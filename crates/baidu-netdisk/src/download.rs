mod manage;
pub use manage::DriveAction;
pub mod playback;
use crate::{BaiduClient, Error, decode, endpoint, netdisk_response, send};
use serde::Deserialize;
use std::{io::Write, time::Duration};
use url::Url;

#[derive(Deserialize)]
struct FileList<T> {
    list: Vec<T>,
}

#[derive(Deserialize)]
struct Entry {
    fs_id: u64,
    path: String,
    size: u64,
    isdir: u8,
    #[serde(default)]
    thumbs: serde_json::Value,
}

#[derive(Deserialize)]
struct Metadata {
    fs_id: u64,
    path: String,
    size: u64,
    dlink: String,
    md5: Option<String>,
}

fn permitted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            ["baidu.com", "baidupcs.com"].iter().any(|domain| {
                host == *domain
                    || host
                        .strip_suffix(domain)
                        .is_some_and(|prefix| prefix.ends_with('.'))
            })
        })
}

fn thumbnail_url(item: &serde_json::Value, directory: &str, id: u64) -> Option<Url> {
    if item["fs_id"].as_u64()? != id
        || item["isdir"].as_u64()? != 0
        || !within_directory(item["path"].as_str()?, directory)
    {
        return None;
    }
    signed_thumbnail(&item["thumbs"])
}

// An opaque, validated URL. Never serialized to the WebView.
pub struct Thumbnail(Url);

fn signed_thumbnail(thumbs: &serde_json::Value) -> Option<Url> {
    ["url2", "url3", "url1", "url0"].iter().find_map(|key| {
        let mut url = Url::parse(thumbs[*key].as_str()?).ok()?;
        if url.scheme() == "http" {
            url.set_scheme("https").ok()?;
        }
        permitted(&url).then_some(url)
    })
}

fn within_directory(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory.trim_end_matches('/'))
        .and_then(|suffix| suffix.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains('/') && !matches!(name, "." | ".."))
}

impl BaiduClient {
    pub fn list_file_backups(
        &self,
        token: &str,
        directory: &str,
        offset: usize,
    ) -> Result<(Vec<crate::RemoteFile>, bool), Error> {
        let (items, more) = self.list_page(token, directory, offset, false)?;
        Ok((
            items
                .into_iter()
                .filter(|item| !item.folder)
                .map(|item| crate::RemoteFile {
                    fs_id: item.fs_id,
                    path: item.path,
                    size: item.size,
                })
                .collect(),
            more,
        ))
    }

    pub fn list_drive(
        &self,
        token: &str,
        directory: &str,
        offset: usize,
    ) -> Result<(Vec<DriveItem>, bool), Error> {
        self.list_page(token, directory, offset, true)
    }

    fn list_page(
        &self,
        token: &str,
        directory: &str,
        offset: usize,
        thumbnails: bool,
    ) -> Result<(Vec<DriveItem>, bool), Error> {
        validate_directory(directory)?;
        let request = self
            .http
            .get(endpoint(&self.netdisk, "/rest/2.0/xpan/file")?)
            .query(&[
                ("method", "list"),
                ("access_token", token),
                ("dir", directory),
                ("start", &offset.to_string()),
                ("limit", "100"),
                ("order", "time"),
                ("desc", "1"),
            ]);
        let request = if thumbnails {
            request.query(&[("web", "web")])
        } else {
            request
        };
        let result: FileList<Entry> = decode(netdisk_response(request, "list")?, "list")?;
        let has_more = result.list.len() == 100;
        let items = result
            .list
            .into_iter()
            .filter(|file| within_directory(&file.path, directory))
            .map(|file| DriveItem {
                name: file.path.rsplit('/').next().unwrap_or_default().to_owned(),
                id: file.fs_id.to_string(),
                fs_id: file.fs_id,
                path: file.path,
                size: file.size,
                folder: file.isdir != 0,
                thumbnail: if file.isdir == 0 {
                    signed_thumbnail(&file.thumbs).map(Thumbnail)
                } else {
                    None
                },
            })
            .collect();
        Ok((items, has_more))
    }

    pub fn thumbnail(&self, token: &str, directory: &str, id: u64) -> Result<Vec<u8>, Error> {
        let timeout = std::time::Duration::from_secs(12);
        validate_directory(directory)?;
        let metadata = netdisk_response(
            self.http
                .get(endpoint(&self.netdisk, "/rest/2.0/xpan/multimedia")?)
                .timeout(timeout)
                .query(&[
                    ("method", "filemetas"),
                    ("access_token", token),
                    ("fsids", &format!("[{id}]")),
                    ("thumb", "1"),
                ]),
            "filemetas",
        )?;
        let url = thumbnail_url(&metadata["list"][0], directory, id)
            .ok_or(Error::Protocol("missing thumbnail"))?;
        self.fetch_thumbnail(Thumbnail(url))
    }

    pub fn fetch_thumbnail(&self, Thumbnail(mut url): Thumbnail) -> Result<Vec<u8>, Error> {
        use std::io::Read;
        const LIMIT: u64 = 512 * 1024;
        let timeout = std::time::Duration::from_secs(12);
        // Only follow the signed thumbnail URL. Never give the WebView a token or fetch the original.
        for _ in 0..4 {
            let response = send(
                self.http
                    .get(url.clone())
                    .timeout(timeout)
                    .header("User-Agent", "pan.baidu.com")
                    .header("Referer", "https://pan.baidu.com/"),
            )?;
            if response.status().is_redirection() {
                url = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| url.join(v).ok())
                    .filter(permitted)
                    .ok_or(Error::Protocol("thumbnail redirect"))?;
                continue;
            }
            if !response.status().is_success()
                || response.content_length().is_some_and(|n| n > LIMIT)
            {
                return Err(Error::Protocol("thumbnail response"));
            }
            let mut bytes = Vec::new();
            response.take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT
                || !(bytes.starts_with(b"\xff\xd8\xff")
                    || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                    || bytes.starts_with(b"GIF8")
                    || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")))
            {
                return Err(Error::Protocol("invalid thumbnail"));
            }
            return Ok(bytes);
        }
        Err(Error::Protocol("too many thumbnail redirects"))
    }

    pub fn drive_source(
        &self,
        token: &str,
        directory: &str,
        id: u64,
    ) -> Result<DriveSource, Error> {
        validate_directory(directory)?;
        let result: FileList<Metadata> = decode(
            netdisk_response(
                self.http
                    .get(endpoint(&self.netdisk, "/rest/2.0/xpan/multimedia")?)
                    .query(&[
                        ("method", "filemetas"),
                        ("access_token", token),
                        ("fsids", &format!("[{id}]")),
                        ("dlink", "1"),
                    ]),
                "filemetas",
            )?,
            "filemetas",
        )?;
        let entry = result
            .list
            .into_iter()
            .find(|entry| entry.fs_id == id && within_directory(&entry.path, directory))
            .ok_or(Error::Protocol("backup file metadata"))?;
        let mut link = Url::parse(&entry.dlink).map_err(|_| Error::Protocol("download URL"))?;
        if !permitted(&link) {
            return Err(Error::Protocol("download URL"));
        }
        link.query_pairs_mut().append_pair("access_token", token);
        Ok(DriveSource { entry, link })
    }

    fn open_source(
        &self,
        source: &DriveSource,
        range: Option<(u64, u64)>,
        timeout: Duration,
    ) -> Result<(Url, reqwest::blocking::Response), Error> {
        let mut link = source.link.clone();
        for _ in 0..6 {
            let request = self
                .http
                .get(link.clone())
                .timeout(timeout)
                .header("User-Agent", "pan.baidu.com");
            let response = send(if let Some((start, end)) = range {
                request
                    .header("Accept-Encoding", "identity")
                    .header("Range", format!("bytes={start}-{end}"))
            } else {
                request
            })?;
            if response.status().is_redirection() {
                link = response
                    .headers()
                    .get("location")
                    .and_then(|header| header.to_str().ok())
                    .and_then(|location| link.join(location).ok())
                    .filter(permitted)
                    .ok_or(Error::Protocol("download redirect"))?;
                continue;
            }
            if !response.status().is_success() {
                return Err(Error::Http(response.status().as_u16()));
            }
            return Ok((link, response));
        }
        Err(Error::Protocol("too many download redirects"))
    }

    /// One byte beyond the display limit tells the decoder whether a final
    /// partial character should be discarded. Never buffer a whole large log,
    /// even on CDNs that return 200 and ignore Range.
    pub fn text_prefix(&self, source: &DriveSource) -> Result<Vec<u8>, Error> {
        use std::io::Read;
        let size = source.size();
        if size == 0 {
            return Ok(Vec::new());
        }
        let count = size.min(1024 * 1024 + 1);
        let (_, response) = self.open_source(
            source,
            (count < size).then_some((0, count - 1)),
            Duration::from_secs(25),
        )?;
        if response.status().as_u16() == 206 {
            let expected = format!("bytes 0-{}/{size}", count - 1);
            if response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                != Some(expected.as_str())
            {
                return Err(Error::Protocol("text range"));
            }
        } else if response.status().as_u16() != 200 {
            return Err(Error::Protocol("text response"));
        }
        let mut bytes = Vec::new();
        response.take(count).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != count {
            return Err(Error::Protocol("text length"));
        }
        Ok(bytes)
    }

    pub fn media_bytes(
        &self,
        source: &DriveSource,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>, Error> {
        use std::io::Read;
        let size = source.size();
        if start > end || end >= size || end - start >= 32 * 1024 * 1024 {
            return Err(Error::InvalidInput("media range"));
        }
        let partial = start != 0 || end + 1 != size;
        let (_, response) = self.open_source(
            source,
            partial.then_some((start, end)),
            Duration::from_secs(3600),
        )?;
        if partial || response.status().as_u16() == 206 {
            let expected = format!("bytes {start}-{end}/{size}");
            if response.status().as_u16() != 206
                || response
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    != Some(expected.as_str())
            {
                return Err(Error::Protocol("media range"));
            }
        }
        let mut bytes = Vec::new();
        response.take(end - start + 2).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != end - start + 1 {
            return Err(Error::Protocol("media length"));
        }
        Ok(bytes)
    }

    pub fn download_file_backup(
        &self,
        token: &str,
        directory: &str,
        id: u64,
        output: &mut impl Write,
    ) -> Result<String, Error> {
        let source = self.drive_source(token, directory, id)?;
        self.download_source(&source, output)?;
        Ok(source.entry.path)
    }

    fn download_source(&self, source: &DriveSource, output: &mut impl Write) -> Result<(), Error> {
        use std::io::Read;
        let size = source.size();
        let checksum = source
            .entry
            .md5
            .as_deref()
            .filter(|v| v.len() == 32 && v.bytes().all(|c| c.is_ascii_hexdigit()));
        let mut hash = checksum.map(|_| md5::Context::new());
        let mut record = |bytes: &[u8]| {
            if let Some(hash) = &mut hash {
                hash.consume(bytes);
            }
        };

        // A one-byte probe resolves the signed CDN URL and validates range
        // support without parking an unused full GET alongside the workers.
        // If a redirector ignores Range, consume its 200 response directly.
        // The probe can become the full body. RequestBuilder::timeout
        // covers the entire response, so cap only confirmed ranges.
        let timeout = Duration::from_secs(3600);
        let mut full = None;
        let mut complete = false;
        if size >= crate::ranges::MIN_PARALLEL {
            match self.open_source(source, Some((0, 0)), timeout) {
                Ok((_, response)) if response.status() == 200 => full = Some(response),
                Ok((link, mut response)) if response.status() == 206 => {
                    let tag = response
                        .headers()
                        .get("etag")
                        .and_then(|v| v.to_str().ok())
                        .filter(|v| crate::ranges::strong_tag(v))
                        .map(str::to_owned);
                    let mut probe = [0];
                    if (tag.is_some() || checksum.is_some())
                        && crate::ranges::valid_range(&response, 0, 0, size)
                        && response.read_exact(&mut probe).is_ok()
                        && matches!(response.read(&mut [0]), Ok(0))
                    {
                        drop(response);
                        // Scale the existing 60 s/MiB deadline so slow CDNs
                        // can finish a larger part without forced restarts.
                        let timeout = crate::ranges::part_timeout(size);
                        complete = crate::ranges::download_ranges(
                            || {
                                self.http
                                    .get(link.clone())
                                    .timeout(timeout)
                                    .header("User-Agent", "pan.baidu.com")
                            },
                            size,
                            tag.as_deref(),
                            Some(probe[0]),
                            output,
                            &mut record,
                        )?;
                    }
                }
                // Some redirectors explicitly reject Range. Follow the
                // original authenticated redirect chain again without it.
                Err(Error::Http(400 | 403 | 405 | 416 | 501)) => {}
                Err(e) => return Err(e),
                _ => return Err(Error::Protocol("download response")),
            }
        }

        if !complete {
            let mut response = match full {
                Some(response) => response,
                None => self.open_source(source, None, timeout)?.1,
            };
            if !crate::ranges::valid_full(&response, size) {
                return Err(Error::Protocol("download file size"));
            }
            let mut buf = vec![0; 128 * 1024];
            let mut remaining = size;
            loop {
                let n = response.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                remaining = remaining
                    .checked_sub(n as u64)
                    .ok_or(Error::Protocol("download file size"))?;
                output.write_all(&buf[..n])?;
                record(&buf[..n]);
            }
            if remaining != 0 {
                return Err(Error::Protocol("download file size"));
            }
        }
        if let (Some(expected), Some(hash)) = (checksum, hash)
            && !expected.eq_ignore_ascii_case(&format!("{:x}", hash.finalize()))
        {
            return Err(Error::Protocol("download checksum"));
        }
        Ok(())
    }
}

fn validate_directory(directory: &str) -> Result<(), Error> {
    if directory != "/"
        && (!directory.starts_with('/')
            || directory.contains('\\')
            || directory[1..]
                .split('/')
                .any(|part| matches!(part, "" | "." | "..") || part.chars().any(char::is_control)))
    {
        return Err(Error::InvalidInput("directory"));
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub struct DriveItem {
    pub id: String,
    pub name: String,
    pub folder: bool,
    #[serde(skip)]
    pub thumbnail: Option<Thumbnail>,
    pub size: u64,
    #[serde(skip)]
    fs_id: u64,
    #[serde(skip)]
    path: String,
}

// The authenticated URL must never be serialized or logged.
pub struct DriveSource {
    entry: Metadata,
    link: Url,
}
impl DriveSource {
    pub fn size(&self) -> u64 {
        self.entry.size
    }
    pub fn path(&self) -> &str {
        &self.entry.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_is_scoped_to_the_requested_file_and_baidu() {
        let item = serde_json::json!({"fs_id":9,"path":"/相册/a.jpg","isdir":0,"thumbs":{
            "url1":"https://baidu.com.invalid/image",
            "url2":"http://thumbnail0.baidupcs.com/thumbnail/file?size=small"
        }});
        assert_eq!(
            thumbnail_url(&item, "/相册", 9).unwrap().as_str(),
            "https://thumbnail0.baidupcs.com/thumbnail/file?size=small"
        );
        assert!(thumbnail_url(&item, "/相册", 10).is_none());
        assert!(thumbnail_url(&item, "/", 9).is_none());
        let mut bad = item.clone();
        bad["isdir"] = 1.into();
        assert!(thumbnail_url(&bad, "/相册", 9).is_none());
        bad["isdir"] = 0.into();
        bad["thumbs"]["url2"] = "https://untrusted.invalid/a".into();
        assert!(thumbnail_url(&bad, "/相册", 9).is_none());
    }

    #[test]
    fn missing_thumbnail_does_not_download_the_original() {
        let mut server = mockito::Server::new();
        let mut client = BaiduClient::new().unwrap();
        client.netdisk = Url::parse(&server.url()).unwrap();
        let meta = server.mock("GET","/rest/2.0/xpan/multimedia")
            .match_query(mockito::Matcher::AllOf(vec![
                mockito::Matcher::UrlEncoded("method".into(),"filemetas".into()),
                mockito::Matcher::UrlEncoded("thumb".into(),"1".into()),
                mockito::Matcher::UrlEncoded("fsids".into(),"[9]".into()),
            ]))
            .with_body(r#"{"errno":0,"list":[{"fs_id":9,"path":"/a.jpg","isdir":0,"dlink":"https://d.pcs.baidu.com/file"}]}"#)
            .create();
        assert!(matches!(
            client.thumbnail("token", "/", 9),
            Err(Error::Protocol("missing thumbnail"))
        ));
        meta.assert();
    }

    #[test]
    fn delete_checks_identity_and_item_result() {
        let mut server = mockito::Server::new();
        let mut client = BaiduClient::new().unwrap();
        client.netdisk = Url::parse(&server.url()).unwrap();
        let meta = server
            .mock("GET", "/rest/2.0/xpan/multimedia")
            .match_query(mockito::Matcher::Any)
            .with_body(r#"{"errno":0,"list":[{"fs_id":42,"path":"/a b","size":8,"isdir":0}]}"#)
            .expect(4)
            .create();
        assert!(client.delete_drive_file("token", "/", 43, "a b").is_err());
        assert!(client.delete_drive_file("token", "/", 42, "other").is_err());
        assert!(
            client
                .delete_drive_file("token", "/", 42, "../a b")
                .is_err()
        );
        for code in [0, -9] {
            let post = server
                .mock("POST", "/rest/2.0/xpan/file")
                .match_query(mockito::Matcher::UrlEncoded(
                    "opera".into(),
                    "delete".into(),
                ))
                .match_body(mockito::Matcher::UrlEncoded(
                    "filelist".into(),
                    r#"["/a b"]"#.into(),
                ))
                .with_body(serde_json::json!({"errno":0,"info":[{"errno":code}]}).to_string())
                .create();
            assert_eq!(
                client.delete_drive_file("token", "/", 42, "a b").is_ok(),
                code == 0
            );
            post.assert();
            post.remove();
        }
        meta.assert();
        meta.remove();
        let folder = server
            .mock("GET", "/rest/2.0/xpan/multimedia")
            .match_query(mockito::Matcher::Any)
            .with_body(r#"{"errno":0,"list":[{"fs_id":42,"path":"/a b","size":0,"isdir":1}]}"#)
            .create();
        assert!(matches!(
            client.delete_drive_file("token", "/", 42, "a b"),
            Err(Error::InvalidInput(_))
        ));
        folder.assert();
    }

    #[test]
    fn delete_folder_requires_exact_child_and_type() {
        let mut server = mockito::Server::new();
        let mut client = BaiduClient::new().unwrap();
        client.netdisk = Url::parse(&server.url()).unwrap();
        let remove = |name| client.delete_drive_item("token", "/相册", 42, name, true);
        for invalid in ["", ".", "..", "子/目录", "/"] {
            assert!(matches!(remove(invalid), Err(Error::InvalidInput(_))));
        }
        for isdir in [0, 1] {
            let meta = server.mock("GET", "/rest/2.0/xpan/multimedia")
                .match_query(mockito::Matcher::Any)
                .with_body(serde_json::json!({"errno":0,"list":[{"fs_id":42,"path":"/相册/旅行 & 家人","size":0,"isdir":isdir}]}).to_string())
                .create();
            let post = server
                .mock("POST", "/rest/2.0/xpan/file")
                .match_query(mockito::Matcher::UrlEncoded(
                    "opera".into(),
                    "delete".into(),
                ))
                .match_body(mockito::Matcher::UrlEncoded(
                    "filelist".into(),
                    r#"["/相册/旅行 & 家人"]"#.into(),
                ))
                .with_body(r#"{"errno":0,"info":[{"errno":0}]}"#)
                .expect(isdir)
                .create();
            assert_eq!(remove("旅行 & 家人").is_ok(), isdir == 1);
            meta.assert();
            post.assert();
            meta.remove();
            post.remove();
        }
    }

    fn source(server: &mockito::Server, size: usize, md5: Option<String>) -> DriveSource {
        DriveSource {
            entry: Metadata {
                fs_id: 1,
                path: "/data.bin".into(),
                size: size as u64,
                dlink: String::new(),
                md5,
            },
            link: Url::parse(&format!("{}/file", server.url())).unwrap(),
        }
    }

    #[test]
    fn download_reuses_probe_and_verifies_digest_without_a_strong_etag() {
        let mut server = mockito::Server::new();
        let data: Vec<_> = (0..crate::ranges::MIN_PARALLEL)
            .map(|i| ((i + 7) % 251) as u8)
            .collect();
        let size = data.len();
        let client = BaiduClient::new().unwrap();
        let probe = server
            .mock("GET", "/file")
            .match_header("range", "bytes=0-0")
            .with_status(206)
            .with_header("content-range", &format!("bytes 0-0/{size}"))
            .with_header("etag", "W/\"weak\"")
            .with_body(&data[..1])
            .create();
        let mut ranges = Vec::new();
        // The probe contributes byte zero. No successful range repeats it.
        for (from, end) in [(1, size / 2), (size / 2, size)] {
            let range = format!("{from}-{}", end - 1);
            ranges.push(
                server
                    .mock("GET", "/file")
                    .match_header("range", format!("bytes={range}").as_str())
                    .match_header("if-range", mockito::Matcher::Missing)
                    .with_status(206)
                    .with_header("content-range", &format!("bytes {range}/{size}"))
                    .with_body(&data[from..end])
                    .create(),
            );
        }
        let item = source(&server, size, Some(format!("{:x}", md5::compute(&data))));
        let mut out = Vec::new();
        client.download_source(&item, &mut out).unwrap();
        assert_eq!(out, data);
        probe.assert();
        for part in ranges {
            part.assert();
        }
    }

    #[test]
    fn rejected_ranges_do_not_prepend_the_probe_to_a_fresh_full_get() {
        let mut server = mockito::Server::new();
        let size = crate::ranges::MIN_PARALLEL as usize;
        let probe = server
            .mock("GET", "/file")
            .match_header("range", "bytes=0-0")
            .with_status(206)
            .with_header("etag", "\"v1\"")
            .with_header("content-range", &format!("bytes 0-0/{size}"))
            .with_body("a")
            .create();
        let refused = server
            .mock("GET", "/file")
            .match_header("if-range", "\"v1\"")
            .with_status(416)
            .expect_at_least(1)
            .create();
        let full = server
            .mock("GET", "/file")
            .match_header("range", mockito::Matcher::Missing)
            .with_header("etag", "\"v2\"")
            .with_body(vec![b'b'; size])
            .create();
        let item = source(&server, size, None);
        let mut out = Vec::new();
        BaiduClient::new()
            .unwrap()
            .download_source(&item, &mut out)
            .unwrap();
        probe.assert();
        refused.assert();
        full.assert();
        assert_eq!(out.len(), size);
        assert!(out.iter().all(|&v| v == b'b'));
    }

    #[test]
    fn download_handles_ignored_or_rejected_probes_and_missing_validators() {
        let mut server = mockito::Server::new();
        let data = vec![b'a'; crate::ranges::MIN_PARALLEL as usize];
        let size = data.len();
        let client = BaiduClient::new().unwrap();
        let item = source(&server, size, None);
        for status in [200, 206, 403, 416] {
            let probe = server
                .mock("GET", "/file")
                .match_header("range", "bytes=0-0")
                .with_status(status);
            let probe = if status == 200 {
                probe.with_body(&data[..])
            } else {
                probe
                    .with_header("content-range", &format!("bytes 0-0/{size}"))
                    .with_body(&data[..1])
            }
            .create();
            let full = server
                .mock("GET", "/file")
                .match_header("range", mockito::Matcher::Missing)
                .with_body(&data[..])
                .expect(usize::from(status != 200))
                .create();
            let mut out = Vec::new();
            client.download_source(&item, &mut out).unwrap();
            assert_eq!(out, data);
            probe.assert();
            full.assert();
            server.reset();
        }
    }

    #[test]
    fn ignored_probe_requires_a_valid_whole_body() {
        let mut server = mockito::Server::new();
        let data = vec![b'a'; crate::ranges::MIN_PARALLEL as usize];
        let client = BaiduClient::new().unwrap();
        let item = source(&server, data.len(), None);
        for (header, value) in [
            ("content-range", "bytes 0-0/1048576"),
            ("content-encoding", "gzip"),
        ] {
            let response = server
                .mock("GET", "/file")
                .match_header("range", "bytes=0-0")
                .with_header(header, value)
                .with_body(&data[..])
                .create();
            let mut out = Vec::new();
            assert!(client.download_source(&item, &mut out).is_err());
            assert!(out.is_empty());
            response.assert();
            server.reset();
        }
    }

    #[test]
    fn small_download_skips_ranges_and_checks_length_and_digest() {
        let mut server = mockito::Server::new();
        let client = BaiduClient::new().unwrap();
        for (body, expected, valid) in [
            ("", "", true),
            ("abc", "abc", true),
            ("ab", "abc", false),
            ("abd", "abc", false),
        ] {
            let file = server
                .mock("GET", "/file")
                .match_header("range", mockito::Matcher::Missing)
                .with_body(body)
                .create();
            let item = source(
                &server,
                expected.len(),
                Some(format!("{:x}", md5::compute(expected))),
            );
            let mut out = Vec::new();
            assert_eq!(client.download_source(&item, &mut out).is_ok(), valid);
            if valid {
                assert_eq!(out, expected.as_bytes());
            }
            file.assert();
            server.reset();
        }
    }

    #[test]
    fn text_reads_only_a_prefix_even_when_the_cdn_ignores_range() {
        let mut server = mockito::Server::new();
        let source = DriveSource {
            entry: Metadata {
                fs_id: 1,
                path: "/test.log".into(),
                size: 2 * 1024 * 1024,
                dlink: String::new(),
                md5: None,
            },
            link: Url::parse(&format!("{}/log", server.url())).unwrap(),
        };
        let client = BaiduClient::new().unwrap();
        for (status, start) in [(200, 0), (206, 0), (206, 1)] {
            let response = server
                .mock("GET", "/log")
                .match_header("range", "bytes=0-1048576")
                .with_status(status)
                .with_header("content-range", &format!("bytes {start}-1048576/2097152"))
                .with_body(vec![b'x'; if status == 200 { 2097152 } else { 1048577 }])
                .create();
            let result = client.text_prefix(&source);
            if start == 0 {
                assert_eq!(result.unwrap().len(), 1048577);
            } else {
                assert!(result.is_err());
            }
            response.assert();
            server.reset();
        }
    }

    #[test]
    fn playback_requires_the_requested_bytes_and_bounds() {
        let mut server = mockito::Server::new();
        let source = DriveSource {
            entry: Metadata {
                fs_id: 1,
                path: "/a.mp4".into(),
                size: 8,
                dlink: String::new(),
                md5: None,
            },
            link: Url::parse(&format!("{}/video", server.url())).unwrap(),
        };
        let client = BaiduClient::new().unwrap();
        for (status, range, data, valid) in [
            (206, "bytes 2-4/8", "abc", true),
            (206, "bytes 0-2/8", "abc", false),
            (206, "bytes 2-4/8", "ab", false),
            (200, "bytes 2-4/8", "abc", false),
        ] {
            let stream = server
                .mock("GET", "/video")
                .match_header("range", "bytes=2-4")
                .match_header("user-agent", "pan.baidu.com")
                .with_status(status)
                .with_header("content-range", range)
                .with_body(data)
                .create();
            let result = client.media_bytes(&source, 2, 4);
            assert_eq!(result.is_ok(), valid);
            if valid {
                assert_eq!(result.unwrap(), b"abc");
            }
            stream.assert();
            server.reset();
        }
        assert!(client.media_bytes(&source, 5, 8).is_err());
    }

    #[test]
    fn restricts_download_links_and_redirects_to_baidu() {
        for url in [
            "https://d.pcs.baidu.com/file",
            "https://cdn.baidupcs.com/file",
        ] {
            assert!(permitted(&Url::parse(url).unwrap()));
        }
        for url in [
            "http://d.pcs.baidu.com/file",
            "https://pcs.baidu.com.example.org/file",
            "https://foo:bar@d.pcs.baidu.com/file",
            "https://d.pcs.baidu.com:1234/file",
        ] {
            assert!(!permitted(&Url::parse(url).unwrap()));
        }
    }
}
