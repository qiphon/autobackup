//! Per-preview loopback endpoint. WebViews can seek using ordinary HTTP without
//! receiving a Baidu credential or buffering a whole response in the IPC layer.
use super::{DriveSource, permitted};
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Method, Response, StatusCode, header},
    routing::get,
};
use futures_util::stream;
use std::{io, time::Duration};
use tokio::{net::TcpListener, sync::watch};
use url::Url;

pub struct Playback {
    url: String,
    // Dropping the only sender wakes both the listener and live transfers.
    _lifetime: watch::Sender<()>,
}

#[derive(Clone)]
struct Video {
    authority: String,
    link: Url,
    size: u64,
    mime: &'static str,
    client: reqwest::Client,
    closed: watch::Receiver<()>,
}

impl Playback {
    pub fn url(&self) -> &str {
        &self.url
    }

    pub async fn start(source: &DriveSource, mime: &'static str, ticket: &str) -> io::Result<Self> {
        if ticket.len() < 32 || !ticket.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err(io::Error::other("invalid ticket"));
        }
        let socket = TcpListener::bind(("127.0.0.1", 0)).await?;
        let authority = socket.local_addr()?.to_string();
        let path = format!("/{ticket}");
        let url = format!("http://{authority}{path}");
        let (lifetime, mut closed) = watch::channel(());
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| io::Error::other("video client"))?;
        let video = Video {
            authority,
            link: source.link.clone(),
            size: source.size(),
            mime,
            client,
            closed: closed.clone(),
        };
        let router = Router::new().route(&path, get(serve)).with_state(video);
        tokio::spawn(async move {
            let _ = axum::serve(socket, router)
                .with_graceful_shutdown(async move {
                    let _ = closed.changed().await;
                })
                .await;
        });
        Ok(Self {
            url,
            _lifetime: lifetime,
        })
    }
}

fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    let last = size.checked_sub(1)?;
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let (start, end) = if from.is_empty() {
        (size.saturating_sub(to.parse().ok()?), last)
    } else {
        (
            from.parse().ok()?,
            if to.is_empty() {
                last
            } else {
                last.min(to.parse().ok()?)
            },
        )
    };
    (start <= end).then_some((start, end))
}

async fn upstream(video: &Video, start: u64, end: u64) -> Option<reqwest::Response> {
    let mut link = video.link.clone();
    for _ in 0..6 {
        let response = video
            .client
            .get(link.clone())
            .header(header::USER_AGENT, "pan.baidu.com")
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::RANGE, format!("bytes={start}-{end}"))
            .send()
            .await
            .ok()?;
        if response.status().is_redirection() {
            let location = response.headers().get(header::LOCATION)?.to_str().ok()?;
            link = link.join(location).ok().filter(permitted)?;
            continue;
        }
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let expected = format!("bytes {start}-{end}/{}", video.size);
                if response
                    .headers()
                    .get(header::CONTENT_RANGE)?
                    .to_str()
                    .ok()?
                    != expected
                {
                    return None;
                }
            }
            StatusCode::OK if start == 0 && response.content_length() == Some(video.size) => {}
            _ => return None,
        }
        return Some(response);
    }
    None
}

async fn serve(
    State(video): State<Video>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response<Body>, StatusCode> {
    if headers.get(header::HOST).and_then(|h| h.to_str().ok()) != Some(video.authority.as_str())
        || video.closed.has_changed().is_err()
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let size = video.size;
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, video.mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff");
    let (start, end) = if let Some(raw) = headers.get(header::RANGE) {
        let Some((a, b)) = raw.to_str().ok().and_then(|v| range(v, size)) else {
            return Ok(builder
                .status(416)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .unwrap());
        };
        builder = builder
            .status(206)
            .header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{size}"));
        (a, b)
    } else {
        (0, size.checked_sub(1).ok_or(StatusCode::NOT_FOUND)?)
    };
    let length = end - start + 1;
    let builder = builder.header(header::CONTENT_LENGTH, length);
    if method == Method::HEAD {
        return Ok(builder.body(Body::empty()).unwrap());
    }
    let mut closed = video.closed.clone();
    let response = tokio::select! {
        _ = closed.changed() => return Err(StatusCode::GONE),
        result = tokio::time::timeout(Duration::from_secs(20), upstream(&video,start,end)) =>
            result.map_err(|_| StatusCode::GATEWAY_TIMEOUT)?.ok_or(StatusCode::BAD_GATEWAY)?,
    };
    // Pull only when the player is ready. Seeking drops the old upstream body.
    let chunks = stream::try_unfold(
        (response, closed, length),
        |(mut response, mut closed, remaining)| async move {
            if remaining == 0 {
                return Ok::<_, io::Error>(None);
            }
            let mut bytes = tokio::select! {
                biased;
                _ = closed.changed() => return Err(io::Error::other("preview closed")),
                part = response.chunk() => part.ok().flatten().ok_or_else(||io::Error::other("interrupted video"))?,
            };
            if bytes.len() as u64 > remaining {
                bytes.truncate(remaining as usize);
            }
            let left = remaining - bytes.len() as u64;
            Ok(Some((bytes, (response, closed, left))))
        },
    );
    Ok(builder.body(Body::from_stream(chunks)).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::Metadata;
    use axum::body::Bytes;

    async fn session(link: Url, size: u64) -> Playback {
        let source = DriveSource {
            entry: Metadata {
                fs_id: 1,
                path: "/movie.mp4".into(),
                size,
                dlink: String::new(),
                md5: None,
            },
            link,
        };
        Playback::start(&source, "video/mp4", "0123456789abcdef0123456789abcdef")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn serves_tail_and_rejects_invalid_or_unauthorized_reads() {
        let mut mock = mockito::Server::new_async().await;
        let tail = mock
            .mock("GET", "/media")
            .match_header("range", "bytes=7-9")
            .with_status(206)
            .with_header("content-range", "bytes 7-9/10")
            .with_body("end")
            .create_async()
            .await;
        let player = session(format!("{}/media", mock.url()).parse().unwrap(), 10).await;
        let http = reqwest::Client::new();
        let url = player.url();
        let head = http.head(url).send().await.unwrap();
        assert_eq!(head.headers()["content-length"], "10");
        assert_eq!(head.headers()["accept-ranges"], "bytes");
        assert_eq!(
            http.get(url)
                .header("host", "other")
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            http.get(format!("{url}1")).send().await.unwrap().status(),
            404
        );
        for invalid in ["bytes=10-", "bytes=0-1,3-4", "bytes=-0"] {
            assert_eq!(
                http.get(url)
                    .header("range", invalid)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                416
            );
        }
        let response = http
            .get(url)
            .header("range", "bytes=-3")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 206);
        assert_eq!(response.headers()["content-range"], "bytes 7-9/10");
        assert_eq!(response.text().await.unwrap(), "end");
        tail.assert_async().await;
    }

    #[tokio::test]
    async fn streams_before_completion_and_closes_inflight_reads() {
        let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let link = format!("http://{}/video", socket.local_addr().unwrap())
            .parse()
            .unwrap();
        let router = Router::new().route(
            "/video",
            get(|| async {
                let parts = stream::try_unfold(false, |sent| async move {
                    if sent {
                        std::future::pending::<()>().await;
                    }
                    Ok::<_, io::Error>(Some((Bytes::from_static(b"first"), true)))
                });
                Response::builder()
                    .status(206)
                    .header("content-range", "bytes 0-9999999/10000000")
                    .body(Body::from_stream(parts))
                    .unwrap()
            }),
        );
        let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
        let player = session(link, 10_000_000).await;
        let mut response = reqwest::Client::new()
            .get(player.url())
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.content_length(), Some(10_000_000));
        assert_eq!(response.chunk().await.unwrap().unwrap(), "first");
        drop(player);
        let result = tokio::time::timeout(Duration::from_secs(1), response.chunk())
            .await
            .unwrap();
        assert!(result.is_err() || result.unwrap().is_none());
        server.abort();
    }

    #[tokio::test]
    async fn rejects_unrelated_bytes_on_seek() {
        let mut mock = mockito::Server::new_async().await;
        let _bad = mock
            .mock("GET", "/media")
            .with_status(206)
            .with_header("content-range", "bytes 0-2/10")
            .with_body("bad")
            .create_async()
            .await;
        let player = session(format!("{}/media", mock.url()).parse().unwrap(), 10).await;
        let result = reqwest::Client::new()
            .get(player.url())
            .header("range", "bytes=7-")
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), 502);
    }
}
