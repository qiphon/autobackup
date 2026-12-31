use super::{Entry, FileList, validate_directory, within_directory};
use crate::{BaiduClient, Error, decode, directory::valid_new_name, endpoint, netdisk_response};
use serde_json::{Value, json};

/// A single synchronous Netdisk operation. Never replace a conflicting target.
#[derive(Clone, Copy, Debug)]
pub enum DriveAction<'a> {
    Copy {
        destination: &'a str,
        new_name: &'a str,
    },
    Move {
        destination: &'a str,
    },
    Rename {
        new_name: &'a str,
    },
    Delete,
}

fn child_path(directory: &str, name: &str) -> String {
    format!("{}/{}", directory.trim_end_matches('/'), name)
}

impl DriveAction<'_> {
    fn filelist(
        self,
        directory: &str,
        name: &str,
        path: &str,
        folder: bool,
    ) -> Result<(&'static str, Value), Error> {
        let (operation, destination, new_name) = match self {
            Self::Copy {
                destination,
                new_name,
            } => ("copy", Some(destination), new_name),
            Self::Move { destination } => ("move", Some(destination), name),
            Self::Rename { new_name } => ("rename", None, new_name),
            Self::Delete => return Ok(("delete", json!([path]))),
        };
        // Preserve existing remote names, even when a new name would be invalid.
        if new_name != name && !valid_new_name(new_name) {
            return Err(Error::InvalidInput("file name"));
        }
        if destination.unwrap_or(directory) == directory && new_name == name {
            return Err(Error::InvalidInput("same path"));
        }
        let Some(dest) = destination else {
            return Ok((operation, json!([{"path": path, "newname": new_name}])));
        };
        validate_directory(dest)?;
        if folder
            && dest
                .strip_prefix(path)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
        {
            return Err(Error::InvalidInput("recursive destination"));
        }
        Ok((
            operation,
            json!([{"path": path, "dest": dest, "newname": new_name}]),
        ))
    }
}

impl BaiduClient {
    pub fn create_drive_folder(
        &self,
        token: &str,
        directory: &str,
        name: &str,
    ) -> Result<(), Error> {
        validate_directory(directory)?;
        if token.is_empty() {
            return Err(Error::InvalidInput("access token"));
        }
        if !valid_new_name(name) {
            return Err(Error::InvalidInput("file name"));
        }
        self.mkdir(token, &child_path(directory, name))
    }

    pub fn delete_drive_file(
        &self,
        token: &str,
        directory: &str,
        id: u64,
        name: &str,
    ) -> Result<(), Error> {
        self.delete_drive_item(token, directory, id, name, false)
    }

    pub fn delete_drive_item(
        &self,
        token: &str,
        directory: &str,
        id: u64,
        name: &str,
        folder: bool,
    ) -> Result<(), Error> {
        self.manage_drive_item(token, directory, id, name, folder, DriveAction::Delete)
    }

    pub fn manage_drive_item(
        &self,
        token: &str,
        directory: &str,
        id: u64,
        name: &str,
        folder: bool,
        action: DriveAction<'_>,
    ) -> Result<(), Error> {
        validate_directory(directory)?;
        let path = child_path(directory, name);
        if token.is_empty()
            || id == 0
            || !within_directory(&path, directory)
            || name.contains('\\')
            || name.chars().any(char::is_control)
        {
            return Err(Error::InvalidInput("file"));
        }
        let (operation, files) = action.filelist(directory, name, &path, folder)?;
        // XPan filemanager operates on paths. Recheck the selected ID and type
        // immediately before the write in case the listing is outdated.
        let metadata: FileList<Entry> = decode(
            netdisk_response(
                self.http
                    .get(endpoint(&self.netdisk, "/rest/2.0/xpan/multimedia")?)
                    .query(&[
                        ("method", "filemetas"),
                        ("access_token", token),
                        ("fsids", &format!("[{id}]")),
                    ]),
                "filemetas",
            )?,
            "filemetas",
        )?;
        if !matches!(metadata.list.as_slice(), [f] if f.fs_id == id && f.isdir == u8::from(folder) && f.path == path)
        {
            return Err(Error::InvalidInput("file changed"));
        }
        let response = netdisk_response(
            self.http
                .post(endpoint(&self.netdisk, "/rest/2.0/xpan/file")?)
                .query(&[
                    ("method", "filemanager"),
                    ("opera", operation),
                    ("access_token", token),
                ])
                .form(&[
                    ("async", "0"),
                    ("filelist", &files.to_string()),
                    ("ondup", "fail"),
                ]),
            operation,
        )?;
        if response["errno"].as_i64() != Some(0)
            || response["info"].as_array().map(Vec::len) != Some(1)
        {
            return Err(Error::Protocol(operation));
        }
        match response["info"][0]["errno"].as_i64() {
            Some(0) => Ok(()),
            Some(code) => Err(Error::Api { operation, code }),
            None => Err(Error::Protocol(operation)),
        }
    }
}
