//! ONVIF Core uses the April 2005 version of WS-Discovery. Only issue a
//! NetworkVideoTransmitter probe, on the interface the user selected.
use super::{MAX_PREVIEWS, endpoint, xml};
use autobackup_lan::network;
use percent_encoding::percent_decode_str;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    time::{Instant, timeout_at},
};
use uuid::Uuid;

const DEFAULT_NAME: &str = "ONVIF 摄像头";

#[derive(Serialize)]
pub struct Camera {
    name: String,
    address: String,
}

impl Camera {
    // Across replies prefer HTTPS, a stable endpoint and a real name.
    fn key(&self) -> (bool, &str, bool, &str) {
        (
            self.address.starts_with("http://"),
            &self.address,
            self.name == DEFAULT_NAME,
            &self.name,
        )
    }
}

fn probe(id: &str) -> String {
    format!(
        r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"
        xmlns:a="http://schemas.xmlsoap.org/ws/2004/08/addressing"
        xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery"
        xmlns:dn="http://www.onvif.org/ver10/network/wsdl">
      <s:Header>
        <a:MessageID>{id}</a:MessageID>
        <a:ReplyTo><a:Address>http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous</a:Address></a:ReplyTo>
        <a:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To>
        <a:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action>
      </s:Header>
      <s:Body><d:Probe><d:Types>dn:NetworkVideoTransmitter</d:Types></d:Probe></s:Body>
    </s:Envelope>"#
    )
}

fn reply(data: &[u8], ids: &[String], source: Ipv4Addr) -> Option<Camera> {
    let doc = xml(std::str::from_utf8(data).ok()?).ok()?;
    let requested = |id: &str| ids.iter().any(|sent| sent == id.trim());
    if !doc
        .descendants()
        .any(|n| n.has_tag_name("RelatesTo") && n.text().is_some_and(requested))
    {
        return None;
    }
    doc.descendants()
        .filter(|n| n.has_tag_name("ProbeMatch"))
        .filter_map(|node| {
            let field = |name: &str| node.children().find(|n| n.has_tag_name(name))?.text();
            if !field("Types")?
                .split_whitespace()
                .any(|t| t.rsplit(':').next() == Some("NetworkVideoTransmitter"))
            {
                return None;
            }
            // Respect the camera's order within one list of service addresses.
            let address = field("XAddrs")?.split_whitespace().find_map(|value| {
                let (url, _) = endpoint(value, Some(source)).ok()?;
                (url.scheme() != "rtsp" && url.query().is_none()).then(|| url.to_string())
            })?;
            let name = field("Scopes")
                .unwrap_or_default()
                .split_whitespace()
                .find_map(|s| s.strip_prefix("onvif://www.onvif.org/name/"))
                .map(|s| {
                    percent_decode_str(s)
                        .decode_utf8_lossy()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(64)
                        .collect::<String>()
                })
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_NAME.into());
            Some(Camera { name, address })
        })
        .min_by(|a, b| a.key().cmp(&b.key()))
}

pub async fn discover(local_ip: Option<Ipv4Addr>) -> Result<Vec<Camera>, String> {
    let interfaces = network::interfaces();
    let nic = network::select(&interfaces, local_ip)?;
    let socket = UdpSocket::bind((nic.ip, 0))
        .await
        .map_err(|_| "无法使用所选网络，请重新选择本机网络。")?;
    let options = socket2::SockRef::from(&socket);
    // Leave room for a burst of simultaneous replies on busy phones.
    if options
        .recv_buffer_size()
        .is_ok_and(|size| size < 512 * 1024)
    {
        let _ = options.set_recv_buffer_size(512 * 1024);
    }
    options
        .set_multicast_if_v4(&nic.ip)
        .map_err(|_| "当前网络无法使用组播，请手动输入地址。")?;
    let destination = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 3702);
    search(&socket, destination, nic).await
}

fn record(
    devices: &mut BTreeMap<Ipv4Addr, Camera>,
    nic: &network::Interface,
    ids: &[String],
    data: &[u8],
    ip: Ipv4Addr,
) {
    if ip != nic.ip
        && (ip.to_bits() ^ nic.ip.to_bits()).leading_zeros() >= u32::from(nic.prefix)
        && let Some(camera) = reply(data, ids, ip)
        && devices.get(&ip).is_none_or(|old| camera.key() < old.key())
    {
        devices.insert(ip, camera);
    }
}

async fn search(
    socket: &UdpSocket,
    destination: SocketAddrV4,
    nic: &network::Interface,
) -> Result<Vec<Camera>, String> {
    // A fresh ID avoids duplicate-probe suppression if a reply was lost.
    // Keep earlier IDs valid on the same socket for slow cameras.
    let start = Instant::now();
    let mut ids = Vec::new();
    let mut devices = BTreeMap::new();
    let mut buf = vec![0; 32 * 1024];
    let mut remaining = MAX_PREVIEWS;
    for millis in [500, 1500, 4500] {
        let until = start + Duration::from_millis(millis);
        if remaining == 0 || Instant::now() >= until {
            continue;
        }
        let id = format!("urn:uuid:{}", Uuid::new_v4());
        if let Ok(Ok(_)) =
            timeout_at(until, socket.send_to(probe(&id).as_bytes(), destination)).await
        {
            ids.push(id);
        }
        // Bound the total number of packets across all rounds, including
        // malformed or unrelated replies. A busy socket cannot delay retries.
        while remaining > 0 && Instant::now() < until {
            let Ok(result) = timeout_at(until, socket.recv_from(&mut buf)).await else {
                break;
            };
            let (len, from) = result.map_err(|_| "无法接收摄像头回复。")?;
            remaining -= 1;
            if let std::net::IpAddr::V4(ip) = from.ip() {
                record(&mut devices, nic, &ids, &buf[..len], ip);
            }
        }
    }
    if ids.is_empty() {
        return Err("无法搜索，请检查局域网权限或手动输入地址。".into());
    }
    Ok(devices.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_onvif_replies_from_the_advertised_lan_ip() {
        let data = br#"<Envelope xmlns:d="urn:d"><RelatesTo>urn:uuid:test</RelatesTo>
          <d:ProbeMatch><d:Types>tds:Device dn:NetworkVideoTransmitter</d:Types>
          <d:Scopes>onvif://www.onvif.org/name/Front%20Door</d:Scopes>
          <d:XAddrs>http://192.168.1.20:8000/onvif/device_service</d:XAddrs></d:ProbeMatch></Envelope>"#;
        let source = Ipv4Addr::new(192, 168, 1, 20);
        let ids = ["urn:uuid:test".to_owned()];
        let camera = reply(data, &ids, source).unwrap();
        assert_eq!(camera.name, "Front Door");
        assert_eq!(
            camera.address,
            "http://192.168.1.20:8000/onvif/device_service"
        );
        assert!(reply(data, &["stale".to_owned()], source).is_none());
        assert!(reply(data, &ids, Ipv4Addr::new(192, 168, 1, 21)).is_none());
        let other = String::from_utf8_lossy(data).replace("NetworkVideoTransmitter", "Printer");
        assert!(reply(other.as_bytes(), &ids, source).is_none());
    }

    fn interface() -> network::Interface {
        network::Interface {
            name: "test".into(),
            ip: Ipv4Addr::new(192, 168, 1, 2),
            prefix: 24,
        }
    }

    // Capture only on loopback. Simulate cameras that miss the first request,
    // answer the second late and repeat earlier replies during the last round.
    #[tokio::test]
    async fn dropped_delayed_and_duplicate_replies_share_one_search() {
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
        let receiver = std::net::UdpSocket::bind(local).unwrap();
        receiver.set_nonblocking(true).unwrap();
        let socket = UdpSocket::bind(local).await.unwrap();
        let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, receiver.local_addr().unwrap().port());
        let nic = interface();
        assert!(search(&socket, target, &nic).await.unwrap().is_empty());
        let mut ids = Vec::new();
        let mut buf = [0; 2048];
        while let Ok((len, from)) = receiver.recv_from(&mut buf) {
            assert_eq!(from, socket.local_addr().unwrap());
            let doc = xml(std::str::from_utf8(&buf[..len]).unwrap()).unwrap();
            let id = doc
                .descendants()
                .find(|n| n.has_tag_name("MessageID"))
                .unwrap()
                .text()
                .unwrap();
            assert!(id.starts_with("urn:uuid:"));
            assert!(!ids.iter().any(|prior| prior == id));
            ids.push(id.to_owned());
        }
        assert_eq!(ids.len(), 3);
        let mut found = BTreeMap::new();
        for (round, last) in [(2, 53), (0, 11), (1, 20), (2, 11), (2, 20)] {
            let ip = Ipv4Addr::new(192, 168, 1, last);
            record(
                &mut found,
                &nic,
                &ids,
                &message(&ids[round], ip, "Front", 80),
                ip,
            );
        }
        let hosts: Vec<_> = found.keys().map(|ip| ip.octets()[3]).collect();
        assert_eq!(hosts, [11, 20, 53]);
    }

    fn message(id: &str, ip: Ipv4Addr, name: &str, port: u16) -> Vec<u8> {
        format!(
            r#"<Envelope><RelatesTo>{id}</RelatesTo>
            <ProbeMatch><Types>dn:NetworkVideoTransmitter</Types>
            <Scopes>onvif://www.onvif.org/name/{name}</Scopes>
            <XAddrs>http://{ip}:{port}/onvif/device_service</XAddrs></ProbeMatch></Envelope>"#
        )
        .into_bytes()
    }

    #[test]
    fn one_device_per_source_is_independent_of_arrival_order() {
        let nic = interface();
        let ip = Ipv4Addr::new(192, 168, 1, 10);
        let ids = ["first".to_string(), "last".to_string()];
        let mut replies = [
            message("last", ip, "Other", 9000),
            message("first", ip, "Entrance", 8000),
            message("last", ip, "", 8000),
        ];
        for _ in 0..2 {
            let mut found = BTreeMap::new();
            for bytes in &replies {
                record(&mut found, &nic, &ids, bytes, ip);
            }
            assert_eq!(found.len(), 1);
            assert_eq!(
                found[&ip].address,
                "http://192.168.1.10:8000/onvif/device_service"
            );
            assert_eq!(found[&ip].name, "Entrance");
            replies.reverse();
        }
    }

    #[test]
    fn respects_advertised_order_and_prefers_https_between_replies() {
        let nic = interface();
        let ip = Ipv4Addr::new(192, 168, 1, 10);
        let ids = ["current".to_owned()];
        let http = format!("http://{ip}/onvif/device_service");
        let https = format!("https://{ip}/onvif/device_service");
        let packet = |first: &str, second: &str| {
            format!(
                "<Envelope><RelatesTo>current</RelatesTo><ProbeMatch>
               <Types>dn:NetworkVideoTransmitter</Types><XAddrs>{first} {second}</XAddrs>
               </ProbeMatch></Envelope>"
            )
        };
        let secure = packet(&https, &http);
        let plain = packet(&http, &https);
        assert_eq!(reply(secure.as_bytes(), &ids, ip).unwrap().address, https);
        assert_eq!(reply(plain.as_bytes(), &ids, ip).unwrap().address, http);
        let mut found = BTreeMap::new();
        for bytes in [&plain, &secure, &plain] {
            record(&mut found, &nic, &ids, bytes.as_bytes(), ip);
        }
        assert_eq!(found[&ip].address, https);
    }

    #[test]
    fn excludes_own_host_wrong_network_and_previous_search() {
        let nic = interface();
        let mut found = BTreeMap::new();
        let ids = ["new".to_string()];
        for (id, ip) in [
            ("new", nic.ip),
            ("new", Ipv4Addr::new(192, 168, 2, 20)),
            ("old", Ipv4Addr::new(192, 168, 1, 20)),
        ] {
            record(&mut found, &nic, &ids, &message(id, ip, "Test", 80), ip);
        }
        assert!(found.is_empty());
    }
}
