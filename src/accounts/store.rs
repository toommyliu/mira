use std::{
    collections::VecDeque,
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task};

use super::migration;
use crate::data_file;

pub(crate) trait Document: Clone + Default + Send + Sync + 'static {
    const NAME: &'static str;

    fn parse(bytes: &[u8]) -> Result<Self, String>;

    fn encode(&self) -> serde_json::Result<Vec<u8>>;
}

#[cfg(test)]
thread_local! {
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn read<D: Document>(path: &Path) -> Result<D, String> {
    #[cfg(test)]
    READS.set(READS.get() + 1);
    match fs::read(path) {
        Ok(bytes) => {
            D::parse(&bytes).map_err(|error| format!("{} isn't valid: {error}", path.display()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(D::default()),
        Err(error) => Err(format!("couldn't read {}: {error}", path.display())),
    }
}

pub(super) fn persist<D: Document>(path: &Path, document: &D) -> io::Result<()> {
    let mut bytes = document.encode().map_err(io::Error::other)?;
    bytes.push(b'\n');
    data_file::write_secret(path, &bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Revision {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
}

impl Revision {
    fn of(path: &Path) -> io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(file) => Ok(Some(Self {
                device: file.dev(),
                inode: file.ino(),
                size: file.len(),
                modified: (file.mtime(), file.mtime_nsec()),
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum WriteError {
    #[error("{0}.json changed outside Mira")]
    ChangedOutside(&'static str),
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn write<D: Document>(
    path: &Path,
    expected: Option<Revision>,
    next: &D,
) -> Result<Option<Revision>, WriteError> {
    if Revision::of(path)? != expected {
        return Err(WriteError::ChangedOutside(D::NAME));
    }
    persist(path, next)?;
    Ok(Revision::of(path).ok().flatten())
}

#[derive(Clone)]
pub(crate) struct Write(Shared<Task<Result<Option<Revision>, Arc<WriteError>>>>);

type OnSave = Box<dyn FnOnce(&mut App)>;
type OnFailure = Box<dyn FnOnce(SharedString, &mut App)>;

struct Pending<D> {
    before: Arc<D>,
    write: Write,
    on_save: Option<OnSave>,
    on_failure: Option<OnFailure>,
}

pub(crate) struct Store<D> {
    path: PathBuf,
    document: Result<Arc<D>, Unloaded>,
    revision: Option<Revision>,
    generation: u64,
    pending: VecDeque<Pending<D>>,
    save_error: Option<SharedString>,
}

struct Unloaded(SharedString);

struct Loaded<D> {
    document: Result<Arc<D>, Unloaded>,
    revision: Option<Revision>,
}

fn load<D: Document>(path: &Path) -> Loaded<D> {
    let migrated = path.parent().map_or(Ok(()), migration::split_setups);
    let revision = Revision::of(path);
    let document = migrated
        .and_then(|()| match &revision {
            Ok(_) => read(path),
            Err(error) => Err(format!("couldn't read {}: {error}", path.display())),
        })
        .map(Arc::new)
        .map_err(|error| Unloaded(error.into()));
    Loaded {
        document,
        revision: revision.ok().flatten(),
    }
}

impl<D: Document> Global for Store<D> {}

impl<D: Document> Store<D> {
    pub(crate) fn open(path: PathBuf) -> Self {
        let Loaded { document, revision } = load(&path);
        Self {
            document,
            path,
            generation: 0,
            revision,
            pending: VecDeque::new(),
            save_error: None,
        }
    }

    pub(super) fn drain(cx: &mut App) {
        if let Some(write) = Self::read(cx).last_write() {
            let _ = cx.foreground_executor().block_on(write.0);
            Self::finish(cx);
        }
    }

    pub(super) fn reload(cx: &mut App) {
        let store = Self::read(cx);
        if store.pending.is_empty() {
            let loaded = load(&store.path);
            Self::replace(loaded, cx);
        }
    }

    fn replace(loaded: Loaded<D>, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        store.document = loaded.document;
        store.revision = loaded.revision;
        store.generation += 1;
        store.save_error = None;
    }

    pub(crate) fn read(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn open_error(&self) -> Option<&SharedString> {
        self.document.as_ref().err().map(|error| &error.0)
    }

    pub(super) fn loaded(&self) -> Option<&D> {
        self.document.as_deref().ok()
    }

    pub(crate) fn save_error(&self) -> Option<SharedString> {
        self.save_error.clone()
    }

    fn last_write(&self) -> Option<Write> {
        self.pending.back().map(|pending| pending.write.clone())
    }

    pub(crate) async fn wait(write: Write, cx: &mut AsyncApp) -> io::Result<()> {
        let result = write.0.await;
        cx.update(Self::finish);
        result.map(|_| ()).map_err(io::Error::other)
    }

    pub(crate) async fn flush(cx: &mut AsyncApp) -> io::Result<()> {
        while let Some(write) = cx.update(|cx| Self::read(cx).last_write()) {
            Self::wait(write, cx).await?;
        }
        Ok(())
    }

    pub(super) fn edit<T, E: From<io::Error>>(
        cx: &mut App,
        change: impl FnOnce(&mut D) -> Result<T, E>,
    ) -> Result<T, E> {
        let store = Self::read(cx);
        let before = store
            .document
            .as_ref()
            .map_err(|error| io::Error::other(error.0.to_string()))?
            .clone();
        let mut document = (*before).clone();
        let result = change(&mut document)?;
        let document = Arc::new(document);
        let previous = store.last_write();
        let revision = store.revision;
        let path = store.path.clone();
        let write = Write(
            cx.background_spawn({
                let next = document.clone();
                async move {
                    let expected = match previous {
                        Some(write) => write.0.await?,
                        None => revision,
                    };
                    write(&path, expected, &*next).map_err(Arc::new)
                }
            })
            .shared(),
        );
        let store = cx.global_mut::<Self>();
        store.save_error = None;
        store.generation += 1;
        store.document = Ok(document);
        store.pending.push_back(Pending {
            before,
            write: write.clone(),
            on_save: None,
            on_failure: None,
        });
        cx.spawn(async move |cx| {
            let _ = write.0.await;
            cx.update(Self::finish);
        })
        .detach();
        Ok(result)
    }

    fn latest(cx: &mut App) -> &mut Pending<D> {
        cx.global_mut::<Self>()
            .pending
            .back_mut()
            .expect("save just queued")
    }

    pub(super) fn latest_write(cx: &mut App) -> Write {
        Self::latest(cx).write.clone()
    }

    pub(crate) fn after_save(cx: &mut App, action: impl FnOnce(&mut App) + 'static) {
        Self::latest(cx).on_save = Some(Box::new(action));
    }

    pub(crate) fn on_failure(cx: &mut App, action: impl FnOnce(SharedString, &mut App) + 'static) {
        Self::latest(cx).on_failure = Some(Box::new(action));
    }

    fn finish(cx: &mut App) {
        while let Some(result) = Self::read(cx)
            .pending
            .front()
            .and_then(|pending| pending.write.0.clone().now_or_never())
        {
            let store = cx.global_mut::<Self>();
            let pending = store.pending.pop_front().unwrap();
            match result {
                Ok(revision) => {
                    store.revision = revision;
                    store.save_error = None;
                    if let Some(action) = pending.on_save {
                        action(cx);
                    }
                }
                Err(error) => {
                    store.generation += 1;
                    store.document = Ok(pending.before);
                    let message: SharedString =
                        format!("couldn't save the {}: {error}", D::NAME).into();
                    tracing::error!("{message}");
                    store.save_error = Some(message.clone());
                    let rest = std::mem::take(&mut store.pending);
                    for action in pending
                        .on_failure
                        .into_iter()
                        .chain(rest.into_iter().filter_map(|edit| edit.on_failure))
                    {
                        action(message.clone(), cx);
                    }
                    if matches!(*error, WriteError::ChangedOutside(_)) {
                        let store = cx.global_mut::<Self>();
                        let refreshed = load(&store.path);
                        store.generation += 1;
                        store.document = refreshed.document;
                        store.revision = refreshed.revision;
                    }
                }
            }
        }
    }

    pub(crate) async fn sync(cx: &mut AsyncApp) -> io::Result<()> {
        loop {
            let saved = Self::flush(cx).await;
            let (path, revision, known) = cx.update(|cx| {
                let store = Self::read(cx);
                let known = store.revision.is_some() || store.document.is_ok();
                (store.path.clone(), store.revision, known)
            });
            let changed = cx
                .background_executor()
                .spawn(async move {
                    let same =
                        known && matches!(Revision::of(&path), Ok(current) if current == revision);
                    (!same).then(|| load(&path))
                })
                .await;
            let applied = cx.update(|cx| {
                let store = Self::read(cx);
                if !store.pending.is_empty() || store.revision != revision {
                    return false;
                }
                if let Some(changed) = changed {
                    Self::replace(changed, cx);
                }
                true
            });
            if applied {
                return saved;
            }
        }
    }
}

#[cfg(test)]
mod tests;
