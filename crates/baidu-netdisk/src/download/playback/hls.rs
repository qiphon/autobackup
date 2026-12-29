//! Baidu PCS returns a signed HLS playlist for accounts and videos that
//! support streaming. Expose only numbered, per-preview TS segments locally.
use super::{Video, permitted, response_builder};
use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, Method, Response, StatusCode, header},
    routing::get,
};
use futures_util::stream;
use std::{io, sync::Arc, time::Duration};
use url::Url;

#[derive(Clone, Copy, serde::Deserialize)]
pub enum Quality {
    #[serde(rename = "480")]
    Smooth,
    #[serde(rename = "720")]
    High,
}

fn playlist_url(token: &str, path: &str, quality: Quality) -> Url {
    let mut url = Url::parse("https://pcs.baidu.com/rest/2.0/pcs/file").unwrap();
    url.query_pairs_mut()
        .append_pair("method", "streaming")
        .append_pair("access_token", token)
        .append_pair("path", path)
        .append_pair(
            "type",
            match quality {
                Quality::Smooth => "M3U8_AUTO_480",
                Quality::High => "M3U8_AUTO_720",
            },
        );
    url
}

fn trusted_link(base: &Url, location: &str) -> Option<Url> {
    let mut url = base.join(location).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    permitted(&url).then_some(url)
}

// Never pass through arbitrary playlist tags (URI, key, nested manifest,
// titles etc.). Only simple on-demand MPEG-TS playlists are supported.
fn playlist(base: &Url, text: &str) -> Option<(String, Vec<Url>)> {
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim);
    if lines.next()? != "#EXTM3U" {
        return None;
    }
    let mut duration = None;
    let mut longest = 0.0_f64;
    let mut index = String::new();
    let mut segments = Vec::new();
    for line in lines {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let secs = info.split(',').next()?.parse::<f64>().ok()?;
            if !(secs > 0.0 && secs <= 600.0) || duration.replace(secs).is_some() {
                return None;
            }
        } else if line == "#EXT-X-DISCONTINUITY" {
            index.push_str("#EXT-X-DISCONTINUITY\n");
        } else if line.starts_with("#EXT-X-KEY:")
            || line.starts_with("#EXT-X-MAP:")
            || line.starts_with("#EXT-X-BYTERANGE:")
            || line.starts_with("#EXT-X-STREAM-INF:")
        {
            return None;
        } else if !line.is_empty() && !line.starts_with('#') {
            let secs = duration.take()?;
            longest = longest.max(secs);
            let id = segments.len();
            segments.push(trusted_link(base, line)?);
            index.push_str(&format!("#EXTINF:{secs},\n{id}.ts\n"));
        }
    }
    if segments.is_empty() || duration.is_some() {
        return None;
    }
    Some((
        format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-PLAYLIST-TYPE:VOD\n{index}#EXT-X-ENDLIST\n",
            longest.ceil()
        ),
        segments,
    ))
}

async fn fetch(video: &Video, mut url: Url) -> Option<reqwest::Response> {
    for _ in 0..5 {
        let resp = video
            .client
            .get(url.clone())
            .header(header::USER_AGENT, "pan.baidu.com")
            .header(header::REFERER, "https://pan.baidu.com/")
            .timeout(Duration::from_secs(45))
            .send()
            .await
            .ok()?;
        if resp.status().is_redirection() {
            url = trusted_link(&url, resp.headers().get(header::LOCATION)?.to_str().ok()?)?;
        } else {
            return (resp.status() == StatusCode::OK).then_some(resp);
        }
    }
    None
}

struct Playlist {
    video: Video,
    index: String,
    segments: Vec<Url>,
}

pub(super) async fn router(
    video: Video,
    ticket: &str,
    token: &str,
    path: &str,
    quality: Quality,
) -> Option<Router> {
    let mut response = fetch(&video, playlist_url(token, path, quality)).await?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > 4 * 1024 * 1024 {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    let (index, segments) = playlist(response.url(), std::str::from_utf8(&data).ok()?)?;
    Some(
        Router::new()
            .route(&format!("/{ticket}/{{part}}"), get(serve))
            .with_state(Arc::new(Playlist {
                video,
                index,
                segments,
            })),
    )
}

async fn serve(
    State(state): State<Arc<Playlist>>,
    Path(part): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response<Body>, StatusCode> {
    let mut builder = response_builder(&state.video, &headers)?;
    if part == "index.m3u8" {
        return Ok(builder
            .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
            .header(header::CONTENT_LENGTH, state.index.len())
            .body(if method == Method::HEAD {
                Body::empty()
            } else {
                Body::from(state.index.clone())
            })
            .unwrap());
    }
    let url = part
        .strip_suffix(".ts")
        .and_then(|n| n.parse::<usize>().ok())
        .and_then(|i| state.segments.get(i))
        .ok_or(StatusCode::NOT_FOUND)?;
    builder = builder.header(header::CONTENT_TYPE, "video/mp2t");
    if method == Method::HEAD {
        return Ok(builder.body(Body::empty()).unwrap());
    }
    let mut closed = state.video.closed.clone();
    let response = tokio::select! {
        _ = closed.changed() => return Err(StatusCode::NOT_FOUND),
        result = fetch(&state.video, url.clone()) => result.ok_or(StatusCode::BAD_GATEWAY)?,
    };
    if let Some(len) = response.content_length() {
        builder = builder.header(header::CONTENT_LENGTH, len);
    }
    let body = stream::try_unfold(
        (response, closed),
        |(mut response, mut closed)| async move {
            tokio::select! {
                _ = closed.changed() => Ok(None),
                chunk = response.chunk() => chunk.map(|v| v.map(|b| (b, (response,closed))))
                    .map_err(|_|io::Error::other("segment interrupted")),
            }
        },
    );
    Ok(builder.body(Body::from_stream(body)).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_renditions_encode_path_and_do_not_reveal_signed_urls() {
        let base = playlist_url("secret", "/旅行/a+b #1.mp4", Quality::Smooth);
        assert_eq!(
            base.query_pairs().find(|p| p.0 == "path").unwrap().1,
            "/旅行/a+b #1.mp4"
        );
        assert!(base.as_str().contains("M3U8_AUTO_480"));
        assert!(
            playlist_url("secret", "/a", Quality::High)
                .as_str()
                .contains("M3U8_AUTO_720")
        );
        let (public,segments) = playlist(&base, "#EXTM3U\r\n#EXTINF:6.5,sensitive\r\nhttp://d.pcs.baidu.com/ts?token=secret\r\n#EXTINF:1,\nsecond.ts\n#EXT-X-ENDLIST").unwrap();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].scheme(), "https");
        assert!(public.contains("TARGETDURATION:7"));
        assert!(public.contains("0.ts\n#EXTINF:1,\n1.ts"));
        assert!(
            !public.contains("secret")
                && !public.contains("sensitive")
                && !public.contains("baidu")
        );
    }

    #[tokio::test]
    async fn local_session_serves_only_its_indexed_segments_and_stops_on_close() {
        let mut cdn = mockito::Server::new_async().await;
        let segment = cdn
            .mock("GET", "/signed.ts")
            .with_body("fixture")
            .expect(1)
            .create_async()
            .await;
        let url = Url::parse(&format!("{}/signed.ts", cdn.url())).unwrap();
        let (lifetime, closed) = tokio::sync::watch::channel(());
        let video = Video {
            cache: Default::default(),
            authority: "127.0.0.1:41234".into(),
            link: url.clone(),
            size: 7,
            mime: "video/mp2t",
            client: reqwest::Client::new(),
            closed,
        };
        let state = Arc::new(Playlist {
            video,
            index: "#EXTM3U\n0.ts".into(),
            segments: vec![url],
        });
        let request = |part: &str, host: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().unwrap());
            headers.insert(header::ORIGIN, "http://tauri.localhost".parse().unwrap());
            serve(
                State(state.clone()),
                Path(part.into()),
                Method::GET,
                headers,
            )
        };
        let host = "127.0.0.1:41234";
        assert_eq!(
            request("0.ts", "untrusted.invalid").await.unwrap_err(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            request("1.ts", host).await.unwrap_err(),
            StatusCode::NOT_FOUND
        );
        let index = request("index.m3u8", host).await.unwrap();
        assert_eq!(
            index.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "http://tauri.localhost"
        );
        assert_eq!(
            index.headers()[header::CONTENT_TYPE],
            "application/vnd.apple.mpegurl"
        );
        let video = request("0.ts", host).await.unwrap();
        assert_eq!(
            axum::body::to_bytes(video.into_body(), 16).await.unwrap(),
            "fixture"
        );
        drop(lifetime);
        assert_eq!(
            request("0.ts", host).await.unwrap_err(),
            StatusCode::NOT_FOUND
        );
        segment.assert_async().await;
    }

    #[test]
    fn invalid_or_unsupported_manifests_cannot_inject_external_requests() {
        let base = playlist_url("secret", "/a", Quality::Smooth);
        for text in [
            "{\"errno\":31341}",
            "#EXTM3U\n#EXTINF:3,\nhttps://baidu.com.bad.test/x",
            "#EXTM3U\n#EXTINF:2,\n//127.0.0.1/x",
            "#EXTM3U\n#EXT-X-KEY:URI=\"evil\"\n#EXTINF:2,\nx.ts",
            "#EXTM3U\n#EXTINF:NaN,\na.ts",
        ] {
            assert!(playlist(&base, text).is_none());
        }
    }
}
