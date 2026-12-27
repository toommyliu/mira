use std::{
    fs::{self, File},
    io::{self, Read as _, Seek as _, SeekFrom},
    os::unix::fs::OpenOptionsExt as _,
    path::Path,
};

use super::{
    Chunk, Entry, Failure, MAX_BYTES, MAX_UPDATE_BYTES, Reason, Snapshot, locate, missing,
};
use crate::data_file::FileRevision;

pub(super) const MAX_ENTRIES: usize = 1_000;

fn utf8(path: &str) -> Failure {
    Failure::new(Reason::InvalidUtf8, "read", path, "it isn't UTF-8 text")
}

fn bytes(file: File, path: &str, limit: usize) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Failure::io("read", path, &error))?;
    Ok(bytes)
}

pub(super) fn read(root: &Path, path: &str) -> Result<Option<String>, Failure> {
    let file = match File::open(locate(root, "read", path)?) {
        Ok(file) => file,
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(Failure::io("read", path, &error)),
    };
    let bytes = bytes(file, path, MAX_BYTES)?;
    if bytes.len() > MAX_BYTES {
        return Err(Failure::new(
            Reason::TooLarge,
            "read",
            path,
            "it's larger than 8 MiB",
        ));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| utf8(path))
}

fn regular(root: &Path, path: &str, updating: bool) -> Result<Option<File>, Failure> {
    let target = locate(root, "read", path)?;
    let failed = |error: io::Error| Failure::io("read", path, &error);
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&target)
    {
        Ok(file) => file,
        Err(error) if missing(&error) => {
            if updating && target.is_symlink() {
                return Err(super::mutation::broken_link(path));
            }
            return Ok(None);
        }
        Err(error) => return Err(failed(error)),
    };
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(Failure::new(
            Reason::NotFile,
            "read",
            path,
            "it isn't a regular file",
        ));
    }
    Ok(Some(file))
}

pub(super) fn snapshot(root: &Path, path: &str) -> Result<Option<Snapshot>, Failure> {
    let Some(file) = regular(root, path, true)? else {
        return Ok(None);
    };
    let failed = |error: io::Error| Failure::io("read", path, &error);
    // Share the lock with readers, excluding in-place appends until the bytes are copied.
    file.lock_shared().map_err(failed)?;
    let version = FileRevision::from_metadata(&file.metadata().map_err(failed)?).token();
    let bytes = bytes(file, path, MAX_UPDATE_BYTES)?;
    super::fits_update(path, bytes.len())?;
    let text = String::from_utf8(bytes).map_err(|_| utf8(path))?;
    Ok(Some(Snapshot { text, version }))
}

pub(super) fn chunk(
    root: &Path,
    path: &str,
    offset: u64,
    max_bytes: usize,
) -> Result<Option<Chunk>, Failure> {
    const SAFE_OFFSET: u64 = (1 << 53) - 1;
    if !(4..=1024 * 1024).contains(&max_bytes) || offset > SAFE_OFFSET {
        return Err(Failure::new(Reason::Io, "read", path, "invalid byte range"));
    }
    let Some(mut file) = regular(root, path, false)? else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| Failure::io("read", path, &error))?;
    let mut bytes = bytes(file, path, max_bytes)?;
    let eof = bytes.len() <= max_bytes;
    bytes.truncate(max_bytes);
    if let Err(error) = str::from_utf8(&bytes) {
        if eof || error.error_len().is_some() {
            return Err(utf8(path));
        }
        bytes.truncate(error.valid_up_to());
    }
    let next_offset = offset + bytes.len() as u64;
    if next_offset > SAFE_OFFSET {
        return Err(Failure::new(
            Reason::Io,
            "read",
            path,
            "offset exceeds Number.MAX_SAFE_INTEGER",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| utf8(path))?;
    Ok(Some(Chunk {
        text,
        next_offset,
        eof,
    }))
}

pub(super) fn list(root: &Path, path: Option<&str>) -> Result<Vec<Entry>, Failure> {
    let (shown, folder) = match path {
        Some(path) => (path, locate(root, "list", path)?),
        None => ("the data folder", root.to_owned()),
    };
    let failed = |error: io::Error| Failure::io("list", shown, &error);
    let items = match fs::read_dir(&folder) {
        Ok(items) => items,
        Err(error) if missing(&error) => return Ok(Vec::new()),
        Err(error) => return Err(failed(error)),
    };
    let mut entries = Vec::new();
    for item in items {
        let item = item.map_err(failed)?;
        let name = item.file_name();
        let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else {
            continue;
        };
        let Some(entry) = fs::metadata(item.path())
            .ok()
            .and_then(|metadata| Entry::of(name, &metadata))
        else {
            continue;
        };
        if entries.len() == MAX_ENTRIES {
            return Err(Failure::new(
                Reason::TooManyEntries,
                "list",
                shown,
                "it has more than 1,000 entries",
            ));
        }
        entries.push(entry);
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

pub(super) fn stat(root: &Path, path: &str) -> Result<Option<Entry>, Failure> {
    let target = locate(root, "check", path)?;
    match fs::metadata(&target) {
        Ok(metadata) => {
            let name = path.rsplit('/').next().unwrap_or(path);
            Ok(Entry::of(name, &metadata))
        }
        Err(error) if missing(&error) => Ok(None),
        Err(error) => Err(Failure::io("check", path, &error)),
    }
}
