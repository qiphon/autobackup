use crate::{BaiduClient, Error, decode, endpoint, netdisk_response};
use reqwest::blocking::multipart::{Form, Part};
use serde::Deserialize;
use std::{
    collections::HashSet,
    io::{Read, Seek, SeekFrom},
};

const FILE_API: &str = "/rest/2.0/xpan/file";
const PART_API: &str = "/rest/2.0/pcs/superfile2";
const MAX_BUFFER_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct RemoteFile {
    pub fs_id: u64,
    pub path: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct Prepared {
    #[serde(default)]
    return_type: u8,
    #[serde(default)]
    uploadid: String,
    block_list: Option<Vec<usize>>,
}

#[derive(Deserialize)]
struct UploadedPart {
    md5: String,
}

impl BaiduClient {
    /// Upload a seekable, stable source. The destination parent directory must already exist.
    /// The caller selects a part size supported by its Baidu application and account.
    pub fn upload(
        &self,
        access_token: &str,
        path: &str,
        source: &mut (impl Read + Seek),
        part_size: usize,
    ) -> Result<RemoteFile, Error> {
        if access_token.is_empty() {
            return Err(Error::InvalidInput("access token"));
        }
        let segments = path
            .strip_prefix("/apps/")
            .ok_or(Error::InvalidInput("Netdisk path"))?;
        if !segments.contains('/')
            || segments
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            || path.contains('\\')
            || path.chars().any(char::is_control)
        {
            return Err(Error::InvalidInput("Netdisk path"));
        }
        if !(1..=MAX_BUFFER_BYTES).contains(&part_size) {
            return Err(Error::InvalidInput("part size"));
        }

        let size = source.seek(SeekFrom::End(0))?;
        if size == 0 {
            return Err(Error::InvalidInput("empty file"));
        }
        source.rewind()?;
        let mut buffer = vec![0; (part_size as u64).min(size) as usize];
        let mut checksums = Vec::new();
        let mut remaining = size;
        while remaining > 0 {
            let len = remaining.min(buffer.len() as u64) as usize;
            source.read_exact(&mut buffer[..len])?;
            checksums.push(checksum(&buffer[..len]));
            remaining -= len as u64;
        }

        let block_list = serde_json::to_string(&checksums).expect("serializable checksums");
        let size_string = size.to_string();
        let prepared = netdisk_response(
            self.http
                .post(endpoint(&self.netdisk, FILE_API)?)
                .query(&[("method", "precreate"), ("access_token", access_token)])
                .form(&[
                    ("path", path),
                    ("size", &size_string),
                    ("isdir", "0"),
                    ("autoinit", "1"),
                    ("rtype", "0"),
                    ("block_list", &block_list),
                ]),
            "precreate",
        )?;
        let response: Prepared = decode(prepared.clone(), "precreate")?;
        if response.return_type == 2 && response.uploadid.is_empty() {
            return confirm_file(decode(prepared, "precreate file metadata")?, path, size);
        }
        let parts = response
            .block_list
            .ok_or(Error::Protocol("precreate block list"))?;
        let unique: HashSet<_> = parts.iter().copied().collect();
        if response.uploadid.is_empty()
            || unique.len() != parts.len()
            || parts.iter().any(|&index| index >= checksums.len())
        {
            return Err(Error::Protocol("precreate part indexes or upload ID"));
        }

        drop(buffer);
        for index in parts {
            let offset = index as u64 * part_size as u64;
            source.seek(SeekFrom::Start(offset))?;
            let len = (size - offset).min(part_size as u64) as usize;
            let mut bytes = vec![0; len];
            source.read_exact(&mut bytes)?;
            let expected = &checksums[index];
            if &checksum(&bytes) != expected {
                return Err(Error::InvalidInput("file changed during upload"));
            }
            let uploaded: UploadedPart = decode(
                netdisk_response(
                    self.http
                        .post(endpoint(&self.upload, PART_API)?)
                        .query(&[
                            ("method", "upload"),
                            ("access_token", access_token),
                            ("type", "tmpfile"),
                            ("path", path),
                            ("uploadid", &response.uploadid),
                            ("partseq", &index.to_string()),
                        ])
                        .multipart(Form::new().part("file", Part::bytes(bytes).file_name("part"))),
                    "superfile2",
                )?,
                "superfile2",
            )?;
            if !uploaded.md5.eq_ignore_ascii_case(expected) {
                return Err(Error::Protocol("uploaded part checksum"));
            }
        }

        let created = netdisk_response(
            self.http
                .post(endpoint(&self.netdisk, FILE_API)?)
                .query(&[("method", "create"), ("access_token", access_token)])
                .form(&[
                    ("path", path),
                    ("size", &size_string),
                    ("isdir", "0"),
                    ("rtype", "0"),
                    ("uploadid", &response.uploadid),
                    ("block_list", &block_list),
                ]),
            "create",
        )?;
        confirm_file(decode(created, "create")?, path, size)
    }
}

fn checksum(bytes: &[u8]) -> String {
    format!("{:x}", md5::compute(bytes))
}

fn confirm_file(file: RemoteFile, path: &str, size: u64) -> Result<RemoteFile, Error> {
    if file.fs_id == 0 || file.path != path || file.size != size {
        return Err(Error::Protocol("target file metadata"));
    }
    Ok(file)
}
