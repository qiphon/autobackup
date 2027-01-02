//! A recording belongs to a specific group of open previews and one Baidu
//! authorization. No new RTSP connection, credential, or public URL is needed.
#[cfg(test)]
mod tests;

use super::{Preview, main_only, mp4::Muxer};
use crate::baidu_auth::AuthSession;
use baidu_netdisk::{BaiduClient, OAuthApp, UploadCheckpoint};
use retina::codec::{VideoFrame, VideoParameters};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use uuid::Uuid;

const MAX_STREAMS: usize = 9;
const MAX_PENDING: usize = 18;
const MIB: usize = 1024 * 1024;
const BLOCKED: &str = "请先停止当前录像，等待上传完成或处理失败的分段。";
const SLOW: &str = "录像写入跟不上视频流，已停止该路录像。请尝试降低码率。";
const SPACE: &str = "无法保存录像分段，请检查本机剩余空间。";
const LOGIN: &str = "网盘授权已变化，已停止上传。";

#[derive(serde::Deserialize)]
pub(crate) struct Selected {
    lease: Option<String>,
    id: String,
    name: String,
}

#[derive(serde::Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    active: Vec<String>,
    ticket: String,
    finishing: usize,
    pending: usize,
    failed: usize,
    uploaded: usize,
    folder: String,
    error: String,
    last_file: String,
}

struct Sample {
    pts: i64,
    entry: Option<Vec<u8>>,
    discontinuity: bool,
    data: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}

struct Clip {
    file: File,
    path: String,
    checkpoint: Option<UploadCheckpoint>,
}

#[derive(Default)]
struct Progress {
    active: BTreeMap<String, mpsc::Sender<Sample>>,
    cloud: BTreeMap<String, (String, Target)>,
    writers: usize,
    pending: usize,
    failed: Vec<Clip>,
    uploaded: usize,
    error: String,
    last_file: String,
}

#[derive(Clone)]
enum Target {
    Baidu(AppHandle),
    #[cfg(test)]
    Local(Arc<dyn Fn(&mut Clip) -> Result<(), String> + Send + Sync>),
}

struct Batch {
    ticket: String,
    owner: Weak<OAuthApp>,
    folder: String,
    cache: PathBuf,
    progress: Mutex<Progress>,
    memory: Arc<Semaphore>,
    uploads: Semaphore,
    cancelled: AtomicBool,
}

impl Batch {
    fn new(folder: String, cache: PathBuf, owner: Weak<OAuthApp>) -> Self {
        Self {
            ticket: Uuid::new_v4().simple().to_string(),
            owner,
            folder,
            cache,
            progress: Mutex::default(),
            memory: Arc::new(Semaphore::new(32 * MIB)),
            uploads: Semaphore::new(2),
            cancelled: AtomicBool::new(false),
        }
    }

    fn status(&self) -> Status {
        let p = self.progress.lock().unwrap();
        Status {
            active: p.active.keys().chain(p.cloud.keys()).cloned().collect(),
            ticket: if p.cloud.is_empty() {
                String::new()
            } else {
                self.ticket.clone()
            },
            finishing: p.writers - p.active.len(),
            pending: p.pending,
            failed: p.failed.len(),
            uploaded: p.uploaded,
            folder: self.folder.clone(),
            error: p.error.clone(),
            last_file: p.last_file.clone(),
        }
    }

    fn stop(&self) {
        let mut p = self.progress.lock().unwrap();
        p.active.clear();
        p.cloud.clear();
    }

    fn upload(self: &Arc<Self>, target: Target, mut clip: Clip) {
        let batch = self.clone();
        tokio::spawn(async move {
            let _slot = batch.uploads.acquire().await.unwrap();
            if batch.cancelled.load(Ordering::Acquire) {
                return;
            }
            let result = match target {
                Target::Baidu(app) => batch.to_baidu(&app, &mut clip).await,
                #[cfg(test)]
                Target::Local(write) => write(&mut clip),
            };
            let mut p = batch.progress.lock().unwrap();
            match result {
                Ok(()) => {
                    p.pending -= 1;
                    p.uploaded += 1;
                    p.last_file = clip.path;
                }
                Err(message) => {
                    if message == LOGIN {
                        p.active.clear();
                        p.cloud.clear();
                    }
                    p.error = message;
                    p.failed.push(clip);
                }
            }
        });
    }

    async fn to_baidu(self: &Arc<Self>, app: &AppHandle, clip: &mut Clip) -> Result<(), String> {
        let (owner, tokens) = app
            .state::<AuthSession>()
            .recording_credentials(app)
            .await?;
        if !self.owner.ptr_eq(&owner) {
            return Err(LOGIN.into());
        }
        // Retain the original file even if the blocking worker fails to join.
        let mut upload = Clip {
            file: clip.file.try_clone().map_err(|_| SPACE)?,
            path: clip.path.clone(),
            checkpoint: clip.checkpoint.clone(),
        };
        let batch = self.clone();
        let (result, checkpoint) = tokio::task::spawn_blocking(move || {
            let result = BaiduClient::new()
                .map_err(|_| "无法连接百度网盘。".to_owned())
                .and_then(|client| batch.send(&client, &tokens.access_token, &mut upload));
            (result, upload.checkpoint)
        })
        .await
        .map_err(|_| "录像上传任务中断。")?;
        clip.checkpoint = checkpoint;
        result
    }

    fn prepare(&self, client: &BaiduClient, token: &str) -> Result<(), String> {
        if self.owner.strong_count() == 0 {
            return Err(LOGIN.into());
        }
        std::fs::create_dir_all(&self.cache).map_err(|_| SPACE)?;
        client
            .ensure_backup_directory(token, &self.folder)
            .map_err(|e| format!("无法创建录像目录，请检查路径和网盘授权（{e}）。"))
    }

    fn send(&self, client: &BaiduClient, token: &str, clip: &mut Clip) -> Result<(), String> {
        let check = |_| {
            if self.cancelled.load(Ordering::Acquire) || self.owner.strong_count() == 0 {
                return Err(std::io::Error::other(LOGIN));
            }
            Ok(())
        };
        check(0).map_err(|_| LOGIN)?;
        // Keep the upload ID and finalizing flag with this exact clip. If
        // create succeeded but its response was lost, verify the remote
        // content before sending any more parts.
        let previous = clip.checkpoint.clone();
        client
            .upload_observed(
                token,
                &clip.path,
                &mut clip.file,
                4 * MIB,
                previous.as_ref(),
                |state| {
                    clip.checkpoint = Some(state.clone());
                    Ok(())
                },
                check,
            )
            .map(|_| ())
            .map_err(|e| format!("录像上传失败，请检查网络与网盘剩余空间（{e}）。"))
    }

    fn retry(self: &Arc<Self>, target: Target) -> Result<Status, String> {
        let clips = {
            let mut p = self.progress.lock().unwrap();
            if p.failed.is_empty() {
                return Err("暂无需要重试的录像。".into());
            }
            p.error.clear();
            std::mem::take(&mut p.failed)
        };
        for clip in clips {
            self.upload(target.clone(), clip);
        }
        Ok(self.status())
    }

    fn finish(self: &Arc<Self>, segment: Segment, target: &Target) -> Result<(), String> {
        let clip = Clip {
            file: segment.mux.finish()?,
            path: segment.path,
            checkpoint: None,
        };
        {
            let mut p = self.progress.lock().unwrap();
            p.pending += 1;
        }
        self.upload(target.clone(), clip);
        Ok(())
    }

    // Dedicated blocking writers own the temporary files. Neither network I/O
    // nor filesystem waits run on the camera frame delivery task.
    fn write(
        self: &Arc<Self>,
        target: Target,
        name: String,
        mut rx: mpsc::Receiver<Sample>,
    ) -> Result<(), String> {
        let mut current: Option<Segment> = None;
        let mut recorded = false;
        let mut waiting = Instant::now();
        while let Some(s) = rx.blocking_recv() {
            if self.cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            if current.as_ref().is_some_and(|seg| seg.rotate(&s)) {
                self.finish(current.take().unwrap(), &target)?;
                waiting = Instant::now();
            }
            if current.is_none() {
                let Some(entry) = s.entry.as_ref() else {
                    if waiting.elapsed() >= Duration::from_secs(20) {
                        return Err("等待录像关键帧超时，请缩短摄像头关键帧间隔。".into());
                    }
                    continue;
                };
                // With at most 9 writers, closing their current clips can
                // exceed the queue watermark by at most 8 clips.
                if self.progress.lock().unwrap().pending >= MAX_PENDING {
                    return Err("网盘上传积压，已停止该路录像。请处理待上传的分段。".into());
                }
                let file = tempfile::tempfile_in(&self.cache).map_err(|_| SPACE)?;
                current = Some(Segment {
                    mux: Muxer::new(file, entry.clone())?,
                    entry: entry.clone(),
                    start: s.pts,
                    bytes: 0,
                    path: format!(
                        "/apps/{}/camera_{}_{}_{}.mp4",
                        self.folder,
                        chrono::Utc::now().format("%Y%m%d_%H%M%S"),
                        name,
                        Uuid::new_v4().simple()
                    ),
                });
                recorded = true;
            }
            let segment = current.as_mut().unwrap();
            segment.mux.push(s.pts, s.entry.is_some(), &s.data)?;
            segment.bytes += s.data.len();
        }
        if let Some(segment) = current {
            self.finish(segment, &target)?;
        }
        if !recorded {
            return Err("尚未收到关键帧，未生成录像。".into());
        }
        Ok(())
    }
}

struct Segment {
    mux: Muxer,
    entry: Vec<u8>,
    start: i64,
    bytes: usize,
    path: String,
}

impl Segment {
    fn rotate(&self, frame: &Sample) -> bool {
        // Split on a random access point. Never grow a file without bound
        // when a device stops supplying keyframes.
        frame.discontinuity
            || self.bytes + frame.data.len() > 48 * MIB
            || frame.entry.as_ref().is_some_and(|entry| {
                entry != &self.entry
                    || self.bytes >= 24 * MIB
                    || frame.pts.abs_diff(self.start) >= 60_000_000
            })
    }
}

#[derive(Default, Clone)]
pub(crate) struct Recorder(Arc<Mutex<Option<Arc<Batch>>>>);

fn camera_label(name: &str, number: usize) -> String {
    // A display label may be supplied by a camera. Never use an endpoint,
    // credentials or a stream query as the name of a cloud object.
    if name.contains(['/', '\\', ':', '@', '?', '=', '%'])
        || name
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .any(|part| part.parse::<std::net::Ipv4Addr>().is_ok())
    {
        return format!("镜头{number}");
    }
    let label: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
        .take(48)
        .collect();
    let label = label.trim_matches([' ', '_', '-']);
    if label.is_empty() {
        format!("镜头{number}")
    } else {
        label.to_owned()
    }
}

fn validate(streams: &[Selected], folder: &str) -> Result<(), String> {
    crate::config_backup::app_directory(folder)?;
    if folder.len() > 768 {
        return Err("录像目录路径过长。".into());
    }
    let mut ids = HashSet::new();
    if streams.is_empty()
        || streams.len() > MAX_STREAMS
        || streams.iter().any(|s| !ids.insert(&s.id))
    {
        return Err("请选择 1 至 9 路正在播放的摄像头。".into());
    }
    Ok(())
}

impl Recorder {
    fn current(&self) -> Option<Arc<Batch>> {
        self.0.lock().unwrap().clone()
    }

    fn start(
        &self,
        streams: Vec<Selected>,
        batch: Batch,
        target: Target,
    ) -> Result<Status, String> {
        let mut current = self.0.lock().unwrap();
        if matches!(&target, Target::Baidu(_)) && batch.owner.strong_count() == 0 {
            return Err(LOGIN.into());
        }
        if let Some(old) = current.as_ref() {
            let p = old.progress.lock().unwrap();
            if p.writers != 0 || !p.cloud.is_empty() || p.pending != 0 {
                return Err(BLOCKED.into());
            }
        }
        let batch = Arc::new(batch);
        for (index, source) in streams.into_iter().enumerate() {
            let name = camera_label(&source.name, index + 1);
            if source.id.starts_with("qh-") {
                batch
                    .progress
                    .lock()
                    .unwrap()
                    .cloud
                    .insert(source.id, (name, target.clone()));
                continue;
            }
            let (tx, rx) = mpsc::channel(120);
            let mut p = batch.progress.lock().unwrap();
            p.writers += 1;
            p.active.insert(source.id.clone(), tx);
            drop(p);
            let worker = batch.clone();
            let target = target.clone();
            tokio::task::spawn_blocking(move || {
                let result = worker.write(target, name, rx);
                let mut p = worker.progress.lock().unwrap();
                p.active.remove(&source.id);
                p.writers -= 1;
                if let Err(e) = result {
                    p.error = e;
                }
            });
        }
        *current = Some(batch.clone());
        Ok(batch.status())
    }

    pub(super) fn capture(
        &self,
        id: &str,
        frame: VideoFrame,
        params: &VideoParameters,
        pts: i64,
        interrupted: bool,
    ) {
        let Some(batch) = self.current() else { return };
        let mut p = batch.progress.lock().unwrap();
        let Some(tx) = p.active.get(id) else { return };
        let entry = if frame.is_random_access_point() {
            match params.mp4_sample_entry().build() {
                Ok(entry) => Some(entry),
                Err(_) => {
                    p.active.remove(id);
                    p.error = "当前摄像头无法封装为 MP4。".into();
                    return;
                }
            }
        } else {
            None
        };
        let discontinuity = interrupted || (frame.has_new_parameters() && entry.is_none());
        let bytes = frame.data().len() + entry.as_ref().map_or(0, Vec::len);
        if let Ok(permit) = batch.memory.clone().try_acquire_many_owned(bytes as u32)
            && tx
                .try_send(Sample {
                    data: frame.into_data(),
                    entry,
                    pts,
                    discontinuity,
                    _permit: permit,
                })
                .is_ok()
        {
            return;
        }
        p.active.remove(id);
        p.error = SLOW.into();
    }

    // Only an explicitly selected, still-live feed may submit completed movies.
    // Recheck the batch identifier after reading the request body: a new user
    // may have selected the same camera with a different folder in the meantime.
    pub(super) fn accepts(&self, id: &str, ticket: &str) -> bool {
        self.current().is_some_and(|batch| {
            batch.ticket == ticket && batch.progress.lock().unwrap().cloud.contains_key(id)
        })
    }

    pub(super) async fn movie(
        &self,
        id: &str,
        ticket: &str,
        bytes: axum::body::Bytes,
        started: i64,
    ) -> Result<(), String> {
        use std::io::{Seek, Write};
        let batch = self
            .current()
            .filter(|b| b.ticket == ticket)
            .ok_or(super::STOPPED)?;
        let ext = if bytes.get(4..8) == Some(b"ftyp") {
            "mp4"
        } else if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
            "webm"
        } else {
            return Err("无法识别 360 录像格式。".into());
        };
        if !(64..=24 * MIB).contains(&bytes.len()) {
            return Err(SPACE.into());
        }
        let (name, target) = {
            let mut p = batch.progress.lock().unwrap();
            let selected = p.cloud.get(id).cloned().ok_or(super::STOPPED)?;
            if p.pending >= MAX_PENDING {
                p.cloud.remove(id);
                p.error = "网盘上传积压，已停止该路录像。请处理待上传的分段。".into();
                return Err(p.error.clone());
            }
            p.pending += 1;
            selected
        };
        // Reserve before writing. A stop after acceptance must not drop the
        // final clip or allow the next batch to replace this one.
        let cache = batch.cache.clone();
        let result = tokio::task::spawn_blocking(move || {
            let mut file = tempfile::tempfile_in(cache)?;
            file.write_all(&bytes)?;
            file.rewind()?;
            Ok::<_, std::io::Error>(file)
        })
        .await;
        let Ok(Ok(file)) = result else {
            let mut p = batch.progress.lock().unwrap();
            p.pending -= 1;
            p.cloud.remove(id);
            p.error = SPACE.into();
            return Err(SPACE.into());
        };
        let now = chrono::Utc::now();
        let start = chrono::DateTime::from_timestamp(started, 0)
            .filter(|time| time.timestamp().abs_diff(now.timestamp()) <= 120)
            .unwrap_or(now);
        batch.upload(
            target,
            Clip {
                file,
                path: format!(
                    "/apps/{}/camera_{}_{}_{}.{}",
                    batch.folder,
                    start.format("%Y%m%d_%H%M%S"),
                    name,
                    Uuid::new_v4().simple(),
                    ext
                ),
                checkpoint: None,
            },
        );
        Ok(())
    }

    pub(super) fn end(&self, id: &str) {
        if let Some(batch) = self.current() {
            let mut p = batch.progress.lock().unwrap();
            p.active.remove(id);
            p.cloud.remove(id);
        }
    }

    pub(crate) fn reset(&self) {
        if let Some(batch) = self.0.lock().unwrap().take() {
            batch.cancelled.store(true, Ordering::Release);
            batch.stop();
        }
    }
}

#[tauri::command]
pub(crate) async fn camera_record_start(
    window: WebviewWindow,
    state: State<'_, Preview>,
    streams: Vec<Selected>,
    folder: String,
) -> Result<Status, String> {
    main_only(&window)?;
    let folder = folder.trim().to_owned();
    validate(&streams, &folder)?;
    let app = window.app_handle();
    let (owner, tokens) = app
        .state::<AuthSession>()
        .recording_credentials(app)
        .await?;
    let cache = app.path().app_cache_dir().map_err(|_| SPACE)?;
    // Resolve the destination once, while it can still be edited. Subsequent
    // uploads can re-create a deleted parent through upload_observed.
    let batch = Batch::new(folder, cache, owner);
    let prepare = tokio::task::spawn_blocking(move || {
        let client = BaiduClient::new().map_err(|_| "无法连接百度网盘。")?;
        batch.prepare(&client, &tokens.access_token)?;
        Ok::<_, String>(batch)
    });
    let batch = tokio::time::timeout(Duration::from_secs(30), prepare)
        .await
        .map_err(|_| "检查网盘目录超时，未开始录像，请重试。")?
        .map_err(|_| "无法检查网盘目录。")??;
    if streams.iter().any(|s| s.id.starts_with("qh-")) {
        let ids = streams
            .iter()
            .map(|s| (s.id.clone(), s.lease.clone().unwrap_or_default()))
            .collect::<Vec<_>>();
        return app.state::<super::qihoo::Account>().with_live(
            ids.iter().map(|(id, lease)| (id.as_str(), lease.as_str())),
            || state.1.start(streams, batch, Target::Baidu(app.clone())),
        );
    }
    let live = state.0.lock().map_err(|_| super::STOPPED)?;
    if streams.iter().any(|source| !live.contains_key(&source.id)) {
        return Err("摄像头或网盘已断开，请重新连接。".into());
    }
    state.1.start(streams, batch, Target::Baidu(app.clone()))
}

#[tauri::command]
pub(crate) fn camera_record_status(
    window: WebviewWindow,
    state: State<'_, Preview>,
) -> Result<Status, String> {
    main_only(&window)?;
    Ok(state
        .1
        .current()
        .map(|batch| batch.status())
        .unwrap_or_default())
}

#[tauri::command]
pub(crate) fn camera_record_stop(
    window: WebviewWindow,
    state: State<'_, Preview>,
    feed: Option<String>,
    ticket: Option<String>,
) -> Result<Status, String> {
    main_only(&window)?;
    let Some(batch) = state.1.current() else {
        return Ok(Status::default());
    };
    if let Some(feed) = feed {
        if ticket.as_deref() == Some(batch.ticket.as_str()) {
            batch.progress.lock().unwrap().cloud.remove(&feed);
        }
    } else if ticket.as_ref().is_none_or(|t| t == &batch.ticket) {
        batch.stop();
    }
    Ok(batch.status())
}

#[tauri::command]
pub(crate) async fn camera_record_retry(
    window: WebviewWindow,
    state: State<'_, Preview>,
) -> Result<Status, String> {
    main_only(&window)?;
    let Some(batch) = state.1.current() else {
        return Ok(Status::default());
    };
    let app = window.app_handle();
    let (owner, _) = app
        .state::<AuthSession>()
        .recording_credentials(app)
        .await?;
    if !owner.ptr_eq(&batch.owner) {
        return Err(LOGIN.into());
    }
    batch.retry(Target::Baidu(app.clone()))
}

#[tauri::command]
pub(crate) fn camera_record_discard(
    window: WebviewWindow,
    state: State<'_, Preview>,
) -> Result<Status, String> {
    main_only(&window)?;
    let Some(batch) = state.1.current() else {
        return Ok(Status::default());
    };
    {
        let mut p = batch.progress.lock().unwrap();
        if p.writers > 0 || !p.cloud.is_empty() || p.failed.len() != p.pending {
            return Err("请等待录像和上传结束。".into());
        }
        p.failed.clear();
        p.pending = 0;
        p.error.clear();
    }
    Ok(batch.status())
}
