//! Real sender runtime + TCP, with an ordered, independently delayed reply
//! path. Exercise the exact same feed and encrypted packet on both paths.
use super::*;
use crate::pointer::{Packet, open, pointer_cipher};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    thread,
};
use uuid::Uuid;

fn accept(server: std::net::TcpListener) -> BufReader<TcpStream> {
    let socket = server.accept().unwrap().0;
    socket.set_nodelay(true).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    BufReader::new(socket)
}

fn headers(input: &mut BufReader<TcpStream>) -> Vec<String> {
    let mut lines = input.by_ref().lines().map(Result::unwrap);
    assert_eq!(lines.next().unwrap(), "POST /keyboard HTTP/1.1");
    lines
        .take_while(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect()
}

fn switch(input: &mut BufReader<TcpStream>, ticket: &str) -> String {
    let fields = headers(input);
    assert!(fields.contains(&format!("upgrade: {}", wire::PROTOCOL)));
    assert!(fields.contains(&format!("{}: {ticket}", wire::CHALLENGE)));
    let id = Uuid::new_v4().to_string();
    write!(input.get_mut(), "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: {}\r\n{}: {id}\r\n\r\n", wire::PROTOCOL, wire::CHALLENGE).unwrap();
    id
}

fn packet(input: &mut BufReader<TcpStream>, expected: &str, upgraded: bool) -> Packet {
    let size = if upgraded {
        let mut length = [0; 2];
        input.read_exact(&mut length).unwrap();
        usize::from(u16::from_be_bytes(length))
    } else {
        headers(input)
            .iter()
            .find_map(|s| s.strip_prefix("content-length: ")?.parse().ok())
            .unwrap()
    };
    assert!(size <= wire::LIMIT);
    let mut body = vec![0; size];
    input.read_exact(&mut body).unwrap();
    let json = open(&pointer_cipher(&[4; 32]), &mut body).unwrap();
    let (challenge, p): (String, Packet) = serde_json::from_str(&json).unwrap();
    assert_eq!(challenge, expected);
    p
}

#[tokio::test]
async fn a_full_window_preserves_clicks_and_holds_return_until_the_final_ack() {
    let (output, sender, server) = tests::crossing();
    let (_link, connection) = watch::channel(());
    let mut result = start(output.clone(), sender, "stream:ticket".into(), connection).unwrap();
    let mut input = accept(server);
    let id = switch(&mut input, "ticket");
    for n in 0..WINDOW + 1 {
        assert!(output.button(1, n % 2 == 0));
    }
    for n in 0..WINDOW {
        let p = packet(&mut input, &wire::challenge(&id, true, n as u64), true);
        assert_eq!(p.buttons, u8::from(n % 2 == 0));
    }
    assert!(output.movement([-120., 0.]));
    // The pending press is discarded on return. Its release must carry
    // an all-up mask even when earlier presses are still in flight.
    for n in 0..WINDOW as u64 {
        input.get_mut().write_all(&n.to_be_bytes()).unwrap();
    }
    let last = packet(&mut input, &wire::challenge(&id, true, WINDOW as u64), true);
    assert_eq!((last.buttons, last.x), (0, 0));
    assert!(result.try_recv().is_err());
    input
        .get_mut()
        .write_all(&(WINDOW as u64).to_be_bytes())
        .unwrap();
    assert!(result.await.unwrap().unwrap().is_some());
}

#[tokio::test]
async fn a_bad_ack_or_disconnect_never_retries_a_click() {
    for disconnect in [false, true] {
        let (output, sender, server) = tests::crossing();
        let (link, connection) = watch::channel(());
        let result = start(output.clone(), sender, "stream:ticket".into(), connection).unwrap();
        let mut input = accept(server);
        let id = switch(&mut input, "ticket");
        assert!(output.button(1, true));
        assert_eq!(
            packet(&mut input, &wire::challenge(&id, true, 0), true).buttons,
            1
        );
        if disconnect {
            drop(link);
        } else {
            input.get_mut().write_all(&1u64.to_be_bytes()).unwrap();
        }
        assert!(result.await.unwrap().is_err());
        assert_eq!(input.read(&mut [0u8]).unwrap(), 0);
        assert_eq!(output.mode(), None);
    }
}

// Run with cargo test --lib pointer::transmit::loopback::latency -- --ignored --nocapture
#[tokio::test(flavor = "current_thread")]
#[ignore = "two minutes for three interleaved A/B rounds"]
async fn latency() {
    for round in 1..=3 {
        for delay in [1, 8, 20, 40, 999] {
            for upgraded in [round % 2 == 0, round % 2 != 0] {
                let (output, sender, server) = tests::crossing();
                let (_link, connection) = watch::channel(());
                let mut nonce = Uuid::new_v4().to_string();
                let challenge = if upgraded {
                    format!("stream:{nonce}")
                } else {
                    nonce.clone()
                };
                let result = start(output.clone(), sender, challenge, connection).unwrap();
                let worker = thread::spawn(move || {
                    let mut input = accept(server);
                    let mut sink = input.get_ref().try_clone().unwrap();
                    let (tx, rx) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
                    let writer = thread::spawn(move || {
                        for (when, reply) in rx {
                            thread::sleep(when.saturating_duration_since(Instant::now()));
                            sink.write_all(&reply).unwrap();
                        }
                    });
                    if upgraded {
                        nonce = switch(&mut input, &nonce);
                    }
                    let mut arrivals = vec![];
                    for n in 0.. {
                        let expected = if upgraded {
                            wire::challenge(&nonce, true, n)
                        } else {
                            nonce.clone()
                        };
                        let p = packet(&mut input, &expected, upgraded);
                        let at = Instant::now();
                        let ms = if delay != 999 {
                            delay
                        } else if n % 10 == 9 {
                            40
                        } else {
                            2
                        };
                        let reply = if upgraded {
                            n.to_be_bytes().to_vec()
                        } else {
                            nonce = Uuid::new_v4().to_string();
                            format!("HTTP/1.1 200 OK\r\nContent-Length: 36\r\n\r\n{nonce}")
                                .into_bytes()
                        };
                        tx.send((at + Duration::from_millis(ms), reply)).unwrap();
                        if p.x == 0 {
                            break;
                        }
                        arrivals.push(at);
                    }
                    drop(tx);
                    writer.join().unwrap();
                    arrivals
                });
                let t0 = Instant::now();
                for n in 0..500 {
                    thread::sleep(
                        (t0 + Duration::from_millis(n * 8))
                            .saturating_duration_since(Instant::now()),
                    );
                    if n % 50 == 0 {
                        output.renew(Instant::now()).unwrap();
                    }
                    assert!(output.movement([2., 0.]));
                }
                thread::sleep(Duration::from_millis(100));
                assert!(output.movement([-6000., 0.]));
                assert!(result.await.unwrap().unwrap().is_some());
                let arrivals = worker.join().unwrap();
                let mut gaps = arrivals
                    .windows(2)
                    .map(|pair| (pair[1] - pair[0]).as_micros())
                    .collect::<Vec<_>>();
                gaps.sort_unstable();
                let stats = output.timing.finish().unwrap();
                println!(
                    "round={round} stream={upgraded} delay_ms={delay} arrivals={} merged={} rate={} median_us={} p95_us={} p99_us={} max_us={}",
                    arrivals.len(),
                    stats.merged_motion,
                    arrivals.len() as f64 / 4.,
                    gaps[gaps.len() / 2],
                    gaps[gaps.len() * 95 / 100],
                    gaps[gaps.len() * 99 / 100],
                    gaps.last().unwrap()
                );
                assert_eq!(arrivals.len() as u64 + stats.merged_motion, 500);
            }
        }
    }
}
