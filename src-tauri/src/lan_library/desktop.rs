use autobackup_lan::sharing::library::{Child, Kind, Listing, PAGE, Provider, Root, is_video};
use futures_util::future::BoxFuture;
use std::path::{Path, PathBuf};

pub struct Desktop;
const UNAVAILABLE: &str = "文件夹不可用，请重新选择。";

#[cfg(target_os = "macos")]
async fn pick(_: &tauri::WebviewWindow) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let result = std::process::Command::new("/usr/bin/osascript")
            .args([
                "-e",
                r#"return POSIX path of (choose folder with prompt "选择只读共享文件夹")"#,
            ])
            .output()
            .map_err(|_| UNAVAILABLE)?;
        if !result.status.success() {
            return Ok(None);
        }
        Ok(Some(PathBuf::from(
            String::from_utf8(result.stdout)
                .map_err(|_| UNAVAILABLE)?
                .trim_end_matches('\n'),
        )))
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[cfg(target_os = "linux")]
async fn pick(window: &tauri::WebviewWindow) -> Result<Option<PathBuf>, String> {
    use gtk::prelude::*;
    let (send, recv) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    window
        .run_on_main_thread(move || {
            let parent = owner.gtk_window().ok();
            let picker = gtk::FileChooserNative::new(
                Some("选择只读共享文件夹"),
                parent.as_ref(),
                gtk::FileChooserAction::SelectFolder,
                Some("共享"),
                Some("取消"),
            );
            let _ = send.send(if picker.run() == gtk::ResponseType::Accept {
                picker.filename()
            } else {
                None
            });
        })
        .map_err(|_| UNAVAILABLE)?;
    recv.await.map_err(|_| UNAVAILABLE.into())
}

#[cfg(windows)]
async fn pick(window: &tauri::WebviewWindow) -> Result<Option<PathBuf>, String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::{
        Win32::{System::Com::CoTaskMemFree, UI::Shell::*},
        w,
    };
    let (send, recv) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    // Tauri's UI thread already has an STA. Free the returned PIDL even for virtual folders.
    window
        .run_on_main_thread(move || unsafe {
            let mut display = [0u16; 260];
            let info = BROWSEINFOW {
                hwndOwner: owner.hwnd().map(|h| h.0).unwrap_or_default(),
                pszDisplayName: display.as_mut_ptr(),
                lpszTitle: w!("选择只读共享文件夹"),
                ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON,
                ..Default::default()
            };
            let pidl = SHBrowseForFolderW(&info);
            let mut path = [0u16; 260];
            let folder = if pidl.is_null() {
                None
            } else {
                let ok = SHGetPathFromIDListW(pidl, path.as_mut_ptr());
                CoTaskMemFree(pidl.cast());
                (ok != 0).then(|| {
                    PathBuf::from(OsString::from_wide(
                        &path[..path.iter().position(|c| *c == 0).unwrap_or(path.len())],
                    ))
                })
            };
            let _ = send.send(folder);
        })
        .map_err(|_| UNAVAILABLE)?;
    recv.await.map_err(|_| UNAVAILABLE.into())
}

pub async fn choose(window: &tauri::WebviewWindow, kind: Kind) -> Result<Option<Root>, String> {
    let Some(folder) = pick(window).await? else {
        return Ok(None);
    };
    let folder = tokio::fs::canonicalize(folder)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let name = folder
        .file_name()
        .ok_or("请选取子文件夹。")?
        .to_string_lossy()
        .into_owned();
    Ok(Some(Root {
        kind,
        name,
        key: folder
            .into_os_string()
            .into_string()
            .map_err(|_| UNAVAILABLE)?,
    }))
}

fn resolve(root: &str, key: &str) -> Result<PathBuf, String> {
    let root = Path::new(root);
    let path = if key.is_empty() {
        root.to_owned()
    } else {
        PathBuf::from(key)
    };
    let canonical = path.canonicalize().map_err(|_| UNAVAILABLE)?;
    if canonical != path || !canonical.starts_with(root) {
        return Err(UNAVAILABLE.into());
    }
    Ok(canonical)
}

fn list(root: Root, directory: String, offset: u32) -> Result<Listing, String> {
    let dir = resolve(&root.key, &directory)?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|_| UNAVAILABLE)?.flatten() {
        let Ok(t) = entry.file_type() else { continue };
        if !t.is_file() && !t.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let video = is_video(&name);
        if root.kind == Kind::Photos
            && !t.is_dir()
            && !video
            && !matches!(
                name.rsplit('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "gif"
                    | "bmp"
                    | "avif"
                    | "heic"
                    | "heif"
                    | "dng"
                    | "tif"
                    | "tiff"
            )
        {
            continue;
        }
        let Ok(key) = entry.path().into_os_string().into_string() else {
            continue;
        };
        entries.push(Child {
            key,
            name,
            folder: t.is_dir(),
            video: video && t.is_file(),
            thumbnail: false,
            bytes: 0,
        });
    }
    entries.sort_unstable_by(|a, b| b.folder.cmp(&a.folder).then(a.name.cmp(&b.name)));
    let end = offset as usize + PAGE;
    let next = (end < entries.len()).then_some(end as u32);
    let items = entries
        .into_iter()
        .skip(offset as usize)
        .take(PAGE)
        .filter_map(|mut e| {
            if !e.folder {
                e.bytes = std::fs::symlink_metadata(&e.key).ok()?.len();
            }
            Some(e)
        })
        .collect();
    Ok(Listing { items, next })
}

impl Provider for Desktop {
    fn list(
        &self,
        root: Root,
        directory: String,
        offset: u32,
    ) -> BoxFuture<'_, Result<Listing, String>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || list(root, directory, offset))
                .await
                .map_err(|_| UNAVAILABLE)?
        })
    }
    // On Unix the library checks device, inode and ctime (including chmod
    // and ACL changes) against the opened descriptor on every block.
    #[cfg(unix)]
    fn metadata(
        &self,
        root: Root,
        item: String,
    ) -> Option<BoxFuture<'_, Result<std::fs::Metadata, String>>> {
        Some(Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let path = resolve(&root.key, &item)?;
                std::fs::symlink_metadata(path).map_err(|_| UNAVAILABLE.to_string())
            })
            .await
            .map_err(|_| UNAVAILABLE)?
        }))
    }

    fn open(&self, root: Root, item: String) -> BoxFuture<'_, Result<tokio::fs::File, String>> {
        Box::pin(async move {
            let file = tokio::task::spawn_blocking(move || {
                let path = resolve(&root.key, &item)?;
                if !path.is_file() {
                    return Err(UNAVAILABLE.to_string());
                }
                let file = std::fs::File::open(&path).map_err(|_| UNAVAILABLE.to_string())?;
                resolve(&root.key, &item)?;
                Ok(file)
            })
            .await
            .map_err(|_| UNAVAILABLE)??;
            Ok(tokio::fs::File::from_std(file))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_children_in_the_chosen_tree_are_readable() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("folder");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "text").unwrap();
        let outside = temp.path().join("private");
        std::fs::write(&outside, "private").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir.join("secret")).unwrap();
        let root = Root {
            kind: Kind::Files,
            name: "folder".into(),
            key: dir.canonicalize().unwrap().to_string_lossy().into(),
        };
        let page = list(root.clone(), String::new(), 0).unwrap();
        assert_eq!(page.items.len(), 1);
        assert!(
            Desktop
                .open(root.clone(), page.items[0].key.clone())
                .await
                .is_ok()
        );
        assert!(
            Desktop
                .open(root.clone(), outside.to_string_lossy().into())
                .await
                .is_err()
        );
        #[cfg(unix)]
        assert!(
            Desktop
                .open(root, dir.join("secret").to_string_lossy().into())
                .await
                .is_err()
        );
    }
}
