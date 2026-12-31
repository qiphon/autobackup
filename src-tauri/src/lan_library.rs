//! Only the main app can choose, revoke or read a paired library.
use crate::{lan, lan_sharing};
use autobackup_lan::sharing::{
    Sharing,
    library::{Catalog, Kind, Page, Video},
};
#[cfg(desktop)]
mod desktop;
#[cfg(mobile)]
mod mobile;

pub fn install(_app: &AppHandle, sharing: &Sharing) {
    #[cfg(mobile)]
    sharing.set_library_provider(std::sync::Arc::new(mobile::Mobile(_app.clone())));
    #[cfg(desktop)]
    sharing.set_library_provider(std::sync::Arc::new(desktop::Desktop));
}

#[derive(serde::Serialize)]
pub struct Settings {
    #[serde(flatten)]
    catalog: Catalog,
    mobile: bool,
    persistent: bool,
}

use tauri::{AppHandle, Manager, WebviewWindow};

fn main_view(window: &WebviewWindow) -> Result<&AppHandle, String> {
    if window.label() != "main" {
        return Err("仅主窗口可管理同步内容。".into());
    }
    Ok(window.app_handle())
}

#[tauri::command]
pub async fn lan_library(
    window: WebviewWindow,
    link: String,
    action: String,
    kind: Option<Kind>,
    enabled: Option<bool>,
    id: Option<String>,
) -> Result<Settings, String> {
    let sharing = lan_sharing::shared(main_view(&window)?).await?;
    let catalog = match action.as_str() {
        "choose" => {
            sharing.local_library(&link).await?;
            let kind = kind.ok_or("缺少共享类型。")?;
            #[cfg(desktop)]
            let root = desktop::choose(&window, kind).await?;
            #[cfg(mobile)]
            let root = mobile::choose(&window, kind).await?;
            match root {
                Some(root) => sharing.library_add_root(&link, root).await,
                None => sharing.local_library(&link).await,
            }
        }
        "status" => sharing.local_library(&link).await,
        "set" => {
            sharing
                .library_set(
                    &link,
                    kind.ok_or("缺少同步类型。")?,
                    enabled.ok_or("缺少开关状态。")?,
                )
                .await
        }
        "remove" => {
            sharing
                .library_remove(&link, &id.ok_or("缺少文件编号。")?)
                .await
        }
        _ => Err("无效的同步操作。".into()),
    }?;
    let persistent = sharing
        .input_preferences()
        .await
        .is_ok_and(|map| map.contains_key(&link));
    Ok(Settings {
        catalog,
        mobile: cfg!(mobile),
        persistent,
    })
}

#[tauri::command]
pub async fn library_file_start(
    window: WebviewWindow,
    link: String,
    kind: Kind,
    name: String,
    size: u64,
) -> Result<String, String> {
    let app = main_view(&window)?;
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|_| "无法打开缓存目录。")?;
    lan_sharing::shared(app)
        .await?
        .library_begin(&link, kind, &cache, &name, size)
        .await
}

#[tauri::command]
pub async fn library_file_finish(
    window: WebviewWindow,
    id: String,
    cancel: bool,
) -> Result<(), String> {
    lan_sharing::shared(main_view(&window)?)
        .await?
        .library_finish(&id, cancel)
        .await
}

#[tauri::command]
pub async fn lan_library_remote(
    window: WebviewWindow,
    link: String,
    revision: Option<u64>,
) -> Result<Option<Catalog>, String> {
    lan_sharing::shared(main_view(&window)?)
        .await?
        .remote_library(&link, revision)
        .await
}

#[tauri::command]
pub async fn lan_library_preview(
    window: WebviewWindow,
    link: String,
    id: String,
    thumbnail: Option<bool>,
) -> Result<tauri::ipc::Response, String> {
    let (sharing, mut stopped) = lan_sharing::session_files(main_view(&window)?).await?;
    tokio::select! {
        _ = stopped.wait_for(|v| *v) => Err("共享已关闭。".into()),
        result = async {
          if thumbnail == Some(true) {sharing.library_thumbnail(&link,&id).await}
          else {sharing.library_preview(&link, &id).await}
        } => result.map(tauri::ipc::Response::new),
    }
}

#[tauri::command]
pub async fn lan_library_save(
    window: WebviewWindow,
    link: String,
    id: String,
) -> Result<String, String> {
    let app = main_view(&window)?;
    let (sharing, mut stopped) = lan_sharing::session_files(app).await?;
    let directory = lan::directory(app)?;
    let record = tokio::select! {
        _ = stopped.wait_for(|v| *v) => return Err("共享已关闭。".into()),
        result = sharing.library_save(&link, &id, &directory) => result?,
    };
    lan::lan_download(app.clone(), record.id)
        .await
        .map_err(|_| "已接收，可在传输记录中重试保存。".to_owned())
}

#[tauri::command]
pub async fn lan_library_page(
    window: WebviewWindow,
    link: String,
    id: String,
    offset: u32,
) -> Result<Page, String> {
    lan_sharing::shared(main_view(&window)?)
        .await?
        .library_page(&link, &id, offset)
        .await
}

#[derive(Default)]
pub struct Playback(tokio::sync::Mutex<Option<Video>>);

#[tauri::command]
pub async fn lan_library_video(
    window: WebviewWindow,
    link: String,
    id: Option<String>,
    close: Option<String>,
) -> Result<Option<String>, String> {
    let app = main_view(&window)?;
    let playback = app.state::<Playback>();
    let mut active = playback.0.lock().await;
    if let Some(url) = close {
        active.take_if(|v| v.url == url);
        return Ok(None);
    }
    let id = id.ok_or("缺少视频编号。")?;
    active.take();
    let (sharing, mut stopped) = lan_sharing::session_files(app).await?;
    let shutdown = stopped.clone();
    let video = tokio::select! {
        _ = stopped.wait_for(|v| *v) => return Err("共享已关闭。".into()),
        result = sharing.library_video_until(&link, &id, Some(shutdown)) => result?,
    };
    let url = video.url.clone();
    *active = Some(video);
    Ok(Some(url))
}
