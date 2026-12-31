use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

#[test]
fn read_lengths_are_bounded_and_v1_requests_remain_valid() {
    assert_eq!(read_count(16, 4, Some(8)), Some(8));
    assert_eq!(read_count(16, 4, Some(13)), None);
    assert_eq!(read_count(16, 3, Some(0)), None);
    assert_eq!(read_count(u64::MAX, 1, Some(BLOCK as u32 + 1)), None);
    assert_eq!(read_count(16, u64::MAX, None), None);
    assert_eq!(read_count(16, 16, None), None);
    let legacy = r#"{"Read":{"id":"x","offset":7}}"#;
    let query: Query = serde_json::from_str(legacy).unwrap();
    assert_eq!(serde_json::to_string(&query).unwrap(), legacy);
    assert_eq!(read_count(16, 7, None), Some(9));
    assert_eq!(read_count(u64::MAX, 7, None), Some(BLOCK));
}

#[test]
fn temporary_documents_negotiate_short_reads_without_a_cache_key() {
    let info: Info = serde_json::from_str(
        r#"{"id":"file","name":"x.mp4","bytes":1024,"folder":false,"video":true,"thumbnail":false,"serial":true,"exact":true}"#,
    ).unwrap();
    assert!(info.version.is_none() && info.serial);
    let request = serde_json::to_value(info.request(12, 2)).unwrap();
    assert_eq!(request["Read"]["length"], 2);
    assert!(request["Read"].get("version").is_none());
}

// Exercise the real HTTP client and AEAD with an offset-only peer that
// rejects unknown fields and initially has no free transfer slots.
#[tokio::test]
async fn legacy_video_uses_offset_only_and_busy_retries_are_bounded() {
    use axum::{Router, routing::post};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    enum Legacy {
        Info(String),
        Read { id: String, offset: u64 },
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let requests = reads.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let link = format!("http://{}/token", listener.local_addr().unwrap());
    let viewer = Arc::new(Sharing::new(
        "viewer".into(),
        "http://127.0.0.1:1/local".into(),
    ));
    viewer
        .remember(
            Connection {
                name: "host".into(),
                link: link.clone(),
            },
            random_token(),
            [4; 32],
            false,
            None,
        )
        .await
        .unwrap();
    let app = Router::new().route(
        "/token/library",
        post(move |body: Bytes| {
            let calls = requests.fetch_add(1, SeqCst);
            async move {
                if calls == 1 || calls >= 3 {
                    return (StatusCode::TOO_MANY_REQUESTS, Vec::new());
                }
                let plain = open(key(&[4; 32], "token", false), &[], body.to_vec()).unwrap();
                let data = match serde_json::from_slice::<Legacy>(&plain).unwrap() {
                    Legacy::Info(id) => serde_json::to_vec(&Item {
                        id,
                        name: "test.mp4".into(),
                        bytes: 2 * BLOCK as u64,
                        folder: false,
                        video: true,
                        thumbnail: false,
                    })
                    .unwrap(),
                    Legacy::Read { id, offset } => {
                        assert!(valid_id(&id));
                        assert_eq!(offset, 3);
                        vec![42; BLOCK]
                    }
                };
                (
                    StatusCode::OK,
                    seal(key(&[4; 32], "token", true), &body, data).unwrap(),
                )
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let id = random_token();
    let video = viewer.library_video(&link, &id).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let res = client
        .get(&video.url)
        .header("range", "bytes=3-4")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 206);
    assert_eq!(&res.bytes().await.unwrap()[..], &[42, 42]);
    assert_eq!(reads.load(SeqCst), 3);
    assert!(!viewer.prefetch_allowed(&link).await);
    assert_eq!(viewer.library_preview(&link, &id).await.unwrap_err(), BUSY);
    assert_eq!(reads.load(SeqCst), 6);
    server.abort();
}
