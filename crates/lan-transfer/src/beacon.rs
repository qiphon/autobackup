//! Optional subnet announcements for networks that filter mDNS.
//! Only the display name and listening port are advertised. A beacon is never a grant.
use crate::{
    lan_ip,
    network::Interface,
    sharing::{Device, valid_name},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, task::JoinHandle};

const PORT: u16 = 45873;
const TTL: Duration = Duration::from_secs(14);
const PROTOCOL: &str = "autobackup-lan-v1";
type Entries = HashMap<(Ipv4Addr, u16), (Device, Instant)>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Announcement {
    protocol: String,
    name: String,
    port: u16,
}

fn decode(bytes: &[u8], from: Ipv4Addr, local: Ipv4Addr, mask: u32) -> Option<Device> {
    if bytes.len() > 512
        || from == local
        || !lan_ip(from)
        || (u32::from(from) & mask) != (u32::from(local) & mask)
    {
        return None;
    }
    let msg: Announcement = serde_json::from_slice(bytes).ok()?;
    (msg.protocol == PROTOCOL && valid_name(&msg.name) && msg.port != 0).then_some(Device {
        name: msg.name,
        ip: from,
        port: msg.port,
    })
}

fn merge(entries: &mut Entries, devices: &mut Vec<Device>, now: Instant) {
    entries.retain(|_, (_, time)| now.saturating_duration_since(*time) < TTL);
    for (device, _) in entries.values() {
        if !devices
            .iter()
            .any(|d| d.ip == device.ip && d.port == device.port)
        {
            devices.push(device.clone());
        }
    }
}

pub struct Beacon {
    entries: Arc<Mutex<Entries>>,
    worker: JoinHandle<()>,
}

impl Beacon {
    pub async fn start(interface: &Interface, name: &str, port: u16) -> io::Result<Self> {
        if !(1..=30).contains(&interface.prefix) {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        let local = interface.ip;
        let mask = u32::MAX << (32 - interface.prefix);
        let target = Ipv4Addr::from(u32::from(local) | !mask);
        if !lan_ip(target) {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        let receive = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
        let send = UdpSocket::bind((local, 0)).await?;
        send.set_broadcast(true)?;
        let packet = serde_json::to_vec(&Announcement {
            protocol: PROTOCOL.into(),
            name: name.into(),
            port,
        })?;
        let entries = Arc::new(Mutex::new(Entries::new()));
        let found = entries.clone();
        let worker = tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(4));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut buf = [0u8; 513];
            loop {
                tokio::select! {
                    _=tick.tick()=>{
                        let _=send.send_to(&packet,(target,PORT)).await;
                        if let Ok(mut map)=found.lock() {map.retain(|_,(_,t)|t.elapsed()<TTL);}
                    }
                    result=receive.recv_from(&mut buf)=>{
                        let Ok((n,SocketAddr::V4(src)))=result else {break};
                        if let Some(device)=decode(&buf[..n],*src.ip(),local,mask)
                            && let Ok(mut map)=found.lock() {
                            let key=(device.ip,device.port);
                            if map.len()<128 || map.contains_key(&key) {map.insert(key,(device,Instant::now()));}
                        }
                    }
                }
            }
        });
        Ok(Self { entries, worker })
    }

    pub fn append(&self, devices: &mut Vec<Device>) {
        if let Ok(mut map) = self.entries.lock() {
            merge(&mut map, devices, Instant::now());
        }
    }
}

impl Drop for Beacon {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_same_network_valid_announcements_and_expires_duplicates() {
        let local = Ipv4Addr::new(192, 168, 1, 2);
        let other = Ipv4Addr::new(192, 168, 1, 3);
        let parse = |data: &[u8], ip| decode(data, ip, local, 0xffffff00);
        let good = br#"{"protocol":"autobackup-lan-v1","name":"Mac","port":4321}"#;
        for ip in [
            local,
            Ipv4Addr::new(192, 168, 2, 3),
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(8, 8, 8, 8),
        ] {
            assert!(parse(good, ip).is_none());
        }
        for data in [
            r#"{"protocol":"other","name":"Mac","port":4321}"#,
            r#"{"protocol":"autobackup-lan-v1","name":"","port":4321}"#,
            r#"{"protocol":"autobackup-lan-v1","name":"Mac","port":0}"#,
            r#"{"protocol":"autobackup-lan-v1","name":"Mac","port":4321,"ip":"10.0.0.1"}"#,
            "bad",
        ] {
            assert!(parse(data.as_bytes(), other).is_none());
        }
        let d = parse(good, other).unwrap();
        assert_eq!(d.ip, other);
        let now = Instant::now();
        let mut entries = Entries::from([((other, 4321), (d, now))]);
        let mut list = Vec::new();
        merge(&mut entries, &mut list, now);
        merge(&mut entries, &mut list, now);
        assert_eq!(list.len(), 1);
        list.clear();
        merge(&mut entries, &mut list, now + TTL);
        assert!(list.is_empty());
    }
}
