use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Mutex,
};

static LOCK: Mutex<()> = Mutex::new(());
const FILE_LIMIT: u64 = 4 * 1024 * 1024;
// Leave headroom for localized timestamps when copying to Android (64 KiB).
const PAGE: u64 = 32 * 1024;

// Serialize with page reads and rotation. Never walk the directory or remove
// anything other than these two generations.
pub fn clear(dir: &Path) -> io::Result<()> {
    let _guard = LOCK.lock().map_err(|_| io::Error::other("log lock"))?;
    for name in ["system.old.log", "system.log"] {
        match fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn append(dir: &Path, line: &str) -> io::Result<()> {
    let _guard = LOCK.lock().map_err(|_| io::Error::other("log lock"))?;
    let size = line.len() as u64 + 1;
    if size > FILE_LIMIT {
        return Err(io::Error::other("oversize record"));
    }
    fs::create_dir_all(dir)?;
    let current = dir.join("system.log");
    let previous = dir.join("system.old.log");
    let mut len = if current.try_exists()? {
        current.metadata()?.len()
    } else {
        0
    };
    if len + size > FILE_LIMIT {
        // Same-directory rename replaces the old generation, without first
        // deleting it or ever splitting one record between files.
        fs::rename(&current, &previous)?;
        len = 0;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&current)?
        .write_all(format!("{line}\n").as_bytes())?;
    if len + size == FILE_LIMIT {
        fs::rename(&current, &previous)?;
        File::create(current)?;
    }
    Ok(())
}

// Read backwards across both generations. Return a byte cursor on a line boundary.
pub fn page(dir: &Path, offset: u64) -> io::Result<(String, Option<u64>)> {
    let _guard = LOCK.lock().map_err(|_| io::Error::other("log lock"))?;
    let mut limit = PAGE;
    loop {
        // Include the byte immediately before the page. If it's a newline,
        // the first row already fits, even exactly at a file boundary.
        let mut data = tail(dir, offset, limit + 1)?;
        if data.len() as u64 <= limit {
            return Ok((String::from_utf8_lossy(&data).into_owned(), None));
        }
        if let Some(i) = data[..data.len() - 1].iter().position(|b| *b == b'\n') {
            data.drain(..=i);
            let next = offset + data.len() as u64;
            return Ok((String::from_utf8_lossy(&data).into_owned(), Some(next)));
        }
        // A legacy record larger than one page must not hide earlier pages.
        if limit >= FILE_LIMIT {
            return Err(io::Error::other("oversize record"));
        }
        limit *= 2;
    }
}

fn tail(dir: &Path, offset: u64, limit: u64) -> io::Result<Vec<u8>> {
    let mut skip = offset;
    let mut data = Vec::new();
    for name in ["system.log", "system.old.log"] {
        let path = dir.join(name);
        if !path.try_exists()? {
            continue;
        }
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if skip >= len {
            skip -= len;
            continue;
        }
        let end = len - skip;
        skip = 0;
        let start = end.saturating_sub(limit - data.len() as u64);
        file.seek(SeekFrom::Start(start))?;
        let mut chunk = Vec::new();
        file.take(end - start).read_to_end(&mut chunk)?;
        chunk.append(&mut data);
        data = chunk;
        if data.len() as u64 == limit {
            break;
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clear_removes_both_generations_and_allows_new_writes() {
        let dir = std::env::temp_dir().join(format!("ab-clear-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        clear(&dir).unwrap();
        append(&dir, "current").unwrap();
        fs::write(dir.join("system.old.log"), "previous\n").unwrap();
        fs::write(dir.join("keep"), "untouched").unwrap();
        clear(&dir).unwrap();
        clear(&dir).unwrap();
        assert_eq!(page(&dir, 0).unwrap(), (String::new(), None));
        assert_eq!(fs::read_to_string(dir.join("keep")).unwrap(), "untouched");
        append(&dir, "new").unwrap();
        assert_eq!(page(&dir, 0).unwrap(), ("new\n".into(), None));
        fs::create_dir(dir.join("system.old.log")).unwrap();
        assert!(clear(&dir).is_err());
        assert_eq!(fs::read_to_string(dir.join("system.log")).unwrap(), "new\n");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn upgrades_in_place_and_rolls_immediately_at_four_mib() {
        let dir = std::env::temp_dir().join(format!("ab-full-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let current = dir.join("system.log");
        let previous = dir.join("system.old.log");
        // The former format used these same two files with a 2.5 MiB cap.
        fs::write(&previous, "legacy\n").unwrap();
        fs::write(&current, "log\n".repeat(640 * 1024)).unwrap();
        append(&dir, "new").unwrap();
        assert_eq!(fs::read_to_string(&previous).unwrap(), "legacy\n");
        assert_eq!(current.metadata().unwrap().len(), 2_621_444);
        fs::write(&current, "log\n".repeat(1024 * 1024 - 1)).unwrap();
        append(&dir, "end").unwrap();
        assert_eq!(current.metadata().unwrap().len(), 0);
        assert_eq!(previous.metadata().unwrap().len(), 4 * 1024 * 1024);
        assert!(page(&dir, 0).unwrap().0.ends_with("end\n"));
        append(&dir, "next").unwrap();
        assert_eq!(fs::read_to_string(&current).unwrap(), "next\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exact_page_at_file_boundary_keeps_every_line() {
        let dir = std::env::temp_dir().join(format!("ab-page-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("system.old.log"), "较早记录\n").unwrap();
        let recent = "新\n".repeat(PAGE as usize / 4);
        fs::write(dir.join("system.log"), &recent).unwrap();
        assert_eq!(page(&dir, 0).unwrap(), (recent, Some(PAGE)));
        assert_eq!(page(&dir, PAGE).unwrap(), ("较早记录\n".into(), None));
        let large = format!("{}\n", "x".repeat(PAGE as usize + 10));
        fs::write(dir.join("system.log"), &large).unwrap();
        assert_eq!(page(&dir, 0).unwrap(), (format!("较早记录\n{large}"), None));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rotation_and_pages() {
        let dir = std::env::temp_dir().join(format!("autobackup-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(page(&dir, 0).unwrap(), (String::new(), None));
        let mut expected = String::new();
        for i in 0..3 {
            let line = format!("{i} {}", "日志".repeat(500));
            for _ in 0..(4 * 1024 * 1024 / (line.len() + 1)) {
                append(&dir, &line).unwrap();
            }
        }
        for name in ["system.old.log", "system.log"] {
            expected.push_str(&fs::read_to_string(dir.join(name)).unwrap());
        }
        assert!(expected.len() <= 8 * 1024 * 1024);
        assert!(!expected.contains("0 "));
        assert!(expected.contains("1 ") && expected.contains("2 "));
        let mut pages = Vec::new();
        let mut offset = Some(0);
        while let Some(cursor) = offset {
            let (text, next) = page(&dir, cursor).unwrap();
            pages.push(text);
            offset = next;
        }
        pages.reverse();
        assert_eq!(pages.concat(), expected);
        assert!(append(&dir, &"x".repeat(FILE_LIMIT as usize)).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
