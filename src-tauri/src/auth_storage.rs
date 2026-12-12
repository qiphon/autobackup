use baidu_netdisk::{OAuthApp, Tokens};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

#[derive(Deserialize, Serialize)]
pub(crate) struct SavedAuth {
    pub app: OAuthApp,
    pub tokens: Option<Tokens>,
    pub expires_at: u64,
}

#[cfg(mobile)]
async fn native<T: serde::de::DeserializeOwned>(
    handle: &AppHandle,
    command: &str,
    payload: serde_json::Value,
) -> Result<T, String> {
    tauri_plugin_autobackup_permissions::handle(handle)
        .run_mobile_plugin_async(command, payload)
        .await
        .map_err(|_| "无法访问手机上的安全凭据存储。".into())
}

pub(crate) async fn load(handle: &AppHandle) -> Result<Option<SavedAuth>, String> {
    #[cfg(mobile)]
    {
        #[derive(Deserialize)]
        struct Stored {
            value: Option<String>,
        }
        let stored: Stored = native(handle, "readBaiduAuth", serde_json::json!({})).await?;
        stored
            .value
            .map(|value| {
                serde_json::from_str(&value).map_err(|_| "无法读取已保存的百度网盘凭据。".into())
            })
            .transpose()
    }
    #[cfg(not(mobile))]
    {
        let _ = handle;
        Ok(None)
    }
}

pub(crate) async fn save(handle: &AppHandle, record: Option<&SavedAuth>) -> Result<(), String> {
    #[cfg(mobile)]
    {
        let value = record
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| "无法保存百度网盘凭据。")?;
        let _: serde_json::Value = native(
            handle,
            "writeBaiduAuth",
            serde_json::json!({ "value": value }),
        )
        .await?;
    }
    #[cfg(not(mobile))]
    let _ = (handle, record);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_expiry_and_rotated_credentials_together() {
        let record = SavedAuth {
            app: OAuthApp::directory("test-app", "test-secret"),
            tokens: Some(Tokens {
                access_token: "new-access".into(),
                refresh_token: "new-refresh".into(),
                expires_in: 3600,
            }),
            expires_at: 1_800_003_600,
        };
        let stored = serde_json::to_string(&record).unwrap();
        let restored: SavedAuth = serde_json::from_str(&stored).unwrap();
        assert_eq!(restored.app.client_id(), "test-app");
        assert!(restored.app.uses_directory_auth());
        assert_eq!(restored.expires_at, 1_800_003_600);
        assert_eq!(restored.tokens.unwrap().refresh_token, "new-refresh");
    }
}
