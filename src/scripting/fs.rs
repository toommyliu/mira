use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read as _, Seek as _, SeekFrom, Write as _},
    os::unix::fs::{MetadataExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    runtime::{Builder, Handle, Runtime},
    sync::Semaphore,
};

use crate::data_file;

const MAX_BYTES: usize = 8 * 1024 * 1024;
// Escaped JSON and QuickJS's wide strings can use several times the file size
// at once while parsing a reply under the 64 MiB script limit.
const MAX_CHUNK_BYTES: usize = 1024 * 1024;
const MAX_UPDATE_BYTES: usize = 1024 * 1024;
const MAX_SAFE_OFFSET: u64 = (1 << 53) - 1;
const MAX_ENTRIES: usize = 1_000;
const MAX_PATH_BYTES: usize = 1_024;
const MAX_NAME_BYTES: usize = 255;
const FINDER_METADATA: &str = ".DS_Store";

struct Files {
    root: PathBuf,
    workers: Runtime,
}

static FILES: OnceLock<Files> = OnceLock::new();

pub(crate) fn init(root: PathBuf) {
    let workers = match Builder::new_current_thread()
        .thread_name("mira-files")
        .build()
    {
        Ok(workers) => workers,
        Err(error) => {
            tracing::error!(%error, "couldn't start the workers for script files");
            return;
        }
    };
    let files = FILES.get_or_init(|| Files { root, workers });
    files
        .workers
        .spawn_blocking(|| data_file::sweep(&files.root));
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Read {
        path: String,
        range: Option<Range>,
    },
    ReadVersioned {
        path: String,
    },
    Create {
        path: String,
        text: String,
    },
    WriteIfUnchanged {
        path: String,
        text: String,
        version: String,
    },
    Write {
        path: String,
        text: String,
    },
    Append {
        path: String,
        text: String,
    },
    List {
        path: Option<String>,
    },
    Stat {
        path: String,
    },
    Remove {
        path: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Range {
    offset: u64,
    max_bytes: usize,
}

pub(crate) struct Queue(Arc<Semaphore>);

impl Default for Queue {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(1)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Reason {
    InvalidPath,
    InvalidRange,
    NotFile,
    NotFolder,
    FolderNotEmpty,
    TooLarge,
    TooManyEntries,
    InvalidUtf8,
    Denied,
    Io,
}

#[derive(Debug, PartialEq)]
struct Failure {
    reason: Reason,
    message: String,
}

impl Failure {
    fn new(reason: Reason, verb: &str, path: &str, problem: impl std::fmt::Display) -> Self {
        Self {
            reason,
            message: format!("couldn't {verb} {path}: {problem}"),
        }
    }

    fn io(verb: &str, path: &str, error: &io::Error) -> Self {
        use io::ErrorKind as Kind;
        let (reason, problem) = match error.kind() {
            Kind::IsADirectory => (Reason::NotFile, "it's a folder".to_owned()),
            Kind::NotADirectory | Kind::AlreadyExists => (
                Reason::NotFolder,
                "part of the path isn't a folder".to_owned(),
            ),
            Kind::DirectoryNotEmpty => {
                (Reason::FolderNotEmpty, "the folder isn't empty".to_owned())
            }
            Kind::PermissionDenied | Kind::ReadOnlyFilesystem => {
                (Reason::Denied, "permission denied".to_owned())
            }
            _ => (Reason::Io, error.to_string()),
        };
        Self::new(reason, verb, path, problem)
    }
}

#[derive(Debug, Serialize)]
struct Entry {
    name: String,
    kind: Kind,
    size: u64,
    modified: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Folder,
}

impl Entry {
    fn of(name: &str, metadata: &Metadata) -> Option<Self> {
        let kind = if metadata.is_file() {
            Kind::File
        } else if metadata.is_dir() {
            Kind::Folder
        } else {
            return None;
        };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as u64);
        Some(Self {
            name: name.to_owned(),
            kind,
            size: if kind == Kind::File {
                metadata.len()
            } else {
                0
            },
            modified,
        })
    }
}

pub(super) async fn serve(queue: &Queue, request: Request) -> Value {
    match FILES.get() {
        Some(files) => serve_in(files.workers.handle(), files.root.clone(), queue, request).await,
        None => reply(Err(Failure {
            reason: Reason::Io,
            message: "the data folder isn't set up".into(),
        })),
    }
}

async fn serve_in(workers: &Handle, root: PathBuf, queue: &Queue, request: Request) -> Value {
    let turn = queue.0.clone().acquire_owned().await;
    let done = workers
        .spawn_blocking(move || {
            let _turn = turn;
            perform(&root, request)
        })
        .await;
    reply(done.unwrap_or_else(|error| {
        Err(Failure {
            reason: Reason::Io,
            message: format!("the file operation stopped: {error}"),
        })
    }))
}

#[cfg(test)]
pub(super) fn serve_now(root: &Path, request: Request) -> Value {
    reply(perform(root, request))
}

fn reply(result: Result<Value, Failure>) -> Value {
    match result {
        Ok(value) => json!({ "ok": true, "value": value }),
        Err(Failure { reason, message }) => {
            json!({ "ok": false, "reason": reason, "message": message })
        }
    }
}

fn perform(root: &Path, request: Request) -> Result<Value, Failure> {
    match request {
        Request::Read { path, range } => {
            read(root, &path, range.map_or(ReadMode::Whole, ReadMode::Range))
        }
        Request::ReadVersioned { path } => read(root, &path, ReadMode::Versioned),
        Request::Create { path, text } => create(root, &path, &text),
        Request::WriteIfUnchanged {
            path,
            text,
            version,
        } => write(root, &path, &text, Some(version)),
        Request::Write { path, text } => write(root, &path, &text, None),
        Request::Append { path, text } => append(root, &path, &text),
        Request::List { path } => list(root, path.as_deref()),
        Request::Stat { path } => stat(root, &path),
        Request::Remove { path } => remove(root, &path),
    }
}

fn locate(root: &Path, verb: &str, path: &str) -> Result<PathBuf, Failure> {
    let problem = if path.is_empty() {
        "the path is empty"
    } else if path.len() > MAX_PATH_BYTES {
        "the path is longer than 1,024 bytes"
    } else if path.starts_with('/') {
        "paths start inside the data folder, not at /"
    } else if path.contains('\\') {
        "folders are separated with /, not \\"
    } else if path.contains('\0') {
        "the path has a NUL character"
    } else if path.split('/').any(str::is_empty) {
        "the path has an empty name"
    } else if path.split('/').any(|name| name == "..") {
        "paths can't leave the data folder"
    } else if path.split('/').any(|name| name.starts_with('.')) {
        "names can't start with a dot"
    } else if path.split('/').any(|name| name.len() > MAX_NAME_BYTES) {
        "a name in the path is longer than 255 bytes"
    } else {
        return Ok(root.join(path));
    };
    Err(Failure::new(Reason::InvalidPath, verb, path, problem))
}

fn missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

fn fits(verb: &str, path: &str, text: &str) -> Result<(), Failure> {
    if text.len() > MAX_BYTES {
        return Err(Failure::new(
            Reason::TooLarge,
            verb,
            path,
            "the text is larger than 8 MiB",
        ));
    }
    Ok(())
}

// Replacements change the inode. Appends grow the same inode. Sample the
// open file before reading so a concurrent append can only invalidate it.
fn version(file: &Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        file.dev(),
        file.ino(),
        file.len(),
        file.mtime(),
        file.mtime_nsec()
    )
}

enum ReadMode {
    Whole,
    Versioned,
    Range(Range),
}

fn read(root: &Path, path: &str, mode: ReadMode) -> Result<Value, Failure> {
    if let ReadMode::Range(range) = mode
        && !(4..=MAX_BYTES).contains(&range.max_bytes)
    {
        return Err(Failure::new(
            Reason::InvalidRange,
            "read",
            path,
            "maxBytes must be between 4 bytes and 8 MiB",
        ));
    }
    let versioned = matches!(mode, ReadMode::Versioned);
    let failed = |error: io::Error| Failure::io("read", path, &error);
    let target = locate(root, "read", path)?;
    let mut options = File::options();
    if versioned {
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.read(true).open(&target) {
        Ok(file) => file,
        Err(error) if versioned && missing(&error) && target.is_symlink() => {
            return Err(broken_link(path));
        }
        Err(error) if missing(&error) => return Ok(Value::Null),
        Err(error) => return Err(failed(error)),
    };
    if let ReadMode::Range(range) = mode {
        return read_range(file, path, range);
    }
    let revision = if versioned {
        let metadata = file.metadata().map_err(failed)?;
        if !metadata.is_file() {
            return Err(Failure::new(
                Reason::NotFile,
                "update",
                path,
                "it isn't a regular file",
            ));
        }
        Some(version(&metadata))
    } else {
        None
    };
    let limit = if versioned {
        MAX_UPDATE_BYTES
    } else {
        MAX_BYTES
    };
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > limit {
        return Err(Failure::new(
            Reason::TooLarge,
            "read",
            path,
            if versioned {
                "it's larger than the 1 MiB update limit"
            } else {
                "it's larger than 8 MiB, use read(path, { offset })"
            },
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| Failure::new(Reason::InvalidUtf8, "read", path, "it isn't UTF-8 text"))?;
    Ok(match revision {
        Some(version) => Value::Object(
            [
                ("text".into(), Value::String(text)),
                ("version".into(), Value::String(version)),
            ]
            .into_iter()
            .collect(),
        ),
        None => Value::String(text),
    })
}

fn read_range(mut file: File, path: &str, range: Range) -> Result<Value, Failure> {
    let failed = |error: io::Error| Failure::io("read", path, &error);
    file.seek(SeekFrom::Start(range.offset)).map_err(failed)?;
    let limit = range.max_bytes.min(MAX_CHUNK_BYTES);
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    let invalid_utf8 = || Failure::new(Reason::InvalidUtf8, "read", path, "it isn't UTF-8 text");
    let eof = bytes.len() <= limit;
    bytes.truncate(limit);
    let text = match str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if !eof && error.error_len().is_none() => {
            str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|_| invalid_utf8())?
        }
        Err(_) => return Err(invalid_utf8()),
    };
    let next_offset = range.offset + text.len() as u64;
    if next_offset > MAX_SAFE_OFFSET {
        return Err(Failure::new(
            Reason::InvalidRange,
            "read",
            path,
            "the next offset exceeds Number.MAX_SAFE_INTEGER",
        ));
    }
    Ok(json!({ "text": text, "nextOffset": next_offset, "eof": eof }))
}

fn create(root: &Path, path: &str, text: &str) -> Result<Value, Failure> {
    fits("create", path, text)?;
    let target = locate(root, "create", path)?;
    let failed = |error: io::Error| Failure::io("create", path, &error);
    match fs::symlink_metadata(&target) {
        Ok(_) => return Ok(Value::Bool(false)),
        Err(error) if missing(&error) => {}
        Err(error) => return Err(failed(error)),
    }
    create_file(&target, text).map(Value::Bool).map_err(failed)
}

fn create_file(target: &Path, text: &str) -> io::Result<bool> {
    let staged = data_file::stage(target, text.as_bytes(), 0o666)?;
    match staged.persist_noclobber(target) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.error),
    }
}

fn broken_link(path: &str) -> Failure {
    Failure::new(
        Reason::Io,
        "write",
        path,
        "it links to a file that isn't there",
    )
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

// A rename can replace the directory entry while we wait for the open inode.
fn lock_current(file: &File, opened: &Metadata, path: &Path) -> io::Result<Option<Metadata>> {
    if opened.is_file() {
        file.lock()?;
        #[cfg(test)]
        if let Some(pause) = tests::AFTER_LOCK.take() {
            pause();
        }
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

fn write(root: &Path, path: &str, text: &str, expected: Option<String>) -> Result<Value, Failure> {
    fits("write", path, text)?;
    let requested = locate(root, "write", path)?;
    let failed = |error: io::Error| Failure::io("write", path, &error);
    loop {
        let target = match fs::canonicalize(&requested) {
            Ok(linked) => linked,
            Err(error) if missing(&error) => {
                if requested.is_symlink() {
                    return Err(broken_link(path));
                }
                if expected.is_some() {
                    return Ok(Value::Bool(false));
                }
                if create_file(&requested, text).map_err(failed)? {
                    return Ok(Value::Null);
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
        let original = file.metadata().map_err(failed)?;
        if let Some(expected) = &expected
            && version(&original) != *expected
        {
            return Ok(Value::Bool(false));
        }
        let staged = if original.is_file() {
            if original.permissions().readonly() {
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
                .set_permissions(original.permissions())
                .map_err(failed)?;
            staged
        } else {
            data_file::stage(&target, text.as_bytes(), 0o666).map_err(failed)?
        };
        let current = lock_current(&file, &original, &requested).map_err(failed)?;
        if expected.is_some() {
            if current.as_ref().map(version) != expected {
                return Ok(Value::Bool(false));
            }
        } else if current.is_none() {
            continue;
        }
        staged
            .persist(&target)
            .map_err(|error| failed(error.error))?;
        return Ok(if expected.is_some() {
            Value::Bool(true)
        } else {
            Value::Null
        });
    }
}

fn append(root: &Path, path: &str, text: &str) -> Result<Value, Failure> {
    fits("append to", path, text)?;
    let target = locate(root, "append to", path)?;
    let failed = |error: io::Error| Failure::io("append to", path, &error);
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder).map_err(failed)?;
    }
    loop {
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&target)
            .map_err(failed)?;
        let opened = file.metadata().map_err(failed)?;
        if opened.is_file()
            && lock_current(&file, &opened, &target)
                .map_err(failed)?
                .is_none()
        {
            continue;
        }
        file.write_all(text.as_bytes()).map_err(failed)?;
        return Ok(Value::Null);
    }
}

fn list(root: &Path, path: Option<&str>) -> Result<Value, Failure> {
    let (shown, folder) = match path {
        Some(path) => (path, locate(root, "list", path)?),
        None => ("the data folder", root.to_owned()),
    };
    let failed = |error: io::Error| Failure::io("list", shown, &error);
    let items = match fs::read_dir(&folder) {
        Ok(items) => items,
        Err(error) if missing(&error) => return Ok(json!([])),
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
    Ok(json!(entries))
}

fn stat(root: &Path, path: &str) -> Result<Value, Failure> {
    let target = locate(root, "check", path)?;
    match fs::metadata(&target) {
        Ok(metadata) => {
            let name = path.rsplit('/').next().unwrap_or(path);
            Ok(json!(Entry::of(name, &metadata)))
        }
        Err(error) if missing(&error) => Ok(Value::Null),
        Err(error) => Err(Failure::io("check", path, &error)),
    }
}

fn remove(root: &Path, path: &str) -> Result<Value, Failure> {
    let target = locate(root, "remove", path)?;
    match remove_entry(&target) {
        Ok(()) => Ok(Value::Null),
        Err(error) if missing(&error) => Ok(Value::Null),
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
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    || (entry.is_symlink() && fs::metadata(target).is_err()) =>
            {
                let current = fs::symlink_metadata(target)?;
                if (current.dev(), current.ino()) != (entry.dev(), entry.ino()) {
                    continue;
                }
                return fs::remove_file(target);
            }
            Err(error) => return Err(error),
        };
        if lock_current(&file, &file.metadata()?, target)?.is_none() {
            continue;
        }
        return fs::remove_file(target);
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

#[cfg(test)]
mod tests {
    use std::{
        ffi::CString,
        fs::Permissions,
        os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _},
        sync::mpsc,
        thread,
        time::{Duration, Instant, SystemTime},
    };

    use super::*;

    thread_local! {
        pub(super) static AFTER_LOCK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let mut random = [0; 8];
            getrandom::getrandom(&mut random).unwrap();
            let root =
                std::env::temp_dir().join(format!("mira-data-{:x}", u64::from_ne_bytes(random)));
            fs::create_dir_all(&root).unwrap();
            Self(fs::canonicalize(root).unwrap())
        }

        fn data(&self) -> PathBuf {
            self.0.join("data")
        }

        fn pipe(&self) -> PathBuf {
            fs::create_dir_all(self.data()).unwrap();
            let pipe = self.data().join("pipe");
            let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            pipe
        }

        fn hold(pipe: &Path) -> File {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let writer = OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(pipe);
                match writer {
                    Ok(writer) => return writer,
                    Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                    Err(error) => panic!("nothing started reading the pipe: {error}"),
                }
            }
        }

        fn run(&self, request: Request) -> Value {
            serve_now(&self.data(), request)
        }

        fn value(&self, request: Request) -> Value {
            let reply = self.run(request);
            assert_eq!(reply["ok"], true, "{reply}");
            reply["value"].clone()
        }

        fn reason(&self, request: Request) -> Value {
            let reply = self.run(request);
            assert_eq!(reply["ok"], false, "{reply}");
            reply["reason"].clone()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: &str) -> Request {
        Request::Read {
            path: path.into(),
            range: None,
        }
    }

    fn read_range(path: &str, offset: u64, max_bytes: usize) -> Request {
        Request::Read {
            path: path.into(),
            range: Some(Range { offset, max_bytes }),
        }
    }

    fn write(path: &str, text: &str) -> Request {
        Request::Write {
            path: path.into(),
            text: text.into(),
        }
    }

    fn append(path: &str, text: &str) -> Request {
        Request::Append {
            path: path.into(),
            text: text.into(),
        }
    }

    fn list(path: &str) -> Request {
        Request::List {
            path: Some(path.into()),
        }
    }

    fn stat(path: &str) -> Request {
        Request::Stat { path: path.into() }
    }

    fn remove(path: &str) -> Request {
        Request::Remove { path: path.into() }
    }

    #[test]
    fn a_file_reads_back_what_was_written_and_appended() {
        let folder = Folder::new();
        assert_eq!(folder.value(read("farm/save.json")), Value::Null);
        assert_eq!(folder.value(stat("farm/save.json")), Value::Null);
        assert_eq!(folder.value(list("farm")), json!([]));
        assert_eq!(folder.value(Request::List { path: None }), json!([]));

        folder.value(write("farm/save.json", "{\"runs\":1}"));
        let saved = folder.data().join("farm/save.json");
        for mode in [0o600, 0o660] {
            fs::set_permissions(&saved, Permissions::from_mode(mode)).unwrap();
            folder.value(write("farm/save.json", "{\"runs\":2}"));
            assert_eq!(folder.value(read("farm/save.json")), "{\"runs\":2}");
            assert_eq!(fs::metadata(&saved).unwrap().mode() & 0o777, mode);
        }

        folder.value(append("farm/logs/today.txt", "one\n"));
        folder.value(append("farm/logs/today.txt", "två\n"));
        assert_eq!(folder.value(read("farm/logs/today.txt")), "one\ntvå\n");

        fs::write(folder.data().join("farm/.DS_Store"), "").unwrap();
        let listed = folder.value(list("farm"));
        let shown: Vec<_> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (&entry["name"], &entry["kind"], &entry["size"]))
            .collect();
        assert_eq!(
            shown,
            [
                (&json!("logs"), &json!("folder"), &json!(0)),
                (&json!("save.json"), &json!("file"), &json!(10)),
            ]
        );
        assert_eq!(folder.value(stat("farm/save.json")), listed[1]);
        let written = fs::metadata(folder.data().join("farm/save.json"))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap();
        assert_eq!(listed[1]["modified"], written.as_millis() as u64);
        assert_eq!(
            folder.value(Request::List { path: None })[0]["name"],
            "farm"
        );
    }

    #[test]
    fn removing_takes_a_file_or_an_empty_folder_and_ignores_what_is_missing() {
        let folder = Folder::new();
        folder.value(write("farm/save.json", "{}"));
        assert_eq!(folder.reason(remove("farm")), "folderNotEmpty");
        folder.value(remove("farm/save.json"));
        folder.value(remove("farm/save.json"));
        assert_eq!(folder.value(read("farm/save.json")), Value::Null);
        folder.value(remove("farm"));
        assert!(!folder.data().join("farm").exists());
        folder.value(remove("never/there"));

        let private = folder.data().join("private");
        fs::write(&private, "data").unwrap();
        fs::set_permissions(&private, Permissions::from_mode(0o000)).unwrap();
        std::os::unix::fs::symlink(&private, folder.data().join("alias")).unwrap();
        folder.value(remove("alias"));
        assert!(private.exists());
        folder.value(remove("private"));
        assert!(!private.exists());

        folder.value(write("seen/save.json", "{}"));
        folder.value(remove("seen/save.json"));
        fs::write(folder.data().join("seen/.DS_Store"), "").unwrap();
        assert_eq!(folder.value(list("seen")), json!([]));
        folder.value(remove("seen"));
        assert!(!folder.data().join("seen").exists());

        folder.value(write("kept/save.json", "{}"));
        folder.value(remove("kept/save.json"));
        fs::write(folder.data().join("kept/.DS_Store"), "").unwrap();
        fs::write(folder.data().join("kept/.gitignore"), "").unwrap();
        assert_eq!(folder.reason(remove("kept")), "folderNotEmpty");
        assert!(folder.data().join("kept/.DS_Store").exists());
    }

    #[test]
    fn what_an_interrupted_write_left_is_swept_once_it_is_stale() {
        let folder = Folder::new();
        folder.value(write("farm/logs/save.json", "{}"));
        let stale = folder.data().join("farm/logs/.mira-1-1.tmp");
        let in_flight = folder.data().join("farm/.mira-2-2.tmp");
        let hidden = folder.data().join("farm/.DS_Store");
        let named_alike = folder.data().join(".git/.mira-3-3.tmp");
        fs::create_dir_all(named_alike.parent().unwrap()).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(120);
        for (path, modified) in [
            (&stale, long_ago),
            (&in_flight, SystemTime::now()),
            (&hidden, long_ago),
            (&named_alike, long_ago),
        ] {
            fs::write(path, "half").unwrap();
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        }

        data_file::sweep(&folder.data());

        assert!(!stale.exists());
        assert!(in_flight.exists() && hidden.exists() && named_alike.exists());
        assert_eq!(folder.value(read("farm/logs/save.json")), "{}");
    }

    #[test]
    fn paths_that_leave_the_data_folder_are_refused() {
        let folder = Folder::new();
        fs::write(folder.0.join("secret.txt"), "token").unwrap();
        let long = "a/".repeat(MAX_PATH_BYTES / 2) + "a";
        let long_name = format!("{}/save.json", "a".repeat(MAX_NAME_BYTES + 1));
        for path in [
            "",
            "../secret.txt",
            "farm/../../secret.txt",
            "/etc/hosts",
            "farm//save.json",
            "farm/",
            "./save.json",
            ".hidden",
            "farm/.mira-1-1.tmp",
            "farm\\save.json",
            "farm/sa\0ve.json",
            long.as_str(),
            long_name.as_str(),
        ] {
            for request in [
                read(path),
                read_range(path, 0, 4),
                write(path, "x"),
                append(path, "x"),
                list(path),
                stat(path),
                remove(path),
            ] {
                assert_eq!(folder.reason(request), "invalidPath", "{path:?}");
            }
        }
        assert_eq!(
            fs::read_to_string(folder.0.join("secret.txt")).unwrap(),
            "token"
        );
        assert!(!folder.data().exists());
    }

    #[test]
    fn failures_name_their_reason() {
        let folder = Folder::new();
        folder.value(write("farm/save.json", "{}"));
        assert_eq!(folder.reason(read("farm")), "notFile");
        assert_eq!(folder.reason(read_range("farm", 0, 4)), "notFile");
        folder.pipe();
        assert_eq!(
            folder.reason(Request::ReadVersioned {
                path: "pipe".into()
            }),
            "notFile"
        );
        assert_eq!(folder.reason(write("farm", "x")), "notFile");
        assert_eq!(folder.reason(append("farm", "x")), "notFile");
        assert_eq!(folder.reason(list("farm/save.json")), "notFolder");
        assert_eq!(folder.reason(read("farm/save.json/inner")), "notFolder");
        assert_eq!(
            folder.reason(write("farm/save.json/inner", "x")),
            "notFolder"
        );
        assert_eq!(
            folder.reason(append("farm/save.json/inner", "x")),
            "notFolder"
        );

        let locked = folder.data().join("farm/locked.txt");
        fs::write(&locked, "keep").unwrap();
        fs::set_permissions(&locked, Permissions::from_mode(0o400)).unwrap();
        assert_eq!(folder.reason(write("farm/locked.txt", "x")), "denied");
        assert_eq!(folder.reason(append("farm/locked.txt", "x")), "denied");
        assert_eq!(folder.value(read("farm/locked.txt")), "keep");

        fs::write(
            folder.data().join("farm/latin1.txt"),
            [0x63, 0x61, 0x66, 0xe9],
        )
        .unwrap();
        assert_eq!(folder.reason(read("farm/latin1.txt")), "invalidUtf8");
        assert_eq!(
            folder.reason(read_range("farm/latin1.txt", 0, 4)),
            "invalidUtf8"
        );

        let most = "a".repeat(MAX_BYTES);
        folder.value(write("farm/big.txt", &most));
        assert_eq!(
            folder.value(read("farm/big.txt")).as_str().map(str::len),
            Some(MAX_BYTES)
        );
        folder.value(append("farm/big.txt", "b"));
        assert_eq!(folder.reason(read("farm/big.txt")), "tooLarge");
        assert_eq!(
            folder.value(read_range("farm/big.txt", MAX_BYTES as u64 - 3, 4)),
            json!({ "text": "aaab", "nextOffset": MAX_BYTES + 1, "eof": true })
        );
        let over = format!("{most}b");
        assert_eq!(folder.reason(write("farm/over.txt", &over)), "tooLarge");
        assert_eq!(folder.reason(append("farm/over.txt", &over)), "tooLarge");
        assert_eq!(folder.value(stat("farm/over.txt")), Value::Null);

        fs::create_dir_all(folder.data().join("many")).unwrap();
        for index in 0..MAX_ENTRIES {
            fs::write(folder.data().join(format!("many/{index}")), "").unwrap();
        }
        assert_eq!(
            folder.value(list("many")).as_array().map(Vec::len),
            Some(MAX_ENTRIES)
        );
        fs::write(folder.data().join("many/one-more"), "").unwrap();
        assert_eq!(folder.reason(list("many")), "tooManyEntries");
    }

    #[test]
    fn ranged_reads_distinguish_a_split_character_from_invalid_text() {
        let folder = Folder::new();
        folder.value(write("log", "abc🌍"));
        for offset in 4..7 {
            assert_eq!(folder.reason(read_range("log", offset, 4)), "invalidUtf8");
        }
        for limit in 4..=6 {
            assert_eq!(
                folder.value(read_range("log", 0, limit)),
                json!({ "text": "abc", "nextOffset": 3, "eof": false })
            );
        }
        fs::write(folder.data().join("log"), [b'a', 0xff, b'b', b'c', b'd']).unwrap();
        assert_eq!(folder.reason(read_range("log", 0, 4)), "invalidUtf8");
    }

    #[test]
    fn a_stalled_append_does_not_block_an_unrelated_update() {
        let folder = Folder::new();
        folder.value(write("save.json", "1"));
        let external = folder.0.join("synced");
        fs::write(&external, "a").unwrap();
        std::os::unix::fs::symlink(&external, folder.data().join("log")).unwrap();
        let path = "save.json".to_owned();
        let snapshot = folder.value(Request::ReadVersioned { path: path.clone() });
        let update = Request::WriteIfUnchanged {
            path,
            version: snapshot["version"].as_str().unwrap().into(),
            text: "2".into(),
        };

        let root = folder.data();
        let log = File::open(&external).unwrap();
        AFTER_LOCK.set(Some(Box::new(move || {
            assert!(matches!(log.try_lock(), Err(fs::TryLockError::WouldBlock)));
            let (done, committed) = mpsc::channel();
            let writer = thread::spawn(move || {
                let _ = done.send(perform(&root, update));
            });
            let result = committed.recv_timeout(Duration::from_secs(2)).unwrap();
            writer.join().unwrap();
            assert_eq!(result, Ok(Value::Bool(true)));
        })));
        folder.value(append("log", "b"));

        assert_eq!(folder.value(read("save.json")), "2");
        assert_eq!(fs::read_to_string(external).unwrap(), "ab");
    }

    #[test]
    fn an_append_through_a_link_reopens_a_replaced_file() {
        let folder = Folder::new();
        folder.value(write("save", "old"));
        let save = folder.data().join("save");
        fs::hard_link(&save, folder.data().join("original")).unwrap();
        std::os::unix::fs::symlink(&save, folder.data().join("alias")).unwrap();
        AFTER_LOCK.set(Some(Box::new(move || {
            data_file::write(&save, b"new").unwrap();
        })));

        folder.value(append("alias", "!"));

        assert_eq!(folder.value(read("save")), "new!");
        assert_eq!(folder.value(read("original")), "old");
    }

    #[test]
    fn concurrent_processes_keep_every_committed_increment() {
        use std::{env, process::Command};

        const CHILD_ROOT: &str = "MIRA_INCREMENT_TEST_ROOT";
        const INCREMENTS: usize = 100;
        if let Some(root) = env::var_os(CHILD_ROOT) {
            let root = Path::new(&root);
            for _ in 0..INCREMENTS {
                let committed = (0..=INCREMENTS).any(|_| {
                    let snapshot = super::read(root, "count", ReadMode::Versioned).unwrap();
                    let count: usize = snapshot["text"].as_str().unwrap().parse().unwrap();
                    let version = snapshot["version"].as_str().unwrap().to_owned();
                    let next = (count + 1).to_string();
                    super::write(root, "count", &next, Some(version)).unwrap() == true
                });
                assert!(committed);
            }
            return;
        }

        let folder = Folder::new();
        folder.value(write("count", "0"));
        let start = || {
            Command::new(env::current_exe().unwrap())
                .args(["--exact", thread::current().name().unwrap()])
                .env(CHILD_ROOT, folder.data())
                .spawn()
                .unwrap()
        };
        let mut first = start();
        let mut second = start();
        let statuses = [first.wait().unwrap(), second.wait().unwrap()];
        assert!(statuses.iter().all(std::process::ExitStatus::success));
        assert_eq!(folder.value(read("count")), (2 * INCREMENTS).to_string());
    }

    #[test]
    fn only_one_writer_can_commit_the_same_snapshot() {
        let folder = Folder::new();
        let path = "farm/save.json";
        fs::create_dir_all(folder.data().join("farm")).unwrap();
        std::os::unix::fs::symlink(folder.data().join("farm"), folder.data().join("alias"))
            .unwrap();
        for _ in 0..3 {
            let snapshot = folder.value(Request::ReadVersioned { path: path.into() });
            let version = snapshot["version"].as_str();
            let ready = std::sync::Barrier::new(4);
            let winners = thread::scope(|scope| {
                let writers: Vec<_> = (0..4)
                    .map(|i| {
                        let path = if i % 2 == 0 { path } else { "alias/save.json" }.to_owned();
                        let text = i.to_string();
                        let request = match version {
                            None => Request::Create { path, text },
                            Some(version) => Request::WriteIfUnchanged {
                                path,
                                text,
                                version: version.into(),
                            },
                        };
                        let ready = &ready;
                        let folder = &folder;
                        scope.spawn(move || {
                            ready.wait();
                            (folder.value(request) == true).then(|| i.to_string())
                        })
                    })
                    .collect();
                writers
                    .into_iter()
                    .filter_map(|w| w.join().unwrap())
                    .collect::<Vec<_>>()
            });
            assert_eq!(winners.len(), 1);
            assert_eq!(folder.value(read(path)), winners[0]);
        }
    }

    #[test]
    fn a_stale_update_cannot_undo_an_append_or_recreate_a_removed_file() {
        let folder = Folder::new();
        let path = "save.json";
        let update = || {
            let snapshot = folder.value(Request::ReadVersioned { path: path.into() });
            Request::WriteIfUnchanged {
                path: path.into(),
                text: "2".into(),
                version: snapshot["version"].as_str().unwrap().into(),
            }
        };
        folder.value(write(path, "1"));
        let stale = update();
        fs::hard_link(folder.data().join(path), folder.data().join("linked")).unwrap();
        folder.value(append("linked", "0"));
        assert_eq!(folder.value(stale), false);
        assert_eq!(folder.value(read(path)), "10");
        let stale = update();
        folder.value(remove(path));
        assert_eq!(folder.value(stale), false);
        assert_eq!(folder.value(read(path)), Value::Null);
    }

    #[test]
    fn a_write_replaces_the_file_whole_and_leaves_nothing_behind() {
        let folder = Folder::new();
        folder.value(write("farm/save.json", "old"));
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let folder = &folder;
                scope.spawn(move || {
                    for _ in 0..50 {
                        folder.value(write("farm/save.json", &writer.to_string().repeat(4096)));
                    }
                });
            }
            for _ in 0..200 {
                let text = folder.value(read("farm/save.json"));
                let text = text.as_str().unwrap();
                assert!(
                    text == "old"
                        || (text.len() == 4096
                            && text.bytes().all(|byte| byte == text.as_bytes()[0])),
                    "read a torn file of {} bytes",
                    text.len()
                );
            }
        });
        let left: Vec<_> = fs::read_dir(folder.data().join("farm"))
            .unwrap()
            .map(|item| item.unwrap().file_name())
            .collect();
        assert_eq!(left, ["save.json"]);
    }

    #[test]
    fn lines_appended_from_several_tabs_stay_whole() {
        let folder = Folder::new();
        std::thread::scope(|scope| {
            for tab in 0..4 {
                let folder = &folder;
                scope.spawn(move || {
                    for _ in 0..100 {
                        folder.value(append(
                            "log.txt",
                            &format!("{}\n", tab.to_string().repeat(200)),
                        ));
                    }
                });
            }
        });
        let text = folder.value(read("log.txt"));
        let lines: Vec<&str> = text.as_str().unwrap().lines().collect();
        assert_eq!(lines.len(), 400);
        assert!(
            lines.iter().all(
                |line| line.len() == 200 && line.bytes().all(|byte| byte == line.as_bytes()[0])
            )
        );
    }

    #[test]
    fn a_link_placed_in_the_data_folder_is_followed() {
        let folder = Folder::new();
        let outside = folder.0.join("synced");
        fs::create_dir_all(outside.join("logs")).unwrap();
        fs::write(outside.join("save.json"), "old").unwrap();
        fs::create_dir_all(folder.data()).unwrap();
        std::os::unix::fs::symlink(outside.join("save.json"), folder.data().join("save.json"))
            .unwrap();
        std::os::unix::fs::symlink(outside.join("logs"), folder.data().join("logs")).unwrap();

        assert_eq!(folder.value(read("save.json")), "old");
        folder.value(write("save.json", "new"));
        folder.value(append("logs/today.txt", "line\n"));
        assert_eq!(
            fs::read_to_string(outside.join("save.json")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read_to_string(outside.join("logs/today.txt")).unwrap(),
            "line\n"
        );
        assert_eq!(folder.value(stat("logs"))["kind"], "folder");

        std::os::unix::fs::symlink(outside.join("gone.json"), folder.data().join("gone.json"))
            .unwrap();
        assert_eq!(folder.reason(write("gone.json", "x")), "io");
        assert!(folder.data().join("gone.json").is_symlink());
        assert!(!outside.join("gone.json").exists());
        folder.value(remove("gone.json"));
        assert!(!folder.data().join("gone.json").is_symlink());

        folder.value(remove("save.json"));
        assert_eq!(folder.value(read("save.json")), Value::Null);
        assert_eq!(
            fs::read_to_string(outside.join("save.json")).unwrap(),
            "new"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_runs_calls_wait_for_each_other_but_not_for_another_runs() {
        let folder = Folder::new();
        let pipe = folder.pipe();

        let run = Arc::new(Queue::default());
        let serve = |queue: &Arc<Queue>, request: Request| {
            let (root, queue) = (folder.data(), queue.clone());
            tokio::spawn(async move { serve_in(&Handle::current(), root, &queue, request).await })
        };
        let blocked = serve(&run, read("pipe"));
        let reading = Folder::hold(&pipe);
        let waiting = serve(&run, write("mine.txt", "x"));
        let other = serve(&Arc::new(Queue::default()), write("theirs.txt", "x"));
        let theirs = other.await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let jumped_ahead = folder.data().join("mine.txt").exists();
        blocked.abort();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let jumped_a_cancelled_call = folder.data().join("mine.txt").exists();
        drop(reading);

        assert_eq!(theirs["ok"], true);
        assert!(!jumped_ahead);
        assert!(!jumped_a_cancelled_call);
        assert_eq!(waiting.await.unwrap()["ok"], true);
        assert!(folder.data().join("mine.txt").exists());
    }

    #[test]
    fn a_tab_closes_while_one_of_its_file_calls_is_stuck() {
        let folder = Folder::new();
        let pipe = folder.pipe();
        let workers = Builder::new_current_thread().build().unwrap();
        let tab = Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let (handle, root) = (workers.handle().clone(), folder.data());
        let written = tab.block_on(serve_in(
            &handle,
            root.clone(),
            &Queue::default(),
            write("save.json", "{}"),
        ));
        assert_eq!(written["ok"], true);
        tab.spawn(async move { serve_in(&handle, root, &Queue::default(), read("pipe")).await });
        let reading = Folder::hold(&pipe);

        let (closed, closing) = mpsc::channel();
        thread::spawn(move || {
            drop(tab);
            let _ = closed.send(());
        });
        let closed = closing.recv_timeout(Duration::from_secs(2));
        drop(reading);

        assert!(closed.is_ok());
    }
}
