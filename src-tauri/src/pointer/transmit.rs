// A separate runtime must own both the sender and its HTTP connections.
// Reusing an existing socket would leave its driver on the application pool.
use super::{PointerSender, capture::Output};
use autobackup_lan::sharing::pointer_stream as wire;
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};

type Outcome = Result<Option<[f64; 2]>, String>;

pub(super) fn start(
    output: Arc<Output>,
    sender: PointerSender,
    challenge: String,
    mut connection: watch::Receiver<()>,
) -> Result<oneshot::Receiver<Outcome>, String> {
    let (mut done, wait) = oneshot::channel();
    std::thread::Builder::new()
        .name("mouse-send".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            super::mac_hid::interactive(&output.timing);
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "无法启动跨屏网络服务。".to_owned())
                .and_then(|runtime| {
                    runtime.block_on(transmit(
                        &output,
                        sender,
                        challenge,
                        &mut done,
                        &mut connection,
                    ))
                });
            // No waiting for AppKit or the caller to resume on disconnect.
            output.stop(Ok(()));
            let _ = done.send(result);
        })
        .map_err(|_| "无法启动跨屏发送线程。")?;
    Ok(wait)
}

async fn transmit(
    output: &Output,
    sender: PointerSender,
    mut challenge: String,
    done: &mut oneshot::Sender<Outcome>,
    connection: &mut watch::Receiver<()>,
) -> Outcome {
    if let Some(ticket) = challenge.strip_prefix("stream:") {
        return pipelined(output, &sender, ticket, done, connection).await;
    }
    let feed = &output.feed;
    loop {
        // Recheck revocation on every packet even if the queue never empties.
        let next = tokio::select! {
            biased;
            _ = done.closed() => return Ok(None),
            _ = connection.changed() => return Err("设备已断开。".into()),
            next = feed.next_timed(&output.timing) => next?,
        };
        let Some((packet, target, queued_at)) = next else {
            return Ok(None);
        };
        // Exactly one challenge in flight. Never retry, reorder or skip an action.
        let start = Instant::now();
        let response = tokio::select! {
            biased;
            _ = done.closed() => return Ok(None),
            _ = connection.changed() => return Err("设备已断开。".into()),
            result = sender.send(challenge, Some(packet)) => result,
        };
        output.timing.reply(start.elapsed());
        let (reply, swipe) = response?;
        challenge = reply.ok_or("跨屏授权已失效。")?;
        if let Some(action) = swipe {
            feed.confirm(action, queued_at);
        }
        if target.is_some() {
            return Ok(target);
        }
    }
}

const WINDOW: usize = 8;
const DEADLINE: Duration = Duration::from_millis(450);
const TIMEOUT: &str = "跨屏连接超时，请检查两台设备的网络。";
const CLOSED: &str = "跨屏连接已中断。";

struct Outstanding {
    seq: u64,
    sent: Instant,
    swipe: Option<(super::gesture::Swipe, Instant)>,
}

async fn upgrade(
    sender: &PointerSender,
    ticket: &str,
) -> Result<(reqwest::Upgraded, String), String> {
    use reqwest::header::{CONNECTION, UPGRADE};
    let response = sender
        .client
        .post(&sender.url)
        .header(CONNECTION, "Upgrade")
        .header(UPGRADE, wire::PROTOCOL)
        .header(wire::CHALLENGE, ticket)
        .send()
        .await
        .map_err(|_| CLOSED)?;
    if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS
        || !response
            .headers()
            .get(UPGRADE)
            .is_some_and(|v| v == wire::PROTOCOL)
    {
        return Err("跨屏授权已失效。".into());
    }
    let id = response
        .headers()
        .get(wire::CHALLENGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| uuid::Uuid::parse_str(v).ok())
        .ok_or(CLOSED)?
        .to_string();
    Ok((response.upgrade().await.map_err(|_| CLOSED)?, id))
}

// Only the peer's positive capability reply selects this path. A failed
// upgrade or write ends the crossing without replaying any input over HTTP.
async fn pipelined(
    output: &Output,
    sender: &PointerSender,
    ticket: &str,
    done: &mut oneshot::Sender<Outcome>,
    connection: &mut watch::Receiver<()>,
) -> Outcome {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut socket, id) = tokio::select! {
        biased;
        _ = done.closed() => return Ok(None),
        _ = connection.changed() => return Err("设备已断开。".into()),
        reply = tokio::time::timeout(DEADLINE, upgrade(sender, ticket)) => reply.map_err(|_| TIMEOUT)??,
    };
    output.timing.streaming();
    let mut seq = 0u64;
    let mut pending = VecDeque::<Outstanding>::with_capacity(WINDOW);
    let mut ack = [0u8; 8];
    let mut filled = 0;
    let mut returning = None;
    loop {
        let deadline = pending.front().map(|p| p.sent + DEADLINE);
        tokio::select! {
            biased;
            _ = done.closed() => return Ok(None),
            _ = connection.changed() => return Err("设备已断开。".into()),
            _ = async { tokio::time::sleep_until(deadline.unwrap().into()).await }, if deadline.is_some() => return Err(TIMEOUT.into()),
            // read() is cancellation safe. Retain partial ACKs across writes.
            n = socket.read(&mut ack[filled..]) => {
                let n = n.map_err(|_| CLOSED)?;
                if n == 0 || pending.is_empty() {
                    return Err(CLOSED.into());
                }
                filled += n;
                if filled < ack.len() {
                    continue;
                }
                filled = 0;
                let sent = pending.pop_front().ok_or(CLOSED)?;
                if u64::from_be_bytes(ack) != sent.seq {
                    return Err("跨屏确认顺序无效。".into());
                }
                output.timing.reply(sent.sent.elapsed());
                if let Some((action, at)) = sent.swipe {
                    output.feed.confirm(action, at);
                }
                if pending.is_empty() && returning.is_some() {
                    return Ok(returning);
                }
            }
            next = output.feed.next_timed(&output.timing), if pending.len() < WINDOW && returning.is_none() => {
                let Some((packet, target, queued)) = next? else { return Ok(None) };
                let sent = Instant::now();
                let nonce = wire::challenge(&id, sender.endpoint == "keyboard", seq);
                let (body, action) = sender.encode(&nonce, packet)?;
                if body.len() > wire::LIMIT {
                    return Err("鼠标数据无效。".into());
                }
                // Prefix and ciphertext leave in one write. No per-frame HTTP
                // request, reconnect or concurrent writes to the socket.
                let mut frame = Vec::with_capacity(body.len() + 2);
                frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
                frame.extend_from_slice(&body);
                let expires = deadline.unwrap_or(sent + DEADLINE);
                tokio::select! {
                    biased;
                    _ = done.closed() => return Ok(None),
                    _ = connection.changed() => return Err("设备已断开。".into()),
                    result = tokio::time::timeout_at(expires.into(), socket.write_all(&frame)) => {
                        result.map_err(|_| TIMEOUT)?.map_err(|_| CLOSED)?;
                    }
                }
                pending.push_back(Outstanding { seq, sent, swipe: action.map(|a| (a, queued)) });
                seq = seq.checked_add(1).ok_or(CLOSED)?;
                returning = target;
            }
        }
    }
}

#[cfg(test)]
mod loopback;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pointer::{Packet, open, pointer_cipher, stream::Stream};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    pub(super) fn crossing() -> (Arc<Output>, PointerSender, TcpListener) {
        let route = serde_json::from_str(r#"{"display":[0,0,1920,1080,2],"vertical":false,"forward":true,"x":512,"y":30368,"keyboard":true}"#).unwrap();
        let output = Arc::new(Output::new(Stream::new(route).unwrap(), 2., Instant::now()));
        assert!(output.enable_native());
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let sender = PointerSender {
            sharing: Default::default(),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            endpoint: "keyboard",
            url: format!("http://{}/keyboard", server.local_addr().unwrap()),
            key: pointer_cipher(&[4; 32]),
        };
        (output, sender, server)
    }

    fn receive(input: &mut BufReader<TcpStream>, challenge: &mut String) -> Packet {
        let mut lines = input.by_ref().lines().map(Result::unwrap);
        assert_eq!(lines.next().unwrap(), "POST /keyboard HTTP/1.1");
        let size: usize = lines
            .take_while(|s| !s.is_empty())
            .filter_map(|s| {
                s.to_lowercase()
                    .strip_prefix("content-length: ")?
                    .parse()
                    .ok()
            })
            .last()
            .unwrap();
        let mut data = vec![0; size];
        input.read_exact(&mut data).unwrap();
        let json = open(&pointer_cipher(&[4; 32]), &mut data).unwrap();
        let (received, packet): (String, Packet) = serde_json::from_str(&json).unwrap();
        assert_eq!(received, *challenge);
        *challenge = uuid::Uuid::new_v4().to_string();
        write!(
            input.get_mut(),
            "HTTP/1.1 200 OK\r\nContent-Length: 36\r\n\r\n{challenge}"
        )
        .unwrap();
        packet
    }

    #[tokio::test(flavor = "current_thread")]
    async fn moves_and_returns_on_one_socket_while_the_app_executor_is_blocked() {
        let (output, sender, server) = crossing();
        let (_link, connection) = watch::channel(());
        let mut challenge = uuid::Uuid::new_v4().to_string();
        let result = start(output.clone(), sender, challenge.clone(), connection).unwrap();
        // Block the only application runtime thread for the entire exchange.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(server.accept().unwrap().0).unwrap());
        assert!(output.movement([12., 0.]));
        let stream = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut input = BufReader::new(stream);
        let first = receive(&mut input, &mut challenge);
        assert!(first.x > 512);
        assert!(output.button(1, true));
        assert_eq!(receive(&mut input, &mut challenge).buttons, 1);
        assert!(output.button(1, false));
        assert_eq!(receive(&mut input, &mut challenge).buttons, 0);
        assert!(output.movement([-120., 0.]));
        assert_eq!(receive(&mut input, &mut challenge).x, 0);
        assert!(result.await.unwrap().unwrap().is_some());
        assert_eq!(output.timing.finish().unwrap().requests, 4);
    }

    #[tokio::test]
    async fn an_already_disconnected_session_never_dequeues_pending_input() {
        let (output, sender, _server) = crossing();
        assert!(output.button(1, true));
        let (link, connection) = watch::channel(());
        drop(link);
        let result = start(output.clone(), sender, String::new(), connection).unwrap();
        assert_eq!(result.await.unwrap(), Err("设备已断开。".into()));
        assert_eq!(output.timing.finish().unwrap().dequeued, 0);
        assert_eq!(output.mode(), None);
    }

    #[tokio::test]
    async fn dropping_the_owner_or_disconnect_stops_capture_without_another_event() {
        for disconnect in [true, false] {
            let (output, sender, _server) = crossing();
            let (link, connection) = watch::channel(());
            let result = start(output.clone(), sender, String::new(), connection).unwrap();
            tokio::time::timeout(Duration::from_secs(1), async {
                if disconnect {
                    drop(link);
                    assert_eq!(result.await.unwrap(), Err("设备已断开。".into()));
                } else {
                    drop(result);
                    link.closed().await;
                }
                while output.mode().is_some() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
    }
}
