//! Keep camera sockets on the source address used for the playback decision.
//! The peer-sharing listener and the default internet route can be unrelated.
use autobackup_lan::network::{self, Interface};
use std::net::Ipv4Addr;

pub(super) const NO_LAN: &str = "摄像头没有可用的局域网接口，请连接 Wi-Fi 或有线网络。";
const DISCONNECTED: &str = "摄像头所选网络已断开，请重新选择本机网络。";
const NO_ROUTE: &str = "无法确定摄像头的网络出口，请检查 Wi-Fi 或 VPN 的局域网设置。";
const CONFLICT: &str = "摄像头流量未走所选局域网，请检查本机网络或 VPN 的局域网设置。";

pub(super) fn select(
    requested: Option<Ipv4Addr>,
    camera: Ipv4Addr,
    resume: bool,
) -> Result<Interface, String> {
    let interfaces = network::interfaces();
    choose(
        &interfaces,
        requested,
        camera,
        network::route_ip(camera),
        resume,
    )
    .cloned()
}

fn choose(
    interfaces: &[Interface],
    requested: Option<Ipv4Addr>,
    camera: Ipv4Addr,
    routed: Option<Ipv4Addr>,
    resume: bool,
) -> Result<&Interface, String> {
    let find = |ip| interfaces.iter().find(|nic| nic.ip == ip);
    let selected = match requested {
        Some(ip) => find(ip).ok_or(DISCONNECTED)?,
        None => {
            let first = interfaces.first().ok_or(NO_LAN)?;
            // Prefer the actual route to this endpoint over the first adapter.
            // If it goes outside the LAN, a new manual connection can still
            // bind a directly attached interface, e.g. Wi-Fi without internet.
            routed
                .and_then(find)
                .or_else(|| {
                    interfaces
                        .iter()
                        .filter(|nic| {
                            (1..=32).contains(&nic.prefix)
                                && (nic.ip.to_bits() ^ camera.to_bits()).leading_zeros()
                                    >= u32::from(nic.prefix)
                        })
                        .max_by_key(|nic| nic.prefix)
                })
                .unwrap_or(first)
        }
    };
    // A saved URL alone can contain a secret. Never replay it over an
    // unknown route, a filtered tunnel, or a different explicitly chosen NIC.
    if resume && routed.ok_or(NO_ROUTE)? != selected.ip {
        return Err(CONFLICT.into());
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nic(name: &str, ip: &str) -> Interface {
        Interface {
            name: name.into(),
            ip: ip.parse().unwrap(),
            prefix: 24,
        }
    }

    #[test]
    fn all_three_automatic_previews_use_the_camera_route_even_after_adapter_reordering() {
        let wifi = nic("wlan0", "192.168.3.20");
        let list = [nic("eth0", "192.168.1.20"), wifi.clone()];
        for n in 1..=3 {
            let target = Ipv4Addr::new(192, 168, 3, n);
            for resume in [false, true] {
                let selected = choose(&list, None, target, Some(wifi.ip), resume).unwrap();
                assert_eq!(selected.ip, wifi.ip);
            }
        }
    }

    #[test]
    fn tunnels_unavailable_routes_and_explicit_selections_never_redirect_history() {
        let wifi = nic("wlan0", "192.168.3.20");
        let ethernet = nic("eth0", "192.168.1.20");
        let list = [ethernet.clone(), wifi.clone()];
        let camera = Ipv4Addr::new(192, 168, 3, 40);
        let vpn = Some(Ipv4Addr::new(10, 8, 0, 2));
        assert_eq!(
            choose(&list, None, camera, vpn, true).unwrap_err(),
            CONFLICT
        );
        assert_eq!(
            choose(&list, None, camera, None, true).unwrap_err(),
            NO_ROUTE
        );
        assert_eq!(
            choose(&list, Some(ethernet.ip), camera, Some(wifi.ip), true).unwrap_err(),
            CONFLICT
        );
        assert_eq!(
            choose(&list, vpn, camera, Some(wifi.ip), false).unwrap_err(),
            DISCONNECTED
        );
        assert_eq!(choose(&[], None, camera, None, true).unwrap_err(), NO_LAN);
        assert_eq!(choose(&list, None, camera, vpn, false).unwrap().ip, wifi.ip);
        assert_eq!(
            choose(&list, Some(ethernet.ip), camera, Some(wifi.ip), false)
                .unwrap()
                .ip,
            ethernet.ip
        );
    }
}
