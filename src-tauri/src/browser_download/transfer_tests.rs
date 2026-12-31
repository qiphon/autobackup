// Tests use the public download entry, including the first GET, retries,
// cancellation and progress. Payload offsets are deliberately non-periodic at MiB boundaries.
use super::*;
use std::{
    io::{BufRead, BufReader},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
};

const MIB: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Parallel,
    SmallUntagged,
    SmallCancel,
    SmallOverflow,
    BadPrefix,
    Mislabeled,
    DuplicateRange,
    Refused,
    PartialNoTag,
    PrefixInterrupted,
    Interrupted,
    Changed,
    Ignored,
    Weak,
    Cancel,
}

fn headers(socket: &TcpStream, index: usize) -> Option<(usize, usize)> {
    let lines = BufReader::new(socket)
        .lines()
        .map(Result::unwrap)
        .take_while(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    assert!(lines.contains("accept-encoding: identity"));
    let range = lines
        .lines()
        .find_map(|h| h.strip_prefix("range: bytes="))?;
    if index == 0 {
        assert!(!lines.contains("if-range:"));
    } else {
        assert!(lines.contains("if-range: \"v1\""));
    }
    let (start, end) = range.split_once('-').unwrap();
    Some((start.parse().unwrap(), end.parse::<usize>().unwrap() + 1))
}

// Wake the blocking accept even when an assertion in the client fails.
struct Stop<'a>(&'a AtomicBool, SocketAddr);
impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.1);
    }
}

fn exercise(case: Case) -> Vec<Option<(usize, usize)>> {
    let size = if case == Case::Parallel {
        4 * MIB
    } else if matches!(
        case,
        Case::SmallUntagged | Case::SmallCancel | Case::SmallOverflow
    ) {
        128 * 1024
    } else {
        2 * MIB
    };
    let data = (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let url = Url::parse(&format!("http://{address}/file.bin")).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    let (sender, signal) = tokio::sync::watch::channel(false);
    let total = AtomicU64::new(0);
    let reports = AtomicU64::new(0);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let peer = scope.spawn(|| {
            let mut requests = Vec::new();
            loop {
                let (mut s, _) = server.accept().unwrap();
                if done.load(Ordering::Acquire) {
                    break;
                }
                let index = requests.len();
                let range = headers(&s, index);
                requests.push(range);
                let data = &data;
                let sender = &sender;
                scope.spawn(move || {
                    if case == Case::SmallOverflow && index == 0 {
                        write!(s, "HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Range: bytes 0-{}/{size}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",size-1,size+1).unwrap();
                        let _ = s.write_all(&vec![0;size+1]);
                        let _ = s.write_all(b"\r\n0\r\n\r\n");
                        return;
                    }
                    if case == Case::SmallCancel || (case == Case::Cancel && index == 1) {
                        if case == Case::SmallCancel {
                            write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").unwrap();
                        } else {
                            sender.send_replace(true);
                        }
                        // Cancellation must interrupt stalled headers and bodies.
                        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                        match s.read(&mut [0]) {
                            Ok(0) => (),
                            Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted) => (),
                            result => panic!("cancel did not close the socket: {result:?}"),
                        }
                        return;
                    }
                    if case == Case::Refused && range.is_some() {
                        write!(s, "HTTP/1.1 416 Range Not Satisfiable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
                        return;
                    }
                    let (start, end) = range.unwrap_or((0, size));
                    let end = end.min(size);
                    let tag = match case {
                        Case::Weak => "W/\"v1\"",
                        Case::Changed if index > 0 => "\"v2\"",
                        _ => "\"v1\"",
                    };
                    let etag = if matches!(case, Case::SmallUntagged | Case::PartialNoTag) {
                        String::new()
                    } else {
                        format!("ETag: {tag}\r\n")
                    };
                    let (status, extra, bytes) = if range.is_some() && case != Case::Ignored {
                        let first = if case == Case::BadPrefix { 1 } else { start };
                        let header = format!("Content-Range: bytes {first}-{}/{size}\r\n",end-1);
                        let status = if case == Case::Mislabeled { "200 OK" } else { "206 Partial Content" };
                        let header = if case == Case::DuplicateRange { header.repeat(2) } else { header };
                        (status, header, &data[start..end])
                    } else {
                        ("200 OK", String::new(), &data[..])
                    };
                    let _ = write!(s, "HTTP/1.1 {status}\r\nConnection: close\r\n{extra}{etag}Content-Length: {}\r\n\r\n", bytes.len());
                    if (case == Case::Interrupted && index == 1)
                        || (case == Case::PrefixInterrupted && index == 0) {
                        s.write_all(&bytes[..65537]).unwrap();
                    } else if case == Case::Changed && index == 0 {
                        let _ = s.write_all(&vec![0; bytes.len()]);
                    } else {
                        let _ = s.write_all(bytes);
                    }
                });
            }
            requests
        });
        let stop = Stop(&done, address);
        let outcome = download(
            url,
            None,
            None,
            None,
            dir.path(),
            &|delta, length| {
                if delta == 0 {
                    total.store(0, Ordering::Relaxed);
                    if case == Case::SmallCancel && length.is_some() {
                        sender.send_replace(true);
                    }
                } else {
                    reports.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(length, Some(size as u64));
                    assert!(total.fetch_add(delta, Ordering::Relaxed) + delta <= size as u64);
                }
            },
            signal,
        );
        drop(stop);
        let requests = peer.join().unwrap();
        if matches!(case, Case::Cancel | Case::SmallCancel) {
            assert_eq!(outcome.unwrap_err(), "下载已中断。");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        } else {
            let (file, name) = outcome.unwrap();
            assert_eq!(name, "file.bin");
            assert_eq!(std::fs::read(file.path()).unwrap(), data);
            assert_eq!(total.load(Ordering::Relaxed), size as u64);
            if case == Case::SmallUntagged {
                assert_eq!(reports.load(Ordering::Relaxed), 1);
            }
        }
        requests
    })
}

#[test]
fn parallel_uses_the_first_get_and_counts_each_byte_once() {
    let mut requests = exercise(Case::Parallel);
    requests.sort();
    assert_eq!(
        requests,
        [
            Some((0, MIB)),
            Some((MIB, 2 * MIB)),
            Some((2 * MIB, 3 * MIB)),
            Some((3 * MIB, 4 * MIB))
        ]
    );
}

#[test]
fn interrupted_part_resumes_even_with_an_unflushed_prefix() {
    assert_eq!(
        exercise(Case::Interrupted),
        [
            Some((0, MIB)),
            Some((MIB, 2 * MIB)),
            Some((MIB + 65537, 2 * MIB))
        ]
    );
}

#[test]
fn etag_change_discards_every_staged_byte_before_restarting() {
    assert_eq!(
        exercise(Case::Changed),
        [Some((0, MIB)), Some((MIB, 2 * MIB)), None]
    );
}

#[test]
fn resume_interrupted_first_range_without_redownloading_the_prefix() {
    let mut ranges = exercise(Case::PrefixInterrupted);
    ranges.sort();
    assert_eq!(
        ranges,
        [Some((0, MIB)), Some((65537, MIB)), Some((MIB, 2 * MIB))]
    );
}

#[test]
fn weak_or_invalid_prefix_requires_a_clean_full_request() {
    for case in [
        Case::Weak,
        Case::PartialNoTag,
        Case::BadPrefix,
        Case::Mislabeled,
        Case::DuplicateRange,
        Case::Refused,
    ] {
        assert_eq!(exercise(case), [Some((0, MIB)), None]);
    }
}

#[test]
fn complete_responses_need_only_one_request_even_without_a_validator() {
    for case in [Case::Ignored, Case::SmallUntagged] {
        assert_eq!(exercise(case), [Some((0, MIB))]);
    }
}

#[test]
fn cancel_aborts_stalled_ranges_and_removes_the_staging_file() {
    exercise(Case::Cancel);
    exercise(Case::SmallCancel);
}

#[test]
fn reuse_public_client_only_on_the_same_runtime_without_cookies() {
    // Reuse of the client is deterministic. Whether an individual TCP
    // socket has returned to its idle pool yet depends on scheduling.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let other = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let create = || Err("needs a new client");
    initial_client(runtime.handle(), false, fresh_client).unwrap();
    assert!(initial_client(runtime.handle(), false, create).is_ok());
    assert!(initial_client(runtime.handle(), true, create).is_err());
    assert!(initial_client(other.handle(), false, create).is_err());
    assert!(initial_client(runtime.handle(), false, create).is_ok());
}

#[test]
fn oversized_chunked_small_file_is_discarded_before_a_full_retry() {
    assert_eq!(exercise(Case::SmallOverflow), [Some((0, MIB)), None]);
}
