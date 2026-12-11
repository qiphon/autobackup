use autobackup_lan::{Record, Session, invite_url, lan_ip};
use std::{
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::PathBuf,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

#[derive(Default)]
pub struct Transfer(Mutex<Option<Session>>);

pub(crate) fn directory(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("lan-received"))
        .map_err(|_| "无法打开应用数据目录。".into())
}

pub(crate) fn address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // UDP connect selects a local interface without sending any datagram.
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if lan_ip(ip) => Some(ip),
        _ => None,
    }
}

#[tauri::command]
pub async fn lan_start(app: AppHandle) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        let result: serde_json::Value = tauri_plugin_autobackup_permissions::handle(&app)
            .run_mobile_plugin_async("requestLan", ())
            .await
            .map_err(|_| "无法申请局域网权限。")?;
        if result["granted"].as_bool() != Some(true) {
            return Err("请允许局域网访问，再点击开启接收。".into());
        }
    }
    let state = app.state::<Transfer>();
    let mut running = state.0.lock().await;
    if let Some(session) = running.as_ref().filter(|session| session.active()) {
        return Ok(session.url.clone());
    }
    let ip = address().ok_or("请先连接具有 IPv4 地址的 Wi-Fi 或有线局域网。")?;
    let session = Session::start(directory(&app)?, ip)
        .await
        .map_err(|_| "无法开启接收，请检查局域网权限和网络连接。")?;
    let url = session.url.clone();
    *running = Some(session);
    Ok(url)
}

#[tauri::command]
pub async fn lan_stop(app: AppHandle) {
    app.state::<Transfer>().0.lock().await.take();
}

#[tauri::command]
pub async fn lan_status(app: AppHandle) -> Option<String> {
    app.state::<Transfer>()
        .0
        .lock()
        .await
        .as_ref()
        .filter(|session| session.active())
        .map(|session| session.url.clone())
}

#[tauri::command]
pub async fn lan_history(app: AppHandle) -> Result<Vec<Record>, String> {
    autobackup_lan::history(&directory(&app)?)
        .await
        .map_err(|_| "无法读取接收记录。".into())
}

#[tauri::command]
pub async fn lan_send(app: AppHandle, link: String) -> Result<(), String> {
    let url = invite_url(&link).ok_or("请输入接收设备生成的 AutoBackup 局域网链接。")?;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| "无法打开系统浏览器。".into())
}

#[tauri::command]
pub async fn lan_download(app: AppHandle, id: String) -> Result<(), String> {
    let url = autobackup_lan::download(directory(&app)?, id)
        .await
        .map_err(|_| "无法打开接收的文件。")?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| "无法打开下载页面。".into())
}
