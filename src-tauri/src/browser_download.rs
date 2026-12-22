use reqwest::{
    Client, Response,
    header::{
        ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_RANGE, COOKIE, ETAG, IF_RANGE, RANGE,
        USER_AGENT,
    },
};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::Path,
    time::Duration,
};
use url::Url;

type Report<'a> = dyn Fn(u64, Option<u64>) + Sync + 'a;

fn copy_counted(
    mut input: impl Read,
    output: &mut impl Write,
    length: Option<u64>,
    report: &Report<'_>,
    signal: &tokio::sync::watch::Receiver<bool>,
) -> io::Result<u64> {
    let mut buffer = vec![0; 64 * 1024];
    let mut written = 0;
    loop {
        if *signal.borrow() {
            return Err(io::Error::other("下载已中断"));
        }
        let bytes = match input.read(&mut buffer) {
            Ok(0) => return Ok(written),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        output.write_all(&buffer[..bytes])?;
        written += bytes as u64;
        report(bytes as u64, length);
    }
}

#[test]
fn progress_counts_written_bytes_across_parts() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let sum = AtomicU64::new(0);
    for part in [65537, 100] {
        copy_counted(
            &vec![0; part][..],
            &mut io::sink(),
            Some(65637),
            &|n, total| {
                assert_eq!(total, Some(65637));
                sum.fetch_add(n, Ordering::Relaxed);
            },
            &tokio::sync::watch::channel(false).1,
        )
        .unwrap();
    }
    assert_eq!(sum.load(Ordering::Relaxed), 65637);
}

const WORKERS: u64 = 4;
const RANGE_THRESHOLD: u64 = 2;

pub(crate) fn allowed_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| {
            let host = host.trim_end_matches('.');
            !matches!(
                host,
                "tauri.localhost" | "ipc.localhost" | "asset.localhost"
            ) && !(matches!(host, "localhost" | "127.0.0.1" | "[::1]") && url.port() == Some(1420))
        })
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || "/\\:*?\"<>|".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches([' ', '.']);
    let device = cleaned
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (device.len() == 4
            && (device.starts_with("COM") || device.starts_with("LPT"))
            && device.as_bytes()[3].is_ascii_digit());
    let mut result = if reserved {
        "_".to_owned()
    } else {
        String::new()
    };
    for ch in cleaned.chars() {
        if result.len() + ch.len_utf8() > 180 {
            break;
        }
        result.push(ch);
    }
    if result.is_empty() {
        "download".into()
    } else {
        result
    }
}

fn ranges(length: u64) -> Vec<(u64, u64)> {
    let part_size = length.div_ceil(WORKERS).max(1);
    (0..length)
        .step_by(part_size.try_into().unwrap_or(usize::MAX))
        .map(|start| (start, start.saturating_add(part_size - 1).min(length - 1)))
        .collect()
}

fn strong_etag(response: &Response) -> Option<String> {
    response
        .headers()
        .get(ETAG)?
        .to_str()
        .ok()
        .filter(|value| value.starts_with('"') && value.ends_with('"'))
        .map(str::to_owned)
}

struct Transfer {
    client: Client,
    url: Url,
    cookie: Option<String>,
    user_agent: Option<String>,
    runtime: tokio::runtime::Handle,
    signal: tokio::sync::watch::Receiver<bool>,
}

impl Transfer {
    // Workers run on blocking threads. Dropping the losing HTTP future also
    // interrupts stalled requests, without waiting for another data chunk.
    fn wait<T>(&self, operation: impl std::future::Future<Output = T>) -> Option<T> {
        let mut signal = self.signal.clone();
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = signal.wait_for(|cancelled| *cancelled) => None,
                result = operation => Some(result),
            }
        })
    }

    fn copy_response(
        &self,
        mut response: Response,
        output: &mut File,
        total: Option<u64>,
        limit: Option<u64>,
        report: &Report<'_>,
    ) -> Option<u64> {
        self.wait(async {
            let mut written = 0u64;
            while let Some(chunk) = response.chunk().await.ok()? {
                written = written.checked_add(chunk.len() as u64)?;
                if *self.signal.borrow() || limit.is_some_and(|max| written > max) {
                    return None;
                }
                output.write_all(&chunk).ok()?;
                report(chunk.len() as u64, total);
            }
            Some(written)
        })?
    }

    fn get(&self) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .get(self.url.clone())
            .header(ACCEPT_ENCODING, "identity");
        if let Some(cookie) = &self.cookie {
            request = request.header(COOKIE, cookie);
        }
        if let Some(user_agent) = &self.user_agent {
            request = request.header(USER_AGENT, user_agent);
        }
        request
    }

    fn parallel(
        &self,
        length: u64,
        etag: &str,
        target: &mut File,
        directory: &Path,
        report: &Report<'_>,
    ) -> Option<()> {
        let parts = std::thread::scope(|scope| {
            let workers: Vec<_> = ranges(length)
                .into_iter()
                .map(|(start, end)| {
                    scope.spawn(move || {
                        let request = self
                            .get()
                            .header(RANGE, format!("bytes={start}-{end}"))
                            .header(IF_RANGE, etag);
                        let response = self.wait(request.send())?.ok()?;
                        let expected = format!("bytes {start}-{end}/{length}");
                        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
                            || response.headers().get(CONTENT_RANGE)?.to_str().ok()? != expected
                            || strong_etag(&response).as_deref() != Some(etag)
                        {
                            return None;
                        }
                        let part_size = end - start + 1;
                        let mut part = tempfile::tempfile_in(directory).ok()?;
                        let size = self.copy_response(
                            response, &mut part, Some(length), Some(part_size), report,
                        )?;
                        if size != part_size {
                            return None;
                        }
                        part.rewind().ok()?;
                        Some(part)
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().ok().flatten())
                .collect::<Option<Vec<_>>>()
        })?;
        for mut part in parts {
            copy_counted(&mut part, target, None, &|_, _| {}, &self.signal).ok()?;
        }
        Some(())
    }
}

pub(crate) fn download(
    url: Url,
    suggested: Option<String>,
    cookie: Option<String>,
    user_agent: Option<String>,
    directory: &Path,
    report: &Report<'_>,
    signal: tokio::sync::watch::Receiver<bool>,
) -> Result<(tempfile::NamedTempFile, String), &'static str> {
    if !allowed_url(&url) {
        return Err("仅支持有效的 HTTP 或 HTTPS 下载链接。");
    }
    let client = Client::builder()
        .referer(false)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(3600))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10
                || !allowed_url(attempt.url())
                || (attempt
                    .previous()
                    .last()
                    .is_some_and(|url| url.scheme() == "https")
                    && attempt.url().scheme() != "https")
            {
                attempt.error("unsupported redirect")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|_| "无法启动下载。")?;
    let transfer = Transfer {
        client,
        url,
        cookie,
        user_agent,
        runtime: tokio::runtime::Handle::current(),
        signal,
    };
    // Retry a dropped GET once before reading any body. Both attempts remain cancellable.
    let send = || transfer.wait(transfer.get().send()).ok_or("下载已中断。");
    let response = match send()? {
        Err(e) if (e.is_connect() || e.is_request()) && !e.is_timeout() && !e.is_redirect() => {
            send()?
        }
        result => result,
    }
    .and_then(Response::error_for_status)
    .map_err(|_| "服务器拒绝下载或网络连接失败。")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("服务器没有返回完整文件。");
    }
    let name = suggested
        .filter(|name| !name.is_empty())
        .or_else(|| {
            response
                .headers()
                .get(CONTENT_DISPOSITION)?
                .to_str()
                .ok()?
                .split(';')
                .skip(1)
                .find_map(|item| {
                    let (key, value) = item.trim().split_once('=')?;
                    key.eq_ignore_ascii_case("filename")
                        .then(|| value.trim_matches('"').to_owned())
                })
        })
        .or_else(|| {
            response
                .url()
                .path_segments()?
                .next_back()
                .filter(|part| !part.is_empty())
                .map(|part| {
                    percent_encoding::percent_decode_str(part)
                        .decode_utf8_lossy()
                        .into_owned()
                })
        })
        .unwrap_or_default();
    if name.to_ascii_lowercase().ends_with(".apk")
        && response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
    {
        return Err("下载链接返回了网页，请确认登录状态或重新获取安装包链接。");
    }
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| "无法创建下载临时文件。")?;
    let length = response.content_length();
    report(0, length);
    if let (Some(length), Some(etag)) = (
        length.filter(|length| *length >= RANGE_THRESHOLD),
        strong_etag(&response),
    ) {
        if transfer
            .parallel(length, &etag, file.as_file_mut(), directory, report)
            .is_some()
        {
            return Ok((file, filename(&name)));
        }
        report(0, Some(length)); // Discard partial ranges before restarting.
        file.as_file_mut()
            .set_len(0)
            .and_then(|_| file.rewind())
            .map_err(|_| "无法重置下载文件。")?;
    }
    let actual = transfer
        .copy_response(response, file.as_file_mut(), length, length, report)
        .ok_or("文件下载中断或磁盘空间不足。")?;
    if length.is_some_and(|length| length != actual) {
        return Err("下载文件不完整。");
    }
    file.flush().map_err(|_| "无法保存下载文件。")?;
    Ok((file, filename(&name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_boundaries_cover_the_file_once() {
        assert_eq!(ranges(11), vec![(0, 2), (3, 5), (6, 8), (9, 10)]);
        assert_eq!(ranges(1), vec![(0, 0)]);
        assert!(ranges(0).is_empty());
    }

    #[test]
    fn filenames_stay_inside_download_directory() {
        assert_eq!(filename("../../evil.txt"), "_.._evil.txt");
        assert_eq!(filename("CON.txt"), "_CON.txt");
        assert_eq!(filename(""), "download");
        assert_eq!(filename("aéa.txt"), "aéa.txt");
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn filters_non_web_and_internal_origins() {
        for address in ["https://example.org", "http://192.168.1.5:8080/files"] {
            assert!(allowed_url(&Url::parse(address).unwrap()));
        }
        for address in [
            "file:///tmp/a",
            "javascript:void(0)",
            "https://user:password@example.org/",
            "http://tauri.localhost/",
            "http://localhost:1420/",
            "http://ipc.localhost/",
        ] {
            assert!(!allowed_url(&Url::parse(address).unwrap()));
        }
    }
}

#[test]
fn cancelled_merge_does_not_write_partial_output() {
    let (_, signal) = tokio::sync::watch::channel(true);
    let mut output = Vec::new();
    assert!(copy_counted(&b"part"[..], &mut output, None, &|_, _| {}, &signal).is_err());
    assert!(output.is_empty());
}
