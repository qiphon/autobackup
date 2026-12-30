//! Local, single-item playback. Never expose the peer grant in the player URL.
use super::*;
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Response},
    routing::get,
};
use std::sync::Weak;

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
    _active: Arc<()>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Video {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Source {
    active: Weak<()>,
    peer: Weak<Sharing>,
    link: String,
    item: Item,
}

impl Sharing {
    pub async fn library_video(self: &Arc<Self>, link: &str, id: &str) -> Result<Video, String> {
        let item = self.library_info(link, id).await?;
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
        let active = Arc::new(());
        let source = Arc::new(Source {
            active: Arc::downgrade(&active),
            peer: Arc::downgrade(self),
            link: link.into(),
            item,
        });
        let router = Router::new().route(&path, get(stream)).with_state(source);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Video {
            url,
            task,
            _active: active,
        })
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
    State(source): State<Arc<Source>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response<Body>, StatusCode> {
    if source.active.upgrade().is_none() {
        return Err(StatusCode::GONE);
    }
    let size = source.item.bytes;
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
            mime(&source.item.name).unwrap_or("video/mp4"),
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
            if offset > end || src.active.upgrade().is_none() {
                return Ok(None);
            }
            let peer = src
                .peer
                .upgrade()
                .ok_or_else(|| std::io::Error::other(CLOSED))?;
            let mut bytes = peer
                .query_library(
                    &src.link,
                    Query::Read {
                        id: src.item.id.clone(),
                        offset,
                    },
                )
                .await
                .map_err(std::io::Error::other)?;
            if bytes.len() as u64 != (size - offset).min(BLOCK as u64) {
                return Err(std::io::Error::other(FAILED));
            }
            bytes.truncate((end - offset + 1) as usize);
            let next = offset + bytes.len() as u64;
            Ok(Some((Bytes::from(bytes), (src, next))))
        });
    Ok(response.body(Body::from_stream(chunks)).unwrap())
}
