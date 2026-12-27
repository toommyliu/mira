mod mutation;
mod path;
mod read;
#[cfg(test)]
mod tests;
pub(crate) mod watch;

use std::{
    fs::Metadata,
    io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    runtime::{Builder, Handle, Runtime},
    sync::Mutex,
};

use self::path::locate;
use super::reply::Answer;
use crate::data_file;
#[cfg(test)]
pub(crate) use watch::Request as WatchRequest;

const MAX_UPDATE_BYTES: usize = 1024 * 1024;
const MAX_BYTES: usize = 8 * 1024 * 1024;

struct Files {
    root: PathBuf,
    workers: Runtime,
    watches: watch::Hub,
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
    let files = FILES.get_or_init(|| Files {
        root,
        workers,
        watches: watch::Hub::default(),
    });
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
    },
    ReadChunk {
        path: String,
        offset: u64,
        max_bytes: usize,
    },
    Snapshot {
        path: String,
    },
    Create {
        path: String,
        text: String,
    },
    Commit {
        path: String,
        text: String,
        version: Option<String>,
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

#[derive(Default)]
pub(crate) struct Queue(Arc<Mutex<()>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Reason {
    InvalidPath,
    NotFile,
    NotFolder,
    FolderNotEmpty,
    TooLarge,
    TooManyEntries,
    InvalidUtf8,
    Denied,
    Io,
}

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Chunk {
    text: String,
    next_offset: u64,
    eof: bool,
}

#[derive(Serialize)]
struct Snapshot {
    text: String,
    version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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
        None => unavailable("the data folder isn't set up".into()),
    }
}

async fn serve_in(workers: &Handle, root: PathBuf, queue: &Queue, request: Request) -> Value {
    let turn = queue.0.clone().lock_owned().await;
    workers
        .spawn_blocking(move || {
            let _turn = turn;
            perform(&root, request)
        })
        .await
        .unwrap_or_else(|error| unavailable(format!("the file operation stopped: {error}")))
}

#[cfg(test)]
pub(super) fn serve_now(root: &Path, request: Request) -> Value {
    perform(root, request)
}

#[derive(Serialize)]
struct FileValue<T> {
    value: T,
}

fn unavailable(message: String) -> Value {
    reply!(Answer<(), Reason>, Answer::failure(Reason::Io, message))
}

fn answer<T>(result: Result<T, Failure>) -> Answer<FileValue<T>, Reason> {
    match result {
        Ok(value) => Answer::success(FileValue { value }),
        Err(Failure { reason, message }) => Answer::failure(reason, message),
    }
}

fn perform(root: &Path, request: Request) -> Value {
    match request {
        Request::Read { path } => reply!(
            Answer<FileValue<Option<String>>, Reason>,
            answer(read::read(root, &path))
        ),
        Request::ReadChunk {
            path,
            offset,
            max_bytes,
        } => reply!(
            Answer<FileValue<Option<Chunk>>, Reason>,
            answer(read::chunk(root, &path, offset, max_bytes))
        ),
        Request::Snapshot { path } => reply!(
            Answer<FileValue<Option<Snapshot>>, Reason>,
            answer(read::snapshot(root, &path))
        ),
        Request::Create { path, text } => reply!(
            Answer<FileValue<bool>, Reason>,
            answer(mutation::create(root, &path, &text))
        ),
        Request::Commit {
            path,
            text,
            version,
        } => reply!(
            Answer<FileValue<bool>, Reason>,
            answer(mutation::commit(root, &path, &text, version.as_deref()))
        ),
        Request::Write { path, text } => reply!(
            Answer<FileValue<()>, Reason>,
            answer(mutation::write(root, &path, &text))
        ),
        Request::Append { path, text } => reply!(
            Answer<FileValue<()>, Reason>,
            answer(mutation::append(root, &path, &text))
        ),
        Request::List { path } => reply!(
            Answer<FileValue<Vec<Entry>>, Reason>,
            answer(read::list(root, path.as_deref()))
        ),
        Request::Stat { path } => reply!(
            Answer<FileValue<Option<Entry>>, Reason>,
            answer(read::stat(root, &path))
        ),
        Request::Remove { path } => {
            reply!(
                Answer<FileValue<()>, Reason>,
                answer(mutation::remove(root, &path))
            )
        }
    }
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

fn fits_update(path: &str, size: usize) -> Result<(), Failure> {
    if size > MAX_UPDATE_BYTES {
        return Err(Failure::new(
            Reason::TooLarge,
            "update",
            path,
            "the JSON is larger than 1 MiB",
        ));
    }
    Ok(())
}
