#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_only_serializes_supported_preferences() {
        let content = configuration("device_code", Some("手机".into()), None).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&content).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "schema_version": 1,
                "authorization_mode": "device_code",
                "lan_display_name": "手机"
            })
        );
    }

    #[test]
    fn manual_backup_keeps_bookmark_title_and_address() {
        let item = crate::browser::Bookmark {
            title: "我的文档".to_owned(),
            url: "https://example.org/docs".to_owned(),
        };
        let body = configuration("device_code", None, Some(vec![item])).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["bookmarks"][0]["title"], "我的文档");
        assert_eq!(value["bookmarks"][0]["url"], "https://example.org/docs");
    }

    #[test]
    fn backup_path_stays_inside_the_named_application_directory() {
        let id = Uuid::nil();
        assert_eq!(
            backup_path(" 相册备份 ", id).unwrap(),
            "/apps/相册备份/autobackup-config-00000000-0000-0000-0000-000000000000.json"
        );
        for invalid in ["", "..", "../other", "one/two", "one\\two", "a\nb"] {
            assert!(backup_path(invalid, id).is_err());
        }
    }
}

use crate::{baidu_auth::AuthSession, lan_sharing};
use baidu_netdisk::BaiduClient;
use serde::Serialize;
use std::io::Cursor;
use tauri::{AppHandle, State};
use uuid::Uuid;

#[derive(Default)]
pub struct ConfigUpload(tokio::sync::Mutex<()>);

#[derive(Serialize)]
struct Preferences {
    schema_version: u32,
    authorization_mode: &'static str,
    lan_display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bookmarks: Option<Vec<crate::browser::Bookmark>>,
}

fn configuration(mode: &'static str, name: Option<String>, bookmarks: Option<Vec<crate::browser::Bookmark>>) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec_pretty(&Preferences {
        schema_version: if bookmarks.is_some() { 2 } else { 1 },
        bookmarks,
        authorization_mode: mode,
        lan_display_name: name,
    })
}

pub(crate) fn app_directory(folder: &str) -> Result<String, String> {
    let folder = folder.trim();
    if folder.is_empty()
        || matches!(folder, "." | "..")
        || folder.contains(['/', '\\'])
        || folder.chars().any(char::is_control)
    {
        return Err("请输入百度网盘应用目录名，不含 /apps/ 或其他路径。".into());
    }
    Ok(format!("/apps/{folder}"))
}

fn backup_path(folder: &str, id: Uuid) -> Result<String, String> {
    Ok(format!(
        "{}/autobackup-config-{id}.json",
        app_directory(folder)?
    ))
}

#[tauri::command]
pub async fn backup_configuration(
    app: AppHandle,
    auth: State<'_, AuthSession>,
    upload: State<'_, ConfigUpload>,
    folder: String,
    bookmarks: Option<Vec<crate::browser::Bookmark>>,
) -> Result<String, String> {
    let path = backup_path(&folder, Uuid::new_v4())?;
    let _guard = upload.0.try_lock().map_err(|_| "配置备份正在上传。")?;
    let (tokens, mode) = auth.config_backup_credentials(&app).await?;
    let name = lan_sharing::saved_name(&app)?;
    crate::browser::validate_bookmarks(bookmarks.as_deref().unwrap_or_default())?;
    let content = configuration(mode, name, bookmarks).map_err(|_| "无法生成配置备份。")?;
    tauri::async_runtime::spawn_blocking(move || {
        let client = BaiduClient::new().map_err(|error| error.to_string())?;
        client
            .upload(
                &tokens.access_token,
                &path,
                &mut Cursor::new(content),
                4 * 1024 * 1024,
            )
            .map(|file| file.path)
            .map_err(|error| format!("配置上传失败。请检查应用目录名和网盘授权（{error}）。"))
    })
    .await
    .map_err(|_| "配置备份任务中断，请重试。")?
}
