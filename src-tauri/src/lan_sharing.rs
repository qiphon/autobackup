use autobackup_lan::{
    Session,
    sharing::{Connection, Device, valid_name},
};
use serde::Serialize;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

struct Active {
    session: Session,
    #[cfg(not(target_os = "ios"))]
    discovery: autobackup_lan::discovery::Discovery,
}

#[derive(Default)]
pub struct Nearby(Mutex<Option<Active>>);

#[derive(Default, Serialize)]
pub struct Snapshot {
    enabled: bool,
    name: Option<String>,
    pin: Option<String>,
    devices: Vec<Device>,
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

#[tauri::command]
pub async fn lan_sharing_start(app: AppHandle, name: String) -> Result<(), String> {
    let name = name.trim().to_owned();
    if !valid_name(&name) {
        return Err("请输入有效的用户名（最多 96 字节）。".into());
    }
    let state = app.state::<Nearby>();
    let mut active = state.0.lock().await;
    if active.is_some() {
        return Ok(());
    }
    #[cfg(target_os = "android")]
    {
        let permission: serde_json::Value = native(&app, "requestLan", ()).await?;
        if permission["granted"].as_bool() != Some(true) {
            return Err("请允许局域网访问，再开启共享。".into());
        }
    }
    let ip = crate::lan::address().ok_or("请连接具有 IPv4 地址的局域网。")?;
    restore_name(&app, Some(&name))?;
    let session = Session::share(crate::lan::directory(&app)?, ip, name.clone())
        .await
        .map_err(|_| "无法开启局域网共享。")?;
    let port = url::Url::parse(&session.url)
        .ok()
        .and_then(|url| url.port())
        .ok_or("无法确定共享端口。")?;

    #[cfg(not(target_os = "ios"))]
    let discovery = autobackup_lan::discovery::Discovery::start(&name, ip, port)
        .map_err(|_| "无法启用设备发现，请检查当前网络。")?;
    #[cfg(mobile)]
    {
        let _: serde_json::Value = native(
            &app,
            "startDiscovery",
            serde_json::json!({ "name": name, "port": port }),
        )
        .await?;
    }
    *active = Some(Active {
        session,
        #[cfg(not(target_os = "ios"))]
        discovery,
    });
    Ok(())
}

#[tauri::command]
pub async fn lan_sharing_stop(app: AppHandle) -> Result<(), String> {
    let state = app.state::<Nearby>();
    let mut active = state.0.lock().await;
    active.take();
    crate::cast::stop(&app).await;
    #[cfg(mobile)]
    {
        let _: serde_json::Value = native(&app, "stopDiscovery", ()).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn lan_sharing_status(app: AppHandle) -> Result<Snapshot, String> {
    let name = saved_name(&app)?;
    let state = app.state::<Nearby>();
    let lock = state.0.lock().await;
    let Some(active) = lock.as_ref() else {
        return Ok(Snapshot {
            name,
            ..Snapshot::default()
        });
    };
    let sharing = active.session.sharing.as_ref().ok_or("共享尚未开启。")?;
    #[cfg(not(target_os = "ios"))]
    let (devices, error) = (active.discovery.devices(), None);
    #[cfg(target_os = "ios")]
    let (devices, error) = {
        #[derive(serde::Deserialize)]
        struct NativeSnapshot {
            devices: Vec<Device>,
            error: Option<String>,
        }
        let snapshot: NativeSnapshot = native(&app, "discoveryStatus", ()).await?;
        (snapshot.devices, snapshot.error)
    };
    Ok(Snapshot {
        enabled: true,
        name,
        pin: Some(sharing.pin.clone()),
        devices,
        error,
        connections: sharing.connections().await,
        clipboard: sharing.received_clipboard().await,
    })
}

#[tauri::command]
pub async fn lan_sharing_connect(
    app: AppHandle,
    device: Device,
    pin: String,
) -> Result<(), String> {
    let state = app.state::<Nearby>();
    let active = state.0.lock().await;
    let sharing = active
        .as_ref()
        .and_then(|active| active.session.sharing.as_ref())
        .ok_or("请先开启共享。")?;
    sharing.connect(device, pin.trim().to_owned()).await
}

#[tauri::command]
pub async fn lan_sharing_clipboard(
    app: AppHandle,
    link: String,
    text: String,
) -> Result<(), String> {
    let state = app.state::<Nearby>();
    let active = state.0.lock().await;
    let sharing = active
        .as_ref()
        .and_then(|active| active.session.sharing.as_ref())
        .ok_or("请先开启共享。")?;
    sharing.send_clipboard(&link, text).await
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

pub(crate) async fn shared(app: &AppHandle) -> Result<std::sync::Arc<autobackup_lan::sharing::Sharing>, String> {
    let state = app.state::<Nearby>();
    let active = state.0.lock().await;
    active.as_ref().and_then(|a| a.session.sharing.clone()).ok_or_else(|| "请先开启共享。".into())
}
