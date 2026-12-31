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
    Interrupted,
    Changed,
    Ignored,
    Weak,
    Cancel,
}

fn headers(socket: &TcpStream) -> Option<(usize, usize)> {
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
    assert!(lines.contains("if-range: \"v1\""));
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
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let peer = scope.spawn(|| {
            let mut requests = Vec::new();
            loop {
                let (mut s, _) = server.accept().unwrap();
                if done.load(Ordering::Acquire) {
                    break;
                }
                let range = headers(&s);
                let index = requests.len();
                requests.push(range);
                let data = &data;
                let sender = &sender;
                scope.spawn(move || {
                    if case == Case::Cancel && range.is_some() {
                        sender.send_replace(true);
                        // Cancellation must interrupt a stalled headers read.
                        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                        match s.read(&mut [0]) {
                            Ok(0) => (),
                            Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted) => (),
                            result => panic!("cancel did not close the socket: {result:?}"),
                        }
                        return;
                    }
                    let (start, end) = range.unwrap_or((0, size));
                    let tag = match case {
                        Case::Weak => "W/\"v1\"",
                        Case::Changed if index > 0 => "\"v2\"",
                        _ => "\"v1\"",
                    };
                    let advertised = if case == Case::Ignored { "" } else { "Accept-Ranges: bytes\r\n" };
                    let (status, extra, bytes) = if range.is_some() && case != Case::Ignored {
                        ("206 Partial Content", format!("Content-Range: bytes {}-{}/{size}\r\n",start,end-1), &data[start..end])
                    } else {
                        ("200 OK", String::new(), &data[..])
                    };
                    // Some sockets close early when a sibling fails or takes a suffix.
                    let _ = write!(s, "HTTP/1.1 {status}\r\nConnection: close\r\n{advertised}{extra}ETag: {tag}\r\nContent-Length: {}\r\n\r\n", bytes.len());
                    if case == Case::Interrupted && index == 1 {
                        s.write_all(&bytes[..65537]).unwrap();
                    } else if case == Case::Changed && index == 0 {
                        let _ = s.write_all(&vec![0; size]);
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
                } else {
                    assert_eq!(length, Some(size as u64));
                    assert!(total.fetch_add(delta, Ordering::Relaxed) + delta <= size as u64);
                }
            },
            signal,
        );
        drop(stop);
        let requests = peer.join().unwrap();
        if case == Case::Cancel {
            assert_eq!(outcome.unwrap_err(), "下载已中断。");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        } else {
            let (file, name) = outcome.unwrap();
            assert_eq!(name, "file.bin");
            assert_eq!(std::fs::read(file.path()).unwrap(), data);
            assert_eq!(total.load(Ordering::Relaxed), size as u64);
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
            None,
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
        [None, Some((MIB, 2 * MIB)), Some((MIB + 65537, 2 * MIB))]
    );
}

#[test]
fn etag_change_discards_every_staged_byte_before_restarting() {
    assert_eq!(exercise(Case::Changed), [None, Some((MIB, 2 * MIB)), None]);
}

#[test]
fn weak_tag_or_ignored_range_uses_untouched_full_response() {
    assert_eq!(exercise(Case::Weak), [None]);
    assert_eq!(exercise(Case::Ignored), [None, Some((MIB, 2 * MIB))]);
}

#[test]
fn cancel_aborts_stalled_ranges_and_removes_the_staging_file() {
    exercise(Case::Cancel);
}
