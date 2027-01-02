//! One disposable loopback origin per sandboxed player. The remote player
//! never runs in a Tauri webview with access to the native command bridge.
use super::{Recorder, web::Play};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::{
    net::TcpListener,
    sync::Semaphore,
    time::{Duration, Instant, timeout},
};
use uuid::Uuid;

const BIND: &str = "无法创建 360 本机播放器。";
static UPLOADS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(2));

pub(super) struct Server {
    pub(super) url: String,
    host: String,
    path: String,
    listener: TcpListener,
    page: String,
}

pub(super) async fn bind(info: Play) -> Result<Server, String> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| BIND)?;
    let host = listener.local_addr().map_err(|_| BIND)?.to_string();
    let path = format!("/{}", Uuid::new_v4().simple());
    let url = format!("http://{host}{path}");
    // JSON in a non-executable script element. Escape every possible HTML
    // end tag, even if a service response contains arbitrary markup.
    let data = serde_json::to_string(&info)
        .map_err(|_| BIND)?
        .replace('<', "\\u003c");
    let page = include_str!("player.html").replace("__CONFIG__", &data);
    Ok(Server {
        url,
        host,
        path,
        listener,
        page,
    })
}

struct Channel {
    host: String,
    id: String,
    page: Mutex<Option<String>>,
    recorder: Recorder,
    seen: Mutex<Instant>,
}

async fn frame(State(channel): State<Arc<Channel>>, headers: HeaderMap) -> Response {
    if headers.get(header::HOST).and_then(|h| h.to_str().ok()) != Some(&channel.host) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(page) = channel.page.lock().unwrap().take() else {
        return StatusCode::GONE.into_response();
    };
    // Decoder workers fetch in-memory blobs and embedded WASM bytes.
    // Only this disposable frame gets these connect sources.
    let policy = format!(
        "default-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval' blob: https://s4.ssl.qhres2.com; worker-src blob:; style-src 'unsafe-inline'; img-src data: blob:; media-src blob: https://*.jia.360.cn; connect-src blob: data: http://{} https://*.jia.360.cn https://*.qhres2.com",
        channel.host
    );
    (
        [
            (header::CONTENT_SECURITY_POLICY, policy.as_str()),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Html(page),
    )
        .into_response()
}

#[derive(serde::Deserialize)]
struct ClipTime {
    start: Option<i64>,
}

async fn receive(
    State(channel): State<Arc<Channel>>,
    Path(ticket): Path<String>,
    Query(time): Query<ClipTime>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if headers.get(header::HOST).and_then(|h| h.to_str().ok()) != Some(&channel.host)
        || headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some("null")
        || channel.page.lock().unwrap().is_some()
    {
        return (
            StatusCode::FORBIDDEN,
            [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "null")],
        )
            .into_response();
    }
    let status = if ticket == "ping" {
        *channel.seen.lock().unwrap() = Instant::now();
        StatusCode::NO_CONTENT
    } else if channel.recorder.accepts(&channel.id, &ticket) {
        // Limit peak resident data even if all nine encoders rotate together.
        match timeout(Duration::from_secs(12), async {
            let slot = UPLOADS.acquire().await.unwrap();
            to_bytes(body, 24 * 1024 * 1024)
                .await
                .map(|bytes| (slot, bytes))
        })
        .await
        {
            Ok(Ok((permit, bytes))) => {
                // Once accepted, complete or roll back the reservation even if
                // the frame disappears before the HTTP response is delivered.
                let write = tokio::spawn(async move {
                    let _permit = permit;
                    channel
                        .recorder
                        .movie(&channel.id, &ticket, bytes, time.start.unwrap_or_default())
                        .await
                });
                if matches!(write.await, Ok(Ok(()))) {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                }
            }
            _ => StatusCode::PAYLOAD_TOO_LARGE,
        }
    } else {
        StatusCode::GONE
    };
    (status, [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "null")]).into_response()
}

impl Server {
    pub(super) async fn serve(self, id: String, recorder: Recorder) {
        let channel = Arc::new(Channel {
            host: self.host,
            id,
            page: Mutex::new(Some(self.page)),
            recorder,
            seen: Mutex::new(Instant::now()),
        });
        let router = Router::new()
            .route(&self.path, get(frame))
            .route(&format!("{}/{{ticket}}", self.path), post(receive))
            .with_state(channel.clone());
        let expire = async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                if channel.seen.lock().unwrap().elapsed() >= Duration::from_secs(60) {
                    return;
                }
            }
        };
        tokio::select! {
            _=expire=>{},
            _=axum::serve(self.listener,router)=>{},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_is_one_time_loopback_only_and_upload_needs_active_batch() {
        let server = bind(
            super::super::web::play_info(
                r#"{"errorCode":0,"relayStream":"stream","playKey":"</script><script>bad()"}"#,
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let url = server.url.clone();
        assert!(url.starts_with("http://127.0.0.1:"));
        let job = tokio::spawn(server.serve("qh-1".into(), Recorder::default()));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let wrong = client
            .get(&url)
            .header(header::HOST, "bogus.invalid")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 403);
        let page = client.get(&url).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert_eq!(page.headers()[header::CACHE_CONTROL], "no-store");
        let policy = page.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(policy.contains("default-src 'none'"));
        assert!(policy.contains("connect-src blob: data: http://127.0.0.1:"));
        assert!(policy.contains("worker-src blob:;"));
        assert!(!policy.contains("'unsafe-eval'"));
        let html = page.text().await.unwrap();
        assert!(!html.contains("</script><script>bad()"));
        assert!(html.contains("stream.flv"));
        assert_eq!(client.get(&url).send().await.unwrap().status(), 410);
        let post = |action: &str, origin: &str| {
            client
                .post(format!("{url}/{action}"))
                .header(header::ORIGIN, origin)
                .send()
        };
        assert_eq!(
            post("ping", "https://example.org").await.unwrap().status(),
            403
        );
        assert_eq!(post("ping", "null").await.unwrap().status(), 204);
        assert_eq!(post("invalid", "null").await.unwrap().status(), 410);
        job.abort();
    }
}
