//! One staging file per download. Poll all network futures from the existing
//! blocking task. Only this thread writes the file or changes range ownership.
use super::{Report, Transfer, strong_etag};
use reqwest::{
    Response, StatusCode,
    header::{ACCEPT_RANGES, CONTENT_ENCODING, CONTENT_RANGE, IF_RANGE, RANGE},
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
    if size < MIB {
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

// Half-open byte ranges. Changing a slow lane's end and assigning the suffix
// to a free lane is synchronous. No await can intervene between those steps.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    next: u64,
    end: u64,
}

struct Lane {
    span: Cell<Span>,
    started: Cell<(u64, Instant)>,
}

impl Lane {
    fn lagging(&self, now: Instant) -> bool {
        // A warm connection can finish before the others have even received
        // their headers. Don't redownload data still in the TCP buffers.
        let (base, since) = self.started.get();
        let Span { next, end } = self.span.get();
        let done = next - base;
        let left = end - next;
        done > 0
            && left >= 2 * MIB
            && left >= 2 * done
            && now.saturating_duration_since(since) >= Duration::from_millis(250)
    }
}

struct Plan {
    active: Vec<Lane>,
    unassigned: Cell<u64>,
    length: u64,
    part: u64,
    splits_left: Cell<usize>,
}

impl Plan {
    fn new(length: u64, count: usize) -> Self {
        let part = length.div_ceil(count as u64).min(MAX_PART);
        let mut start = 0;
        let mut active = Vec::with_capacity(count);
        for _ in 0..count {
            if start == length {
                break;
            }
            let end = (start + part).min(length);
            active.push(Lane {
                span: Cell::new(Span { next: start, end }),
                started: Cell::new((start, Instant::now())),
            });
            start = end;
        }
        Self {
            active,
            unassigned: Cell::new(start),
            length,
            part,
            splits_left: Cell::new(count * 2),
        }
    }

    fn claim(&self, now: Instant) -> Option<Span> {
        let next = self.unassigned.get();
        if next < self.length {
            let end = next.saturating_add(self.part).min(self.length);
            self.unassigned.set(end);
            return Some(Span { next, end });
        }
        // Limit speculative requests and keep small tails on warm sockets.
        let budget = self.splits_left.get().checked_sub(1)?;
        let slow = &self
            .active
            .iter()
            .filter(|lane| lane.lagging(now))
            .max_by_key(|lane| {
                let span = lane.span.get();
                span.end - span.next
            })?
            .span;
        let Span { next, end } = slow.get();
        let remaining = end - next;
        let mid = next + remaining / 2;
        self.splits_left.set(budget);
        slow.set(Span { next, end: mid });
        Some(Span { next: mid, end })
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
        lane: &Cell<Span>,
        mut response: Response,
        wire_end: u64,
        buffer: &mut Vec<u8>,
    ) -> Result<(), Failure> {
        loop {
            let chunk = timeout(IDLE, response.chunk())
                .await
                .map_err(|_| Failure::Retry)?
                .map_err(|_| Failure::Retry)?;
            // Re-read the limit after *every* await. Another lane may now
            // own the suffix of this response, even during a partial retry.
            let Span { next, end } = lane.get();
            let Some(chunk) = chunk else {
                return if next == end {
                    Ok(())
                } else {
                    Err(Failure::Retry)
                };
            };
            if chunk.len() as u64 > wire_end - next {
                return Err(Failure::Restart);
            }
            let take = (end - next).min(chunk.len() as u64) as usize;
            let cursor = next + take as u64;
            if buffer.is_empty() && take >= BUFFER {
                self.write(next, &chunk[..take])?;
            } else {
                buffer.extend_from_slice(&chunk[..take]);
                if buffer.len() >= BUFFER || cursor == end {
                    self.write(cursor - buffer.len() as u64, buffer)?;
                    buffer.clear();
                }
            }
            lane.set(Span { next: cursor, end });
            if cursor == end && end < wire_end {
                return Ok(());
            }
        }
    }

    async fn worker(
        &self,
        slot: &Lane,
        mut initial: Option<(Response, u64)>,
    ) -> Result<(), Failure> {
        let mut buffer = Vec::with_capacity(BUFFER);
        let lane = &slot.span;
        loop {
            slot.started.set((lane.get().next, Instant::now()));
            let mut retries = 0;
            loop {
                let span = lane.get();
                let opened = match initial.take() {
                    Some(pair) => Ok(pair),
                    None => self.request(span).await.map(|r| (r, span.end)),
                };
                let result = match opened {
                    Ok((response, end)) => self.receive(lane, response, end, &mut buffer).await,
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => break,
                    // Keep the buffered prefix. Resume only from the first
                    // missing byte, with the same validator on every attempt.
                    Err(Failure::Retry) if retries < 2 && lane.get().next < lane.get().end => {
                        retries += 1;
                        tokio::time::sleep(Duration::from_millis(120 * retries)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
            let Some(work) = self.plan.claim(Instant::now()) else {
                return Ok(());
            };
            lane.set(work);
        }
    }

    async fn run(&self, original: Response) -> Result<Option<Response>, Failure> {
        let mut second = None;
        if !original.headers().contains_key(ACCEPT_RANGES) {
            // Servers need not advertise Range. Probe with a real part and
            // retain the untouched GET on rejection, avoiding a full restart.
            let span = self.plan.active[1].span.get();
            match self.request(span).await {
                Ok(response) => second = Some((response, span.end)),
                Err(_) => return Ok(Some(original)),
            }
        }
        // The initial full GET supplies the prefix, never an idle extra
        // connection. A failed future drops all in-flight requests immediately.
        let mut first = Some((original, self.plan.length));
        let jobs = self
            .plan
            .active
            .iter()
            .map(|lane| self.worker(lane, first.take().or_else(|| second.take())));
        futures_util::future::try_join_all(jobs).await?;
        Ok(None)
    }
}

pub(super) enum Outcome {
    Complete,
    Single(Response),
    Restart,
}

pub(super) fn start(
    transfer: &Transfer,
    response: Response,
    file: &File,
    report: &Report<'_>,
) -> Result<Outcome, &'static str> {
    let Some(length) = response.content_length() else {
        return Ok(Outcome::Single(response));
    };
    let count = lanes(length);
    if count < 2
        || !identity(&response)
        || response
            .headers()
            .get(ACCEPT_RANGES)
            .is_some_and(|value| !value.as_bytes().eq_ignore_ascii_case(b"bytes"))
    {
        return Ok(Outcome::Single(response));
    }
    let Some(tag) = strong_etag(&response) else {
        return Ok(Outcome::Single(response));
    };
    let source = if super::github_asset(response.url()) || super::action_archive(&transfer.url) {
        response.url().clone()
    } else {
        transfer.url.clone()
    };
    let job = Download {
        transfer,
        source,
        tag,
        plan: Plan::new(length, count),
        output: file,
        report,
    };
    match transfer.wait(job.run(response)) {
        Some(Ok(None)) if file.metadata().is_ok_and(|m| m.len() == length) => Ok(Outcome::Complete),
        Some(Ok(Some(original))) => Ok(Outcome::Single(original)),
        Some(Err(Failure::Disk)) => Err("无法写入下载文件，请检查剩余存储空间。"),
        _ => Ok(Outcome::Restart),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_boundaries_cover_the_file_once() {
        for length in [0, 1, 11, MIB + 1, MAX_PART * 28 + 1] {
            let plan = Plan::new(length, 4);
            let mut written = 0;
            for lane in &plan.active {
                let Span { next, end } = lane.span.get();
                assert_eq!(next, written);
                written = end;
                lane.span.set(Span { next: end, end });
            }
            while let Some(Span { next, end }) = plan.claim(Instant::now()) {
                assert_eq!(next, written);
                assert!(end > next && end - next <= MAX_PART);
                written = end;
            }
            assert_eq!(written, length);
        }
        assert_eq!(lanes(MIB - 1), 1);
        assert_eq!(lanes(MIB), 2);
        assert_eq!(lanes(32 * MIB), 8);
        assert!(lanes(u64::MAX) <= 12);
    }

    #[test]
    fn fast_lane_only_takes_the_unreceived_tail() {
        let plan = Plan::new(16 * MIB, 2);
        plan.active[0].span.set(Span {
            next: 8 * MIB,
            end: 8 * MIB,
        });
        let start = Instant::now();
        plan.active[1].started.set((8 * MIB, start));
        assert_eq!(plan.claim(start + IDLE), None);
        plan.active[1].span.set(Span {
            next: 10 * MIB,
            end: 16 * MIB,
        });
        assert_eq!(plan.claim(start), None);
        let extra = plan.claim(start + IDLE).unwrap();
        assert_eq!(
            extra,
            Span {
                next: 13 * MIB,
                end: 16 * MIB
            }
        );
        assert_eq!(
            plan.active[1].span.get(),
            Span {
                next: 10 * MIB,
                end: extra.next
            }
        );
    }
}
