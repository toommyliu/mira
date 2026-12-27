use std::{
    fs::{self, File},
    io::{self, Read as _},
    path::Path,
};

use super::{Entry, Failure, MAX_BYTES, Reason, locate, missing};

pub(super) const MAX_ENTRIES: usize = 1_000;

pub(super) fn read(root: &Path, path: &str) -> Result<Option<String>, Failure> {
    let failed = |error: io::Error| Failure::io("read", path, &error);
    let file = match File::open(locate(root, "read", path)?) {
        Ok(file) => file,
        Err(error) if missing(&error) => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > MAX_BYTES {
        return Err(Failure::new(
            Reason::TooLarge,
            "read",
            path,
            "it's larger than 8 MiB",
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Failure::new(Reason::InvalidUtf8, "read", path, "it isn't UTF-8 text"))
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
