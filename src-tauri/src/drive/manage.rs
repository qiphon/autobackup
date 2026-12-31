use super::{AuthSession, browse_client};
use baidu_netdisk::{BaiduClient, DriveAction, Error};
use tauri::{AppHandle, State, WebviewWindow};

#[derive(serde::Deserialize)]
pub struct Request {
    directory: String,
    name: String,
    #[serde(flatten)]
    change: Change,
}

// IDs are decimal strings all the way through the webview, including in copies.
#[derive(serde::Deserialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Change {
    Mkdir,
    Rename {
        id: String,
        folder: bool,
        new_name: String,
    },
    Copy {
        id: String,
        folder: bool,
        destination: String,
        new_name: String,
    },
    Move {
        id: String,
        folder: bool,
        destination: String,
    },
    // Deletion is only exposed via the dedicated confirmation flow.
    #[serde(skip)]
    Delete {
        id: String,
        folder: bool,
    },
}

impl Request {
    fn execute(self, client: &BaiduClient, token: &str) -> Result<(), Error> {
        let (id, folder, action) = match &self.change {
            Change::Mkdir => return client.create_drive_folder(token, &self.directory, &self.name),
            Change::Rename {
                id,
                folder,
                new_name,
            } => (id, folder, DriveAction::Rename { new_name }),
            Change::Copy {
                id,
                folder,
                destination,
                new_name,
            } => (
                id,
                folder,
                DriveAction::Copy {
                    destination,
                    new_name,
                },
            ),
            Change::Move {
                id,
                folder,
                destination,
            } => (id, folder, DriveAction::Move { destination }),
            Change::Delete { id, folder } => (id, folder, DriveAction::Delete),
        };
        let id = id.parse().map_err(|_| Error::InvalidInput("file"))?;
        client.manage_drive_item(token, &self.directory, id, &self.name, *folder, action)
    }
}

fn describe(error: Error) -> String {
    match error {
        Error::InvalidInput("same path") => "目标与原路径相同，请更换名称或目标目录。".into(),
        Error::InvalidInput("recursive destination") => {
            "不能把文件夹复制或移动到自身或其子目录中。".into()
        }
        Error::InvalidInput("file name") => "名称无效，请检查空格和特殊字符。".into(),
        Error::Api {
            code: -8 | 31061, ..
        } => "目标目录中已有同名项目，请更换名称或目录。".into(),
        Error::InvalidInput(_)
        | Error::Api {
            code: -9 | 31066, ..
        } => "文件或目录已变化，或路径无效，请刷新目录后再试。".into(),
        Error::Timeout | Error::Protocol(_) | Error::Transport => {
            format!("无法确认操作结果，请先刷新并核对网盘内容（{error}）。")
        }
        _ => format!("操作失败，请检查网盘文件管理权限和剩余空间（{error}）。"),
    }
}

#[tauri::command]
pub async fn drive_manage(
    app: AppHandle,
    window: WebviewWindow,
    auth: State<'_, AuthSession>,
    request: Request,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅主窗口可管理网盘文件。".into());
    }
    let (tokens, _) = auth.config_backup_credentials(&app).await?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        request.execute(browse_client()?, &tokens.access_token)
    })
    .await
    .map_err(|_| "操作中断，请刷新目录确认结果。")?
    .map_err(describe);
    super::clear_thumbnails(&app);
    result
}

#[tauri::command]
pub async fn drive_delete(
    app: AppHandle,
    window: WebviewWindow,
    auth: State<'_, AuthSession>,
    directory: String,
    id: String,
    name: String,
    folder: bool,
) -> Result<(), String> {
    drive_manage(
        app,
        window,
        auth,
        Request {
            directory,
            name,
            change: Change::Delete { id, folder },
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn changes_require_explicit_action_fields_and_exact_ids() {
        let request: Request = serde_json::from_value(json!({
            "action":"copy", "directory":"/", "id":"9007199254740993", "name":"a.txt",
            "folder":false, "destination":"/文档", "newName":"副本.txt"
        }))
        .unwrap();
        assert!(matches!(request.change, Change::Copy { id, new_name, .. }
            if id == "9007199254740993" && new_name == "副本.txt"));
        for mut action in [
            json!({"action":"mkdir"}),
            json!({"action":"rename","id":"1","folder":true,"newName":"新目录"}),
            json!({"action":"move","id":"42","folder":false,"destination":"/"}),
        ] {
            action["directory"] = json!("/源");
            action["name"] = json!("目录");
            assert!(serde_json::from_value::<Request>(action).is_ok());
        }
        for mut invalid in [
            json!({"action":"delete","id":"1","folder":true}),
            json!({"action":"move","id":"42","folder":true}),
            json!({"action":"rename","id":9007199254740993_u64,"folder":true,"newName":"b"}),
            json!({"action":"copy","id":"42","destination":"/","newName":"b"}),
        ] {
            invalid["directory"] = json!("/源");
            invalid["name"] = json!("原件");
            assert!(serde_json::from_value::<Request>(invalid).is_err());
        }
    }

    #[test]
    fn conflicts_and_unknown_outcomes_are_distinct() {
        let conflict = Error::Api {
            operation: "copy",
            code: -8,
        };
        assert!(describe(conflict).contains("同名"));
        assert!(describe(Error::Timeout).contains("核对"));
    }
}
