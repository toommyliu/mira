use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::Path,
};

use super::{Failure, Reason, fits, locate, missing};
use crate::data_file;

const FINDER_METADATA: &str = ".DS_Store";

fn lock(file: &File) -> io::Result<()> {
    file.lock()?;
    #[cfg(test)]
    if let Some(pause) = super::tests::AFTER_LOCK.take() {
        pause();
    }
    Ok(())
}

// Locking the open file also coordinates aliases and other Mira processes.
// A rename while waiting may have detached it from the requested path.
fn lock_current(file: &File, path: &Path) -> io::Result<Option<Metadata>> {
    let opened = file.metadata()?;
    if opened.is_file() {
        lock(file)?;
    }
    match fs::metadata(path) {
        Ok(current) if (current.dev(), current.ino()) == (opened.dev(), opened.ino()) => {
            Ok(Some(current))
        }
        Ok(_) => Ok(None),
        Err(error) if missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_for_mutation(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.custom_flags(libc::O_NONBLOCK);
    match options.read(true).open(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            options.read(false).write(true).open(path)
        }
        result => result,
    }
}

fn write_new(target: &Path, text: &str) -> io::Result<bool> {
    let staged = data_file::stage(target, text.as_bytes(), 0o666)?;
    match staged.persist_noclobber(target) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // Some network volumes support hard links but not exclusive renames.
        Err(error) if error.error.kind() == io::ErrorKind::Unsupported => {
            match fs::hard_link(error.file.path(), target) {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    publish_locked(target, error.file)
                }
                Err(e) => Err(e),
            }
        }
        Err(error) => Err(error.error),
    }
}

// Filesystems such as FAT have neither exclusive rename nor hard links.
// Serialize only the final name check and publication, never the data transfer.
pub(super) fn publish_locked(target: &Path, staged: tempfile::NamedTempFile) -> io::Result<bool> {
    let mut folder = File::open(target.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    if let Err(error) = lock(&folder) {
        if !matches!(
            error.kind(),
            io::ErrorKind::IsADirectory | io::ErrorKind::Unsupported
        ) {
            return Err(error);
        }
        // SMB may reject locks on directories. Coordinate local Mira processes
        // by the mounted folder's identity without leaving files on the share.
        let parent = folder.metadata()?;
        let local =
            std::env::temp_dir().join(format!("mira-create-{}-{}", parent.dev(), parent.ino()));
        fs::create_dir_all(&local)?;
        folder = File::open(local)?;
        lock(&folder)?;
    }
    match fs::symlink_metadata(target) {
        Ok(_) => return Ok(false),
        Err(error) if missing(&error) => {}
        Err(error) => return Err(error),
    }
    staged
        .persist(target)
        .map(|_| true)
        .map_err(|error| error.error)
}

pub(super) fn write(root: &Path, path: &str, text: &str) -> Result<(), Failure> {
    fits("write", path, text)?;
    let requested = locate(root, "write", path)?;
    let failed = |error: io::Error| Failure::io("write", path, &error);
    loop {
        let target = match fs::canonicalize(&requested) {
            Ok(linked) => linked,
            Err(error) if missing(&error) => {
                if requested.is_symlink() {
                    return Err(Failure::new(
                        Reason::Io,
                        "write",
                        path,
                        "it links to a file that isn't there",
                    ));
                }
                if write_new(&requested, text).map_err(failed)? {
                    return Ok(());
                }
                continue;
            }
            Err(error) => return Err(failed(error)),
        };
        let file = match open_for_mutation(&target) {
            Ok(file) => file,
            Err(error) if missing(&error) => continue,
            Err(error) => return Err(failed(error)),
        };
        let Some(current) = lock_current(&file, &requested).map_err(failed)? else {
            continue;
        };
        if !current.is_file() {
            return data_file::write(&target, text.as_bytes()).map_err(failed);
        }
        if current.permissions().readonly() {
            return Err(Failure::new(
                Reason::Denied,
                "write",
                path,
                "the file is read-only",
            ));
        }
        let staged = data_file::stage(&target, text.as_bytes(), 0o600).map_err(failed)?;
        staged
            .as_file()
            .set_permissions(current.permissions())
            .map_err(failed)?;
        staged
            .persist(&target)
            .map_err(|error| failed(error.error))?;
        return Ok(());
    }
}

pub(super) fn append(root: &Path, path: &str, text: &str) -> Result<(), Failure> {
    fits("append to", path, text)?;
    let target = locate(root, "append to", path)?;
    let failed = |error: io::Error| Failure::io("append to", path, &error);
    loop {
        let mut file = match OpenOptions::new().append(true).open(&target) {
            Ok(file) => file,
            Err(error) if missing(&error) => {
                if append_new(&target, text).map_err(failed)? {
                    return Ok(());
                }
                continue;
            }
            Err(error) => return Err(failed(error)),
        };
        if lock_current(&file, &target).map_err(failed)?.is_some() {
            return file.write_all(text.as_bytes()).map_err(failed);
        }
    }
}

// Publish the first append just like a new write. Unlike write, append follows
// a dangling final link, but does not create missing folders beyond that link.
fn append_new(target: &Path, text: &str) -> io::Result<bool> {
    let mut destination = target.to_owned();
    while destination.is_symlink() {
        if destination.try_exists()? {
            return Ok(false);
        }
        let link = match fs::read_link(&destination) {
            Ok(link) => link,
            Err(error) if missing(&error) || error.kind() == io::ErrorKind::InvalidInput => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        destination = destination.with_file_name(link);
        fs::metadata(destination.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    }
    write_new(&destination, text)
}

pub(super) fn remove(root: &Path, path: &str) -> Result<(), Failure> {
    let target = locate(root, "remove", path)?;
    match remove_entry(&target) {
        Ok(()) => Ok(()),
        Err(error) if missing(&error) => Ok(()),
        Err(error) => Err(Failure::io("remove", path, &error)),
    }
}

fn remove_entry(target: &Path) -> io::Result<()> {
    loop {
        let entry = fs::symlink_metadata(target)?;
        if entry.is_dir() {
            return remove_folder(target);
        }
        if !entry.is_file() && !entry.is_symlink() {
            return fs::remove_file(target);
        }
        let file = match open_for_mutation(target) {
            Ok(file) => file,
            // Removing a directory entry requires no access to the file's contents.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied || entry.is_symlink() => {
                let current = fs::symlink_metadata(target)?;
                if (current.dev(), current.ino()) != (entry.dev(), entry.ino()) {
                    continue;
                }
                return fs::remove_file(target);
            }
            Err(error) => return Err(error),
        };
        if lock_current(&file, target)?.is_some() {
            return fs::remove_file(target);
        }
    }
}

fn remove_folder(folder: &Path) -> io::Result<()> {
    match fs::remove_dir(folder) {
        Err(error)
            if error.kind() == io::ErrorKind::DirectoryNotEmpty
                && holds_only_finder_metadata(folder) =>
        {
            fs::remove_file(folder.join(FINDER_METADATA))?;
            fs::remove_dir(folder)
        }
        removed => removed,
    }
}

fn holds_only_finder_metadata(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut items| {
        items.all(|item| item.is_ok_and(|item| item.file_name() == FINDER_METADATA))
    })
}
