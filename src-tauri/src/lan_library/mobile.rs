use crate::lan_sharing::native;
use autobackup_lan::sharing::library::{Kind, Listing, PAGE, Provider, Root};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use std::os::fd::FromRawFd;
use tauri::{AppHandle, Manager, WebviewWindow};

pub struct Mobile(pub AppHandle);

pub async fn choose(window: &WebviewWindow, kind: Kind) -> Result<Option<Root>, String> {
    let app = window.app_handle();
    if kind == Kind::Photos {
        let mut status: Value = native(app, "status", ()).await?;
        if !matches!(status["media"].as_str(), Some("granted" | "limited")) {
            status = native(app, "requestMedia", ()).await?;
        }
        let name = match status["media"].as_str() {
            Some("granted") => "全部照片和视频",
            Some("limited") => "已授权的照片和视频",
            _ => return Err("请在系统设置中允许访问照片和视频。".into()),
        };
        return Ok(Some(Root {
            kind,
            name: name.into(),
            key: "album".into(),
        }));
    }
    let result: Value = native(app, "pickLibraryFolder", ())
        .await
        .map_err(|_| "无法取得文件夹权限，请重新选择。")?;
    let Some(key) = result["key"].as_str() else {
        return Ok(None);
    };
    Ok(Some(Root {
        kind,
        key: key.into(),
        name: result["name"].as_str().unwrap_or("共享文件夹").into(),
    }))
}

impl Provider for Mobile {
    fn list(
        &self,
        root: Root,
        directory: String,
        offset: u32,
    ) -> BoxFuture<'_, Result<Listing, String>> {
        Box::pin(async move {
            native(
                &self.0,
                "listLibrary",
                json!({"root":root.key,"key":directory,"offset":offset,"limit":PAGE}),
            )
            .await
        })
    }
    fn thumbnail(&self, root: Root, item: String) -> BoxFuture<'_, Result<Vec<u8>, String>> {
        Box::pin(async move {
            use base64::Engine;
            let result: Value = native(
                &self.0,
                "libraryThumbnail",
                json!({"root":root.key,"key":item}),
            )
            .await?;
            base64::engine::general_purpose::STANDARD
                .decode(result["jpeg"].as_str().unwrap_or_default())
                .map_err(|_| "无法读取缩略图。".into())
        })
    }
    fn open(&self, root: Root, item: String) -> BoxFuture<'_, Result<tokio::fs::File, String>> {
        Box::pin(async move {
            #[derive(serde::Deserialize)]
            struct Descriptor {
                fd: i32,
            }
            let file: Descriptor =
                native(&self.0, "openLibrary", json!({"root":root.key,"key":item})).await?;
            if file.fd < 0 {
                return Err("无权访问文件。".into());
            }
            // The native plugin transfers ownership of one read-only descriptor.
            Ok(tokio::fs::File::from_std(unsafe {
                std::fs::File::from_raw_fd(file.fd)
            }))
        })
    }
}
