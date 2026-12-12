use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt as _,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Serialize, de::DeserializeOwned};

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    read_json(path)
        .unwrap_or_else(|error| {
            set_aside(path, &error);
            None
        })
        .unwrap_or_default()
}

pub(crate) fn set_aside(path: &Path, problem: &dyn fmt::Display) {
    match move_aside(path) {
        Ok(backup) => {
            tracing::warn!(%problem, path = %path.display(), backup = %backup.display(), "moved an unreadable file aside");
        }
        Err(error) => {
            tracing::error!(%problem, %error, path = %path.display(), "couldn't move an unreadable file aside");
        }
    }
}

pub(crate) fn move_aside(path: &Path) -> io::Result<PathBuf> {
    backup_at(path, Backup::Move, SystemTime::now())
}

pub(crate) fn copy_aside(path: &Path) -> io::Result<PathBuf> {
    backup_at(path, Backup::Copy, SystemTime::now())
}

enum Backup {
    Copy,
    Move,
}

fn backup_at(path: &Path, operation: Backup, now: SystemTime) -> io::Result<PathBuf> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _};

    let source = CString::new(path.as_os_str().as_bytes())?;
    let seconds = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .map_or_else(String::new, |extension| format!(".{}", extension.display()));
    let mut attempt = 0;
    loop {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let backup = path.with_file_name(format!("{stem}-{seconds}{suffix}{extension}.bad"));
        let destination = CString::new(backup.as_os_str().as_bytes())?;
        // SAFETY: both NUL-terminated paths live through the call. copyfile accepts null state.
        let result = unsafe {
            match operation {
                Backup::Move => {
                    libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL)
                }
                Backup::Copy => libc::copyfile(
                    source.as_ptr(),
                    destination.as_ptr(),
                    std::ptr::null_mut(),
                    libc::COPYFILE_DATA | libc::COPYFILE_METADATA | libc::COPYFILE_EXCL,
                ),
            }
        };
        if result == 0 {
            return Ok(backup);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        attempt += 1;
    }
}

#[test]
fn same_second_backups_preserve_earlier_versions_and_dangling_links() {
    let folder = crate::storyboard::scratch("backup-versions");
    let path = folder.join("schedules.json");
    let link = folder.join("schedules-0.json.bad");
    let target = folder.join("missing");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    fs::write(&path, "first").unwrap();
    let first = backup_at(&path, Backup::Copy, UNIX_EPOCH).unwrap();
    fs::write(&path, "second").unwrap();
    let second = backup_at(&path, Backup::Copy, UNIX_EPOCH).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second");
    fs::write(&path, "third").unwrap();
    let third = backup_at(&path, Backup::Move, UNIX_EPOCH).unwrap();

    assert!(!path.exists());
    assert_eq!(fs::read_link(link).unwrap(), target);
    assert!(!target.exists());
    assert_eq!(fs::read(first).unwrap(), b"first");
    assert_eq!(fs::read(second).unwrap(), b"second");
    assert_eq!(fs::read(third).unwrap(), b"third");
    fs::remove_dir_all(folder).unwrap();
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write(path, &bytes)
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace(path, bytes, &OpenOptions::new(), false)
}

pub(crate) fn write_secret(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace(path, bytes, OpenOptions::new().mode(0o600), true)
}

fn replace(path: &Path, bytes: &[u8], options: &OpenOptions, sync: bool) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = options
        .clone()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(bytes)?;
    if sync {
        file.sync_all()?;
    }
    fs::rename(temporary, path)
}

#[cfg(test)]
pub(crate) fn backed_up(folder: &Path, contents: &str) -> bool {
    fs::read_dir(folder).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        path.extension().is_some_and(|extension| extension == "bad")
            && fs::read_to_string(path).is_ok_and(|text| text == contents)
    })
}
