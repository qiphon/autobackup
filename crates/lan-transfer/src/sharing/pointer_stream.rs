//! Upgrade only after successful ordinary cross-screen entry. An older peer
//! never sees a new packet type. Each crossing has one reader, a fresh UUID
//! and a strictly ordered counter authenticated inside the existing ciphertext.
use super::{Channel, HttpError, Receiver, admit};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, FromRequest, Path, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use hyper_util::rt::TokioIo;
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const PROTOCOL: &str = "autobackup-pointer-v1";
pub const SUPPORT: &str = "x-autobackup-pointer";
pub const CHALLENGE: &str = "x-autobackup-challenge";
pub const LIMIT: usize = 512;

pub fn challenge(id: &str, keyboard: bool, seq: u64) -> String {
    let mut out = String::with_capacity(id.len() + 31);
    challenge_into(&mut out, id, keyboard, seq);
    out
}

pub fn challenge_into(out: &mut String, id: &str, keyboard: bool, seq: u64) {
    use std::fmt::Write;
    out.clear();
    write!(out, "stream/{id}/{}/{seq}", u8::from(keyboard)).expect("writing to a String");
}

pub(crate) async fn pointer(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    request: Request,
) -> Result<Response, HttpError> {
    handle(receiver, source, token, request, Channel::Mouse).await
}

pub(crate) async fn keyboard(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    request: Request,
) -> Result<Response, HttpError> {
    handle(receiver, source, token, request, Channel::Keyboard).await
}

async fn handle(
    receiver: Receiver,
    source: SocketAddr,
    token: String,
    mut request: Request,
    channel: Channel,
) -> Result<Response, HttpError> {
    let upgrade = request
        .headers()
        .get(header::UPGRADE)
        .is_some_and(|v| v == PROTOCOL);
    if !upgrade {
        // Preserve the route's original 512-byte body limit and UUID reply.
        let body = match Bytes::from_request(request, &()).await {
            Ok(body) => body,
            Err(err) => return Ok(err.into_response()),
        };
        let next = admit(&receiver, source, &token, body, channel, None).await?;
        return Ok(([(SUPPORT, PROTOCOL)], next).into_response());
    }

    let denied = (StatusCode::FORBIDDEN, "跨屏授权已失效");
    if request.headers().get(header::TRANSFER_ENCODING).is_some()
        || request
            .headers()
            .get(header::CONTENT_LENGTH)
            .is_some_and(|v| v != "0")
    {
        return Err(denied);
    }
    let current = admit(&receiver, source, &token, Bytes::new(), channel, None).await?;
    if !request
        .headers()
        .get(CHALLENGE)
        .is_some_and(|v| v == &current)
    {
        return Err(denied);
    }
    let upgraded = hyper::upgrade::on(&mut request);
    let sharing = receiver.sharing.as_ref().ok_or(denied)?;
    let link = sharing.granted_link(&token).await?;
    let (_, mut disconnected) = sharing.watch_connection(&link).await.ok_or(denied)?;
    let id = uuid::Uuid::new_v4().to_string();
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let tx = {
        let mut slot = sharing.pointer.lock().await;
        let session = slot
            .as_mut()
            .filter(|s| s.link == link && s.challenge == current && !s.tx.is_closed())
            .ok_or(denied)?;
        session.stream = Some(cancel);
        session.challenge = id.clone();
        session.tx.clone()
    };
    let response = (
        StatusCode::SWITCHING_PROTOCOLS,
        [
            (header::CONNECTION.as_str(), "Upgrade"),
            (header::UPGRADE.as_str(), PROTOCOL),
            (CHALLENGE, &id),
        ],
    )
        .into_response();

    tokio::spawn(async move {
        let mut stop = receiver.stop.clone();
        let read = async {
            // The sender writes the prefix and body together. Read both with
            // one syscall when available, still handling split TCP frames.
            let io = TokioIo::new(upgraded.await.ok()?);
            let mut socket = tokio::io::BufReader::with_capacity(LIMIT + 2, io);
            for seq in 0..u64::MAX {
                let size = usize::from(socket.read_u16().await.ok()?);
                if !(29..=LIMIT).contains(&size) {
                    return None;
                }
                let mut body = vec![0; size];
                socket.read_exact(&mut body).await.ok()?;
                // Exactly the same peer, permission and queue checks as HTTP.
                // Only this task can assign a sequence number for this UUID.
                admit(
                    &receiver,
                    source,
                    &token,
                    body.into(),
                    channel,
                    Some((&id, seq)),
                )
                .await
                .ok()?;
                socket.get_mut().write_u64(seq).await.ok()?;
            }
            Some(())
        };
        tokio::select! {
            biased;
            _ = stop.wait_for(|s| *s) => {},
            _ = disconnected.changed() => {},
            _ = tx.closed() => {},
            _ = cancelled => {},
            _ = read => {},
        }
    });
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sharing::tests::input_pair;
    use std::time::Duration;
    use tokio::sync::watch;

    #[test]
    fn reused_challenge_matches_wire_format_even_after_a_shorter_id() {
        let mut buf = String::new();
        challenge_into(&mut buf, "session", true, u64::MAX);
        assert_eq!(buf, "stream/session/1/18446744073709551615");
        let capacity = buf.capacity();
        challenge_into(&mut buf, "new", false, 0);
        assert_eq!(buf, "stream/new/0/0");
        assert_eq!(capacity, buf.capacity());
    }

    #[tokio::test]
    async fn upgrade_preserves_permissions_and_revocation_including_an_idle_connection() {
        let (mut receiver, source, token, link) = input_pair().await;
        let sharing = receiver.sharing.as_ref().unwrap().clone();
        let (stop, stopped) = watch::channel(false);
        receiver.stop = stopped;
        let app = crate::receiver_routes(receiver).layer(axum::Extension(ConnectInfo(source)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/{}", listener.local_addr().unwrap(), token);
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let upgrade = |endpoint: &str, id: &str| {
            client
                .post(format!("{base}/{endpoint}"))
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, PROTOCOL)
                .header(CHALLENGE, id)
                .send()
        };

        for finish in 0..4 {
            let mut inbox = sharing.allow_pointer(link.clone()).await;
            let entry = client
                .post(format!("{base}/pointer"))
                .body(vec![1; 32])
                .send()
                .await
                .unwrap();
            assert_eq!(entry.headers()[SUPPORT], PROTOCOL);
            assert_eq!(inbox.recv().await.unwrap().body, vec![1; 32]);
            let ticket = entry.text().await.unwrap();
            assert!(uuid::Uuid::parse_str(&ticket).is_ok());
            assert_eq!(
                upgrade("keyboard", &ticket).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                upgrade("pointer", "stale").await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
            let reply = upgrade("pointer", &ticket).await.unwrap();
            assert_eq!(reply.status(), StatusCode::SWITCHING_PROTOCOLS);
            let id = reply.headers()[CHALLENGE].to_str().unwrap().to_owned();
            assert_ne!(ticket, id);
            let mut socket = reply.upgrade().await.unwrap();
            assert_eq!(
                upgrade("pointer", &ticket).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
            for seq in 0..3 {
                assert!(sharing.set_pointer_swipes(&link, seq == 1).await);
                socket.write_u16(32).await.unwrap();
                socket.write_all(&[4; 32]).await.unwrap();
                assert_eq!(socket.read_u64().await.unwrap(), seq);
                let input = inbox.recv().await.unwrap();
                assert_eq!(input.challenge, challenge(&id, false, seq));
                assert!(!input.keyboard);
                assert_eq!(input.swipes, seq == 1);
            }
            assert!(sharing.interactive());
            match finish {
                0 => {
                    socket.write_u16(513).await.unwrap();
                }
                1 => {
                    drop(sharing.allow_pointer(link.clone()).await);
                }
                2 => drop(inbox),
                _ => stop.send(true).unwrap(),
            }
            let closed = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut [0]))
                .await
                .unwrap();
            assert!(matches!(closed, Ok(0) | Err(_)));
        }
        task.abort();
    }
}
