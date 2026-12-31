// A manual adapter remains pinned. An automatic session may migrate only
// after a trusted peer proves it is reachable via the new local address.
use super::{Nearby, advertise, saved_name};
use autobackup_lan::{
    Session,
    network::{self, Interface},
    sharing::Sharing,
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::sync::{Notify, watch};

fn candidate<'a>(previous: &Interface, interfaces: &'a [Interface]) -> Option<&'a Interface> {
    if interfaces.iter().any(|entry| entry.ip == previous.ip) {
        return None;
    }
    let mut same = interfaces
        .iter()
        .filter(|entry| entry.name == previous.name);
    match (same.next(), same.next(), interfaces) {
        (Some(entry), None, _) | (None, None, [entry]) => Some(entry),
        _ => None,
    }
}

pub(super) fn monitor(
    app: AppHandle,
    previous: Interface,
    sharing: Arc<Sharing>,
    mut closed: watch::Receiver<bool>,
) -> Arc<Notify> {
    let wake = Arc::new(Notify::new());
    let check = wake.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = closed.changed() => break,
                _ = check.notified() => (),
                // The webview may be suspended while the screen is locked.
                _ = tokio::time::sleep(Duration::from_secs(12)) => (),
            }
            let interfaces = network::interfaces();
            let Some(target) = candidate(&previous, &interfaces) else {
                continue;
            };
            tokio::select! {
                biased;
                _ = closed.changed() => break,
                result = migrate(&app, &sharing, &previous, target) => {
                    if result.is_ok() { break; }
                }
            }
            // Avoid rapidly retrying an offline or incompatible peer.
            tokio::select! {
                _ = closed.changed() => break,
                _ = tokio::time::sleep(Duration::from_secs(6)) => (),
            }
        }
    });
    wake
}

async fn migrate(
    app: &AppHandle,
    old: &Arc<Sharing>,
    previous: &Interface,
    target: &Interface,
) -> Result<(), String> {
    let state = app.state::<Nearby>();
    #[cfg(target_os = "ios")]
    let native_devices = super::ios_discovery(app).await;
    let (start_bytes, nearby) = {
        let guard = state.0.lock().await;
        let active = guard.as_ref().ok_or("已停止共享")?;
        if !active.automatic || active.session.transfer_active().await {
            return Err("正在传输".into());
        }
        let (nearby, _) = super::discover(
            active,
            #[cfg(target_os = "ios")]
            native_devices,
        );
        (active.session.traffic.load(Ordering::Relaxed), nearby)
    };
    tokio::time::sleep(Duration::from_millis(750)).await;
    let still_selected =
        || candidate(previous, &network::interfaces()).map(|n| n.ip) == Some(target.ip);
    if !still_selected() || !old.trusted_network(target.ip, &nearby).await || !still_selected() {
        return Err("未确认可信网络".into());
    }
    let name = saved_name(app)?.ok_or("设备名称不可用")?;
    let session = Session::share(crate::lan::directory(app)?, target.ip, name.clone())
        .await
        .map_err(|_| "无法恢复共享")?;
    let mut guard = state.0.lock().await;
    let active = guard.as_mut().ok_or("已停止共享")?;
    if !active.automatic
        || !active
            .session
            .sharing
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, old))
        || active.session.traffic.load(Ordering::Relaxed) != start_bytes
        || active.session.transfer_active().await
        || old.interactive()
        || !still_selected()
    {
        return Err("会话已变化".into());
    }
    session
        .sharing
        .as_ref()
        .ok_or("共享未开启")?
        .inherit_paused(old)
        .await;
    // The UDP socket listens on all adapters. Release its port before rebinding.
    if let Some(beacon) = active.beacon.take() {
        beacon.shutdown().await;
    }
    let replacement = advertise(app, session, target, name, true).await?;
    crate::input::stop(app, None).await;
    crate::cast::stop(app).await;
    *active = replacement;
    Ok(())
}

#[test]
fn only_move_after_address_loss_and_never_guess_between_adapters() {
    let nic = |name: &str, n| Interface {
        name: name.into(),
        ip: std::net::Ipv4Addr::new(192, 168, 1, n),
        prefix: 24,
    };
    let old = nic("wifi", 2);
    let moved = nic("wifi", 3);
    let ethernet = nic("eth", 4);
    assert!(candidate(&old, &[]).is_none());
    assert!(candidate(&old, &[moved.clone(), old.clone()]).is_none());
    assert!(candidate(&old, &[ethernet.clone(), nic("other", 5)]).is_none());
    assert!(candidate(&old, &[moved.clone(), nic("wifi", 6)]).is_none());
    assert_eq!(
        candidate(&old, &[ethernet, moved.clone()]).unwrap().ip,
        moved.ip
    );
}
