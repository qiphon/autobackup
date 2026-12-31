//! One staging file per download. Poll all network futures from the existing
//! blocking task. Only this thread writes the file or changes range ownership.
use super::{Report, Transfer, strong_etag};
use reqwest::{
    Response, StatusCode,
    header::{CONTENT_ENCODING, CONTENT_RANGE, IF_RANGE, RANGE},
};
use std::{
    cell::Cell,
    fs::File,
    time::{Duration, Instant},
};
use tokio::time::timeout;
use url::Url;

const MIB: u64 = 1024 * 1024;
const MAX_PART: u64 = 16 * MIB;
const BUFFER: usize = 128 * 1024;
const IDLE: Duration = Duration::from_secs(20);

fn lanes(size: u64) -> usize {
    if size <= MIB {
        return 1;
    }
    let cap = if cfg!(any(target_os = "android", target_os = "ios")) || size < 48 * MIB {
        8
    } else {
        12
    };
    size.div_ceil(MIB).clamp(2, cap) as usize
}

fn identity(response: &Response) -> bool {
    response
        .headers()
        .get_all(CONTENT_ENCODING)
        .iter()
        .all(|v| v.as_bytes().eq_ignore_ascii_case(b"identity"))
}

// Use the first MiB as both the probe and the first piece of the file.
// A complete response never needs a validator, even if the server used 206.
pub(super) enum Prefix {
    Complete(u64),
    Partial(Parts),
}

pub(super) struct Parts {
    pub(super) length: u64,
    tag: String,
    header_delay: Duration,
}

fn prefix(response: &Response, header_delay: Duration) -> Option<Prefix> {
    let mut values = response.headers().get_all(CONTENT_RANGE).iter();
    let (last, length) = values
        .next()?
        .to_str()
        .ok()?
        .strip_prefix("bytes 0-")?
        .split_once('/')?;
    if values.next().is_some()
        || !identity(response)
        || !last.bytes().all(|b| b.is_ascii_digit())
        || !length.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let length = length.parse::<u64>().ok()?;
    let end = last.parse::<u64>().ok()?.checked_add(1)?;
    if end != length.min(MIB) || response.content_length().is_some_and(|n| n != end) {
        return None;
    }
    if length == end {
        return Some(Prefix::Complete(length));
    }
    Some(Prefix::Partial(Parts {
        length,
        tag: strong_etag(response)?,
        header_delay,
    }))
}

pub(super) async fn open(
    transfer: &Transfer,
    ranged: bool,
) -> Result<(Response, Option<Prefix>), reqwest::Error> {
    if ranged {
        let started = Instant::now();
        let response = transfer
            .get(&transfer.url)
            .header(RANGE, format!("bytes=0-{}", MIB - 1))
            .send()
            .await?;
        match response.status().as_u16() {
            206 => {
                if let Some(prefix) = prefix(&response, started.elapsed()) {
                    return Ok((response, Some(prefix)));
                }
            }
            200 if response.headers().contains_key(CONTENT_RANGE) => {}
            // Some origins reject Range, including for zero-length files.
            400 | 403 | 405 | 416 | 501 => {}
            _ => return Ok((response, None)),
        }
        // Drop unverifiable bytes before opening a clean single stream.
    }
    Ok((transfer.get(&transfer.url).send().await?, None))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    next: u64,
    end: u64,
}

// Assign disjoint half-open ranges only once. Short pieces let fast workers
// take more of the remaining file without racing bytes already on the wire.
struct Plan {
    unassigned: Cell<u64>,
    length: u64,
    part: u64,
}

impl Plan {
    fn new(length: u64, count: usize, header_delay: Duration) -> Self {
        let remaining = length - MIB;
        // Usually leave a second round for faster workers. When headers
        // are slow, save a round trip by using fewer, larger pieces.
        let target = if header_delay >= Duration::from_millis(80) {
            count
        } else {
            2 * count - 1
        };
        let parts = (target as u64).min(remaining.div_ceil(MIB));
        Self {
            unassigned: Cell::new(MIB),
            length,
            part: remaining.div_ceil(parts).min(MAX_PART),
        }
    }

    fn claim(&self) -> Option<Span> {
        let next = self.unassigned.get();
        if next == self.length {
            return None;
        }
        let end = next.saturating_add(self.part).min(self.length);
        self.unassigned.set(end);
        Some(Span { next, end })
    }
}

#[derive(Debug)]
enum Failure {
    Retry,
    Restart,
    Disk,
}

struct Download<'a> {
    transfer: &'a Transfer,
    source: Url,
    tag: String,
    plan: Plan,
    output: &'a File,
    report: &'a Report<'a>,
}

impl Download<'_> {
    async fn request(&self, Span { next, end }: Span) -> Result<Response, Failure> {
        let last = end - 1;
        let request = self
            .transfer
            .get(&self.source)
            .header(RANGE, format!("bytes={next}-{last}"))
            .header(IF_RANGE, &self.tag);
        let response = timeout(IDLE, request.send())
            .await
            .map_err(|_| Failure::Retry)?
            .map_err(|_| Failure::Retry)?;
        if matches!(response.status().as_u16(), 408 | 500 | 502 | 503 | 504)
            && !response
                .headers()
                .contains_key(reqwest::header::RETRY_AFTER)
        {
            return Err(Failure::Retry);
        }
        let expected = format!("bytes {next}-{last}/{}", self.plan.length);
        if response.status() != StatusCode::PARTIAL_CONTENT
            || response.headers().get_all(CONTENT_RANGE).iter().count() != 1
            || response
                .headers()
                .get(CONTENT_RANGE)
                .is_none_or(|v| v != &expected)
            || strong_etag(&response).as_deref() != Some(self.tag.as_str())
            || !identity(&response)
            || response.content_length().is_some_and(|n| n != end - next)
        {
            return Err(Failure::Restart);
        }
        Ok(response)
    }

    fn write(&self, at: u64, data: &[u8]) -> Result<(), Failure> {
        if *self.transfer.signal.borrow() {
            return Err(Failure::Restart);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            self.output
                .write_all_at(data, at)
                .map_err(|_| Failure::Disk)?;
        }
        #[cfg(not(unix))]
        {
            // All futures are polled on one thread. No other seek can run
            // between these two calls, including on a synchronous Windows file.
            use std::io::{Seek, SeekFrom, Write};
            let mut out = self.output;
            out.seek(SeekFrom::Start(at))
                .and_then(|_| out.write_all(data))
                .map_err(|_| Failure::Disk)?;
        }
        (self.report)(data.len() as u64, Some(self.plan.length));
        Ok(())
    }

    async fn receive(
        &self,
        span: &mut Span,
        mut response: Response,
        buffer: &mut Vec<u8>,
    ) -> Result<(), Failure> {
        loop {
            let chunk = timeout(IDLE, response.chunk())
                .await
                .map_err(|_| Failure::Retry)?
                .map_err(|_| Failure::Retry)?;
            let Some(chunk) = chunk else {
                return if span.next == span.end {
                    Ok(())
                } else {
                    Err(Failure::Retry)
                };
            };
            if chunk.len() as u64 > span.end - span.next {
                return Err(Failure::Restart);
            }
            let cursor = span.next + chunk.len() as u64;
            if buffer.is_empty() && chunk.len() >= BUFFER {
                self.write(span.next, &chunk)?;
            } else {
                buffer.extend_from_slice(&chunk);
                if buffer.len() >= BUFFER || cursor == span.end {
                    self.write(cursor - buffer.len() as u64, buffer)?;
                    buffer.clear();
                }
            }
            span.next = cursor;
        }
    }

    async fn worker(&self, mut initial: Option<Response>) -> Result<(), Failure> {
        let mut buffer = Vec::with_capacity(BUFFER);
        let mut work = if initial.is_some() {
            Some(Span { next: 0, end: MIB })
        } else {
            self.plan.claim()
        };
        while let Some(mut span) = work {
            let mut retries = 0;
            loop {
                let opened = match initial.take() {
                    Some(response) => Ok(response),
                    None => self.request(span).await,
                };
                let result = match opened {
                    Ok(response) => self.receive(&mut span, response, &mut buffer).await,
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => break,
                    // Keep the buffered prefix. Resume only from the first
                    // missing byte, with the same validator on every attempt.
                    Err(Failure::Retry) if retries < 2 && span.next < span.end => {
                        retries += 1;
                        tokio::time::sleep(Duration::from_millis(120 * retries)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
            work = self.plan.claim();
        }
        Ok(())
    }
}

pub(super) fn start(
    transfer: &Transfer,
    response: Response,
    parts: Parts,
    file: &File,
    report: &Report<'_>,
) -> Result<bool, &'static str> {
    let Parts {
        length,
        tag,
        header_delay,
    } = parts;
    let count = lanes(length);
    let source = if super::github_asset(response.url()) || super::action_archive(&transfer.url) {
        response.url().clone()
    } else {
        transfer.url.clone()
    };
    let job = Download {
        transfer,
        source,
        tag,
        plan: Plan::new(length, count, header_delay),
        output: file,
        report,
    };
    // A failed future drops all in-flight requests immediately.
    let mut first = Some(response);
    let jobs = (0..count).map(|_| job.worker(first.take()));
    match transfer.wait(futures_util::future::try_join_all(jobs)) {
        Some(Ok(_)) => Ok(file.metadata().is_ok_and(|m| m.len() == length)),
        Some(Err(Failure::Disk)) => Err("无法写入下载文件，请检查剩余存储空间。"),
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_headers_use_fewer_disjoint_requests() {
        let length = 32 * MIB;
        for (delay, expected) in [(0, 15), (100, 8)] {
            let plan = Plan::new(length, lanes(length), Duration::from_millis(delay));
            let mut offset = MIB;
            for _ in 0..expected {
                let span = plan.claim().unwrap();
                assert_eq!(span.next, offset);
                offset = span.end;
            }
            assert_eq!(offset, length);
            assert!(plan.claim().is_none());
        }
    }

    #[test]
    fn range_boundaries_cover_the_file_once() {
        for length in [MIB + 1, 2 * MIB, 9 * MIB + 1, 32 * MIB, MAX_PART * 28 + 1] {
            let plan = Plan::new(length, lanes(length), Duration::ZERO);
            let mut written = MIB;
            while let Some(Span { next, end }) = plan.claim() {
                assert_eq!(next, written);
                assert!(end > next && end - next <= MAX_PART);
                written = end;
            }
            assert_eq!(written, length);
            // Even when all issued requests are still in flight.
            assert_eq!(plan.claim(), None);
        }
        assert_eq!(lanes(MIB), 1);
        assert_eq!(lanes(MIB + 1), 2);
        assert_eq!(lanes(32 * MIB), 8);
        assert!(lanes(u64::MAX) <= 12);
    }
}
