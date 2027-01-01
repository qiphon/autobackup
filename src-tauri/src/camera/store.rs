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
const FILE: &str = "camera-playback-v1.bin";
const LIMIT: usize = 8 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Store {
    directory: PathBuf,
    value: Option<String>,
}

#[cfg(mobile)]
async fn open(app: &AppHandle, clear: bool) -> Result<Store, String> {
    tauri_plugin_autobackup_permissions::handle(app)
        .run_mobile_plugin_async("cameraKey", serde_json::json!({"clear": clear}))
        .await
        .map_err(|_| ERROR.into())
}

#[cfg(mobile)]
async fn save_key(app: &AppHandle, key: &str) -> Result<(), String> {
    let _: serde_json::Value = tauri_plugin_autobackup_permissions::handle(app)
        .run_mobile_plugin_async("writeCameraKey", serde_json::json!({"value": key}))
        .await
        .map_err(|_| ERROR)?;
    Ok(())
}

#[cfg(not(mobile))]
async fn desktop<T: Send + 'static>(
    app: &AppHandle,
    action: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static,
) -> Result<T, String> {
    let service = app.config().identifier.clone();
    tauri::async_runtime::spawn_blocking(move || {
        action(keyring::Entry::new(&service, "camera-playback-v1")?)
    })
    .await
    .map_err(|_| ERROR)?
    .map_err(|_| ERROR.into())
}

#[cfg(not(mobile))]
async fn open(app: &AppHandle, clear: bool) -> Result<Store, String> {
    use tauri::Manager;
    let directory = app.path().app_local_data_dir().map_err(|_| ERROR)?;
    let value = if clear {
        desktop(app, |entry| match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        })
        .await
        .inspect_err(|_| {
            // A temporarily locked keyring must not bring stopped feeds back later.
            let _ = fs::remove_file(directory.join(FILE));
        })?
    } else if directory.join(FILE).try_exists().map_err(|_| ERROR)? {
        desktop(app, |entry| match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        })
        .await?
    } else {
        None
    };
    Ok(Store { directory, value })
}

#[cfg(not(mobile))]
async fn save_key(app: &AppHandle, key: &str) -> Result<(), String> {
    let value = key.to_owned();
    desktop(app, move |entry| entry.set_password(&value)).await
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

    fn read(&self) -> Result<Option<String>, String> {
        let path = self.directory.join(FILE);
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
            .open_in_place(nonce, Aad::from(FILE.as_bytes()), sealed)
            .map_err(|_| ERROR)?;
        Ok(Some(
            std::str::from_utf8(clear).map_err(|_| ERROR)?.to_owned(),
        ))
    }

    fn write(&self, data: Option<String>) -> Result<(), String> {
        let path = self.directory.join(FILE);
        let Some(data) = data else {
            return match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(ERROR.into()),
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
                Aad::from(FILE.as_bytes()),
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
    let store = open(app, false).await?;
    tauri::async_runtime::spawn_blocking(move || store.read())
        .await
        .map_err(|_| ERROR)?
}

pub(super) async fn write(app: &AppHandle, value: Option<&str>) -> Result<(), String> {
    let mut store = open(app, value.is_none()).await?;
    if value.is_some() && store.value.is_none() {
        let key = STANDARD.encode(random::<32>()?);
        save_key(app, &key).await?;
        store.value = Some(key);
    }
    let data = value.map(str::to_owned);
    tauri::async_runtime::spawn_blocking(move || store.write(data))
        .await
        .map_err(|_| ERROR)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_local_record_is_encrypted_replaced_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            directory: dir.path().to_owned(),
            value: Some(STANDARD.encode(random::<32>().unwrap())),
        };
        let path = dir.path().join(FILE);
        let secret = "rtsp://192.168.1.10/front?secret=example";
        let large = format!(
            r#"{{"address":"{secret}","entries":"{}"}}"#,
            "摄像头".repeat(150_000)
        );
        assert_eq!(store.read().unwrap(), None);
        store.write(Some(large.clone())).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
        assert!(store.read().unwrap().as_ref() == Some(&large));
        store.write(Some(large)).unwrap();
        assert_ne!(
            &bytes[..aead::NONCE_LEN],
            &fs::read(&path).unwrap()[..aead::NONCE_LEN]
        );
        store.write(Some("replacement".into())).unwrap();
        assert_eq!(store.read().unwrap().as_deref(), Some("replacement"));
        store.write(None).unwrap();
        store.write(None).unwrap();
        assert_eq!(store.read().unwrap(), None);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn a_missing_key_or_damaged_record_never_returns_or_writes_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store {
            directory: dir.path().to_owned(),
            value: Some(STANDARD.encode(random::<32>().unwrap())),
        };
        let path = dir.path().join(FILE);
        store.write(Some("private".into())).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let key = store.value.take();
        assert_eq!(store.read().unwrap_err(), ERROR);
        assert_eq!(store.write(Some("do not save".into())).unwrap_err(), ERROR);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        store.value = key;
        bytes[aead::NONCE_LEN] ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert_eq!(store.read().unwrap_err(), ERROR);
        fs::write(&path, &bytes[..2]).unwrap();
        assert_eq!(store.read().unwrap_err(), ERROR);
    }
}
