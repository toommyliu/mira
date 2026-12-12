use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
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
    let seconds = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .map_or_else(String::new, |extension| format!(".{}", extension.display()));
    let directory = matches!(operation, Backup::Move) && fs::symlink_metadata(path)?.is_dir();
    let mut attempt = 0;
    loop {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let backup = path.with_file_name(format!("{stem}-{seconds}{suffix}{extension}.bad"));
        let reserve = if directory {
            fs::create_dir(&backup).and_then(|_| fs::File::open(&backup))
        } else {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&backup)
        };
        let reservation = match reserve {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                attempt += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let result = match operation {
            Backup::Copy => fs::copy(path, &backup).map(|_| ()),
            Backup::Move => fs::rename(path, &backup),
        };
        if let Err(error) = result {
            if let (Ok(owned), Ok(current)) =
                (reservation.metadata(), fs::symlink_metadata(&backup))
                && owned.dev() == current.dev()
                && owned.ino() == current.ino()
            {
                if directory {
                    let _ = fs::remove_dir(&backup);
                } else {
                    let _ = fs::remove_file(&backup);
                }
            }
            return Err(error);
        }
        return Ok(backup);
    }
}

#[test]
fn recovery_moves_an_unexpected_directory_with_its_contents() {
    let folder = crate::storyboard::scratch("backup-directory");
    let path = folder.join("script-inputs.json");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("keep"), "original").unwrap();
    let backup = move_aside(&path).unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read(backup.join("keep")).unwrap(), b"original");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn failed_backups_remove_only_their_reservation() {
    let folder = crate::storyboard::scratch("backup-failure");
    let path = folder.join("missing.json");
    let existing = folder.join("missing-0.json.bad");
    fs::write(&existing, "previous").unwrap();

    for operation in [Backup::Copy, Backup::Move] {
        let error = backup_at(&path, operation, UNIX_EPOCH).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(&existing).unwrap(), b"previous");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn same_second_backups_preserve_earlier_versions_and_dangling_links() {
    let folder = crate::storyboard::scratch("backup-versions");
    let path = folder.join("schedules.json");
    let link = folder.join("schedules-0.json.bad");
    let target = folder.join("missing");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    write_secret(&path, b"first").unwrap();
    let first = backup_at(&path, Backup::Copy, UNIX_EPOCH).unwrap();
    fs::write(&path, "second").unwrap();
    let second = backup_at(&path, Backup::Copy, UNIX_EPOCH).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second");
    fs::write(&path, "third").unwrap();
    let third = backup_at(&path, Backup::Move, UNIX_EPOCH).unwrap();

    assert!(!path.exists());
    assert_eq!(fs::read_link(link).unwrap(), target);
    assert!(!target.exists());
    for backup in [&first, &second, &third] {
        assert_eq!(fs::metadata(backup).unwrap().mode() & 0o777, 0o600);
    }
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
