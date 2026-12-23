use std::{
    collections::VecDeque,
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task};

use super::migration;
use crate::data_file;

const REPLAYS: u8 = 3;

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
struct Contents {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Revision {
    contents: Contents,
    mode: u32,
    changed: (i64, i64),
}

impl Revision {
    fn of(path: &Path) -> io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(file) => Ok(Some(Self {
                contents: Contents {
                    device: file.dev(),
                    inode: file.ino(),
                    size: file.len(),
                    modified: (file.mtime(), file.mtime_nsec()),
                },
                mode: file.mode(),
                changed: (file.ctime(), file.ctime_nsec()),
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
    let contents = |revision: Revision| revision.contents;
    if Revision::of(path)?.map(contents) != expected.map(contents) {
        return Err(WriteError::ChangedOutside(D::NAME));
    }
    persist(path, next)?;
    Ok(Revision::of(path).ok().flatten())
}

#[derive(Clone)]
pub(crate) struct Write(Shared<Task<Result<Option<Revision>, Arc<WriteError>>>>);

type OnSave = Box<dyn FnOnce(&mut App)>;
type OnFailure = Box<dyn FnOnce(SharedString, &mut App)>;

type Change<D> = Rc<dyn Fn(&mut D, &App) -> bool>;

struct Replay<D> {
    change: Change<D>,
    left: u8,
}

struct Pending<D> {
    before: Arc<D>,
    write: Write,
    on_save: Vec<OnSave>,
    on_failure: Vec<OnFailure>,
    replays: Vec<Replay<D>>,
}

pub(crate) struct Store<D> {
    path: PathBuf,
    document: Result<Arc<D>, Unloaded>,
    revision: Option<Revision>,
    generation: u64,
    migrated: bool,
    pending: VecDeque<Pending<D>>,
    replays: Vec<Replay<D>>,
    save_error: Option<SharedString>,
}

#[derive(PartialEq, Eq)]
struct Unloaded(SharedString);

struct Loaded<D> {
    document: Result<Arc<D>, Unloaded>,
    revision: Option<Revision>,
    migrated: bool,
}

fn load<D: Document>(path: &Path) -> Loaded<D> {
    let migration = path.parent().map_or(Ok(()), migration::split_setups);
    let migrated = migration.is_ok();
    let revision = Revision::of(path);
    let document = migration
        .and_then(|()| match &revision {
            Ok(_) => read(path),
            Err(error) => Err(format!("couldn't read {}: {error}", path.display())),
        })
        .map(Arc::new)
        .map_err(|error| Unloaded(error.into()));
    Loaded {
        document,
        revision: revision.ok().flatten(),
        migrated,
    }
}

impl<D: Document> Global for Store<D> {}

impl<D: Document> Store<D> {
    pub(crate) fn open(path: PathBuf) -> Self {
        let Loaded {
            document,
            revision,
            migrated,
        } = load(&path);
        Self {
            document,
            path,
            generation: 0,
            revision,
            migrated,
            pending: VecDeque::new(),
            replays: Vec::new(),
            save_error: None,
        }
    }

    pub(super) fn drain(cx: &mut App) {
        loop {
            while let Some(write) = Self::read(cx).last_write() {
                let _ = cx.foreground_executor().block_on(write.0);
                Self::finish(cx);
            }
            if Self::read(cx).replays.is_empty() {
                return;
            }
            Self::reload(cx);
            if Self::read(cx).pending.is_empty() {
                return;
            }
        }
    }

    pub(super) fn reload(cx: &mut App) {
        let store = Self::read(cx);
        if store.pending.is_empty() {
            let loaded = load(&store.path);
            cx.global_mut::<Self>().save_error = None;
            Self::replace(loaded, cx);
            Self::replay(cx);
        }
    }

    fn replace(loaded: Loaded<D>, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        store.document = loaded.document;
        store.revision = loaded.revision;
        store.migrated = loaded.migrated;
        store.generation += 1;
    }

    fn failed_the_same_way(&self, loaded: &Loaded<D>) -> bool {
        self.revision == loaded.revision
            && self.migrated == loaded.migrated
            && matches!((&self.document, &loaded.document), (Err(old), Err(new)) if old == new)
    }

    fn replay(cx: &mut App) {
        let store = Self::read(cx);
        if store.replays.is_empty() || !store.pending.is_empty() {
            return;
        }
        let Some(before) = store.document.as_ref().ok().cloned() else {
            return;
        };
        let replays = std::mem::take(&mut cx.global_mut::<Self>().replays);
        let mut document = (*before).clone();
        let mut changed = false;
        for replay in &replays {
            changed |= (replay.change)(&mut document, cx);
        }
        if changed {
            Self::queue(before, document, replays, cx);
        }
    }

    fn sync_soon(cx: &App) {
        cx.spawn(async |cx| {
            let _ = Self::sync(cx).await;
        })
        .detach();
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

    pub(crate) fn unmigrated(&self) -> bool {
        !self.migrated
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
        cx.global_mut::<Self>().save_error = None;
        Self::queue(before, document, Vec::new(), cx);
        Ok(result)
    }

    pub(super) fn edit_or_replay(cx: &mut App, change: impl Fn(&mut D, &App) -> bool + 'static) {
        let store = Self::read(cx);
        let replay = Replay {
            change: Rc::new(change),
            left: REPLAYS,
        };
        if store.replays.is_empty()
            && let Some(before) = store.document.as_ref().ok().cloned()
        {
            let mut document = (*before).clone();
            if (replay.change)(&mut document, cx) {
                Self::queue(before, document, vec![replay], cx);
                return;
            }
        }
        cx.global_mut::<Self>().replays.push(replay);
        Self::sync_soon(cx);
    }

    fn queue(before: Arc<D>, document: D, replays: Vec<Replay<D>>, cx: &mut App) {
        let store = Self::read(cx);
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
        store.generation += 1;
        store.document = Ok(document);
        store.pending.push_back(Pending {
            before,
            write: write.clone(),
            on_save: Vec::new(),
            on_failure: Vec::new(),
            replays,
        });
        cx.spawn(async move |cx| {
            let _ = write.0.await;
            cx.update(Self::finish);
        })
        .detach();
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
        Self::latest(cx).on_save.push(Box::new(action));
    }

    pub(crate) fn on_failure(cx: &mut App, action: impl FnOnce(SharedString, &mut App) + 'static) {
        Self::latest(cx).on_failure.push(Box::new(action));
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
                    for action in pending.on_save {
                        action(cx);
                    }
                }
                Err(error) => {
                    store.generation += 1;
                    store.document = Ok(pending.before.clone());
                    let failed: Vec<_> = std::iter::once(pending)
                        .chain(std::mem::take(&mut store.pending))
                        .collect();
                    Self::fail(failed, &error, cx);
                }
            }
        }
    }

    fn fail(failed: Vec<Pending<D>>, error: &WriteError, cx: &mut App) {
        let outside = matches!(error, WriteError::ChangedOutside(_));
        let message: SharedString = format!("couldn't save the {}: {error}", D::NAME).into();
        let mut lost = false;
        let mut on_failure = Vec::new();
        let mut earlier = Vec::new();
        let store = cx.global_mut::<Self>();
        for edit in failed {
            on_failure.extend(edit.on_failure);
            lost |= edit.replays.is_empty();
            for replay in edit.replays {
                match replay.left.checked_sub(1).filter(|_| outside) {
                    Some(left) => earlier.push(Replay { left, ..replay }),
                    None => lost = true,
                }
            }
        }
        earlier.append(&mut store.replays);
        store.replays = earlier;
        if lost {
            tracing::error!("{message}");
            store.save_error = Some(message.clone());
        } else {
            tracing::warn!("{message}, so the change will be made again");
        }
        for action in on_failure {
            action(message.clone(), cx);
        }
        if outside {
            Self::sync_soon(cx);
        }
    }

    pub(crate) async fn sync(cx: &mut AsyncApp) -> io::Result<()> {
        loop {
            let saved = Self::flush(cx).await;
            let (path, revision, known) = cx.update(|cx| {
                let store = Self::read(cx);
                let known = store.migrated && (store.revision.is_some() || store.document.is_ok());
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
                if let Some(changed) = changed
                    && !store.failed_the_same_way(&changed)
                {
                    Self::replace(changed, cx);
                }
                Self::replay(cx);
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
