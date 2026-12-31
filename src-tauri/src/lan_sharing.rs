use autobackup_lan::{
    Session, network,
    sharing::{Connection, Device, valid_name},
};
use serde::Serialize;
use crate::known_devices;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

mod roaming;

struct Reconnector(tokio::task::JoinHandle<()>);
impl Drop for Reconnector {
    fn drop(&mut self) { self.0.abort(); }
}

struct Active {
    _reconnector: Reconnector,
    check_network: Option<std::sync::Arc<tokio::sync::Notify>>,
    automatic: bool,
    session: Session,
    ip: std::net::Ipv4Addr,
    beacon: Option<autobackup_lan::beacon::Beacon>,
    #[cfg(not(target_os = "ios"))]
    discovery: Option<autobackup_lan::discovery::Discovery>,
    address: String,
    discovery_error: Option<String>,
}

#[derive(Default)]
pub struct Nearby(Mutex<Option<Active>>);

#[derive(Default, Serialize)]
pub struct Snapshot {
    browser_code: Option<String>,
    browser_cast: Option<String>,
    browser_entries: Vec<autobackup_lan::room::Entry>,
    browser_revision: u64,
    browser_delta: bool,
    message_versions: std::collections::HashMap<String, (u64, u64)>,
    interfaces: Vec<network::Interface>,
    network_changed: bool,
    auto_rebind: bool,
    enabled: bool,
    name: Option<String>,
    invitation: Option<autobackup_lan::sharing::Invitation>,
    pin: Option<String>,
    address: Option<String>,
    scanner: bool,
    reconnecting: Vec<String>,
    devices: Vec<Device>,
    known: Vec<known_devices::Known>,
    auto_paired: Vec<Device>,
    #[cfg(desktop)]
    input_preferences: std::collections::HashMap<String, Option<autobackup_lan::sharing::trust::InputPreference>>,
    keyboard_request: Option<String>,
    connections: Vec<Connection>,
    clipboard: Option<String>,
    error: Option<String>,
}

fn name_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("lan-display-name"))
        .map_err(|_| "无法读取用户名设置。".into())
}

static NAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn saved_name(app: &AppHandle) -> Result<Option<String>, String> {
    load_or_create_name(name_path(app)?).map(Some)
}

fn load_or_create_name(path: PathBuf) -> Result<String, String> {
    let _guard = NAME_LOCK.lock().map_err(|_| "无法读取用户名设置。")?;
    match std::fs::read_to_string(&path) {
        Ok(name) if valid_name(&name) => return Ok(name),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("无法读取用户名设置。".into()),
    }
    let name = format!("AutoBackup-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    write_name(path, Some(&name))?;
    Ok(name)
}

pub(crate) fn restore_name(app: &AppHandle, name: Option<&str>) -> Result<(), String> {
    let _guard = NAME_LOCK.lock().map_err(|_| "无法保存用户名。")?;
    write_name(name_path(app)?, name)
}

fn write_name(path: PathBuf, name: Option<&str>) -> Result<(), String> {
    if let Some(value) = name {
        if !valid_name(value) { return Err("备份中的局域网用户名无效。".into()); }
        std::fs::create_dir_all(path.parent().ok_or("无法保存用户名。")?)
            .map_err(|_| "无法保存用户名。")?;
        std::fs::write(path, value).map_err(|_| "无法保存用户名。".to_owned())
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("无法清除旧用户名。".into()),
        }
    }
}

#[cfg(mobile)]
pub(crate) async fn native<T: serde::de::DeserializeOwned>(
    app: &AppHandle,
    command: &str,
    payload: impl serde::Serialize,
) -> Result<T, String> {
    tauri_plugin_autobackup_permissions::handle(app)
        .run_mobile_plugin_async(command, payload)
        .await
        .map_err(|_| "无法操作系统的局域网发现。".into())
}

// Native plugins return an owned file descriptor. Even if a range read or a
// transfer is cancelled, consume the callback and drop the file on this task.
#[cfg(mobile)]
pub(crate) async fn open_descriptor(
    app: &AppHandle, command: &'static str, args: serde_json::Value,
) -> Result<tokio::fs::File, String> {
    use std::os::fd::FromRawFd;
    #[derive(serde::Deserialize)]
    struct Descriptor {
        fd: i32,
    }
    let app = app.clone();
    tokio::spawn(async move {
        let file: Descriptor = native(&app, command, args).await?;
        if file.fd < 0 { return Err("无权访问文件。".into()); }
        // SAFETY: the private plugin transfers sole ownership (detachFd/open).
        Ok(tokio::fs::File::from_std(unsafe { std::fs::File::from_raw_fd(file.fd) }))
    }).await.map_err(|_| "无法打开共享文件。")?
}

#[tauri::command]
pub async fn lan_sharing_start(app: AppHandle, name: String, local_ip: Option<std::net::Ipv4Addr>) -> Result<(), String> {
    start(app, Some(name), local_ip).await.map(|_| ())
}

pub(crate) async fn start(app: AppHandle, name: Option<String>, local_ip: Option<std::net::Ipv4Addr>) -> Result<&'static str, String> {
    let state = app.state::<Nearby>();
    let mut active = state.0.lock().await;
    if active.is_some() {
        return Ok("active");
    }
    // A delayed startup retry must observe a manual stop, even when they race.
    let mut interfaces = None;
    let (name, local_ip) = if let Some(name) = name {
        (name.trim().to_owned(), local_ip)
    } else {
        if known_devices::RESUME_SHARING {
            interfaces = Some(network::interfaces());
        }
        let selection = known_devices::resume_selection(&app, interfaces.as_deref().unwrap_or_default())?;
        match selection {
            known_devices::Resume::Off => return Ok("off"),
            known_devices::Resume::Waiting => return Ok("waiting"),
            known_devices::Resume::Start(ip) => (saved_name(&app)?.ok_or("暂无本机名称")?, ip),
        }
    };
    if !valid_name(&name) {
        return Err("请输入有效的用户名（最多 96 字节）。".into());
    }
    #[cfg(target_os = "android")]
    {
        let permission: serde_json::Value = native(&app, "requestLan", ()).await?;
        if permission["granted"].as_bool() != Some(true) {
            return Err("请允许局域网访问，再开启共享。".into());
        }
    }
    let interfaces = interfaces.unwrap_or_else(network::interfaces);
    let interface = network::select(&interfaces, local_ip)?;
    let ip = interface.ip;
    restore_name(&app, Some(&name))?;
    let session = Session::share(crate::lan::directory(&app)?, ip, name.clone())
        .await
        .map_err(|_| "无法开启局域网共享。")?;
    let next = advertise(&app, session, interface, name, local_ip.is_none()).await?;
    known_devices::set_resume(&app, true, local_ip.map(|_| interface))?;
    *active = Some(next);
    Ok("active")
}

async fn advertise(app: &AppHandle, session: Session, interface: &network::Interface, name: String, automatic: bool) -> Result<Active, String> {
    // Covers both initial sharing and replacing the listener on another interface.
    #[cfg(target_os = "android")]
    crate::android_transfer::protect_lan(app, &session).await?;
    let ip = interface.ip;
    let sharing = session.sharing.as_ref().ok_or("共享未开启")?;
    let file = known_devices::path(app)?;
    sharing.set_trust_file(known_devices::trust_path(app)?);
    crate::lan_library::install(app,sharing);
    sharing.on_pair(move |peer| {
        let _ = known_devices::remember(file.clone(), peer);
    });
    for peer in sharing.connections().await {
        known_devices::remember(known_devices::path(app)?,&peer)?;
    }
    let port = url::Url::parse(&session.url)
        .ok()
        .and_then(|url| url.port())
        .ok_or("无法确定共享端口。")?;

    // Multicast discovery can be unavailable even when unicast works.
    #[cfg(not(target_os = "ios"))]
    let discovery = autobackup_lan::discovery::Discovery::start(&name, ip, port).ok();
    let beacon = autobackup_lan::beacon::Beacon::start(interface, &name, port).await.ok();
    #[cfg(not(target_os = "ios"))]
    let available = discovery.is_some() || beacon.is_some();
    #[cfg(target_os = "ios")]
    let available = true;
    #[cfg(mobile)]
    let available = native::<serde_json::Value>(
        app, "startDiscovery", serde_json::json!({ "name": name, "port": port }),
    ).await.is_ok() && available;
    if let Some(beacon) = &beacon {
        beacon.set_known(known_devices::saved(app)?.into_iter().map(|d| d.ip).filter(|i| *i!=ip).collect());
    }
    let messages = sharing.message_changed.clone();
    let chat_host = app.clone();
    let mut stopped = session.shutdown_signal();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = stopped.changed() => break,
                _ = messages.notified() => {
                    // Coalesce bursts. Never emit a link, text, or file metadata.
                    let _ = chat_host.emit_to("main", "lan-chat-changed", ());
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                }
            }
        }
    });
    let host = app.clone();
    let reconnect = std::sync::Arc::clone(sharing);
    let worker = tokio::spawn(async move {
        // This belongs to the native sharing session, not the LAN page.
        // Never hold the session lock during network requests.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        loop {
            #[cfg(target_os = "ios")]
            let native_devices = ios_discovery(&host).await;
            let devices = {
                let state = host.state::<Nearby>();
                let slot = state.0.lock().await;
                let Some(active) = slot.as_ref() else { break };
                let (devices, _) = discover(active, #[cfg(target_os = "ios")] native_devices);
                devices
            };
            reconnect.reconnect_saved(&devices).await;
            tokio::time::sleep(std::time::Duration::from_secs(6)).await;
        }
    });
    let check_network = automatic.then(|| roaming::monitor(
        app.clone(), interface.clone(), sharing.clone(), session.shutdown_signal(),
    ));
    Ok(Active {
        _reconnector: Reconnector(worker),
        check_network,
        automatic,
        ip,
        beacon,
        address: format!("{ip}:{port}"),
        discovery_error: (!available).then(|| "附近设备发现不可用，请扫码或输入地址连接。".into()),
        session,
        #[cfg(not(target_os = "ios"))]
        discovery,
    })
}

#[tauri::command]
pub async fn lan_sharing_stop(app: AppHandle) -> Result<(), String> {
    stop_session(app, None).await
}

pub(crate) async fn stop_session(app: AppHandle, expected: Option<&str>) -> Result<(), String> {
    let state = app.state::<Nearby>();
    let mut active = state.0.lock().await;
    if expected.is_some_and(|url| active.as_ref().is_none_or(|a| a.session.url != url)) {
        return Ok(());
    }
    active.take();
    crate::input::stop(&app, None).await;
    let saved = known_devices::set_resume(&app,false,None);
    #[cfg(desktop)]
    let saved = saved.and_then(|_| autobackup_lan::sharing::trust::clear_input(&known_devices::trust_path(&app)?));
    drop(active);
    #[cfg(desktop)]
    for (label, view) in app.webview_windows() {
        if label.starts_with("cast-viewer-") { let _ = view.destroy(); }
    }
    crate::cast::stop(&app).await;
    #[cfg(mobile)]
    {
        let _: serde_json::Value = native(&app, "stopDiscovery", ()).await?;
    }
    saved
}

#[cfg(target_os = "ios")]
async fn ios_discovery(app: &AppHandle) -> (Vec<Device>, Option<String>) {
    #[derive(serde::Deserialize)]
    struct NativeSnapshot {
        devices: Vec<Device>,
        error: Option<String>,
    }
    match native::<NativeSnapshot>(app, "discoveryStatus", ()).await {
        Ok(snapshot) => (snapshot.devices, snapshot.error),
        Err(error) => (vec![], Some(error)),
    }
}

fn discover(
    active: &Active,
    #[cfg(target_os = "ios")] (devices, error): (Vec<Device>, Option<String>),
) -> (Vec<Device>, Option<String>) {
    #[cfg(not(target_os = "ios"))]
    let (devices, error) = (active.discovery.as_ref().map(|d| d.devices()).unwrap_or_default(), None);
    let mut devices = devices;
    if let Some(beacon) = &active.beacon {
        beacon.append(&mut devices);
    }
    devices.retain(|d| autobackup_lan::lan_ip(d.ip) && d.port != 0 && valid_name(&d.name)
        && format!("{}:{}", d.ip, d.port) != active.address);
    devices.sort_by_key(|d| (d.ip, d.port));
    devices.dedup_by_key(|d| (d.ip, d.port));
    (devices, error)
}

#[tauri::command]
pub async fn lan_sharing_status(app: AppHandle, browser_code: Option<String>, after: Option<u64>) -> Result<Snapshot, String> {
    let name = saved_name(&app)?;
    let known = known_devices::saved(&app)?;
    let (auto_paired, trust_error) = match autobackup_lan::sharing::trust::enabled(&known_devices::trust_path(&app)?) {
        Ok(devices) => (devices, None),
        Err(error) => (vec![], Some(error)),
    };
    let interfaces = network::interfaces();
    let state = app.state::<Nearby>();
    #[cfg(target_os = "ios")]
    let native_devices = if state.0.lock().await.is_some() {
        ios_discovery(&app).await
    } else {
        (Vec::new(), None)
    };
    let lock = state.0.lock().await;
    let Some(active) = lock.as_ref() else {
        return Ok(Snapshot {
            name,
            interfaces,
            known,
            auto_paired,
            error: trust_error,
            ..Snapshot::default()
        });
    };
    let sharing = active.session.sharing.clone().ok_or("共享尚未开启。")?;
    if let Some(beacon) = &active.beacon {
        beacon.set_known(known.iter().map(|d| d.ip).filter(|ip| *ip != active.ip).collect());
    }
    let (devices, error) = discover(active, #[cfg(target_os = "ios")] native_devices);
    let auto_rebind = active.check_network.is_some() && !auto_paired.is_empty();
    let network_changed = !interfaces.iter().any(|i| i.ip == active.ip);
    if network_changed && let Some(wake) = &active.check_network {
        wake.notify_one();
    }
    let address = active.address.clone();
    let discovery_error = active.discovery_error.clone();
    drop(lock);
    let cursor = after.filter(|_| browser_code.as_ref() == Some(&sharing.room.code));
    let page = sharing.room.page(cursor).await;
    #[cfg(desktop)]
    let input_preferences = sharing.input_preferences().await;
    #[cfg(desktop)]
    let trust_error = trust_error.or_else(|| input_preferences.as_ref().err().cloned());
    Ok(Snapshot {
        network_changed,
        auto_rebind,
        interfaces,
        enabled: true,
        name,
        invitation: sharing.invitation().await,
        pin: Some(sharing.pin().await),
        browser_code: Some(sharing.room.code.clone()),
        browser_cast: sharing.room.cast_source().await,
        browser_entries: page.items,
        browser_revision: page.revision,
        browser_delta: !page.reset,
        message_versions: sharing.message_versions().await,
        address: Some(address),
        known,
        auto_paired,
        #[cfg(desktop)]
        input_preferences: input_preferences.unwrap_or_default(),
        scanner: cfg!(mobile),
        reconnecting: sharing.reconnecting().await,
        devices,
        error: trust_error.or(error).or(discovery_error),
        keyboard_request: sharing.keyboard_request().await,
        connections: sharing.connections().await,
        clipboard: sharing.received_clipboard().await,
    })
}

#[tauri::command]
pub async fn lan_answer_pair(app: AppHandle, id: String, accept: bool, auto_pair: Option<bool>) -> Result<(), String> {
    shared(&app).await?.answer_with(&id, accept, auto_pair.unwrap_or(false)).await
}

#[tauri::command]
pub async fn lan_sharing_connect(
    app: AppHandle,
    device: Device,
    pin: Option<String>,
    auto_pair: Option<bool>,
) -> Result<bool, String> {
    let auto_pair = auto_pair.unwrap_or(false) && pin.is_none();
    let pin = pin.map(|s| s.trim().to_owned());
    let sharing = shared(&app).await?;
    if network::interfaces().iter().any(|i| i.ip == device.ip) {
        return Err("目标地址属于本机，请检查两端的局域网地址和 VPN 设置。".into());
    }
    // A different route requires a matching listener for callbacks. Never
    // replace a manually chosen interface or an established session.
    if autobackup_lan::lan_ip(device.ip) && device.port != 0 {
        let interfaces = network::interfaces();
        if let Some(interface) = network::route_ip(device.ip)
            .and_then(|ip| interfaces.iter().find(|i| i.ip == ip)) {
            let state = app.state::<Nearby>();
            let slot = state.0.lock().await;
            let current = slot.as_ref().ok_or("共享已关闭。")?;
            if current.automatic && current.ip != interface.ip && sharing.connections().await.is_empty()
                && current.session.sharing.as_ref().is_some_and(|s| std::sync::Arc::ptr_eq(s,&sharing)) {
                if current.session.transfer_active().await {
                    return Err("正在传输文件，请稍后再切换网络。".into());
                }
                let mut closed = current.session.shutdown_signal();
                drop(slot);
                let name = saved_name(&app)?.ok_or("请先设置本机名称。")?;
                let session = Session::share(crate::lan::directory(&app)?, interface.ip, name.clone())
                    .await.map_err(|_| "无法在目标网络开启共享。")?;
                let alternate = session.sharing.as_ref().ok_or("共享未开启")?;
                alternate.set_trust_file(known_devices::trust_path(&app)?);
                alternate.inherit_paused(&sharing).await;
                let enrolled = tokio::select! {
                    biased;
                    _ = closed.changed() => return Err("共享已关闭。".into()),
                    result = alternate.connect_preference(device, pin, auto_pair) => result?,
                };
                let mut slot = state.0.lock().await;
                if !slot.as_ref().is_some_and(|a| a.automatic && a.session.sharing.as_ref()
                    .is_some_and(|s| std::sync::Arc::ptr_eq(s,&sharing)))
                    || !sharing.connections().await.is_empty() {
                    return Err("共享会话已变化，请重试。".into());
                }
                let old = slot.as_mut().ok_or("共享已关闭。")?;
                if old.session.transfer_active().await {
                    return Err("正在传输文件，请稍后再切换网络。".into());
                }
                if let Some(beacon) = old.beacon.take() { beacon.shutdown().await; }
                *slot = Some(advertise(&app, session, interface, name, true).await?);
                return Ok(enrolled);
            }
        }
    }
    let enrolled = sharing.connect_preference(device, pin, auto_pair).await?;
    if !std::sync::Arc::ptr_eq(&sharing, &shared(&app).await?) {
        return Err("本机共享已重启，请重新配对。".into());
    }
    Ok(enrolled)
}

#[tauri::command]
pub async fn lan_sharing_disconnect(app: AppHandle, link: String) -> Result<(), String> {
    crate::input::stop(&app, Some(&link)).await;
    // End the live leases. Saved choices belong to the authenticated pairing,
    // which can outlive this particular connection and URL.
    shared(&app).await?.disconnect(&link).await
}

#[cfg(desktop)]
#[tauri::command]
pub async fn remember_lan_input(
    window: tauri::WebviewWindow,
    link: String,
    input: Option<autobackup_lan::sharing::trust::InputPreference>,
) -> Result<(), String> {
    if window.label() != "main" { return Err("仅主窗口可保存键鼠共享设置。".into()); }
    let state = window.app_handle().state::<Nearby>();
    let active = state.0.lock().await;
    let sharing = active.as_ref().and_then(|a| a.session.sharing.as_ref()).ok_or("共享未开启。")?;
    sharing.remember_input(&link, input).await
}

#[tauri::command]
pub async fn lan_scan_pair(app: AppHandle) -> Result<String, String> {
    #[cfg(mobile)]
    {
        shared(&app).await?;
        let result: serde_json::Value = native(&app, "scanPair", ()).await
            .map_err(|_| "无法启动扫码，请检查相机权限。")?;
        Ok(result["code"].as_str().unwrap_or_default().to_string())
    }
    #[cfg(not(mobile))]
    {
        let _ = app;
        Err("请用手机扫描配对码。".into())
    }
}

#[tauri::command]
pub async fn lan_sharing_clipboard(
    app: AppHandle,
    link: String,
    text: String,
) -> Result<(), String> {
    let (sharing, mut stop) = session_files(&app).await?;
    let (_, mut disconnected) = sharing.watch_connection(&link).await.ok_or("设备已断开。")?;
    tokio::select! {
        biased;
        _ = stop.changed() => Err("共享已关闭。".into()),
        _ = disconnected.changed() => Err("设备已断开。".into()),
        sent = sharing.send_clipboard(&link, text) => sent,
    }
}

#[tauri::command]
pub async fn lan_sharing_files(app: AppHandle, link: String, images: bool) -> Result<(), String> {
    let state = app.state::<Nearby>();
    let active = state.0.lock().await;
    let sharing = active
        .as_ref()
        .and_then(|active| active.session.sharing.as_ref())
        .ok_or("请先开启共享。")?;
    if !sharing
        .connections()
        .await
        .iter()
        .any(|connection| connection.link == link)
    {
        return Err("请先配对设备。".into());
    }
    let mut url = autobackup_lan::invite_url(&link).ok_or("设备连接已失效。")?;
    if images {
        url.set_query(Some("images=1"));
    }
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| "无法打开发送页。".into())
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn generated_name_is_stable_and_yields_to_restored_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lan-display-name");
        let first = load_or_create_name(path.clone()).unwrap();
        assert!(first.starts_with("AutoBackup-") && valid_name(&first));
        assert_eq!(load_or_create_name(path.clone()).unwrap(), first);
        write_name(path.clone(), Some("工作手机")).unwrap();
        assert_eq!(load_or_create_name(path).unwrap(), "工作手机");
    }
}

pub(crate) async fn session_files(app: &AppHandle) -> Result<(std::sync::Arc<autobackup_lan::sharing::Sharing>, tokio::sync::watch::Receiver<bool>), String> {
    let slot = app.state::<Nearby>();
    let guard = slot.0.lock().await;
    let session = &guard.as_ref().ok_or("局域网共享已关闭。")?.session;
    Ok((session.sharing.clone().ok_or("请先开启共享。")?, session.shutdown_signal()))
}

pub(crate) async fn shared(app: &AppHandle) -> Result<std::sync::Arc<autobackup_lan::sharing::Sharing>, String> {
    let state = app.state::<Nearby>();
    let active = state.0.lock().await;
    active.as_ref().and_then(|a| a.session.sharing.clone()).ok_or_else(|| "请先开启共享。".into())
}


#[tauri::command]
pub async fn lan_messages(
    app: AppHandle, link: String, after: Option<u64>,
) -> Result<autobackup_lan::history::Page<autobackup_lan::sharing::Message>, String> {
    shared(&app).await?.message_page(&link, after).await.ok_or("设备已断开。".into())
}

#[tauri::command]
pub async fn lan_send_message(app: AppHandle, link: String, text: String) -> Result<(),String> {
    shared(&app).await?.send_message(&link,text).await
}

#[tauri::command]
pub async fn browser_room(app: AppHandle, text: Option<String>) -> Result<(), String> {
    let sharing = shared(&app).await?;
    if let Some(text) = text {
        return sharing.room.add("本机".into(), text, None).await.map_err(|(_, msg)| msg.to_owned());
    }
    app.opener().open_url(format!("http://{}/?code={}", sharing.browser_address(), sharing.room.code), None::<&str>)
        .map_err(|_| "请在浏览器中打开上方地址。".to_owned())
}

#[tauri::command]
pub async fn browser_cast_frame(window: tauri::WebviewWindow, stop: bool, after: Option<u64>) -> Result<Option<(u64, Option<String>)>, String> {
    if window.label() != "main" { return Err("仅主界面可接收浏览器投屏".into()); }
    let (sharing, mut closed) = session_files(window.app_handle()).await?;
    tokio::select! {
        biased;
        _ = closed.changed() => Ok(None),
        frame = sharing.room.next_cast(stop, after) => Ok(frame),
    }
}

#[tauri::command]
pub async fn browser_file_start(
    window: tauri::WebviewWindow, code: String, name: String, size: u64,
) -> Result<String, String> {
    if window.label() != "main" { return Err("仅主窗口可发送文件。".into()); }
    let app = window.app_handle();
    let sharing = shared(app).await?;
    if sharing.room.code != code { return Err("共享已重启，请重新选择文件。".into()); }
    let cache = app.path().app_cache_dir().map_err(|_| "无法打开缓存目录。")?;
    sharing.room.begin_file(&cache.join("room-files"), &name, size).await
}

#[tauri::command]
pub async fn browser_file_chunk(
    window: tauri::WebviewWindow, request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    append_chunk(window, request, Destination::Room).await
}

#[tauri::command]
pub async fn peer_file_chunk(
    window: tauri::WebviewWindow, request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    append_chunk(window, request, Destination::Peer).await
}

#[tauri::command]
pub async fn library_file_chunk(
    window: tauri::WebviewWindow, request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    append_chunk(window, request, Destination::Library).await
}

pub(crate) fn binary_chunk<'a>(
    request: &'a tauri::ipc::Request<'_>,
) -> Result<(&'a str, u64, std::borrow::Cow<'a, [u8]>), String> {
    use std::borrow::Cow;
    let headers = request.headers();
    let id = headers.get("x-file-id").and_then(|v| v.to_str().ok()).ok_or("缺少文件标识。")?;
    let offset = headers.get("x-file-offset").and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok()).ok_or("缺少分片位置。")?;
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) if bytes.len() <= 1024 * 1024 => Cow::Borrowed(bytes.as_slice()),
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(values)) if values.len() <= 1024 * 1024 => {
            // Some WebViews use the JSON postMessage fallback for binary IPC.
            let decoded = values.iter().map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect::<Option<Vec<_>>>().ok_or("文件分片无效。")?;
            Cow::Owned(decoded)
        }
        _ => return Err("不支持的文件分片。".into()),
    };
    Ok((id, offset, bytes))
}

enum Destination { Room, Peer, Library }

async fn append_chunk(
    window: tauri::WebviewWindow, request: tauri::ipc::Request<'_>, target: Destination,
) -> Result<(), String> {
    if window.label() != "main" { return Err("仅主窗口可发送文件。".into()); }
    let (id, offset, data) = binary_chunk(&request)?;
    let bytes = data.as_ref();
    let sharing = shared(window.app_handle()).await?;
    match target {
        Destination::Peer => sharing.upload_chunk(id, offset, bytes).await,
        Destination::Room => sharing.room.append_file(id, offset, bytes).await,
        Destination::Library => sharing.library_append(id, offset, bytes).await,
    }
}

#[tauri::command]
pub async fn browser_file_finish(
    window: tauri::WebviewWindow, id: String, cancel: bool,
) -> Result<(), String> {
    if window.label() != "main" { return Err("仅主窗口可发送文件。".into()); }
    shared(window.app_handle()).await?.room.finish_file(&id, cancel).await
}

#[tauri::command]
pub async fn peer_file_start(
    window: tauri::WebviewWindow, link: String, name: String, size: u64,
) -> Result<String, String> {
    if window.label() != "main" { return Err("仅主窗口可发送文件。".into()); }
    shared(window.app_handle()).await?.start_upload(link, &name, size).await
}

#[tauri::command]
pub async fn peer_file_finish(
    window: tauri::WebviewWindow, id: String, cancel: bool,
) -> Result<(), String> {
    if window.label() != "main" { return Err("仅主窗口可发送文件。".into()); }
    shared(window.app_handle()).await?.finish_upload(&id, cancel).await
}
