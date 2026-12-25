use std::{
    collections::{HashMap, VecDeque},
    fs, io, iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task};

use super::{
    Accounts, migration,
    setups::{Setup, SetupId},
};
use crate::data_file::{self, FileRevision};

#[cfg(test)]
thread_local! {
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn read(path: &Path) -> Result<Accounts, String> {
    #[cfg(test)]
    READS.set(READS.get() + 1);
    match fs::read(path) {
        Ok(bytes) => Accounts::parse(&bytes)
            .map_err(|error| format!("{} isn't valid: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Accounts::default()),
        Err(error) => Err(format!("couldn't read {}: {error}", path.display())),
    }
}

pub(super) fn persist(path: &Path, accounts: &Accounts) -> io::Result<()> {
    let mut bytes = accounts.encode().map_err(io::Error::other)?;
    bytes.push(b'\n');
    data_file::write_secret(path, &bytes)
}

#[derive(Debug, thiserror::Error)]
pub(super) enum WriteError {
    #[error("accounts.json changed outside Mira")]
    ChangedOutside,
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub(super) fn write(
    path: &Path,
    expected: Option<FileRevision>,
    next: &Accounts,
) -> Result<Option<FileRevision>, WriteError> {
    if FileRevision::contents_changed(path, expected)? {
        return Err(WriteError::ChangedOutside);
    }
    persist(path, next)?;
    Ok(FileRevision::of(path).ok().flatten())
}

type Written = Result<Option<FileRevision>, Arc<WriteError>>;

#[derive(Clone)]
pub(crate) struct Write(Shared<Task<Written>>);

type OnSave = Box<dyn FnOnce(&mut App)>;
type OnFailure = Box<dyn FnOnce(SharedString, &mut App)>;

struct Pending {
    before: Arc<Accounts>,
    write: Write,
    on_save: Vec<OnSave>,
    on_failure: Vec<OnFailure>,
}

pub(crate) struct Loaded {
    path: PathBuf,
    accounts: Result<Arc<Accounts>, SharedString>,
    revision: Option<FileRevision>,
    migrated: bool,
}

fn load(path: PathBuf) -> Loaded {
    let migration = path
        .parent()
        .map_or(Ok(false), migration::migrate_if_needed);
    after_migration(path, migration.map(|_| ()))
}

fn after_migration(path: PathBuf, migration: Result<(), String>) -> Loaded {
    let migrated = migration.is_ok();
    let revision = FileRevision::of(&path).ok().flatten();
    Loaded {
        accounts: migration
            .and_then(|()| read(&path))
            .map(Arc::new)
            .map_err(SharedString::from),
        path,
        revision,
        migrated,
    }
}

pub(crate) struct AccountsStore {
    loaded: Loaded,
    generation: u64,
    queue_revisions: HashMap<SetupId, u64>,
    pending: VecDeque<Pending>,
    save_error: Option<SharedString>,
}

impl Global for AccountsStore {}

impl AccountsStore {
    #[cfg(test)]
    pub(crate) fn open(path: PathBuf) -> Self {
        Self::from_loaded(load(path))
    }

    pub(crate) fn load_with_schedules<T>(
        folder: &Path,
        read_schedules: impl FnOnce(PathBuf) -> T,
    ) -> (Loaded, Option<T>) {
        let path = folder.join("accounts.json");
        let schedules = folder.join("schedules.json");
        migration::with_migrated_schedules(&schedules, || {
            let accounts = after_migration(path.clone(), Ok(()));
            (accounts, Some(read_schedules(schedules.clone())))
        })
        .unwrap_or_else(|error| (after_migration(path, Err(error)), None))
    }

    pub(crate) fn from_loaded(loaded: Loaded) -> Self {
        Self {
            loaded,
            generation: 0,
            queue_revisions: HashMap::new(),
            pending: VecDeque::new(),
            save_error: None,
        }
    }

    pub(crate) fn install(self, cx: &mut App) {
        cx.set_global(self);
        cx.on_app_quit(|cx| {
            Self::drain(cx);
            async {}
        })
        .detach();
    }

    pub(crate) fn read(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn queue_revision(&self, id: SetupId) -> u64 {
        self.queue_revisions.get(&id).copied().unwrap_or(0)
    }

    fn note_queue_changes(&mut self, before: Option<&Accounts>) {
        let after = self.loaded.accounts.as_deref().ok();
        let mut ids = Vec::new();
        if let Some(before) = before {
            ids.extend(before.setups.list().iter().map(Setup::id));
        }
        if let Some(after) = after {
            for id in after.setups.list().iter().map(Setup::id) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        for id in ids {
            let prev = before
                .and_then(|accounts| accounts.setups.get(id))
                .map(|setup| setup.queue.as_slice());
            let next = after
                .and_then(|accounts| accounts.setups.get(id))
                .map(|setup| setup.queue.as_slice());
            if prev != next {
                *self.queue_revisions.entry(id).or_default() += 1;
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.loaded.path
    }

    pub(crate) fn open_error(&self) -> Option<&SharedString> {
        self.loaded.accounts.as_ref().err()
    }

    pub(crate) fn unmigrated(&self) -> bool {
        !self.loaded.migrated
    }

    pub(crate) fn save_error(&self) -> Option<SharedString> {
        self.save_error.clone()
    }

    pub(super) fn loaded(&self) -> Option<&Accounts> {
        self.loaded.accounts.as_deref().ok()
    }

    pub(super) fn is_saving(&self) -> bool {
        !self.pending.is_empty()
    }

    fn last_write(&self) -> Option<Write> {
        self.pending.back().map(|pending| pending.write.clone())
    }

    pub(super) fn edit<T, E: From<io::Error>>(
        cx: &mut App,
        change: impl FnOnce(&mut Accounts) -> Result<T, E>,
    ) -> Result<T, E> {
        let store = Self::read(cx);
        let before = match &store.loaded.accounts {
            Ok(accounts) => accounts.clone(),
            Err(error) => return Err(io::Error::other(error.to_string()).into()),
        };
        let mut accounts = Accounts::clone(&before);
        let result = change(&mut accounts)?;
        let accounts = Arc::new(accounts);
        let next = accounts.clone();
        let (path, revision) = (store.loaded.path.clone(), store.loaded.revision);
        let previous = store.last_write();
        let write = Write(
            cx.background_spawn(async move {
                let expected = match previous {
                    Some(write) => write.0.await?,
                    None => revision,
                };
                write(&path, expected, &next).map_err(Arc::new)
            })
            .shared(),
        );
        let store = cx.global_mut::<Self>();
        store.save_error = None;
        store.generation += 1;
        store.loaded.accounts = Ok(accounts);
        store.note_queue_changes(Some(&before));
        store.pending.push_back(Pending {
            before,
            write: write.clone(),
            on_save: Vec::new(),
            on_failure: Vec::new(),
        });
        cx.spawn(async move |cx| {
            let _ = write.0.await;
            cx.update(Self::finish);
        })
        .detach();
        Ok(result)
    }

    fn latest(cx: &mut App) -> &mut Pending {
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
                    store.loaded.revision = revision;
                    for action in pending.on_save {
                        action(cx);
                    }
                }
                Err(error) => Self::roll_back(pending, &error, cx),
            }
        }
    }

    fn roll_back(failed: Pending, error: &WriteError, cx: &mut App) {
        let message = SharedString::from(format!("couldn't save the accounts and setups: {error}"));
        tracing::error!("{message}");
        let store = cx.global_mut::<Self>();
        let previous = store.loaded.accounts.as_ref().ok().cloned();
        store.generation += 1;
        store.loaded.accounts = Ok(failed.before);
        store.note_queue_changes(previous.as_deref());
        store.save_error = Some(message.clone());
        let later = std::mem::take(&mut store.pending);
        for action in iter::once(failed.on_failure)
            .chain(later.into_iter().map(|pending| pending.on_failure))
            .flatten()
        {
            action(message.clone(), cx);
        }
        if matches!(error, WriteError::ChangedOutside) {
            Self::sync_soon(cx);
        }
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

    fn drain(cx: &mut App) {
        while let Some(write) = Self::read(cx).last_write() {
            let _ = cx.foreground_executor().block_on(write.0);
            Self::finish(cx);
        }
    }

    pub(crate) fn reload(cx: &mut App) {
        let store = Self::read(cx);
        if store.pending.is_empty() {
            let loaded = load(store.loaded.path.clone());
            cx.global_mut::<Self>().save_error = None;
            Self::replace(loaded, cx);
        }
    }

    fn replace(loaded: Loaded, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        let previous = store.loaded.accounts.as_ref().ok().cloned();
        store.loaded = loaded;
        store.note_queue_changes(previous.as_deref());
        store.generation += 1;
    }

    fn failed_the_same_way(&self, loaded: &Loaded) -> bool {
        self.loaded.revision == loaded.revision
            && self.loaded.migrated == loaded.migrated
            && matches!((&self.loaded.accounts, &loaded.accounts), (Err(old), Err(new)) if old == new)
    }

    fn sync_soon(cx: &App) {
        cx.spawn(async move |cx| {
            let _ = Self::sync(cx).await;
        })
        .detach();
    }

    pub(crate) async fn sync(cx: &mut AsyncApp) -> io::Result<()> {
        let mut saved = Ok(());
        loop {
            if let Err(error) = Self::flush(cx).await
                && saved.is_ok()
            {
                saved = Err(error);
            }
            let (path, revision, known) = cx.update(|cx| {
                let loaded = &Self::read(cx).loaded;
                let known =
                    loaded.migrated && (loaded.accounts.is_ok() || loaded.revision.is_some());
                (loaded.path.clone(), loaded.revision, known)
            });
            let changed = cx
                .background_executor()
                .spawn(async move {
                    let same = known
                        && matches!(FileRevision::of(&path), Ok(current) if current == revision);
                    (!same).then(|| load(path))
                })
                .await;
            let applied = cx.update(|cx| {
                let store = Self::read(cx);
                if !store.pending.is_empty() || store.loaded.revision != revision {
                    return false;
                }
                if let Some(changed) = changed
                    && !store.failed_the_same_way(&changed)
                {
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
