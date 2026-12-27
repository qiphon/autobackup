use autobackup_lan::{Record, Session, invite_url, network};
use std::path::PathBuf;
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
    let ip = network::select(&network::interfaces(), None)?.ip;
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

// Bind every IPC operation to the invitation visible when it started. A late
// file chunk or draft must never land in a replacement session.
async fn web_room(
    app: &AppHandle,
    link: &str,
) -> Result<std::sync::Arc<autobackup_lan::web::Room>, String> {
    app.state::<Transfer>()
        .0
        .lock()
        .await
        .as_ref()
        .filter(|session| session.url == link)
        .and_then(Session::web)
        .ok_or_else(|| "网页分享已结束，请重新开启。".into())
}

#[derive(serde::Serialize)]
pub struct WebUpdates {
    connected: bool,
    messages: Vec<autobackup_lan::web::Message>,
}

#[tauri::command]
pub async fn lan_web_messages(
    app: AppHandle,
    link: String,
    after: u64,
) -> Result<WebUpdates, String> {
    let room = web_room(&app, &link).await?;
    Ok(WebUpdates {
        connected: room.connected().await,
        messages: room.messages(after).await,
    })
}

#[tauri::command]
pub async fn lan_web_send(
    app: AppHandle,
    link: String,
    kind: String,
    text: String,
) -> Result<(), String> {
    Ok(web_room(&app, &link).await?.send(&kind, text).await?)
}

#[tauri::command]
pub async fn lan_web_begin(
    app: AppHandle,
    link: String,
    name: String,
    bytes: u64,
) -> Result<String, String> {
    Ok(web_room(&app, &link).await?.begin(&name, bytes).await?)
}

#[tauri::command]
pub async fn lan_web_append(
    app: AppHandle,
    link: String,
    id: String,
    offset: u64,
    data: String,
) -> Result<(), String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let room = web_room(&app, &link).await?;
    let bytes = STANDARD.decode(data).map_err(|_| "文件分片无效")?;
    Ok(room.append(&id, offset, &bytes).await?)
}
