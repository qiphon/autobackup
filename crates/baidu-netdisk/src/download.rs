use crate::{BaiduClient, Error, decode, endpoint, netdisk_response, send};
use serde::Deserialize;
use std::io::Write;
use url::Url;

#[cfg(test)]
mod tests {
    use super::*;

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

fn within_directory(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory)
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
        let result: FileList<Entry> = decode(
            netdisk_response(
                self.http
                    .get(endpoint(&self.netdisk, "/rest/2.0/xpan/file")?)
                    .query(&[
                        ("method", "list"),
                        ("access_token", token),
                        ("dir", directory),
                        ("start", &offset.to_string()),
                        ("limit", "100"),
                        ("order", "time"),
                        ("desc", "1"),
                    ]),
                "list",
            )?,
            "list",
        )?;
        let has_more = result.list.len() == 100;
        Ok((
            result
                .list
                .into_iter()
                .filter(|file| file.isdir == 0 && within_directory(&file.path, directory))
                .map(|file| crate::RemoteFile {
                    fs_id: file.fs_id,
                    path: file.path,
                    size: file.size,
                })
                .collect(),
            has_more,
        ))
    }

    pub fn download_file_backup(
        &self,
        token: &str,
        directory: &str,
        id: u64,
        output: &mut impl Write,
    ) -> Result<String, Error> {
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
        for _ in 0..6 {
            let response = send(
                self.http
                    .get(link.clone())
                    .timeout(std::time::Duration::from_secs(3600))
                    .header("User-Agent", "pan.baidu.com"),
            )?;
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
            let tag = response
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .filter(|v| v.starts_with('"') && v.ends_with('"'));
            let checksum = entry
                .md5
                .as_deref()
                .filter(|v| v.len() == 32 && v.bytes().all(|c| c.is_ascii_hexdigit()));
            if tag.is_some() || checksum.is_some() {
                let mut hash = md5::Context::new();
                if crate::parallel_download(
                    || {
                        self.http
                            .get(link.clone())
                            .timeout(std::time::Duration::from_secs(3600))
                            .header("User-Agent", "pan.baidu.com")
                    },
                    entry.size,
                    tag,
                    output,
                    |bytes| hash.consume(bytes),
                )? {
                    if let Some(sum) = checksum
                        && !sum.eq_ignore_ascii_case(&format!("{:x}", hash.finalize()))
                    {
                        return Err(Error::Protocol("download checksum"));
                    }
                    return Ok(entry.path);
                }
            }
            let size = std::io::copy(
                &mut std::io::Read::take(response, entry.size.saturating_add(1)),
                output,
            )?;
            if size != entry.size {
                return Err(Error::Protocol("download file size"));
            }
            return Ok(entry.path);
        }
        Err(Error::Protocol("too many download redirects"))
    }
}
