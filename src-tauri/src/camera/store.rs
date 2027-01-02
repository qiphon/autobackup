//! Only a random data key goes through the platform credential store. A list of
//! cameras and RTSP paths can easily exceed the Windows credential size limit.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{fs, io::Write, path::PathBuf};
use tauri::AppHandle;

const ERROR: &str = "无法访问本机的摄像头安全存储。";
const LIMIT: usize = 8 * 1024 * 1024;

// Keep the original LAN file, AAD and key name across upgrades. Logging
// out of 360 must not affect any remembered LAN feed, or vice versa.
#[derive(Clone, Copy)]
enum Slot {
    Lan,
    Qihoo,
}

impl Slot {
    fn file(self) -> &'static str {
        match self {
            Self::Lan => "camera-playback-v1.bin",
            Self::Qihoo => "camera360-session-v1.bin",
        }
    }

    #[cfg(not(mobile))]
    fn account(self) -> &'static str {
        match self {
            Self::Lan => "camera-playback-v1",
            Self::Qihoo => "camera360-session-v1",
        }
    }
}

#[derive(serde::Deserialize)]
struct Store {
    directory: PathBuf,
    value: Option<String>,
    // On platforms with a locked keychain still remove the encrypted file.
    #[serde(default, rename = "clearFailed")]
    clear_failed: bool,
}

#[cfg(mobile)]
async fn open(app: &AppHandle, slot: Slot, clear: bool) -> Result<Store, String> {
    let command = match slot {
        Slot::Lan => "cameraKey",
        Slot::Qihoo => "camera360Key",
    };
    tauri_plugin_autobackup_permissions::handle(app)
        .run_mobile_plugin_async(command, serde_json::json!({"clear": clear}))
        .await
        .map_err(|_| ERROR.into())
}

#[cfg(mobile)]
async fn save_key(app: &AppHandle, slot: Slot, key: &str) -> Result<(), String> {
    let command = match slot {
        Slot::Lan => "writeCameraKey",
        Slot::Qihoo => "writeCamera360Key",
    };
    let _: serde_json::Value = tauri_plugin_autobackup_permissions::handle(app)
        .run_mobile_plugin_async(command, serde_json::json!({"value": key}))
        .await
        .map_err(|_| ERROR)?;
    Ok(())
}

#[cfg(not(mobile))]
async fn desktop<T: Send + 'static>(
    app: &AppHandle,
    slot: Slot,
    action: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static,
) -> Result<T, String> {
    let service = app.config().identifier.clone();
    tauri::async_runtime::spawn_blocking(move || {
        action(keyring::Entry::new(&service, slot.account())?)
    })
    .await
    .map_err(|_| ERROR)?
    .map_err(|_| ERROR.into())
}

#[cfg(not(mobile))]
async fn open(app: &AppHandle, slot: Slot, clear: bool) -> Result<Store, String> {
    use tauri::Manager;
    let directory = app.path().app_local_data_dir().map_err(|_| ERROR)?;
    if clear {
        let result = desktop(app, slot, |entry| match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error),
        })
        .await;
        return Ok(Store {
            directory,
            value: None,
            clear_failed: result.is_err(),
        });
    }
    let value = if directory
        .join(slot.file())
        .try_exists()
        .map_err(|_| ERROR)?
    {
        desktop(app, slot, |entry| match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        })
        .await?
    } else {
        None
    };
    Ok(Store {
        directory,
        value,
        clear_failed: false,
    })
}

#[cfg(not(mobile))]
async fn save_key(app: &AppHandle, slot: Slot, key: &str) -> Result<(), String> {
    let value = key.to_owned();
    desktop(app, slot, move |entry| entry.set_password(&value)).await
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| ERROR)?;
    Ok(bytes)
}

impl Store {
    fn cipher(&self) -> Result<LessSafeKey, String> {
        let key = STANDARD
            .decode(self.value.as_ref().ok_or(ERROR)?)
            .map_err(|_| ERROR)?;
        let key = UnboundKey::new(&aead::AES_256_GCM, &key).map_err(|_| ERROR)?;
        Ok(LessSafeKey::new(key))
    }

    fn read(&self, slot: Slot) -> Result<Option<String>, String> {
        let path = self.directory.join(slot.file());
        let size = match fs::metadata(&path) {
            Ok(info) => info.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ERROR.into()),
        };
        if size > (LIMIT + aead::NONCE_LEN + aead::AES_256_GCM.tag_len()) as u64 {
            return Err(ERROR.into());
        }
        let mut bytes = fs::read(path).map_err(|_| ERROR)?;
        let (iv, sealed) = bytes.split_at_mut_checked(aead::NONCE_LEN).ok_or(ERROR)?;
        let nonce = Nonce::try_assume_unique_for_key(iv).map_err(|_| ERROR)?;
        let clear = self
            .cipher()?
            .open_in_place(nonce, Aad::from(slot.file().as_bytes()), sealed)
            .map_err(|_| ERROR)?;
        Ok(Some(
            std::str::from_utf8(clear).map_err(|_| ERROR)?.to_owned(),
        ))
    }

    fn write(&self, slot: Slot, data: Option<String>) -> Result<(), String> {
        let path = self.directory.join(slot.file());
        let Some(data) = data else {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Err(ERROR.into());
            }
            return if self.clear_failed {
                Err(ERROR.into())
            } else {
                Ok(())
            };
        };
        if data.len() > LIMIT {
            return Err(ERROR.into());
        }
        let iv = random()?;
        let mut sealed = data.into_bytes();
        self.cipher()?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(iv),
                Aad::from(slot.file().as_bytes()),
                &mut sealed,
            )
            .map_err(|_| ERROR)?;
        fs::create_dir_all(&self.directory).map_err(|_| ERROR)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.directory).map_err(|_| ERROR)?;
        tmp.write_all(&iv)
            .and_then(|_| tmp.write_all(&sealed))
            .map_err(|_| ERROR)?;
        tmp.persist(path).map_err(|_| ERROR)?;
        Ok(())
    }
}

pub(super) async fn read(app: &AppHandle) -> Result<Option<String>, String> {
    read_slot(app, Slot::Lan).await
}

// This empty file contains no account data. It lives outside the keyring
// so an interrupted logout can be resumed even after the process exits.
fn pending_logout(app: &AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let directory = app.path().app_local_data_dir().map_err(|_| ERROR)?;
    Ok(directory.join("camera360-logout.pending"))
}

pub(super) async fn read_360(app: &AppHandle) -> Result<Option<String>, String> {
    if resume_logout(&pending_logout(app)?, write_360(app, None)).await? {
        return Ok(None);
    }
    read_slot(app, Slot::Qihoo).await
}

async fn read_slot(app: &AppHandle, slot: Slot) -> Result<Option<String>, String> {
    let store = open(app, slot, false).await?;
    tauri::async_runtime::spawn_blocking(move || store.read(slot))
        .await
        .map_err(|_| ERROR)?
}

pub(super) async fn write(app: &AppHandle, value: Option<&str>) -> Result<(), String> {
    write_slot(app, Slot::Lan, value).await
}

pub(super) async fn write_360(app: &AppHandle, value: Option<&str>) -> Result<(), String> {
    let marker = pending_logout(app);
    if value.is_none()
        && let Ok(path) = &marker
    {
        // Still try deleting both the key and ciphertext on a read-only
        // filesystem or when the marker itself cannot be created.
        let _ = mark_logout(path);
    }
    write_slot(app, Slot::Qihoo, value).await?;
    finish_logout(&marker?)
}

fn mark_logout(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::File::create(path)?.sync_all()
}

async fn resume_logout(
    path: &std::path::Path,
    clear: impl Future<Output = Result<(), String>>,
) -> Result<bool, String> {
    if !path.try_exists().map_err(|_| ERROR)? {
        return Ok(false);
    }
    clear.await?;
    Ok(true)
}

fn finish_logout(path: &std::path::Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(ERROR.into()),
    }
}

async fn write_slot(app: &AppHandle, slot: Slot, value: Option<&str>) -> Result<(), String> {
    let mut store = open(app, slot, value.is_none()).await?;
    if value.is_some() && store.value.is_none() {
        let key = STANDARD.encode(random::<32>()?);
        save_key(app, slot, &key).await?;
        store.value = Some(key);
    }
    let data = value.map(str::to_owned);
    tauri::async_runtime::spawn_blocking(move || store.write(slot, data))
        .await
        .map_err(|_| ERROR)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_interrupted_logout_must_finish_before_any_saved_session_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pending");
        mark_logout(&marker).unwrap();
        assert_eq!(fs::metadata(&marker).unwrap().len(), 0);
        assert!(
            resume_logout(&marker, async { Err(ERROR.into()) })
                .await
                .is_err()
        );
        assert!(marker.exists());
        assert!(
            resume_logout(&marker, async { finish_logout(&marker) })
                .await
                .unwrap()
        );
        assert!(
            !resume_logout(&marker, async { panic!("unexpected clear") })
                .await
                .unwrap()
        );
    }

    #[test]
    fn large_local_record_is_encrypted_replaced_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            directory: dir.path().to_owned(),
            value: Some(STANDARD.encode(random::<32>().unwrap())),
            clear_failed: false,
        };
        let path = dir.path().join(Slot::Lan.file());
        let secret = "rtsp://192.168.1.10/front?secret=example";
        let large = format!(
            r#"{{"address":"{secret}","entries":"{}"}}"#,
            "摄像头".repeat(150_000)
        );
        assert_eq!(store.read(Slot::Lan).unwrap(), None);
        store.write(Slot::Lan, Some(large.clone())).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
        assert!(store.read(Slot::Lan).unwrap().as_ref() == Some(&large));
        store.write(Slot::Lan, Some(large)).unwrap();
        assert_ne!(
            &bytes[..aead::NONCE_LEN],
            &fs::read(&path).unwrap()[..aead::NONCE_LEN]
        );
        store.write(Slot::Lan, Some("replacement".into())).unwrap();
        assert_eq!(
            store.read(Slot::Lan).unwrap().as_deref(),
            Some("replacement")
        );
        store.write(Slot::Lan, None).unwrap();
        store.write(Slot::Lan, None).unwrap();
        assert_eq!(store.read(Slot::Lan).unwrap(), None);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn qihoo_and_lan_survive_restarts_and_clear_independently() {
        let dir = tempfile::tempdir().unwrap();
        let slot = |value| Store {
            directory: dir.path().to_owned(),
            value,
            clear_failed: false,
        };
        let lan_key = Some(STANDARD.encode(random::<32>().unwrap()));
        let session_key = Some(STANDARD.encode(random::<32>().unwrap()));
        let lan = slot(lan_key.clone());
        let session = slot(session_key.clone());
        assert_eq!(Slot::Lan.file(), "camera-playback-v1.bin");
        #[cfg(not(mobile))]
        assert_ne!(Slot::Lan.account(), Slot::Qihoo.account());
        let sample = "Q=sample-session-value; T=test";
        lan.write(Slot::Lan, Some("lan".into())).unwrap();
        session.write(Slot::Qihoo, Some(sample.into())).unwrap();
        let path = dir.path().join(Slot::Qihoo.file());
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(sample.len()).any(|w| w == sample.as_bytes()));
        assert_eq!(
            slot(session_key.clone())
                .read(Slot::Qihoo)
                .unwrap()
                .as_deref(),
            Some(sample)
        );
        assert_eq!(lan.read(Slot::Qihoo).unwrap_err(), ERROR);
        // Even with the same key a file from one slot cannot be read as the other.
        fs::write(&path, fs::read(dir.path().join(Slot::Lan.file())).unwrap()).unwrap();
        assert_eq!(lan.read(Slot::Qihoo).unwrap_err(), ERROR);
        session.write(Slot::Qihoo, None).unwrap();
        session.write(Slot::Qihoo, None).unwrap();
        assert_eq!(
            slot(lan_key).read(Slot::Lan).unwrap().as_deref(),
            Some("lan")
        );
        session.write(Slot::Qihoo, Some("new".into())).unwrap();
        lan.write(Slot::Lan, None).unwrap();
        assert_eq!(
            slot(session_key).read(Slot::Qihoo).unwrap().as_deref(),
            Some("new")
        );
        let locked = Store {
            clear_failed: true,
            ..slot(None)
        };
        assert_eq!(locked.write(Slot::Qihoo, None).unwrap_err(), ERROR);
        assert!(session.read(Slot::Qihoo).unwrap().is_none());
    }

    #[test]
    fn a_missing_key_or_damaged_record_never_returns_or_writes_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store {
            directory: dir.path().to_owned(),
            value: Some(STANDARD.encode(random::<32>().unwrap())),
            clear_failed: false,
        };
        let path = dir.path().join(Slot::Lan.file());
        store.write(Slot::Lan, Some("private".into())).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let key = store.value.take();
        assert_eq!(store.read(Slot::Lan).unwrap_err(), ERROR);
        assert_eq!(
            store
                .write(Slot::Lan, Some("do not save".into()))
                .unwrap_err(),
            ERROR
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        store.value = key;
        bytes[aead::NONCE_LEN] ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert_eq!(store.read(Slot::Lan).unwrap_err(), ERROR);
        fs::write(&path, &bytes[..2]).unwrap();
        assert_eq!(store.read(Slot::Lan).unwrap_err(), ERROR);
    }
}
