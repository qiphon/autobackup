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

// One allocation per buffer per session. Serialize and authenticate directly
// behind the length prefix instead of allocating and copying each ciphertext.
struct Encoder {
    challenge: String,
    frame: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        Self {
            challenge: String::with_capacity(80),
            frame: Vec::with_capacity(wire::LIMIT + 2),
        }
    }

    fn encode(
        &mut self,
        sender: &PointerSender,
        id: &str,
        seq: u64,
        mut packet: super::Packet,
    ) -> Result<Option<super::gesture::Swipe>, String> {
        wire::challenge_into(&mut self.challenge, id, sender.endpoint == "keyboard", seq);
        let action = sender.prepare(&mut packet);
        self.frame.clear();
        self.frame.extend_from_slice(&[0, 0]);
        serde_json::to_writer(&mut self.frame, &(&self.challenge, packet))
            .map_err(|_| "鼠标数据无效。")?;
        crate::cast::seal_framed(&sender.key, &mut self.frame)?;
        let size = self.frame.len() - 2;
        if size > wire::LIMIT {
            return Err("鼠标数据无效。".into());
        }
        self.frame[..2].copy_from_slice(&(size as u16).to_be_bytes());
        Ok(action)
    }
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
    let mut encoder = Encoder::new();
    let mut ack = [0u8; WINDOW * 8];
    let mut filled = 0;
    let mut returning = None;
    // Deadlines only move forward. Keep the original timer armed across ACKs
    // and sends, and advance it only when it fires. Revocation still wins.
    let watchdog = tokio::time::sleep(DEADLINE);
    tokio::pin!(watchdog);
    loop {
        let deadline = pending.front().map(|p| p.sent + DEADLINE);
        tokio::select! {
            biased;
            _ = done.closed() => return Ok(None),
            _ = connection.changed() => return Err("设备已断开。".into()),
            _ = &mut watchdog, if deadline.is_some() => {
                let at = deadline.expect("only armed for unacknowledged packets");
                if Instant::now() >= at {
                    return Err(TIMEOUT.into());
                }
                watchdog.as_mut().reset(at.into());
            }
            // read() is cancellation safe. Retain partial ACKs across writes.
            n = socket.read(&mut ack[filled..]) => {
                let n = n.map_err(|_| CLOSED)?;
                if n == 0 || filled + n > pending.len() * 8 {
                    return Err(CLOSED.into());
                }
                // A delayed task can wake up to several ACKs. Drain a bounded
                // window in one read, validating every sequence individually.
                filled += n;
                let consumed = filled / 8 * 8;
                for bytes in ack[..consumed].chunks_exact(8) {
                    let sent = pending.pop_front().ok_or(CLOSED)?;
                    if bytes != sent.seq.to_be_bytes() {
                        return Err("跨屏确认顺序无效。".into());
                    }
                    output.timing.reply(sent.sent.elapsed());
                    if let Some((action, at)) = sent.swipe {
                        output.feed.confirm(action, at);
                    }
                }
                ack.copy_within(consumed..filled, 0);
                filled -= consumed;
                if pending.is_empty() && returning.is_some() {
                    return Ok(returning);
                }
            }
            next = output.feed.next_timed(&output.timing), if pending.len() < WINDOW && returning.is_none() => {
                let Some((packet, target, queued)) = next? else { return Ok(None) };
                let sent = Instant::now();
                let action = encoder.encode(sender, &id, seq, packet)?;
                let expires = deadline.unwrap_or(sent + DEADLINE);
                tokio::select! {
                    biased;
                    _ = done.closed() => return Ok(None),
                    _ = connection.changed() => return Err("设备已断开。".into()),
                    result = tokio::time::timeout_at(expires.into(), socket.write_all(&encoder.frame)) => {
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

    #[test]
    fn stream_encoder_reuses_buffers_and_keeps_each_packet_authenticated() {
        let (_, sender, _server) = crossing();
        let id = uuid::Uuid::new_v4().to_string();
        let mut encoder = Encoder::new();
        let storage = (encoder.challenge.as_ptr(), encoder.frame.as_ptr());
        let key = pointer_cipher(&[4; 32]);
        for seq in [0, 8, 10, u64::MAX] {
            let packet: Packet =
                serde_json::from_str(r#"{"x":2050,"y":60000,"buttons":1,"wheel":0}"#).unwrap();
            encoder.encode(&sender, &id, seq, packet).unwrap();
            assert_eq!(
                storage,
                (encoder.challenge.as_ptr(), encoder.frame.as_ptr())
            );
            let size = u16::from_be_bytes(encoder.frame[..2].try_into().unwrap()) as usize;
            assert_eq!(size, encoder.frame.len() - 2);
            let mut changed = encoder.frame[2..].to_vec();
            changed[0] ^= 1;
            assert!(open(&key, &mut changed).is_err());
            let data = crate::cast::open_packet(&key, &mut encoder.frame[2..]).unwrap();
            let (challenge, packet): (&str, Packet) = serde_json::from_slice(data).unwrap();
            assert_eq!(challenge, wire::challenge(&id, true, seq));
            assert_eq!((packet.x, packet.y, packet.buttons), (2050, 60000, 1));
        }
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
