// A separate runtime must own both the sender and its HTTP connections.
// Reusing an existing socket would leave its driver on the application pool.
use super::{PointerSender, capture::Output};
use std::{sync::Arc, time::Instant};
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
    let feed = &output.feed;
    loop {
        // Recheck revocation on every packet even if the queue never empties.
        let next = tokio::select! {
            biased;
            _ = done.closed() => return Ok(None),
            _ = connection.changed() => return Err("设备已断开。".into()),
            next = feed.next_timed(&output.timing) => next?,
        };
        let Some((packet, target)) = next else {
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
            feed.confirm(action);
        }
        if target.is_some() {
            return Ok(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pointer::{Packet, open, pointer_cipher, stream::Stream};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    fn crossing() -> (Arc<Output>, PointerSender, TcpListener) {
        let route = serde_json::from_str(r#"{"display":[0,0,1920,1080,2],"vertical":false,"forward":true,"x":512,"y":30368,"keyboard":true}"#).unwrap();
        let output = Arc::new(Output::new(Stream::new(route).unwrap(), 2., Instant::now()));
        assert!(output.enable_native());
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let sender = PointerSender {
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
