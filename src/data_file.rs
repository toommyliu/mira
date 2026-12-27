use std::{
    fmt, fs,
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

const TEMPORARY_PREFIX: &str = ".mira-";
const TEMPORARY_SUFFIX: &str = ".tmp";
const RANDOM_CHARS: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Contents {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileRevision {
    contents: Contents,
    mode: u32,
    changed: (i64, i64),
}

impl FileRevision {
    pub(crate) fn from_metadata(file: &fs::Metadata) -> Self {
        Self {
            contents: Contents {
                device: file.dev(),
                inode: file.ino(),
                size: file.len(),
                modified: (file.mtime(), file.mtime_nsec()),
            },
            mode: file.mode(),
            changed: (file.ctime(), file.ctime_nsec()),
        }
    }

    pub(crate) fn token(self) -> String {
        let c = self.contents;
        format!(
            "{}:{}:{}:{}:{}:{}:{}:{}",
            c.device,
            c.inode,
            c.size,
            c.modified.0,
            c.modified.1,
            self.mode,
            self.changed.0,
            self.changed.1
        )
    }

    pub(crate) fn of(path: &Path) -> io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(file) => Ok(Some(Self::from_metadata(&file))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn contents_changed(path: &Path, since: Option<Self>) -> io::Result<bool> {
        let contents = |revision: Self| revision.contents;
        Ok(Self::of(path)?.map(contents) != since.map(contents))
    }
}

pub(crate) fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn is_damaged(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::IsADirectory
    )
}

pub(crate) fn load_json<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match read_json(path) {
        Ok(value) => Ok(value.unwrap_or_default()),
        Err(error) if set_aside(path, &error) => Ok(T::default()),
        Err(error) => Err(error),
    }
}

pub(crate) fn remove_folder(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

pub(crate) fn set_aside(path: &Path, problem: &dyn fmt::Display) -> bool {
    match move_aside(path) {
        Ok(backup) => {
            tracing::warn!(%problem, path = %path.display(), backup = %backup.display(), "moved an unreadable file aside");
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => {
            tracing::error!(%problem, %error, path = %path.display(), "couldn't move an unreadable file aside");
            false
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

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write(path, &bytes)
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage(path, bytes, 0o666)?.persist(path)?;
    Ok(())
}

pub(crate) fn write_secret(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = stage(path, bytes, 0o600)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}

pub(crate) fn stage(path: &Path, bytes: &[u8], mode: u32) -> io::Result<NamedTempFile> {
    static PREFIX: LazyLock<String> =
        LazyLock::new(|| format!("{TEMPORARY_PREFIX}{}.", std::process::id()));
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let mut file = tempfile::Builder::new()
        .prefix(PREFIX.as_str())
        .rand_bytes(RANDOM_CHARS)
        .suffix(TEMPORARY_SUFFIX)
        .make_in(folder, |path| {
            fs::File::options()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(path)
        })?;
    file.as_file_mut().write_all(bytes)?;
    Ok(file)
}

pub(crate) struct ClaimedFile(NamedTempFile);

impl ClaimedFile {
    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }
}

pub(crate) fn claim(path: &Path) -> io::Result<Option<ClaimedFile>> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => return Err(io::ErrorKind::IsADirectory.into()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let staged = stage(path, &[], 0o600)?;
    match fs::rename(path, staged.path()) {
        Ok(()) => Ok(Some(ClaimedFile(staged))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn sweep(root: &Path) {
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(items) = fs::read_dir(&folder) else {
            continue;
        };
        for item in items.flatten() {
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Ok(kind) = item.file_type() else {
                continue;
            };
            if kind.is_dir() && !name.starts_with('.') {
                folders.push(item.path());
            } else if kind.is_file() && ((name == "device-id" && folder == root) || abandoned(name))
            {
                let _ = fs::remove_file(item.path());
            }
        }
    }
}

fn abandoned(name: &str) -> bool {
    let Some((pid, random)) = name
        .strip_prefix(TEMPORARY_PREFIX)
        .and_then(|name| name.strip_suffix(TEMPORARY_SUFFIX))
        .and_then(|id| id.split_once('.'))
    else {
        return false;
    };
    let Ok(pid) = pid.parse::<libc::pid_t>() else {
        return false;
    };
    pid > 0
        && random.len() == RANDOM_CHARS
        && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && unsafe { libc::kill(pid, 0) } == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(test)]
pub(crate) fn backed_up(folder: &Path, contents: &str) -> bool {
    fs::read_dir(folder).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        path.extension().is_some_and(|extension| extension == "bad")
            && fs::read_to_string(path).is_ok_and(|text| text == contents)
    })
}

#[cfg(test)]
pub(crate) fn block_replacement(path: impl AsRef<Path>) -> impl Drop {
    use std::os::{fd::AsRawFd as _, macos::fs::MetadataExt as _};

    struct Locked(fs::File, u32);

    fn set_flags(file: &fs::File, flags: u32) {
        if unsafe { libc::fchflags(file.as_raw_fd(), flags) } != 0 {
            panic!("couldn't change file flags: {}", io::Error::last_os_error());
        }
    }

    impl Drop for Locked {
        fn drop(&mut self) {
            set_flags(&self.0, self.1);
        }
    }

    let file = fs::File::open(path).unwrap();
    let flags = file.metadata().unwrap().st_flags();
    set_flags(&file, flags | libc::UF_IMMUTABLE);
    Locked(file, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_moves_an_unexpected_directory_with_its_contents() {
        let folder = crate::test_support::scratch("backup-directory");
        let path = folder.join("settings.json");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("keep"), "original").unwrap();
        let backup = move_aside(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(backup.join("keep")).unwrap(), b"original");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn failed_backups_remove_only_their_reservation() {
        let folder = crate::test_support::scratch("backup-failure");
        let path = folder.join("missing.json");
        let existing = folder.join("missing-0.json.bad");
        fs::write(&existing, "previous").unwrap();

        let error = backup_at(&path, Backup::Copy, UNIX_EPOCH).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::write(&path, "current").unwrap();
        let lock = block_replacement(&path);
        assert!(backup_at(&path, Backup::Move, UNIX_EPOCH).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"current");
        assert_eq!(fs::read(&existing).unwrap(), b"previous");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        drop(lock);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn same_second_backups_preserve_earlier_versions_and_dangling_links() {
        let folder = crate::test_support::scratch("backup-versions");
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

    #[test]
    fn startup_removes_the_old_device_id_only_at_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let id = dir.path().join("device-id");
        let nested = dir.path().join("data/device-id");
        fs::create_dir(dir.path().join("data")).unwrap();
        fs::write(&nested, "keep").unwrap();
        fs::write(&id, "0123456789abcdef0123456789abcdef\n").unwrap();

        sweep(dir.path());
        assert!(!id.exists());
        assert_eq!(fs::read(&nested).unwrap(), b"keep");

        std::os::unix::fs::symlink(&nested, &id).unwrap();
        sweep(dir.path());
        assert_eq!(fs::read_link(id).unwrap(), nested);
    }

    #[test]
    fn only_abandoned_saves_are_removed_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let active = stage(&path, b"new", 0o600).unwrap();
        let mut exited = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        exited.wait().unwrap();
        let name = format!(".mira-{}.AbCdEf123456.tmp", exited.id());
        let abandoned = dir.path().join("farm/logs").join(&name);
        let hidden = dir.path().join(".git").join(&name);
        let neighbor = dir.path().join(".mira-unrelated.tmp");
        fs::create_dir_all(abandoned.parent().unwrap()).unwrap();
        fs::create_dir_all(hidden.parent().unwrap()).unwrap();
        fs::write(&abandoned, "partial").unwrap();
        fs::write(&hidden, "hidden").unwrap();
        fs::write(&neighbor, "other").unwrap();

        sweep(dir.path());

        assert!(!abandoned.exists());
        active.persist(&path).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"new");
        assert_eq!(fs::read(hidden).unwrap(), b"hidden");
        assert_eq!(fs::read(neighbor).unwrap(), b"other");
    }

    #[test]
    fn a_claimed_file_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.json");
        assert!(claim(&path).unwrap().is_none());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        fs::write(&path, "plan").unwrap();
        let claimed = claim(&path).unwrap().unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(claimed.path()).unwrap(), b"plan");
        assert!(claim(&path).unwrap().is_none());
        drop(claimed);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn only_one_of_many_claimants_gets_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.json");
        for _ in 0..20 {
            fs::write(&path, "plan").unwrap();
            let start = std::sync::Barrier::new(8);
            let claims: Vec<_> = std::thread::scope(|scope| {
                let claimants: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            claim(&path).unwrap()
                        })
                    })
                    .collect();
                claimants
                    .into_iter()
                    .filter_map(|claimant| claimant.join().unwrap())
                    .collect()
            });
            assert_eq!(claims.len(), 1);
            assert_eq!(fs::read(claims[0].path()).unwrap(), b"plan");
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_claim_abandoned_by_a_crash_is_swept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.json");
        fs::write(&path, "plan").unwrap();
        let claimed = claim(&path).unwrap().unwrap();
        let name = claimed.path().file_name().unwrap().to_str().unwrap();
        let mut exited = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        exited.wait().unwrap();
        let crashed = name.replace(&std::process::id().to_string(), &exited.id().to_string());
        fs::copy(claimed.path(), dir.path().join(crashed)).unwrap();

        sweep(dir.path());

        assert!(claimed.path().exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_directory_cannot_be_claimed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resume.json");
        fs::create_dir(&path).unwrap();
        let error = claim(&path).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::IsADirectory);
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn overlapping_saves_each_publish_their_own_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("save");
        let first = stage(&path, b"first", 0o666).unwrap();
        let second = stage(&path, b"second", 0o666).unwrap();
        assert!(!path.exists());
        first.persist(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        second.persist(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn replacing_a_file_leaves_its_neighbors_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let neighbor = dir.path().join("settings.json.tmp");
        fs::write(&neighbor, "other").unwrap();
        write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(neighbor).unwrap(), b"other");
    }

    #[test]
    fn ordinary_saves_use_the_default_file_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let ordinary = dir.path().join("ordinary");
        let saved = dir.path().join("saved");
        fs::write(&ordinary, "").unwrap();
        write(&saved, b"").unwrap();
        assert_eq!(
            fs::metadata(saved).unwrap().permissions(),
            fs::metadata(ordinary).unwrap().permissions()
        );
    }

    #[test]
    fn failed_replacement_leaves_only_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(&path, "original").unwrap();
        let blocked = block_replacement(&path);
        assert!(write_secret(&path, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        drop(blocked);
        write_secret(&path, b"new").unwrap();
        assert_eq!(fs::read(path).unwrap(), b"new");
    }
}
