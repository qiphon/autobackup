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
async fn a_split_ack_can_span_clicks_and_finish_in_a_batch() {
    let (output, sender, server) = tests::crossing();
    let (_link, connection) = watch::channel(());
    let mut result = start(output.clone(), sender, "stream:ticket".into(), connection).unwrap();
    let mut input = accept(server);
    let id = switch(&mut input, "ticket");
    let replies: Vec<_> = (0..3u64).flat_map(u64::to_be_bytes).collect();
    for seq in 0..2 {
        assert!(output.button(1, seq == 0));
        let click = packet(&mut input, &wire::challenge(&id, true, seq), true);
        assert_eq!(click.buttons, u8::from(seq == 0));
        if seq == 0 {
            input.get_mut().write_all(&replies[..3]).unwrap();
        }
    }
    assert!(output.movement([-120., 0.]));
    assert_eq!(
        packet(&mut input, &wire::challenge(&id, true, 2), true).x,
        0
    );
    // Complete the first two replies and leave just one byte outstanding.
    input.get_mut().write_all(&replies[3..23]).unwrap();
    assert!(result.try_recv().is_err());
    input.get_mut().write_all(&replies[23..]).unwrap();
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
// AUTOBACKUP_POINTER_CASE=stream/8 runs one 8 ms sample. Alternate the
// same case between builds so that host scheduling affects both versions.
#[tokio::test(flavor = "current_thread")]
#[ignore = "two minutes for three interleaved A/B rounds"]
async fn latency() {
    let case = std::env::var("AUTOBACKUP_POINTER_CASE").ok();
    let mut tested = false;
    for round in 1..=3 {
        for delay in [1, 8, 20, 40, 999] {
            for upgraded in [round % 2 == 0, round % 2 != 0] {
                let protocol = if upgraded { "stream" } else { "http" };
                if let Some(case) = &case
                    && (round != 1 || case != &format!("{protocol}/{delay}"))
                {
                    continue;
                }
                tested = true;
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
                    let mut arrivals = Vec::with_capacity(500);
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
                        arrivals.push((at, p.x));
                    }
                    drop(tx);
                    writer.join().unwrap();
                    arrivals
                });
                let mut generated = Vec::with_capacity(500);
                let t0 = Instant::now();
                for n in 0..500 {
                    thread::sleep(
                        (t0 + Duration::from_millis(n * 8))
                            .saturating_duration_since(Instant::now()),
                    );
                    if n % 50 == 0 {
                        output.renew(Instant::now()).unwrap();
                    }
                    generated.push(Instant::now());
                    assert!(output.movement([2., 0.]));
                }
                thread::sleep(Duration::from_millis(100));
                assert!(output.movement([-6000., 0.]));
                assert!(result.await.unwrap().unwrap().is_some());
                let arrivals = worker.join().unwrap();
                let mut gaps = arrivals
                    .windows(2)
                    .map(|pair| (pair[1].0 - pair[0].0).as_micros())
                    .collect::<Vec<_>>();
                // Match each absolute X to the newest synthetic sample it
                // represents, including coalesced motion. This fixture starts
                // at 512 and scales 2 units by 2 on a 1920-wide display.
                // Once X saturates only the arrival gap is still observable.
                let step = (2.0_f64 * 2. * 65535. / 1920.).round() as usize;
                let mut ages = Vec::new();
                let mut slow = 0;
                let mut source_slow = 0;
                let mut last = None;
                for (i, &(at, x)) in arrivals.iter().enumerate() {
                    if x == u16::MAX {
                        break;
                    }
                    let delta = usize::from(x) - 512;
                    assert_eq!(delta % step, 0);
                    let sample = delta / step - 1;
                    ages.push(
                        at.checked_duration_since(generated[sample])
                            .unwrap()
                            .as_micros(),
                    );
                    if let Some(prior) = last {
                        assert!(sample > prior);
                        if gaps[i - 1] > 16_000 {
                            slow += 1;
                            if generated[prior..=sample]
                                .windows(2)
                                .any(|p| p[1] - p[0] > Duration::from_millis(16))
                            {
                                source_slow += 1;
                            }
                        }
                    }
                    last = Some(sample);
                }
                let mut producer = generated
                    .windows(2)
                    .map(|p| (p[1] - p[0]).as_micros())
                    .collect::<Vec<_>>();
                producer.sort_unstable();
                ages.sort_unstable();
                gaps.sort_unstable();
                let stats = output.timing.finish().unwrap();
                println!(
                    "round={round} stream={upgraded} delay_ms={delay} arrivals={} merged={} rate={} median_us={} p95_us={} p99_us={} max_us={} producer_p99_us={} age_p50_us={} age_p99_us={} matched={} slow={slow} source_slow={source_slow}",
                    arrivals.len(),
                    stats.merged_motion,
                    arrivals.len() as f64 / 4.,
                    gaps[gaps.len() / 2],
                    gaps[gaps.len() * 95 / 100],
                    gaps[gaps.len() * 99 / 100],
                    gaps.last().unwrap(),
                    producer[producer.len() * 99 / 100],
                    ages[ages.len() / 2],
                    ages[ages.len() * 99 / 100],
                    ages.len()
                );
                assert_eq!(arrivals.len() as u64 + stats.merged_motion, 500);
            }
        }
    }
    assert!(tested, "unknown AUTOBACKUP_POINTER_CASE");
}
