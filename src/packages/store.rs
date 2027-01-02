use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use super::{
    COLLECTIONS, Collection, Kind, PackagePath, Plain, RECEIPT, Sha,
    archive::{self, Files},
    dotnet::rename,
};

const STAGING: &str = ".staging";
const MARKER: &str = ".mira-stage";
const UNPACKED: &str = "unpacked";
const IGNORED: [&str; 1] = [".DS_Store"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Receipt {
    pub(crate) repository: u64,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) path: PackagePath,
    pub(crate) branch: String,
    pub(crate) commit: Sha,
    pub(crate) tree: Sha,
    pub(crate) files: Files,
}

impl Receipt {
    pub(crate) fn read(package: &Path) -> Result<Option<Self>, String> {
        let record = package.join(RECEIPT);
        match fs::read(&record) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!("Its install record is damaged: {error}.")),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !record.is_symlink() => {
                Ok(None)
            }
            Err(error) => Err(format!("Couldn't read its install record: {error}.")),
        }
    }

    fn write(&self, package: &Path, kind: Kind) -> io::Result<()> {
        if kind == Kind::Skua && Collection::of(self).is_none() {
            return Err(Plain::io(
                io::ErrorKind::Other,
                "The downloaded files don't match this Skua package. Try again.",
            ));
        }
        File::create_new(package.join(RECEIPT))?.write_all(&serde_json::to_vec_pretty(self)?)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Edits {
    pub(crate) changed: Vec<PackagePath>,
    pub(crate) added: Vec<PackagePath>,
    pub(crate) removed: Vec<PackagePath>,
}

impl Edits {
    pub(crate) fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }

    pub(crate) fn find(package: &Path, baseline: &Files, kind: Kind) -> io::Result<Self> {
        let mut edits = Self::default();
        let mut seen = HashSet::with_capacity(baseline.len());
        let mut unreadable = Vec::new();
        let tracked = |path: &PackagePath| {
            path.as_str() != RECEIPT
                && !kind.rewritten().contains(&path.as_str())
                && !path.segments().any(|part| IGNORED.contains(&part))
        };
        visit(package, package, &mut unreadable, &mut |path, file| {
            if !tracked(&path) {
                return Ok(());
            }
            match baseline.get(&path) {
                Some(hash) => {
                    match archive::hash(file) {
                        Ok(actual) if actual == *hash => {}
                        Err(error)
                            if error.kind() != io::ErrorKind::PermissionDenied
                                && error.raw_os_error() != Some(libc::ELOOP) =>
                        {
                            return Err(error);
                        }
                        _ => edits.changed.push(path.clone()),
                    }
                    seen.insert(path);
                }
                None if kind.generated().contains(&path.as_str()) => {}
                None => edits.added.push(path),
            }
            Ok(())
        })?;
        for folder in unreadable {
            let mut known = false;
            for path in baseline.keys() {
                if tracked(path) && Path::new(path.as_str()).starts_with(folder.as_str()) {
                    edits.changed.push(path.clone());
                    seen.insert(path.clone());
                    known = true;
                }
            }
            if !known {
                edits.added.push(folder);
            }
        }
        edits.removed = baseline
            .keys()
            .filter(|path| tracked(path) && !seen.contains(path))
            .cloned()
            .collect();
        edits.changed.sort();
        edits.added.sort();
        Ok(edits)
    }
}

pub(super) fn visit(
    root: &Path,
    dir: &Path,
    unreadable: &mut Vec<PackagePath>,
    found: &mut impl FnMut(PackagePath, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && dir != root => {
            let relative = dir.strip_prefix(root).unwrap_or(dir);
            let Some(folder) = relative.to_str().and_then(PackagePath::parse) else {
                return Err(error);
            };
            unreadable.push(folder);
            return Ok(());
        }
        entries => entries?,
    };
    for item in entries {
        let item = item?;
        let name = item.file_name();
        if IGNORED.iter().any(|ignored| name == *ignored) {
            continue;
        }
        let path = item.path();
        if item.file_type()?.is_dir() {
            visit(root, &path, unreadable, found)?;
            continue;
        }
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let Some(relative) = relative.to_str().and_then(PackagePath::parse) else {
            continue;
        };
        found(relative, &path)?;
    }
    Ok(())
}

pub(crate) type Trash = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub(crate) enum StoreError {
    #[error("{0} already exists in the packages folder")]
    Exists(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, thiserror::Error)]
pub(super) enum ReplaceError {
    #[error("This package has local edits.")]
    Edited(Edits),
    #[error("{0}")]
    Io(#[from] io::Error),
}

#[derive(Debug)]
pub(crate) struct SkuaScripts {
    _home: ScriptLock,
    packages: Vec<ScriptLock>,
}

impl SkuaScripts {
    pub(crate) fn acquire(home: &Path, packages: &Path, entry: &Path) -> io::Result<Self> {
        let mut files = Self {
            _home: ScriptLock::home(home)?,
            packages: Vec::new(),
        };
        let root = match packages.metadata() {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(files),
            Err(error) => return Err(error),
        };

        // Canonicalizing the entry would skip packages containing intermediate links.
        let mut path = PathBuf::new();
        let mut pending = std::path::absolute(entry)?;
        let mut in_root = false;
        const MAX_LINKS: usize = 32;
        'links: for _ in 0..=MAX_LINKS {
            let mut parts = pending.components();
            while let Some(part) = parts.next() {
                path.push(part);
                if in_root && matches!(part, Component::Normal(_)) && parts.clone().next().is_some()
                {
                    files.packages.push(ScriptLock::package(&path)?);
                }
                let metadata = path.symlink_metadata()?;
                if metadata.is_symlink() {
                    let target = fs::read_link(&path)?;
                    path.pop();
                    pending = target.join(parts.as_path());
                    continue 'links;
                }
                in_root = (metadata.dev(), metadata.ino()) == (root.dev(), root.ino());
            }
            return Ok(files);
        }
        Err(io::Error::from_raw_os_error(libc::ELOOP))
    }
}

#[derive(Debug)]
struct ScriptLock(File);

impl Drop for ScriptLock {
    fn drop(&mut self) {
        // A concurrently forked child can hold a duplicate until exec.
        let _ = self.0.unlock();
    }
}

impl ScriptLock {
    fn open(path: &Path) -> io::Result<File> {
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)
    }

    fn home(home: &Path) -> io::Result<Self> {
        let dir = match Self::open(home) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(home)?;
                Self::open(home)?
            }
            result => result?,
        };
        Self::shared(dir)
    }

    fn package(path: &Path) -> io::Result<Self> {
        let lock = Self::shared(Self::open(path)?)?;
        lock.check(path)?;
        Ok(lock)
    }

    fn shared(dir: File) -> io::Result<Self> {
        dir.try_lock_shared().map_err(|error| match error {
            fs::TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                Plain("Mira is updating script files. Try again once it finishes."),
            ),
            fs::TryLockError::Error(error) => error,
        })?;
        Ok(Self(dir))
    }

    fn exclusive(dir: File) -> io::Result<Self> {
        dir.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                Plain(
                    "This package is in use. Stop any running scripts from this package and try again.",
                ),
            ),
            fs::TryLockError::Error(error) => error,
        })?;
        Ok(Self(dir))
    }

    fn check(&self, path: &Path) -> io::Result<()> {
        check_directory(&self.0, path, path.metadata()?)
    }
}

#[derive(Clone)]
pub(crate) struct PackageStore {
    root: PathBuf,
    trash: Trash,
    kind: Kind,
}

impl PackageStore {
    pub(crate) fn new(root: PathBuf, trash: Trash, kind: Kind) -> Self {
        Self { root, trash, kind }
    }

    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn check_root(&self) -> io::Result<()> {
        if self.kind == Kind::Skua && self.root.is_symlink() {
            tracing::warn!(path = %self.root.display(), "the Skua folder is a symbolic link");
            return Err(Plain::io(
                io::ErrorKind::Other,
                "Your Skua folder is a symbolic link. Restore the original Skua folder and try again.",
            ));
        }
        Ok(())
    }

    pub(crate) fn package(&self, dir: &str) -> PathBuf {
        self.root.join(dir)
    }

    pub(crate) fn receipts(&self) -> Vec<(String, Receipt)> {
        if self.kind == Kind::Skua {
            return COLLECTIONS
                .into_iter()
                .filter_map(|collection| {
                    let receipt = collection.receipt(self).ok()??;
                    Some((collection.folder.to_owned(), receipt))
                })
                .collect();
        }
        let Ok(items) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        items
            .flatten()
            .filter_map(|item| {
                let dir = item.file_name().into_string().ok()?;
                let receipt = Receipt::read(&item.path()).ok()??;
                Some((dir, receipt))
            })
            .collect()
    }

    pub(crate) fn sweep(&self) -> io::Result<()> {
        self.check_root()?;
        let path = self.root.join(STAGING);
        let staging = match Directory::open(&path) {
            Ok(staging) => staging,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for item in fs::read_dir(&path)? {
            let item = item?;
            if !item.file_type()?.is_dir() {
                continue;
            }
            let dir = item.path();
            let candidate = match Directory::open(&dir) {
                Ok(candidate) => candidate,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if !Staged::marked(&dir, &candidate.0.metadata()?) {
                continue;
            }
            match candidate.0.try_lock() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) => continue,
                Err(fs::TryLockError::Error(error)) => return Err(error),
            }
            staging.check(&path)?;
            match candidate.check(&dir) {
                Ok(()) => (self.trash)(&dir)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn stage(&self) -> io::Result<Staged> {
        self.check_root()?;
        let staging = self.root.join(STAGING);
        fs::create_dir_all(&staging)?;
        Directory::open(&staging)?;
        Staged::new(staging.join(random_name()?))
    }

    pub(crate) fn publish(
        &self,
        staged: Staged,
        dir: &str,
        receipt: &Receipt,
    ) -> Result<PathBuf, StoreError> {
        self.check_root()?;
        receipt.write(&staged.unpacked(), self.kind)?;
        let target = self.package(dir);
        match staged.publish(&target) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(StoreError::Exists(dir.to_owned()))
            }
            result => Ok(result.map(|()| target)?),
        }
    }

    pub(super) fn replace(
        &self,
        mut staged: Staged,
        dir: &str,
        original: Directory,
        previous: &Receipt,
        receipt: &Receipt,
        overwrite_edits: bool,
    ) -> Result<(), ReplaceError> {
        let verify = |path: &Path| -> Result<(), ReplaceError> {
            if Receipt::read(path).map_err(io::Error::other)?.as_ref() != Some(previous) {
                return Err(Plain::io(
                    io::ErrorKind::Other,
                    "This package changed while updating. Try again.",
                )
                .into());
            }
            if !overwrite_edits {
                let edits = Edits::find(path, &previous.files, self.kind)?;
                if !edits.is_empty() {
                    return Err(ReplaceError::Edited(edits));
                }
            }
            Ok(())
        };
        self.check_root()?;
        receipt.write(&staged.unpacked(), self.kind)?;
        let target = self.package(dir);
        original.check(&target)?;
        verify(&target)?;
        {
            let _change = match self.kind {
                Kind::Skua => (ScriptLock::exclusive(Directory::open(&self.root)?.0)?, None),
                Kind::Mira => (
                    ScriptLock::exclusive(original.0.try_clone()?)?,
                    // The incoming folder is visible before swap can rule out a rollback.
                    Some(ScriptLock::exclusive(staged.unpacked.0.try_clone()?)?),
                ),
            };
            staged.swap(&target, original, verify)?;
        }
        staged.trash_previous(&self.trash);
        Ok(())
    }

    pub(crate) fn uninstall(&self, dir: &str) -> io::Result<()> {
        self.check_root()?;
        if matches!(dir, "" | "." | "..") || dir.contains(['/', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid package folder name",
            ));
        }
        let package = self.package(dir);
        let _change = match self.kind {
            Kind::Skua => {
                if !fs::metadata(&package)?.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotADirectory,
                        "The package path is not a folder",
                    ));
                }
                ScriptLock::exclusive(Directory::open(&self.root)?.0)?
            }
            Kind::Mira => {
                let lock = ScriptLock::exclusive(ScriptLock::open(&package)?)?;
                lock.check(&package)?;
                lock
            }
        };
        (self.trash)(&package)
    }
}

fn random_name() -> io::Result<String> {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(format!("{:016x}", u64::from_ne_bytes(random)))
}

pub(super) struct Directory(File);

impl Directory {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map(Self)
    }

    pub(super) fn check(&self, path: &Path) -> io::Result<()> {
        check_directory(&self.0, path, path.symlink_metadata()?)
    }
}

fn check_directory(file: &File, path: &Path, actual: fs::Metadata) -> io::Result<()> {
    let expected = file.metadata()?;
    if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino()) {
        return Err(io::Error::other(format!(
            "The folder at {} changed.",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) struct Staged {
    dir: PathBuf,
    container: Directory,
    unpacked: Directory,
    kept: bool,
}

impl Staged {
    #[cfg(test)]
    pub(super) fn abandon(mut self) {
        self.kept = true;
    }

    fn marked(dir: &Path, metadata: &fs::Metadata) -> bool {
        let marker = dir.join(MARKER);
        marker
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 20)
            && fs::read_to_string(marker).is_ok_and(|s| s == metadata.ino().to_string())
    }

    fn new(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir(&dir)?;
        let container = Directory::open(&dir)?;
        // A second copy of Mira can sweep the folder as soon as the marker is visible.
        container.0.try_lock_shared()?;
        let mut marker = File::create_new(dir.join(MARKER))?;
        write!(marker, "{}", container.0.metadata()?.ino())?;
        fs::create_dir(dir.join(UNPACKED))?;
        let unpacked = Directory::open(&dir.join(UNPACKED))?;
        Ok(Self {
            dir,
            container,
            unpacked,
            kept: false,
        })
    }

    fn publish(&self, target: &Path) -> io::Result<()> {
        let dir = self.unpacked();
        self.unpacked.check(&dir)?;
        rename(&dir, target, libc::RENAME_EXCL)?;
        self.unpacked.check(target)
    }

    fn swap(
        &mut self,
        target: &Path,
        original: Directory,
        verify: impl FnOnce(&Path) -> Result<(), ReplaceError>,
    ) -> Result<(), ReplaceError> {
        let displaced = self.unpacked();
        let new = &self.unpacked;
        new.check(&displaced)?;
        original.check(target)?;
        rename(&displaced, target, libc::RENAME_SWAP)?;
        self.kept = true;
        let verified = original
            .check(&displaced)
            .map_err(ReplaceError::from)
            .and_then(|()| verify(&displaced))
            .and_then(|()| new.check(target).map_err(ReplaceError::from));
        if let Err(error) = verified {
            new.check(target)?;
            rename(&displaced, target, libc::RENAME_SWAP)?;
            new.check(&displaced)?;
            self.kept = false;
            return Err(error);
        }
        original.check(&displaced)?;
        self.unpacked = original;
        self.kept = false;
        Ok(())
    }

    pub(crate) fn unpacked(&self) -> PathBuf {
        self.dir.join(UNPACKED)
    }

    fn trash_previous(&mut self, trash: &Trash) {
        if let Err(error) = self
            .unpacked
            .check(&self.unpacked())
            .and_then(|()| trash(&self.unpacked()))
        {
            tracing::warn!(%error, path = %self.dir.display(), "couldn't move the previous copy to the Trash");
            self.kept = true;
        }
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.kept || self.container.check(&self.dir).is_err() {
            return;
        }
        if let Err(error) = self.unpacked.check(&self.unpacked())
            && error.kind() != io::ErrorKind::NotFound
        {
            return;
        }
        if let Err(error) = fs::remove_dir_all(&self.dir)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.dir.display(), "couldn't clean up a package download");
        }
    }
}

pub(crate) fn move_to_trash(path: &Path) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| io::Error::other(error.localizedDescription().to_string()))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::test_support::scratch;

    pub(crate) struct Bin {
        pub(crate) dir: PathBuf,
        pub(crate) broken: Arc<Mutex<bool>>,
    }

    impl Bin {
        pub(crate) fn new(root: &Path) -> (Self, Trash) {
            let dir = root.join("trash");
            fs::create_dir_all(&dir).unwrap();
            let broken = Arc::new(Mutex::new(false));
            let into = dir.clone();
            let failing = broken.clone();
            let trash: Trash = Arc::new(move |path: &Path| {
                if *failing.lock().unwrap() {
                    return Err(io::Error::other("the Trash is full"));
                }
                fs::rename(path, into.join(random_name()?))
            });
            (Self { dir, broken }, trash)
        }

        pub(crate) fn contents(&self) -> Vec<Vec<u8>> {
            let mut found = Vec::new();
            for item in fs::read_dir(&self.dir).unwrap() {
                let root = item.unwrap().path();
                visit(&root, &root, &mut Vec::new(), &mut |path, file| {
                    if !path.as_str().ends_with(RECEIPT) && path.as_str() != MARKER {
                        found.push(fs::read(file)?);
                    }
                    Ok(())
                })
                .unwrap();
            }
            found.sort();
            found
        }
    }

    fn sha(digit: char) -> Sha {
        Sha::parse(&digit.to_string().repeat(40)).unwrap()
    }

    pub(crate) fn receipt(files: Files) -> Receipt {
        Receipt {
            repository: 7,
            owner: "o".into(),
            repo: "r".into(),
            path: PackagePath::default(),
            branch: "main".into(),
            commit: sha('a'),
            tree: sha('b'),
            files,
        }
    }

    pub(crate) fn stage_files(store: &PackageStore, files: &[(&str, &str)]) -> (Staged, Files) {
        let staged = store.stage().unwrap();
        let mut hashes = Files::new();
        for (path, text) in files {
            let file = staged.unpacked().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, text).unwrap();
            hashes.insert(
                PackagePath::parse(path).unwrap(),
                archive::hash(&file).unwrap(),
            );
        }
        (staged, hashes)
    }

    fn staging_is_empty(store: &PackageStore) -> bool {
        fs::read_dir(store.root().join(STAGING))
            .map(|mut items| items.next().is_none())
            .unwrap_or(true)
    }

    #[test]
    fn inherited_descriptors_do_not_prolong_script_reservations() {
        let root = scratch("skua-descriptors");
        let run = ScriptLock::home(&root).unwrap();
        let _inherited_run = run.0.try_clone().unwrap();
        drop(run);
        let change = ScriptLock::exclusive(Directory::open(&root).unwrap().0).unwrap();
        let _inherited_change = change.0.try_clone().unwrap();
        drop(change);
        let _retry = ScriptLock::home(&root).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_run_cannot_start_during_removal_and_can_retry_after_a_failure() {
        let root = scratch("skua-removal");
        let path = root.join("Scripts");
        fs::create_dir(&path).unwrap();
        let trash = Arc::new(|path: &Path| {
            let busy = ScriptLock::home(path.parent().unwrap()).unwrap_err();
            assert_eq!(busy.kind(), io::ErrorKind::WouldBlock);
            Err(io::Error::other("Trash is full"))
        });
        let store = PackageStore::new(root.clone(), trash, Kind::Skua);
        assert_eq!(
            store.uninstall("Scripts").unwrap_err().to_string(),
            "Trash is full"
        );
        let _run = ScriptLock::home(&root).unwrap();

        let (_, trash) = Bin::new(&root);
        let other = PackageStore::new(root.clone(), trash, Kind::Mira);
        fs::create_dir(root.join("other")).unwrap();
        other.uninstall("other").unwrap();
        assert!(path.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_mixed_package_stays_readable_until_the_last_csharp_run_ends() {
        use std::os::unix::fs::symlink;

        let root = scratch("mixed");
        let (bin, trash) = Bin::new(&root);
        let packages = root.join("packages");
        fs::create_dir(root.join("library")).unwrap();
        symlink(root.join("library"), &packages).unwrap();
        let store = PackageStore::new(packages.clone(), trash, Kind::Mira);
        let files = [
            ("scripts/a.ts", ""),
            ("scripts/a.cs", ""),
            ("data.txt", "original"),
        ];
        let (staged, hashes) = stage_files(&store, &files);
        let previous = receipt(hashes);
        let installed = store.publish(staged, "mixed", &previous).unwrap();
        let (staged, _) = stage_files(&store, &files);
        store.publish(staged, "other", &previous).unwrap();
        let alias = root.join("alias.cs");
        let entry = installed.join("scripts/a.cs");
        symlink(&entry, &alias).unwrap();
        let home = root.join("skua");
        let first = SkuaScripts::acquire(&home, &packages, &entry).unwrap();
        let last = SkuaScripts::acquire(&home, &packages, &alias).unwrap();
        store.uninstall("other").unwrap();
        let replace = || {
            let (staged, next) = stage_files(&store, &[("data.txt", "updated")]);
            store.replace(
                staged,
                "mixed",
                Directory::open(&installed).unwrap(),
                &previous,
                &receipt(next),
                false,
            )
        };
        assert!(
            matches!(replace(), Err(ReplaceError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock)
        );
        drop(first);
        assert_eq!(
            store.uninstall("mixed").unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read(installed.join("data.txt")).unwrap(), b"original");
        assert!(staging_is_empty(&store));
        drop(last);
        replace().unwrap();
        assert_eq!(fs::read(installed.join("data.txt")).unwrap(), b"updated");
        store.uninstall("mixed").unwrap();
        assert!(!installed.exists());
        assert!(bin.contents().contains(&b"updated".to_vec()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_external_alias_keeps_each_package_on_the_way_to_the_entry_in_place() {
        use std::os::unix::fs::symlink;

        let root = scratch("entry-chain");
        let home = root.join("skua");
        let packages = root.join("packages");
        let store = PackageStore::new(packages.clone(), Bin::new(&root).1, Kind::Mira);
        let (staged, hashes) = stage_files(&store, &[("real.cs", "original")]);
        let previous = receipt(hashes);
        store.publish(staged, "target", &previous).unwrap();
        for name in ["first", "second", "other"] {
            let (staged, _) = stage_files(&store, &[("real.cs", "original")]);
            store.publish(staged, name, &previous).unwrap();
        }
        let alias = root.join("alias.cs");
        symlink("packages/first/entry.cs", &alias).unwrap();
        symlink("../second/scripts/real.cs", packages.join("first/entry.cs")).unwrap();
        symlink("../target", packages.join("second/scripts")).unwrap();

        let run = SkuaScripts::acquire(&home, &packages, &alias).unwrap();
        store.uninstall("other").unwrap();
        let update = |name| {
            let (staged, files) = stage_files(&store, &[("new.cs", "updated")]);
            store.replace(
                staged,
                name,
                Directory::open(&store.package(name)).unwrap(),
                &previous,
                &receipt(files),
                true,
            )
        };
        for name in ["first", "second", "target"] {
            assert!(
                matches!(update(name), Err(ReplaceError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock),
                "{name}"
            );
            assert_eq!(
                store.uninstall(name).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            assert_eq!(fs::read(&alias).unwrap(), b"original");
        }
        drop(run);
        update("first").unwrap();
        store.uninstall("second").unwrap();
        store.uninstall("target").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_linked_entry_needs_both_packages_and_releases_them_on_failure() {
        let root = scratch("linked-entry");
        let packages = root.join("packages");
        let home = root.join("skua");
        let entry = packages.join("one/alias.cs");
        let target = packages.join("two/test.cs");
        fs::create_dir_all(packages.join("one")).unwrap();
        fs::create_dir_all(packages.join("two")).unwrap();
        fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &entry).unwrap();

        let run = Arc::new(move || SkuaScripts::acquire(&home, &packages, &entry));
        let during_removal = run.clone();
        let trash = Arc::new(move |_: &Path| {
            assert_eq!(
                during_removal().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            Err(io::Error::other("Trash is full"))
        });
        let store = PackageStore::new(root.join("packages"), trash, Kind::Mira);
        let files = run().unwrap();
        for name in ["one", "two"] {
            assert_eq!(
                store.uninstall(name).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
        drop(files);
        assert_eq!(
            store.uninstall("two").unwrap_err().kind(),
            io::ErrorKind::Other
        );
        fs::File::open(root.join("skua"))
            .unwrap()
            .try_lock()
            .unwrap();
        fs::File::open(store.package("one"))
            .unwrap()
            .try_lock()
            .unwrap();
        drop(run().unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn installing_publishes_the_package_with_its_receipt_and_never_overwrites() {
        let root = scratch("store");
        let (_bin, trash) = Bin::new(&root);
        let store = PackageStore::new(root.join("packages"), trash, Kind::Mira);
        let (staged, files) = stage_files(&store, &[("package.json", "{}"), ("scripts/a.ts", "a")]);
        let installed = store
            .publish(staged, "o-r", &receipt(files.clone()))
            .unwrap();
        assert_eq!(
            fs::read_to_string(installed.join("scripts/a.ts")).unwrap(),
            "a"
        );
        assert_eq!(Receipt::read(&installed), Ok(Some(receipt(files))));
        assert!(staging_is_empty(&store));

        let (again, files) = stage_files(&store, &[("scripts/a.ts", "different")]);
        assert!(matches!(
            store.publish(again, "o-r", &receipt(files)),
            Err(StoreError::Exists(dir)) if dir == "o-r"
        ));
        assert_eq!(
            fs::read_to_string(installed.join("scripts/a.ts")).unwrap(),
            "a"
        );
        assert!(staging_is_empty(&store));

        assert_eq!(Receipt::read(&root), Ok(None));
        std::os::unix::fs::symlink("missing", root.join(RECEIPT)).unwrap();
        assert!(Receipt::read(&root).is_err());
        fs::write(installed.join(RECEIPT), "{").unwrap();
        assert!(
            Receipt::read(&installed)
                .unwrap_err()
                .starts_with("Its install record is damaged")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn edits_since_install_are_found_and_kept_in_the_trash_when_replaced() {
        let root = scratch("store");
        let (bin, trash) = Bin::new(&root);
        let store = PackageStore::new(root.join("packages"), trash, Kind::Mira);
        let (staged, files) = stage_files(
            &store,
            &[
                ("scripts/a.ts", "a"),
                ("scripts/b.ts", "b"),
                ("lib/c.ts", "c"),
                ("lib/.DS_Store", "finder"),
            ],
        );
        let installed = store
            .publish(staged, "o-r", &receipt(files.clone()))
            .unwrap();
        assert_eq!(
            Edits::find(&installed, &files, Kind::Mira).unwrap(),
            Edits::default()
        );

        fs::write(installed.join("scripts/a.ts"), "my edit").unwrap();
        fs::remove_file(installed.join("lib/c.ts")).unwrap();
        fs::write(installed.join("scripts/mine.ts"), "mine").unwrap();
        fs::write(installed.join(".DS_Store"), "finder").unwrap();
        fs::write(installed.join("tsconfig.json"), "{}").unwrap();
        let path = |text: &str| PackagePath::parse(text).unwrap();
        assert_eq!(
            Edits::find(&installed, &files, Kind::Mira).unwrap(),
            Edits {
                changed: vec![path("scripts/a.ts")],
                added: vec![path("scripts/mine.ts")],
                removed: vec![path("lib/c.ts")],
            }
        );

        let (staged, next) = stage_files(&store, &[("scripts/a.ts", "new"), ("scripts/b.ts", "b")]);
        store
            .replace(
                staged,
                "o-r",
                Directory::open(&installed).unwrap(),
                &receipt(files),
                &receipt(next.clone()),
                true,
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(installed.join("scripts/a.ts")).unwrap(),
            "new"
        );
        assert!(!installed.join("scripts/mine.ts").exists());
        assert_eq!(Receipt::read(&installed), Ok(Some(receipt(next.clone()))));
        assert_eq!(
            Edits::find(&installed, &next, Kind::Mira).unwrap(),
            Edits::default()
        );
        let trashed = bin.contents();
        assert!(trashed.contains(&b"my edit".to_vec()));
        assert!(trashed.contains(&b"mine".to_vec()));

        let (staged, shipped) = stage_files(&store, &[("tsconfig.json", "{}")]);
        let configured = store
            .publish(staged, "o-config", &receipt(shipped.clone()))
            .unwrap();
        fs::write(configured.join("tsconfig.json"), r#"{"strict":false}"#).unwrap();
        assert_eq!(
            Edits::find(&configured, &shipped, Kind::Mira).unwrap(),
            Edits {
                changed: vec![path("tsconfig.json")],
                ..Edits::default()
            }
        );
        assert!(staging_is_empty(&store));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn replacing_a_script_with_a_link_counts_as_an_edit_without_reading_its_target() {
        let root = tempfile::tempdir().unwrap();
        let (_, trash) = Bin::new(root.path());
        let store = PackageStore::new(root.path().join("packages"), trash, Kind::Mira);
        let (staged, files) = stage_files(&store, &[("a.ts", "a")]);
        let script = staged.unpacked().join("a.ts");
        fs::write(root.path().join("copy.ts"), "a").unwrap();
        for target in [
            Path::new("missing"),
            Path::new("."),
            &root.path().join("copy.ts"),
        ] {
            fs::remove_file(&script).unwrap();
            std::os::unix::fs::symlink(target, &script).unwrap();
            assert_eq!(
                Edits::find(&staged.unpacked(), &files, Kind::Mira)
                    .unwrap()
                    .changed,
                [PackagePath::parse("a.ts").unwrap()]
            );
        }
    }

    #[test]
    fn a_previous_copy_that_couldnt_be_trashed_is_trashed_on_the_next_sweep() {
        let root = scratch("store");
        let (bin, trash) = Bin::new(&root);
        let store = PackageStore::new(root.join("packages"), trash, Kind::Mira);
        store.sweep().unwrap();
        let (staged, files) = stage_files(&store, &[("scripts/a.ts", "old")]);
        let previous = receipt(files);
        let installed = store.publish(staged, "o-r", &previous).unwrap();

        *bin.broken.lock().unwrap() = true;
        let (staged, next) = stage_files(&store, &[("scripts/a.ts", "new")]);
        store
            .replace(
                staged,
                "o-r",
                Directory::open(&installed).unwrap(),
                &previous,
                &receipt(next),
                false,
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(installed.join("scripts/a.ts")).unwrap(),
            "new"
        );
        assert!(!staging_is_empty(&store));
        let (abandoned, _) = stage_files(&store, &[("scripts/a.ts", "half")]);
        abandoned.abandon();
        let (active, _) = stage_files(&store, &[("scripts/a.ts", "downloading")]);

        *bin.broken.lock().unwrap() = false;
        store.sweep().unwrap();
        store.sweep().unwrap();
        assert_eq!(
            fs::read(active.unpacked().join("scripts/a.ts")).unwrap(),
            b"downloading"
        );
        drop(active);
        assert!(staging_is_empty(&store));
        assert_eq!(bin.contents(), [b"half".to_vec(), b"old".to_vec()]);
        assert_eq!(
            fs::read_to_string(installed.join("scripts/a.ts")).unwrap(),
            "new"
        );

        store.uninstall("o-r").unwrap();
        assert!(!installed.exists());
        assert_eq!(
            bin.contents(),
            [b"half".to_vec(), b"new".to_vec(), b"old".to_vec()]
        );
        assert!(store.receipts().is_empty());
        assert_eq!(
            store.uninstall("o-r").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::remove_dir_all(root).unwrap();
    }
}
