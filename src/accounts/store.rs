use std::{
    collections::{HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task};

use super::{
    Account, AccountId, Accounts, Change, Draft, Revision, SaveError, SetupError, account_settings,
    persist,
    setups::{Setup, SetupId},
};

#[derive(Debug, thiserror::Error)]
enum WriteError {
    #[error("accounts.json changed outside Mira")]
    ChangedOutside,
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn write(
    path: &Path,
    expected: Option<Revision>,
    before: &Accounts,
    next: &Accounts,
) -> Result<Option<Revision>, WriteError> {
    if Revision::of(path)? != expected {
        return Err(WriteError::ChangedOutside);
    }
    persist(path, before, next)?;
    Ok(Revision::of(path).ok().flatten())
}

type Write = Shared<Task<Result<Option<Revision>, Arc<WriteError>>>>;
type OnSave = Box<dyn FnOnce(&mut App)>;
type OnFailure = Box<dyn FnOnce(SharedString, &mut App)>;

pub(crate) struct AccountWrite(Write);

impl AccountWrite {
    pub(crate) async fn wait(self, cx: &mut AsyncApp) -> io::Result<()> {
        let result = self.0.await;
        cx.update(AccountsStore::finish);
        result.map(|_| ()).map_err(io::Error::other)
    }
}

struct Pending {
    before: Arc<Accounts>,
    write: Write,
    on_save: Vec<OnSave>,
    on_failure: Option<OnFailure>,
    subject: &'static str,
}

pub(crate) struct AccountsStore {
    path: PathBuf,
    accounts: Result<Arc<Accounts>, Unloaded>,
    revision: Option<Revision>,
    generation: u64,
    pending: VecDeque<Pending>,
    save_error: Option<SharedString>,
}

struct Unloaded(SharedString);

impl Global for AccountsStore {}

impl AccountsStore {
    pub(crate) fn open(path: PathBuf) -> Self {
        let revision = Revision::of(&path);
        Self {
            accounts: Self::load(&path, &revision),
            path,
            generation: 0,
            revision: revision.ok().flatten(),
            pending: VecDeque::new(),
            save_error: None,
        }
    }

    fn load(
        path: &Path,
        revision: &io::Result<Option<Revision>>,
    ) -> Result<Arc<Accounts>, Unloaded> {
        revision
            .as_ref()
            .map_err(|error| format!("couldn't read {}: {error}", path.display()))
            .and_then(|_| Accounts::open(path.to_owned()))
            .map(Arc::new)
            .map_err(|error| Unloaded(error.into()))
    }

    pub(crate) fn install(self, cx: &mut App) {
        self.publish(cx);
        cx.on_app_quit(|cx| {
            if let Some(write) = Self::read(cx).last_write() {
                let _ = cx.foreground_executor().block_on(write);
                Self::finish(cx);
            }
            async {}
        })
        .detach();
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    fn publish(mut self, cx: &mut App) {
        if let Some(previous) = cx.try_global::<Self>() {
            self.generation = previous.generation + 1;
        }
        cx.set_global(self);
        if let Err(error) = Self::queue_setup_ids(cx) {
            tracing::warn!(%error, "couldn't save the setups' ids yet");
        }
    }

    pub(crate) fn reload(cx: &mut App) {
        let store = Self::read(cx);
        if store.pending.is_empty() {
            Self::open(store.path.clone()).publish(cx);
        }
    }

    pub(crate) fn read(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn open_error(&self) -> Option<&SharedString> {
        self.accounts.as_ref().err().map(|error| &error.0)
    }

    fn loaded(&self) -> Result<&Accounts, &SharedString> {
        self.accounts.as_deref().map_err(|error| &error.0)
    }

    pub(crate) fn accounts(&self) -> &[Account] {
        self.loaded().map(Accounts::list).unwrap_or_default()
    }

    pub(crate) fn account(&self, id: &AccountId) -> Option<&Account> {
        self.loaded().ok()?.get(id)
    }

    pub(crate) fn named(&self, ids: &[AccountId]) -> Vec<Account> {
        self.loaded()
            .map(|accounts| accounts.named(ids))
            .unwrap_or_default()
    }

    pub(crate) fn setups(&self) -> &[Setup] {
        self.loaded().map(Accounts::setups).unwrap_or_default()
    }

    pub(crate) fn setup(&self, id: SetupId) -> Option<&Setup> {
        self.loaded().ok()?.setup(id)
    }

    pub(crate) fn setup_ids_saved(&self) -> bool {
        self.saved().is_some_and(Accounts::setup_ids_saved)
    }

    fn saved(&self) -> Option<&Accounts> {
        self.pending
            .front()
            .map(|pending| pending.before.as_ref())
            .or_else(|| self.loaded().ok())
    }

    pub(crate) fn saved_setups(&self) -> &[Setup] {
        self.saved()
            .filter(|accounts| accounts.setup_ids_saved())
            .map(Accounts::setups)
            .unwrap_or_default()
    }

    pub(crate) fn save_error(&self) -> Option<SharedString> {
        self.save_error.clone()
    }

    fn last_write(&self) -> Option<Write> {
        self.pending.back().map(|pending| pending.write.clone())
    }

    pub(crate) async fn flush(cx: &mut AsyncApp) -> io::Result<()> {
        while let Some(write) = cx.update(|cx| Self::read(cx).last_write()) {
            AccountWrite(write).wait(cx).await?;
        }
        Ok(())
    }

    fn edit<T, E: From<io::Error>>(
        subject: &'static str,
        cx: &mut App,
        change: impl FnOnce(&mut Accounts) -> Result<T, E>,
    ) -> Result<T, E> {
        let store = Self::read(cx);
        let before = store
            .accounts
            .as_ref()
            .map_err(|error| io::Error::other(error.0.to_string()))?
            .clone();
        let mut accounts = (*before).clone();
        let result = change(&mut accounts)?;
        accounts.unsaved_ids = false;
        let accounts = Arc::new(accounts);
        let previous = store.last_write();
        let revision = store.revision;
        let path = store.path.clone();
        let write = cx
            .background_spawn({
                let saved = before.clone();
                let next = accounts.clone();
                async move {
                    let expected = match previous {
                        Some(write) => write.await?,
                        None => revision,
                    };
                    write(&path, expected, &saved, &next).map_err(Arc::new)
                }
            })
            .shared();
        let store = cx.global_mut::<Self>();
        store.save_error = None;
        store.generation += 1;
        store.accounts = Ok(accounts);
        store.pending.push_back(Pending {
            before,
            write: write.clone(),
            on_save: Vec::new(),
            on_failure: None,
            subject,
        });
        cx.spawn(async move |cx| {
            let _ = write.await;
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

    pub(crate) fn after_save(cx: &mut App, action: impl FnOnce(&mut App) + 'static) {
        Self::latest(cx).on_save.push(Box::new(action));
    }

    pub(crate) fn on_failure(cx: &mut App, action: impl FnOnce(SharedString, &mut App) + 'static) {
        Self::latest(cx).on_failure = Some(Box::new(action));
    }

    fn finish(cx: &mut App) {
        while let Some(result) = Self::read(cx)
            .pending
            .front()
            .and_then(|pending| pending.write.clone().now_or_never())
        {
            let store = cx.global_mut::<Self>();
            let pending = store.pending.pop_front().unwrap();
            match result {
                Ok(revision) => {
                    store.revision = revision;
                    store.save_error = None;
                    for action in pending.on_save {
                        action(cx);
                    }
                }
                Err(error) => {
                    store.generation += 1;
                    store.accounts = Ok(pending.before);
                    let message: SharedString =
                        format!("couldn't save the {}: {error}", pending.subject).into();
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
                    if matches!(*error, WriteError::ChangedOutside) {
                        let store = cx.global_mut::<Self>();
                        let refreshed = Self::open(store.path.clone());
                        store.generation += 1;
                        store.accounts = refreshed.accounts;
                        store.revision = refreshed.revision;
                    }
                }
            }
        }
    }

    fn queue_setup_ids(cx: &mut App) -> io::Result<()> {
        if !Self::read(cx).loaded().is_ok_and(Accounts::setup_ids_saved) {
            Self::edit("setup IDs", cx, |_| io::Result::Ok(()))?;
        }
        Ok(())
    }

    pub(crate) async fn ensure_setup_ids(cx: &mut AsyncApp) -> io::Result<()> {
        cx.update(Self::queue_setup_ids)?;
        Self::flush(cx).await
    }

    pub(crate) async fn sync(cx: &mut AsyncApp) -> io::Result<()> {
        loop {
            let saved = Self::flush(cx).await;
            let (path, revision, known) = cx.update(|cx| {
                let store = Self::read(cx);
                let known = store.revision.is_some() || store.accounts.is_ok();
                (store.path.clone(), store.revision, known)
            });
            let changed = cx
                .background_executor()
                .spawn(async move {
                    let disk = Revision::of(&path);
                    if known && matches!(disk, Ok(current) if current == revision) {
                        return None;
                    }
                    let accounts = Self::load(&path, &disk);
                    Some((path, accounts, disk.ok().flatten()))
                })
                .await;
            let applied = cx.update(|cx| {
                let store = Self::read(cx);
                if !store.pending.is_empty() || store.revision != revision {
                    return false;
                }
                if let Some((path, accounts, disk)) = changed {
                    Self {
                        path,
                        accounts,
                        generation: 0,
                        revision: disk,
                        pending: VecDeque::new(),
                        save_error: None,
                    }
                    .publish(cx);
                }
                true
            });
            if applied {
                return saved;
            }
        }
    }

    pub(crate) fn save_account(
        editing: Option<&AccountId>,
        draft: Draft,
        cx: &mut App,
    ) -> Result<AccountId, SaveError> {
        let id = Self::edit("accounts", cx, |accounts| {
            Ok::<_, SaveError>(accounts.save(editing, draft)?)
        })?;
        if let Some(old) = editing.filter(|old| **old != id) {
            let (old, new) = (old.clone(), id.clone());
            Self::after_save(cx, move |cx| account_settings::rename(&old, &new, cx));
        }
        Ok(id)
    }

    pub(crate) fn remove_account(id: &AccountId, cx: &mut App) -> io::Result<()> {
        Self::edit("accounts", cx, |accounts| {
            accounts.remove(id);
            io::Result::Ok(())
        })?;
        let id = id.clone();
        Self::after_save(cx, move |cx| account_settings::forget(&id, cx));
        Ok(())
    }

    pub(crate) fn change_accounts(
        ids: &HashSet<AccountId>,
        change: Change,
        cx: &mut App,
    ) -> io::Result<()> {
        Self::edit("accounts", cx, |accounts| {
            accounts.change(ids, change);
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn delay_next_write(wait: std::time::Duration, cx: &mut App) {
        let store = Self::read(cx);
        let before = store.accounts.as_ref().ok().unwrap().clone();
        let revision = store.revision;
        let timer = cx.background_executor().timer(wait);
        let write = cx
            .background_spawn(async move {
                timer.await;
                Ok(revision)
            })
            .shared();
        cx.global_mut::<Self>().pending.push_back(Pending {
            before,
            write,
            on_save: Vec::new(),
            on_failure: None,
            subject: "accounts",
        });
    }

    #[cfg(test)]
    pub(crate) fn create_setup(
        script: Option<PathBuf>,
        members: Vec<super::setups::Member>,
        cx: &mut App,
    ) -> io::Result<SetupId> {
        Self::edit("setups", cx, |accounts| {
            accounts
                .setups
                .create(script, members)
                .map_err(io::Error::other)
        })
    }

    pub(crate) fn save_setup(
        id: Option<SetupId>,
        name: &str,
        edit: impl FnOnce(&mut Setup),
        cx: &mut App,
    ) -> Result<(SetupId, AccountWrite), SetupError> {
        let id = Self::edit("setups", cx, |accounts| -> Result<_, SetupError> {
            let setups = &mut accounts.setups;
            let id = match id {
                Some(id) => id,
                None => setups.create(None, Vec::new()).map_err(io::Error::other)?,
            };
            setups.rename(id, name)?;
            setups.edit(id, edit);
            Ok(id)
        })?;
        Ok((id, AccountWrite(Self::latest(cx).write.clone())))
    }

    #[cfg(test)]
    pub(crate) fn rename_setup(id: SetupId, name: &str, cx: &mut App) -> Result<(), SetupError> {
        Self::edit("setups", cx, |accounts| {
            Ok(accounts.setups.rename(id, name)?)
        })
    }

    pub(crate) fn edit_setup(
        id: SetupId,
        edit: impl FnOnce(&mut Setup),
        cx: &mut App,
    ) -> io::Result<()> {
        Self::edit("setups", cx, |accounts| {
            accounts.setups.edit(id, edit);
            Ok(())
        })
    }

    pub(crate) fn duplicate_setup(id: SetupId, cx: &mut App) -> io::Result<Option<SetupId>> {
        Self::edit("setups", cx, |accounts| {
            accounts.setups.duplicate(id).map_err(io::Error::other)
        })
    }

    pub(crate) fn remove_setup(id: SetupId, cx: &mut App) -> io::Result<()> {
        Self::edit("setups", cx, |accounts| {
            accounts.setups.remove(id);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::READS;
    use std::{cell::Cell, fs, rc::Rc};

    #[gpui::test]
    fn opening_the_library_reads_once_and_install_persists_missing_setup_ids(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(&path, r#"{"accounts":[{"name":"Main","username":"main","password":"saved"}],"setups":[{"name":"Daily","members":[{"username":"main"}]}]}"#).unwrap();
        let before = READS.get();
        let library = AccountsStore::open(path.clone());
        let daily = library.setups()[0].clone();
        assert_eq!(
            library.account(&daily.members[0].id()).unwrap().name,
            "Main"
        );
        assert!(!library.setup_ids_saved());
        assert_eq!(READS.get() - before, 1);
        cx.update(|cx| {
            library.install(cx);
            assert!(!AccountsStore::read(cx).setup_ids_saved());
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path).unwrap();
        assert!(reopened.setup_ids_saved());
        assert_eq!(reopened.setup(daily.id()), Some(&daily));
    }

    #[gpui::test]
    fn unreadable_accounts_are_protected_until_reload(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        cx.update(|cx| AccountsStore::open(path.clone()).install(cx));
        fs::write(&path, "{").unwrap();
        cx.update(|cx| AccountsStore::create_setup(None, vec![], cx).unwrap());
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(AccountsStore::read(cx).open_error().is_some());
            assert!(AccountsStore::read(cx).save_error().is_some());
            assert!(AccountsStore::create_setup(None, vec![], cx).is_err());
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        fs::write(
            &path,
            r#"{"accounts":[],"setups":[{"name":"Recovered","members":[]}]}"#,
        )
        .unwrap();
        cx.update(AccountsStore::reload);
        cx.run_until_parked();
        assert!(Accounts::open(path).unwrap().setup_ids_saved());
        cx.read(|cx| {
            let library = AccountsStore::read(cx);
            assert!(library.open_error().is_none());
            assert_eq!(library.setups()[0].name, "Recovered");
        });
    }

    #[gpui::test]
    fn observers_see_the_persisted_account_after_a_save(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        cx.update(|cx| cx.set_global(AccountsStore::open(path.clone())));
        let seen = Rc::new(Cell::new(0));
        let observed = seen.clone();
        let _watch = cx.update(|cx| {
            cx.observe_global::<AccountsStore>(move |cx| {
                observed.set(AccountsStore::read(cx).accounts().len());
            })
        });
        cx.update(|cx| {
            AccountsStore::save_account(
                None,
                Draft {
                    username: "main".into(),
                    password: "saved".into(),
                    ..Draft::default()
                },
                cx,
            )
        })
        .unwrap();
        assert_eq!(seen.get(), 1);
        cx.run_until_parked();
        let saved = Accounts::open(path).unwrap();
        cx.read(|cx| assert_eq!(AccountsStore::read(cx).accounts(), saved.list()));
    }

    #[gpui::test]
    fn quit_drains_pending_edits_in_order(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let id = cx.update(|cx| {
            AccountsStore::open(path.clone()).install(cx);
            let id = AccountsStore::create_setup(None, vec![], cx).unwrap();
            AccountsStore::rename_setup(id, "Daily", cx).unwrap();
            assert_eq!(AccountsStore::read(cx).setup(id).unwrap().name, "Daily");
            assert!(AccountsStore::read(cx).saved_setups().is_empty());
            id
        });
        cx.quit();
        assert_eq!(
            Accounts::open(path).unwrap().setup(id).unwrap().name,
            "Daily"
        );
    }

    #[gpui::test]
    fn an_external_change_refreshes_the_library_for_the_next_edit(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let id = cx.update(|cx| {
            AccountsStore::open(path.clone()).install(cx);
            AccountsStore::create_setup(None, vec![], cx).unwrap()
        });
        cx.run_until_parked();
        fs::write(
            &path,
            r#"{"accounts":[],"setups":[{"id":1,"name":"External","members":[]}]}"#,
        )
        .unwrap();
        cx.update(|cx| AccountsStore::rename_setup(id, "Stale", cx).unwrap());
        cx.run_until_parked();
        cx.update(|cx| {
            let store = AccountsStore::read(cx);
            assert!(store.save_error().unwrap().contains("changed outside Mira"));
            assert_eq!(store.setup(id).unwrap().name, "External");
            AccountsStore::create_setup(None, vec![], cx).unwrap();
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path).unwrap();
        assert_eq!(reopened.setup(id).unwrap().name, "External");
        assert_eq!(reopened.setups().len(), 2);
        assert!(cx.read(|cx| AccountsStore::read(cx).save_error().is_none()));
    }

    #[gpui::test]
    fn a_failed_write_rolls_back_dependent_edits_and_allows_retry(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let id = cx.update(|cx| {
            cx.set_global(AccountsStore::open(path.clone()));
            AccountsStore::create_setup(None, vec![], cx).unwrap()
        });
        cx.run_until_parked();
        let original = fs::read(&path).unwrap();
        let blocked = crate::data_file::block_replacement(&path);
        cx.update(|cx| {
            AccountsStore::rename_setup(id, "Daily", cx).unwrap();
            AccountsStore::duplicate_setup(id, cx).unwrap();
            assert_eq!(AccountsStore::read(cx).setups().len(), 2);
        });
        cx.run_until_parked();
        assert_eq!(fs::read(&path).unwrap(), original);
        drop(blocked);
        cx.update(|cx| {
            let store = AccountsStore::read(cx);
            assert!(store.save_error().is_some());
            assert_eq!(
                store.setups(),
                Accounts::open(path.clone()).unwrap().setups()
            );
            AccountsStore::rename_setup(id, "Retry", cx).unwrap();
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path).unwrap();
        assert_eq!(reopened.setups().len(), 1);
        assert_eq!(reopened.setup(id).unwrap().name, "Retry");
        assert!(cx.read(|cx| AccountsStore::read(cx).save_error().is_none()));
    }
}
