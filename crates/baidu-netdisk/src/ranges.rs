//! Concurrent range reads with one ordered writer and bounded look-ahead.
use reqwest::{
    blocking::{RequestBuilder, Response},
    header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, RANGE},
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const MIB: u64 = 1024 * 1024;
pub(super) const MIN_PARALLEL: u64 = MIB;
const MAX_LANES: u64 = 8;

// Larger desktop files amortize HTTP round trips and worker handoffs.
// Keep smaller jobs responsive to a single slow connection. Mobile stays
// within its existing 16 MiB payload budget, even on a multi-GiB download.
fn max_part(size: u64) -> u64 {
    if cfg!(any(target_os = "android", target_os = "ios")) || size < 64 * MIB {
        MIB
    } else if size < 128 * MIB {
        2 * MIB
    } else {
        4 * MIB
    }
}

/// Per-request deadline for one range, scaled to the chosen part size.
pub fn part_timeout(size: u64) -> Duration {
    Duration::from_secs(60 * (max_part(size) / MIB))
}

fn buffer_count(lanes: u64, part: u64) -> u64 {
    (2 * lanes).min(40 * MIB / part)
}

pub(super) fn strong_tag(value: &str) -> bool {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .is_some_and(|inner| {
            inner
                .bytes()
                .all(|b| b == b'!' || (b'#'..=b'~').contains(&b))
        })
}

fn identity(response: &Response) -> bool {
    let headers = response.headers();
    [CONTENT_ENCODING, CONTENT_RANGE, ETAG]
        .into_iter()
        .all(|name| headers.get_all(name).iter().nth(1).is_none())
        && headers
            .get(CONTENT_ENCODING)
            .is_none_or(|v| v.as_bytes().eq_ignore_ascii_case(b"identity"))
}

pub(super) fn valid_full(response: &Response, size: u64) -> bool {
    response.status() == 200
        && identity(response)
        && !response.headers().contains_key(CONTENT_RANGE)
        && response.content_length().is_none_or(|n| n == size)
}

pub(super) fn valid_range(response: &Response, start: u64, last: u64, size: u64) -> bool {
    response.status() == 206
        && identity(response)
        && response
            .headers()
            .get(CONTENT_RANGE)
            .is_some_and(|v| v == format!("bytes {start}-{last}/{size}").as_str())
        && response
            .content_length()
            .is_none_or(|n| n == last - start + 1)
}

fn read_part(
    request: &impl Fn() -> RequestBuilder,
    first: u64,
    size: u64,
    etag: Option<&str>,
    buf: &mut [u8],
    stopped: &AtomicBool,
) -> bool {
    let last = first + buf.len() as u64 - 1;
    let mut filled = 0;
    for attempt in 0..3 {
        if attempt != 0 {
            thread::sleep(Duration::from_millis(100 * attempt));
        }
        if stopped.load(Ordering::Relaxed) {
            return false;
        }
        // A disconnected body need not cost an entire range. All requests
        // are bound to the same ETag or to the caller's final digest.
        let start = first + filled as u64;
        let mut req = request()
            .header(RANGE, format!("bytes={start}-{last}"))
            .header(ACCEPT_ENCODING, "identity");
        if let Some(tag) = etag {
            req = req.header(IF_RANGE, tag);
        }
        let mut response = match req.send() {
            Ok(r)
                if matches!(r.status().as_u16(), 408 | 500 | 502 | 503 | 504)
                    && !r.headers().contains_key(reqwest::header::RETRY_AFTER) =>
            {
                continue;
            }
            Ok(r) => r,
            Err(e) if e.is_connect() || e.is_timeout() => continue,
            Err(_) => return false,
        };
        if !valid_range(&response, start, last, size)
            || etag.is_some_and(|tag| response.headers().get(ETAG).is_none_or(|v| v != tag))
        {
            return false;
        }
        while filled < buf.len() {
            if stopped.load(Ordering::Relaxed) {
                return false;
            }
            match response.read(&mut buf[filled..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => filled += n,
            }
        }
        if filled == buf.len() {
            // Also require clean EOF for chunked responses without a length.
            return matches!(response.read(&mut [0]), Ok(0));
        }
    }
    false
}

/// Returns false only before writing, for small files or an unsupported initial
/// set of ranges. Without a strong ETag callers must verify the final digest
/// before publishing the staged file.
pub fn parallel_download(
    request: impl Fn() -> RequestBuilder + Sync,
    size: u64,
    etag: Option<&str>,
    out: &mut impl Write,
    written: impl FnMut(&[u8]),
) -> io::Result<bool> {
    download_ranges(request, size, etag, None, out, written)
}

pub(super) fn download_ranges(
    request: impl Fn() -> RequestBuilder + Sync,
    size: u64,
    etag: Option<&str>,
    probe: Option<u8>,
    out: &mut impl Write,
    written: impl FnMut(&[u8]),
) -> io::Result<bool> {
    if size < MIN_PARALLEL || etag.is_some_and(|v| !strong_tag(v)) {
        return Ok(false);
    }
    let lanes = size.div_ceil(512 * 1024).min(MAX_LANES);
    let part = size.div_ceil(lanes).min(max_part(size));
    ordered(size, lanes, part, out, written, |offset, buf, stopped| {
        // Hold the probe in the first buffer until the initial ranges
        // validate. Failed negotiation can still fall back to a clean GET.
        if offset == 0
            && let Some(byte) = probe
        {
            buf[0] = byte;
            return read_part(&request, 1, size, etag, &mut buf[1..], stopped);
        }
        read_part(&request, offset, size, etag, buf, stopped)
    })
}

fn ordered(
    size: u64,
    lanes: u64,
    part: u64,
    out: &mut impl Write,
    mut written: impl FnMut(&[u8]),
    fetch: impl Fn(u64, &mut [u8], &AtomicBool) -> bool + Sync,
) -> io::Result<bool> {
    let (submit, jobs) = mpsc::channel::<(u64, Vec<u8>)>();
    let jobs = Mutex::new(jobs);
    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        // The sender must close *before* the scope joins the workers, even
        // on a failed write. Receiving a job is the only serialized step.
        let dispatch = submit;
        let (ready, completed) = mpsc::channel();
        for _ in 0..lanes {
            let (jobs, fetch, stopped, ready) = (&jobs, &fetch, &stopped, ready.clone());
            thread::Builder::new().spawn_scoped(scope, move || {
                loop {
                    let job = jobs.lock().unwrap().recv();
                    let Ok((offset, mut buf)) = job else { break };
                    if stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    buf.resize((size - offset).min(part) as usize, 0);
                    // A panicking caller must not leave the writer waiting
                    // for an offset while the other workers wait for jobs.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        fetch(offset, &mut buf, stopped)
                    }));
                    if !matches!(result, Ok(true)) {
                        stopped.store(true, Ordering::Relaxed);
                        let _ = ready.send(None);
                        if let Err(panic) = result {
                            std::panic::resume_unwind(panic);
                        }
                        break;
                    }
                    if ready.send(Some((offset, buf))).is_err() {
                        break;
                    }
                }
            })?;
        }
        drop(ready);
        // Each buffer is a token. A fast worker can claim another range as
        // soon as it finishes. Even a stalled first range cannot grow the
        // total payload beyond the buffer budget across queues and workers.
        let mut offsets = (0..size.div_ceil(part)).map(|i| i * part);
        let mut schedule = |buffer| {
            if let Some(offset) = offsets.next() {
                dispatch.send((offset, buffer)).unwrap();
            }
        };
        for _ in 0..buffer_count(lanes, part) {
            schedule(Vec::new());
        }

        let mut next = 0;
        let mut pending = BTreeMap::new();
        // Before the first write we can still fall back to a full GET if
        // any initial range is refused. Workers keep fetching meanwhile.
        let mut initial = lanes;
        while next < size {
            let Some((offset, buf)) = completed.recv().ok().flatten() else {
                if next == 0 {
                    return Ok(false);
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid download range",
                ));
            };
            pending.insert(offset, buf);
            if offset < lanes * part {
                initial -= 1;
            }
            if initial != 0 {
                continue;
            }
            while let Some(buf) = pending.remove(&next) {
                if let Err(e) = out.write_all(&buf) {
                    stopped.store(true, Ordering::Relaxed);
                    return Err(e);
                }
                written(&buf);
                next += buf.len() as u64;
                schedule(buf);
            }
        }
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_files_reduce_round_trips_without_unbounded_prefetch() {
        let mobile = cfg!(any(target_os = "android", target_os = "ios"));
        for (mib, desktop_part) in [(32, 1), (63, 1), (64, 2), (127, 2), (128, 4), (2048, 4)] {
            let size = mib * MIB;
            let part = max_part(size);
            assert_eq!(part, if mobile { MIB } else { desktop_part * MIB });
            assert_eq!(part_timeout(size).as_secs(), 60 * (part / MIB));
            let slots = buffer_count(MAX_LANES, part);
            assert!(slots > MAX_LANES);
            assert!(slots * part <= if mobile { 16 * MIB } else { 40 * MIB });
            if mib == 128 && !mobile {
                assert_eq!(size.div_ceil(part), 32);
            }
        }
    }

    #[test]
    fn orders_ranges_and_rejects_ignored_requests() {
        let mut server = mockito::Server::new();
        let mut mocks = Vec::new();
        let part = 512 * 1024;
        let size = part * 4 - 1;
        let mut expected = Vec::new();
        for i in 0..4 {
            let start = i * part;
            let end = (start + part).min(size);
            let range = format!("{start}-{}", end - 1);
            let body = vec![b'a' + i as u8; end - start];
            expected.extend_from_slice(&body);
            mocks.push(
                server
                    .mock("GET", "/file")
                    .match_header("range", format!("bytes={range}").as_str())
                    .match_header("if-range", "\"v1\"")
                    .match_header("accept-encoding", "identity")
                    .with_status(206)
                    .with_header("content-range", format!("bytes {range}/{size}").as_str())
                    .with_header("etag", "\"v1\"")
                    .with_body(body)
                    .create(),
            );
        }
        let ignored = server
            .mock("GET", "/ignored")
            .with_body("abcdefg")
            .expect_at_least(1)
            .expect_at_most(4)
            .create();
        let client = reqwest::blocking::Client::new();
        let mut output = Vec::new();
        let mut reported = Vec::new();
        let url = server.url();
        assert!(
            parallel_download(
                || client.get(format!("{url}/file")),
                size as u64,
                Some("\"v1\""),
                &mut output,
                |bytes| reported.extend_from_slice(bytes)
            )
            .unwrap()
        );
        assert_eq!(output, expected);
        assert_eq!(reported, expected);
        for mock in mocks {
            mock.assert();
        }
        output.clear();
        assert!(
            !parallel_download(
                || client.get(format!("{url}/ignored")),
                size as u64,
                None,
                &mut output,
                |_| panic!("reported unsupported bytes")
            )
            .unwrap()
        );
        assert!(output.is_empty());
        ignored.assert();
        assert!(
            !parallel_download(
                || panic!("unexpected GET"),
                MIN_PARALLEL - 1,
                None,
                &mut output,
                |_| {}
            )
            .unwrap()
        );
    }

    #[test]
    fn slow_head_does_not_block_next_jobs_or_reorder_output() {
        // Both workers must be able to move past a two-job batch before
        // releasing its first job. The window is capped at four buffers.
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let mut out = Vec::new();
        let mut progress = Vec::new();
        let done = ordered(
            101,
            2,
            1,
            &mut out,
            |b| progress.extend_from_slice(b),
            |offset, buf, _| {
                if offset == 0 {
                    if wait
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(4))
                        .is_err()
                    {
                        return false;
                    }
                } else if offset == 3 {
                    release.send(()).unwrap();
                }
                buf[0] = offset as u8;
                true
            },
        )
        .unwrap();
        assert!(done);
        assert_eq!(out, (0..101).collect::<Vec<_>>());
        assert_eq!(out, progress);
    }

    #[test]
    fn failure_after_writing_cannot_fall_back_on_top_of_partial_output() {
        let mut out = Vec::new();
        let result = ordered(
            12,
            2,
            1,
            &mut out,
            |_| {},
            |offset, buf, _| {
                buf[0] = offset as u8;
                offset != 9
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!out.is_empty() && out.len() <= 9);
        assert_eq!(out, (0..out.len() as u8).collect::<Vec<_>>());
    }

    #[test]
    fn interrupted_body_retries_only_missing_suffix() {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for (range, length, body) in [("3-8", 6, "abc"), ("6-8", 3, "def")] {
                let (mut stream, _) = listener.accept().unwrap();
                let headers = BufReader::new(&stream)
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
                    .to_ascii_lowercase();
                assert!(headers.contains(&format!("range: bytes={range}")));
                assert!(headers.contains("if-range: \"v1\""));
                write!(stream,"HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Range: bytes {range}/9\r\nETag: \"v1\"\r\nContent-Length: {length}\r\n\r\n{body}").unwrap();
            }
        });
        let client = reqwest::blocking::Client::new();
        let mut bytes = [0; 6];
        assert!(read_part(
            &|| client.get(&url),
            3,
            9,
            Some("\"v1\""),
            &mut bytes,
            &AtomicBool::new(false)
        ));
        assert_eq!(&bytes, b"abcdef");
        server.join().unwrap();
    }

    #[test]
    fn ambiguous_headers_cannot_authorize_ranges() {
        for tag in ["W/\"a\"", "\"a\",\"b\"", "\"a\"b\"", "\""] {
            assert!(!strong_tag(tag));
        }
        let mut server = mockito::Server::new();
        let client = reqwest::blocking::Client::new();
        for (name, value) in [
            ("etag", "\"v2\""),
            ("content-range", "bytes 0-1/3"),
            ("content-encoding", "gzip"),
        ] {
            let mock = server
                .mock("GET", "/file")
                .with_status(206)
                .with_header("etag", "\"v1\"")
                .with_header("content-range", "bytes 1-2/3")
                .with_header("content-encoding", "identity")
                .with_header(name, value)
                .with_body("ok")
                .create();
            let response = client.get(format!("{}/file", server.url())).send().unwrap();
            assert!(!valid_range(&response, 1, 2, 3));
            mock.assert();
            server.reset();
        }
    }

    #[test]
    fn validator_range_and_length_mismatches_are_not_retried() {
        let mut server = mockito::Server::new();
        let client = reqwest::blocking::Client::new();
        for (tag, range, body) in [
            ("\"v2\"", "bytes 1-2/3", "ok"),
            ("\"v1\"", "bytes 0-1/3", "ok"),
            ("\"v1\"", "bytes 1-2/3", "long"),
        ] {
            let mock = server
                .mock("GET", "/file")
                .with_status(206)
                .with_header("etag", tag)
                .with_header("content-range", range)
                .with_body(body)
                .expect(1)
                .create();
            let url = format!("{}/file", server.url());
            assert!(!read_part(
                &|| client.get(&url),
                1,
                3,
                Some("\"v1\""),
                &mut [0; 2],
                &AtomicBool::new(false)
            ));
            mock.assert();
            server.reset();
        }
    }
}
