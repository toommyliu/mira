use std::{
    collections::VecDeque,
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};

use super::migration;
use crate::data_file;

const REPLAYS: u8 = 3;

pub(crate) trait Document: Clone + Default + Send + Sync + 'static {
    const NAME: &'static str;

    type Change: Clone + Serialize + DeserializeOwned + Send + Sync + 'static;

    fn parse(bytes: &[u8]) -> Result<Self, String>;

    fn encode(&self) -> serde_json::Result<Vec<u8>>;

    fn apply(&mut self, change: &Self::Change) -> bool;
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

fn digest<D: Document>(document: &D) -> io::Result<String> {
    let bytes = document.encode().map_err(io::Error::other)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn journal_path<D: Document>(document: &Path) -> PathBuf {
    document.with_file_name(format!("{}-pending.json", D::NAME))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal<C> {
    changes: Vec<C>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commits: Option<String>,
}

impl<C: Serialize + DeserializeOwned> Journal<C> {
    fn read(path: &Path) -> Option<Self> {
        data_file::load_json(path)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        bytes.push(b'\n');
        data_file::write_secret(path, &bytes)
    }

    fn append(path: &Path, changes: Vec<C>) {
        if changes.is_empty() {
            return;
        }
        let mut all = Self::read(path).map_or_else(Vec::new, |journal| journal.changes);
        all.extend(changes);
        let journal = Self {
            changes: all,
            commits: None,
        };
        if let Err(error) = journal.save(path) {
            tracing::error!(%error, path = %path.display(), "couldn't keep the unsaved changes");
        }
    }

    fn clear(path: &Path) {
        if let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "couldn't remove the saved changes");
        }
    }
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
    #[error("{0}")]
    Unloaded(SharedString),
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn write<D: Document>(
    path: &Path,
    expected: Option<Revision>,
    next: &D,
    changes: Vec<D::Change>,
) -> Result<Option<Revision>, WriteError> {
    let journal = (!changes.is_empty()).then(|| journal_path::<D>(path));
    if let Some(journal) = &journal {
        let commits = Some(digest(next)?);
        Journal { changes, commits }.save(journal)?;
    }
    let contents = |revision: Revision| revision.contents;
    if Revision::of(path)?.map(contents) != expected.map(contents) {
        return Err(WriteError::ChangedOutside(D::NAME));
    }
    persist(path, next)?;
    if let Some(journal) = &journal {
        Journal::<D::Change>::clear(journal);
    }
    Ok(Revision::of(path).ok().flatten())
}

type Written = Result<Option<Revision>, Arc<WriteError>>;

#[derive(Clone)]
pub(crate) struct Write(Shared<Task<Written>>);

type OnSave = Box<dyn FnOnce(&mut App)>;
type OnFailure = Box<dyn FnOnce(SharedString, &mut App)>;

struct Replay<C> {
    change: C,
    left: u8,
    journaled: bool,
}

struct Pending<D: Document> {
    before: Result<Arc<D>, Unloaded>,
    write: Write,
    on_save: Vec<OnSave>,
    on_failure: Vec<OnFailure>,
    replays: Vec<Replay<D::Change>>,
    edited: bool,
}

pub(crate) struct Store<D: Document> {
    path: PathBuf,
    document: Result<Arc<D>, Unloaded>,
    revision: Option<Revision>,
    generation: u64,
    migrated: bool,
    pending: VecDeque<Pending<D>>,
    replays: Vec<Replay<D::Change>>,
    blocked: Option<SharedString>,
    save_error: Option<SharedString>,
}

#[derive(Clone, PartialEq, Eq)]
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

fn unsaved<D: Document>(error: &WriteError) -> SharedString {
    format!("couldn't save the {}: {error}", D::NAME).into()
}

impl<D: Document> Global for Store<D> {}

impl<D: Document> Store<D> {
    pub(crate) fn open(path: PathBuf) -> Self {
        let Loaded {
            document,
            revision,
            migrated,
        } = load(&path);
        let mut store = Self {
            document,
            path,
            generation: 0,
            revision,
            migrated,
            pending: VecDeque::new(),
            replays: Vec::new(),
            blocked: None,
            save_error: None,
        };
        store.recover();
        store
    }

    fn recover(&mut self) {
        let path = journal_path::<D>(&self.path);
        let Some(Journal { changes, commits }) = Journal::read(&path) else {
            return;
        };
        if let Ok(before) = &self.document {
            let mut document = (**before).clone();
            let committed = commits.is_some() && commits == digest(&document).ok();
            let mut changed = false;
            if !committed {
                for change in &changes {
                    changed |= document.apply(change);
                }
            }
            if !changed {
                Journal::<D::Change>::clear(&path);
                return;
            }
            match write(&self.path, self.revision, &document, changes.clone()) {
                Ok(revision) => {
                    self.document = Ok(Arc::new(document));
                    self.revision = revision;
                    return;
                }
                Err(error) => self.document = Err(Unloaded(unsaved::<D>(&error))),
            }
        }
        self.blocked = self.open_error().cloned();
        self.replays = changes
            .into_iter()
            .map(|change| Replay {
                change,
                left: REPLAYS,
                journaled: true,
            })
            .collect();
    }

    pub(super) fn drain(cx: &mut App) {
        let mut retried = false;
        loop {
            while let Some(write) = Self::read(cx).last_write() {
                let _ = cx.foreground_executor().block_on(write.0);
                Self::finish(cx);
            }
            let store = Self::read(cx);
            if store.replays.is_empty() || (retried && store.blocked()) {
                return;
            }
            retried = true;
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
        let mut document = store.document.as_deref().cloned().map_err(Unloaded::clone);
        let wanted = match &mut document {
            Ok(document) => {
                let mut wanted = false;
                for replay in &store.replays {
                    wanted |= document.apply(&replay.change) | replay.journaled;
                }
                wanted
            }
            Err(_) => store.replays.iter().any(|replay| !replay.journaled),
        };
        if wanted {
            let replays = std::mem::take(&mut cx.global_mut::<Self>().replays);
            Self::queue(document, replays, false, cx);
        } else if document.is_ok() {
            cx.global_mut::<Self>().replays.clear();
        }
    }

    fn refresh_soon(replay: bool, cx: &App) {
        cx.spawn(async move |cx| {
            let _ = Self::refresh(replay, cx).await;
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
        self.save_error.clone().or_else(|| self.blocked.clone())
    }

    pub(super) fn blocked(&self) -> bool {
        self.blocked.is_some()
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
        let mut document = store
            .document
            .as_deref()
            .map_err(|error| io::Error::other(error.0.to_string()))?
            .clone();
        for replay in &store.replays {
            document.apply(&replay.change);
        }
        let result = change(&mut document)?;
        let store = cx.global_mut::<Self>();
        store.save_error = None;
        let replays = std::mem::take(&mut store.replays);
        Self::queue(Ok(document), replays, true, cx);
        Ok(result)
    }

    pub(super) fn edit_or_replay(change: D::Change, cx: &mut App) {
        let store = Self::read(cx);
        let current = store.document.as_deref().ok();
        let changed = current
            .filter(|_| store.replays.is_empty())
            .cloned()
            .and_then(|mut document| document.apply(&change).then_some(document));
        let replay = Replay {
            change,
            left: REPLAYS,
            journaled: false,
        };
        if let Some(document) = changed {
            Self::queue(Ok(document), vec![replay], false, cx);
        } else {
            cx.global_mut::<Self>().replays.push(replay);
            Self::refresh_soon(true, cx);
        }
    }

    fn queue(
        document: Result<D, Unloaded>,
        replays: Vec<Replay<D::Change>>,
        edited: bool,
        cx: &mut App,
    ) {
        let store = Self::read(cx);
        let before = store.document.clone();
        let document = document.map(Arc::new);
        let previous = store.last_write();
        let path = store.path.clone();
        let changes: Vec<_> = replays
            .iter()
            .map(|replay| (replay.change.clone(), replay.journaled))
            .collect();
        let target = match &document {
            Ok(next) => Ok((store.revision, next.clone())),
            Err(error) => Err(Arc::new(WriteError::Unloaded(error.0.clone()))),
        };
        let write = Write(
            cx.background_spawn(async move {
                let target = match previous {
                    Some(write) => match write.0.await {
                        Ok(revision) => target.map(|(_, next)| (revision, next)),
                        Err(error) => Err(error),
                    },
                    None => target,
                };
                match target {
                    Ok((expected, next)) => {
                        let changes = changes.into_iter().map(|(change, _)| change).collect();
                        write(&path, expected, &*next, changes).map_err(Arc::new)
                    }
                    Err(error) => {
                        let fresh = changes
                            .into_iter()
                            .filter_map(|(change, journaled)| (!journaled).then_some(change))
                            .collect();
                        Journal::append(&journal_path::<D>(&path), fresh);
                        Err(error)
                    }
                }
            })
            .shared(),
        );
        let store = cx.global_mut::<Self>();
        store.generation += 1;
        store.document = document;
        store.pending.push_back(Pending {
            before,
            write: write.clone(),
            on_save: Vec::new(),
            on_failure: Vec::new(),
            replays,
            edited,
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
                    store.blocked = None;
                    for action in pending.on_save {
                        action(cx);
                    }
                }
                Err(error) => {
                    store.generation += 1;
                    store.document = pending.before.clone();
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
        let message = unsaved::<D>(error);
        let mut lost = false;
        let mut blocked = false;
        let mut on_failure = Vec::new();
        let mut replays = Vec::new();
        for write in failed {
            on_failure.extend(write.on_failure);
            lost |= write.edited;
            for mut replay in write.replays {
                let again = outside && replay.left > 0;
                blocked |= !again;
                replay.left -= u8::from(again);
                replay.journaled = true;
                replays.push(replay);
            }
        }
        let store = cx.global_mut::<Self>();
        replays.append(&mut store.replays);
        store.replays = replays;
        if lost {
            store.save_error = Some(message.clone());
        }
        if blocked {
            store.blocked = Some(message.clone());
        }
        if lost || blocked {
            tracing::error!("{message}");
        } else {
            tracing::warn!("{message}, so the change will be made again");
        }
        for action in on_failure {
            action(message.clone(), cx);
        }
        if outside {
            Self::refresh_soon(!blocked, cx);
        }
    }

    pub(crate) async fn sync(cx: &mut AsyncApp) -> io::Result<()> {
        Self::refresh(true, cx).await
    }

    async fn refresh(replay: bool, cx: &mut AsyncApp) -> io::Result<()> {
        loop {
            let saved = Self::flush(cx).await;
            let (path, revision, known) = cx.update(|cx| {
                let store = Self::read(cx);
                let known = store.migrated
                    && (store.document.is_ok() || store.revision.is_some() && !store.blocked());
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
                if replay {
                    Self::replay(cx);
                }
                true
            });
            if applied {
                return saved.and(Self::flush(cx).await);
            }
        }
    }
}

#[cfg(test)]
mod tests;
