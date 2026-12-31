//! Local, single-item playback. Never expose the peer grant in the player URL.
use super::*;
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Response},
    routing::get,
    serve::ListenerExt,
};
use std::{collections::VecDeque, sync::Weak};
use tokio::sync::watch;

pub(super) fn mime(name: &str) -> Option<&'static str> {
    Some(
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "m4v" | "mp4" => "video/mp4",
            "mov" => "video/quicktime",
            "webm" => "video/webm",
            "mkv" => "video/x-matroska",
            "3gp" | "3gpp" => "video/3gpp",
            "avi" => "video/x-msvideo",
            "mpg" | "mpeg" => "video/mpeg",
            "ts" | "m2ts" => "video/mp2t",
            "flv" => "video/x-flv",
            "wmv" => "video/x-ms-wmv",
            _ => return None,
        },
    )
}

pub struct Video {
    pub url: String,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Video {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Source {
    closed: watch::Receiver<()>,
    peer: Weak<Sharing>,
    link: String,
    info: Info,
    cache: Mutex<VecDeque<(u64, Bytes)>>,
}

impl Source {
    async fn read(&self, offset: u64, end: u64) -> Result<Bytes, String> {
        let peer = self.peer.upgrade().ok_or(CLOSED)?;
        // One fetch per playback at a time. Overlapping local requests wait
        // here, then consume the shared span or request only its missing tail.
        let mut cache = self.cache.lock().await;
        let mut stop = (end + 1).min(offset + BLOCK as u64);
        if self.info.version.is_some() {
            for (start, bytes) in cache.iter() {
                if *start > offset {
                    stop = stop.min(*start);
                } else if offset - start < bytes.len() as u64 {
                    // Do not serve previously fetched bytes after the owner
                    // unshares, changes the file or loses system permission.
                    let info = peer.library_info(&self.link, &self.info.item.id).await?;
                    if info.version != self.info.version || info.item.bytes != self.info.item.bytes
                    {
                        return Err(MISSING.into());
                    }
                    let last = (stop - start).min(bytes.len() as u64);
                    return Ok(bytes.slice((offset - start) as usize..last as usize));
                }
            }
        }
        let count = (stop - offset) as usize;
        let expected = if self.info.exact {
            count
        } else {
            read_count(self.info.item.bytes, offset, None).ok_or(FAILED)?
        };
        let data = peer
            .query_library(&self.link, self.info.request(offset, count))
            .await?;
        if data.len() != expected {
            return Err(FAILED.into());
        }
        let bytes = Bytes::from(data).slice(..count);
        if self.info.version.is_some() {
            // At most two 1 MiB spans. Never share them between player URLs.
            if cache.len() == 2 {
                cache.pop_front();
            }
            cache.push_back((offset, bytes.clone()));
        }
        Ok(bytes)
    }

    async fn chunk(&self, offset: u64, end: u64) -> Result<Bytes, std::io::Error> {
        let mut closed = self.closed.clone();
        tokio::select! {
            biased;
            _ = closed.changed() => Err(std::io::Error::other(CLOSED)),
            result = self.read(offset,end) => match result {
                Ok(bytes) => Ok(bytes),
                Err(e) => {
                    self.cache.lock().await.clear();
                    Err(std::io::Error::other(e))
                }
            }
        }
    }
}

impl Sharing {
    pub async fn library_video(self: &Arc<Self>, link: &str, id: &str) -> Result<Video, String> {
        self.library_video_until(link, id, None).await
    }

    pub async fn library_video_until(
        self: &Arc<Self>,
        link: &str,
        id: &str,
        mut shutdown: Option<watch::Receiver<bool>>,
    ) -> Result<Video, String> {
        let (_, mut lifetime) = self.watch_connection(link).await.ok_or(CLOSED)?;
        let info = self.library_info(link, id).await?;
        let item = &info.item;
        if (!item.video && !is_video(&item.name)) || item.bytes == 0 {
            return Err(MISSING.into());
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| FAILED)?;
        let path = format!("/{}", random_token());
        let url = format!(
            "http://{}{path}",
            listener.local_addr().map_err(|_| FAILED)?
        );
        // A small final range may follow separately flushed HTTP headers.
        let listener = listener.tap_io(|stream| {
            let _ = stream.set_nodelay(true);
        });
        let (active, closed) = watch::channel(());
        let source = Arc::new(Source {
            closed,
            peer: Arc::downgrade(self),
            link: link.into(),
            info,
            cache: Mutex::default(),
        });
        let router = Router::new()
            .route(&path, get(stream))
            .with_state(Arc::downgrade(&source));
        let task = tokio::spawn(async move {
            // Closing playback must also wake already accepted HTTP streams.
            // Their keep-alive connections hold only a weak reference.
            let _active = (active, source);
            let stopped = async {
                match &mut shutdown {
                    Some(stop) => {
                        let _ = stop.wait_for(|v| *v).await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = stopped => {}
                _ = lifetime.changed() => {}
                _ = axum::serve(listener, router) => {}
            }
        });
        Ok(Video { url, task })
    }
}

fn bounds(range: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = range.strip_prefix("bytes=")?.split_once('-')?;
    let start = if a.is_empty() {
        size.saturating_sub(b.parse().ok()?)
    } else {
        a.parse().ok()?
    };
    let end = if a.is_empty() || b.is_empty() {
        size - 1
    } else {
        (size - 1).min(b.parse().ok()?)
    };
    (start <= end).then_some((start, end))
}

async fn stream(
    State(source): State<Weak<Source>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response<Body>, StatusCode> {
    let active = source.upgrade().ok_or(StatusCode::GONE)?;
    let size = active.info.item.bytes;
    let range = headers.get("range");
    let (start, end) = match range {
        Some(r) => {
            bounds(r.to_str().unwrap_or_default(), size).ok_or(StatusCode::RANGE_NOT_SATISFIABLE)?
        }
        None => (0, size - 1),
    };
    let mut response = Response::builder()
        .header("Accept-Ranges", "bytes")
        .header(
            "Content-Type",
            mime(&active.info.item.name).unwrap_or("video/mp4"),
        )
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Length", end - start + 1);
    if range.is_some() {
        response = response
            .status(206)
            .header("Content-Range", format!("bytes {start}-{end}/{size}"));
    }
    if method == Method::HEAD {
        return Ok(response.body(Body::empty()).unwrap());
    }
    let chunks =
        futures_util::stream::try_unfold((source, start), move |(src, offset)| async move {
            if offset > end {
                return Ok(None);
            }
            let active = src.upgrade().ok_or_else(|| std::io::Error::other(CLOSED))?;
            let bytes = active.chunk(offset, end).await?;
            let next = offset + bytes.len() as u64;
            Ok::<_, std::io::Error>(Some((bytes, (src, next))))
        });
    Ok(response.body(Body::from_stream(chunks)).unwrap())
}
