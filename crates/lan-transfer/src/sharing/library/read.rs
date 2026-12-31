//! One dynamic descriptor per pairing. Providers must explicitly support
//! rechecking access without reopening. Mobile providers reopen every time.
use super::*;
use std::fs::Metadata;

pub(super) type Version = [u8; 16];
type Handle = Arc<Mutex<File>>;
pub(super) type Handles = Arc<Mutex<Option<Lease>>>;
const IDLE: Duration = Duration::from_secs(2);

pub(super) struct Lease {
    id: String,
    version: Version,
    file: Handle,
    used: Instant,
}

async fn expire(handles: std::sync::Weak<Mutex<Option<Lease>>>) {
    let mut remaining = IDLE;
    loop {
        tokio::time::sleep(remaining).await;
        let Some(handles) = handles.upgrade() else {
            return;
        };
        let mut slot = handles.lock().await;
        let Some(lease) = slot.as_ref() else { return };
        let Some(delay) = IDLE.checked_sub(lease.used.elapsed()) else {
            *slot = None;
            return;
        };
        remaining = delay;
    }
}

// Bind a transfer to one file revision without exposing path, inode or times.
// Identity and timestamps stay local. This is not a content checksum.
fn revision(meta: &Metadata, bytes: u64, secret: &[u8; 32], id: &str) -> Option<Version> {
    if !meta.is_file() || meta.len() != bytes {
        return None;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("session key");
    mac.update(b"autobackup/library/revision/v1");
    mac.update(id.as_bytes());
    mac.update(&bytes.to_be_bytes());
    let modified = match meta.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(t) => t.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    mac.update(&modified.to_be_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        mac.update(&meta.dev().to_be_bytes());
        mac.update(&meta.ino().to_be_bytes());
        mac.update(&meta.ctime().to_be_bytes());
        mac.update(&meta.ctime_nsec().to_be_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        mac.update(&meta.creation_time().to_be_bytes());
    }
    Some(mac.finalize().into_bytes()[..16].try_into().unwrap())
}

pub(super) enum Source {
    Staged(Handle),
    Live {
        root: Root,
        key: String,
        provider: Arc<dyn Provider>,
        handles: Handles,
    },
}

impl Source {
    pub(super) fn new(entry: &Entry, lib: &Library, sharing: &Sharing) -> Option<Self> {
        match &entry.content {
            Content::Staged(file) => Some(Self::Staged(file.clone())),
            Content::Child { .. } => {
                let (_, root, key) = lib.location(entry)?;
                Some(Self::Live {
                    root,
                    key,
                    provider: sharing.library_provider.get()?.clone(),
                    handles: lib.handles.clone(),
                })
            }
            Content::Root(_) => None,
        }
    }

    pub(super) fn stable_identity(&self) -> bool {
        match self {
            Self::Staged(_) => true,
            Self::Live { root, provider, .. } => provider.stable_identity(root),
        }
    }

    pub(super) async fn version(&self, item: &Item, secret: &[u8; 32]) -> Option<Version> {
        let Self::Live {
            root,
            key,
            provider,
            ..
        } = self
        else {
            // A committed staged file is immutable, with a fresh random ID.
            return Some([0; 16]);
        };
        let meta = match provider.metadata(root.clone(), key.clone()) {
            Some(stat) => stat.await.ok()?,
            None => provider
                .open(root.clone(), key.clone())
                .await
                .ok()?
                .metadata()
                .await
                .ok()?,
        };
        revision(&meta, item.bytes, secret, &item.id)
    }

    async fn handle(
        &self,
        item: &Item,
        secret: &[u8; 32],
        version: Option<Version>,
    ) -> Option<Handle> {
        let Self::Live {
            root,
            key,
            provider,
            handles,
        } = self
        else {
            let Self::Staged(file) = self else {
                unreachable!()
            };
            return (version.is_none() || version == Some([0; 16])).then(|| file.clone());
        };
        if let Some(expected) = version
            && let Some(stat) = provider.metadata(root.clone(), key.clone())
        {
            if revision(&stat.await.ok()?, item.bytes, secret, &item.id)? != expected {
                return None;
            }
            let mut slot = handles.lock().await;
            if let Some(lease) = slot.as_mut()
                && lease.id == item.id
                && lease.version == expected
                && lease.used.elapsed() < IDLE
            {
                lease.used = Instant::now();
                return Some(lease.file.clone());
            }
            let file = Arc::new(Mutex::new(
                provider.open(root.clone(), key.clone()).await.ok()?,
            ));
            if slot.is_none() {
                tokio::spawn(expire(Arc::downgrade(handles)));
            }
            *slot = Some(Lease {
                id: item.id.clone(),
                version: expected,
                file: file.clone(),
                used: Instant::now(),
            });
            Some(file)
        } else {
            Some(Arc::new(Mutex::new(
                provider.open(root.clone(), key.clone()).await.ok()?,
            )))
        }
    }

    pub(super) async fn read(
        &self,
        item: &Item,
        secret: &[u8; 32],
        version: Option<Version>,
        offset: u64,
        count: usize,
    ) -> Option<Vec<u8>> {
        let file = self.handle(item, secret, version).await?;
        let mut file = file.lock().await;
        let check = |meta: &Metadata| {
            let actual = revision(meta, item.bytes, secret, &item.id)?;
            (version.is_none() || version == Some(actual)).then_some(actual)
        };
        let live = matches!(self, Self::Live { .. });
        let before = if live {
            Some(check(&file.metadata().await.ok()?)?)
        } else {
            None
        };
        let mut bytes = vec![0; count];
        file.seek(SeekFrom::Start(offset)).await.ok()?;
        file.read_exact(&mut bytes).await.ok()?;
        if live && Some(check(&file.metadata().await.ok()?)?) != before {
            return None;
        }
        Some(bytes)
    }
}
