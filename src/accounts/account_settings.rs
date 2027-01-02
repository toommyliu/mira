use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use futures::{FutureExt as _, channel::oneshot, future::Shared};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::{
    accounts::{AccountId, AccountsStore},
    automation::{auto_relogin, game_settings, scripts, settings::Automation},
    data_file,
    domain::same_name,
    settings::save::{Queue, SaveState, Writer},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ClientMode {
    #[default]
    #[serde(rename = "headed")]
    Standard,
    #[serde(rename = "headless")]
    Lite,
}

impl ClientMode {
    pub(crate) const ALL: [Self; 2] = [Self::Standard, Self::Lite];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Lite => "Lite",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Standard => "Uses Ruffle, so you can play by hand.",
            Self::Lite => "Skips Ruffle, so you can't play by hand.",
        }
    }

    pub(crate) fn switch_label(self) -> &'static str {
        match self {
            Self::Standard => "Switch to Standard",
            Self::Lite => "Switch to Lite",
        }
    }

    pub(crate) fn switching_label(self) -> &'static str {
        match self {
            Self::Standard => "Switching to Standard…",
            Self::Lite => "Switching to Lite…",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct AccountSettings {
    pub(crate) client_mode: ClientMode,
    pub(crate) scripts: scripts::Settings,
    pub(crate) options: GameOptions,
}

impl AccountSettings {
    // A tab opened before a retry can have older values for untouched options.
    pub(crate) fn edit_scripts(&mut self, before: scripts::Settings, after: scripts::Settings) {
        let scripts = &mut self.scripts;
        if before.safe_start_stop != after.safe_start_stop {
            scripts.safe_start_stop = after.safe_start_stop;
        }
        if before.restart_after_reconnect != after.restart_after_reconnect {
            scripts.restart_after_reconnect = after.restart_after_reconnect;
        }
        if before.rooms != after.rooms {
            scripts.rooms = after.rooms;
        }
        for (rule, old, new) in [
            (&mut scripts.stalled, before.stalled, after.stalled),
            (&mut scripts.every, before.every, after.every),
        ] {
            if old.action != new.action {
                rule.action = new.action;
            }
            if old.minutes != new.minutes {
                rule.minutes = new.minutes;
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct GameOptions {
    pub(crate) game: game_settings::Settings,
    pub(crate) frame_rate: Option<u32>,
    pub(crate) relogin: auto_relogin::Settings,
    pub(crate) auto_attack_profile: Option<String>,
}

impl GameOptions {
    pub(crate) fn apply_to(&self, automation: &Automation) {
        automation.load_game_settings(self.game.clone(), self.frame_rate);
        automation.update_auto_attack(|settings| {
            settings.profile.clone_from(&self.auto_attack_profile);
        });
        automation.update_auto_relogin(|settings| {
            *settings = auto_relogin::Settings {
                enabled: settings.enabled,
                server: settings.server.take(),
                ..self.relogin.clone()
            }
        });
    }
}

const SETTINGS: &str = "settings.json";

type Operation = Box<dyn FnOnce(&mut Files) + Send>;
type Edit = Box<dyn FnOnce(&mut AccountSettings) + Send>;

enum Unsaved {
    // Don't apply an edit to defaults if we couldn't read or back up the original.
    Unread(Vec<Edit>),
    Edited(Box<AccountSettings>),
}

struct Failure {
    error: io::ErrorKind,
    pending: Unsaved,
}

struct FolderMove {
    from: AccountId,
    to: AccountId,
    error: io::ErrorKind,
}

struct Saved {
    root: PathBuf,
    settings: Mutex<HashMap<AccountId, AccountSettings>>,
    taken: Mutex<Option<AccountId>>,
}

impl Saved {
    fn get(&self, account: &AccountId) -> AccountSettings {
        self.settings
            .lock()
            .unwrap()
            .get(account)
            .cloned()
            .unwrap_or_default()
    }

    fn read(&self, account: &AccountId) -> io::Result<(PathBuf, AccountSettings)> {
        let path = self.folder(account)?.join(SETTINGS);
        if let Some(settings) = self.settings.lock().unwrap().get(account) {
            return Ok((path, settings.clone()));
        }
        let settings: AccountSettings = data_file::load_json(&path)?;
        self.settings
            .lock()
            .unwrap()
            .insert(account.clone(), settings.clone());
        Ok((path, settings))
    }

    fn folder(&self, account: &AccountId) -> io::Result<PathBuf> {
        let name = account.as_str();
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This account's username can't be used for a separate settings folder.",
            ));
        }
        Ok(self.root.join(name))
    }
}

pub(crate) struct Files {
    saved: Arc<Saved>,
    failed: HashMap<AccountId, Failure>,
    // Keep the order when the next account takes the first one's old name.
    moves: Vec<FolderMove>,
    removals: HashMap<AccountId, io::ErrorKind>,
}

type FolderChange = Shared<oneshot::Receiver<Vec<AccountId>>>;

pub(crate) struct AccountSettingsStore {
    saved: Arc<Saved>,
    writer: Writer<Operation>,
    folders: Option<FolderChange>,
    deferred_retry: bool,
}

impl Global for AccountSettingsStore {}

impl AccountSettingsStore {
    pub(crate) fn open(root: PathBuf) -> Files {
        let entries = fs::read_dir(&root).inspect_err(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, folder = %root.display(), "couldn't read character settings");
            }
        });
        let settings = entries
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let folder = entry.ok()?.path();
                let path = folder.join(SETTINGS);
                let name = folder.file_name()?.to_str()?;
                if !path.is_file() {
                    return None;
                }
                Some((AccountId::of(name), data_file::load_json(&path).ok()?))
            })
            .collect();
        Files {
            saved: Arc::new(Saved {
                root,
                settings: Mutex::new(settings),
                taken: Mutex::default(),
            }),
            failed: HashMap::new(),
            moves: Vec::new(),
            removals: HashMap::new(),
        }
    }

    pub(crate) fn folder(&self, account: &AccountId) -> io::Result<PathBuf> {
        self.saved.folder(account)
    }
}

impl Files {
    pub(crate) fn install(mut self, cx: &mut App) {
        let saved = self.saved.clone();
        let writer = Writer::new(
            Queue::All,
            move |operation: Operation| {
                operation(&mut self);
                *self.saved.taken.lock().unwrap() = self.taken_username().cloned();
                self.problem()
            },
            cx,
        );
        cx.set_global(AccountSettingsStore {
            saved,
            writer,
            folders: None,
            deferred_retry: false,
        });
    }

    fn change(
        &mut self,
        account: &AccountId,
        edit: impl FnOnce(&mut AccountSettings) + Send + 'static,
    ) -> io::Result<()> {
        // A manual sign-in can edit a character without adding it back to Manager.
        self.removals.remove(account);
        self.save(account, Some(Box::new(edit)))
    }

    fn save(&mut self, account: &AccountId, edit: Option<Edit>) -> io::Result<()> {
        let loaded = match self
            .moves
            .iter()
            .find(|m| &m.from == account || &m.to == account)
        {
            Some(m) => Err(io::Error::from(m.error)),
            None => self.saved.read(account),
        };
        let (path, previous) = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                let pending = self.failed.remove(account).map(|failure| failure.pending);
                let mut pending = pending.unwrap_or_else(|| Unsaved::Unread(Vec::new()));
                if let Some(edit) = edit {
                    match &mut pending {
                        Unsaved::Unread(edits) => edits.push(edit),
                        Unsaved::Edited(settings) => edit(settings),
                    }
                }
                self.failed.insert(
                    account.clone(),
                    Failure {
                        error: error.kind(),
                        pending,
                    },
                );
                return Err(error);
            }
        };
        let mut next = match self.failed.remove(account).map(|failure| failure.pending) {
            Some(Unsaved::Edited(settings)) => *settings,
            Some(Unsaved::Unread(edits)) => {
                let mut settings = previous.clone();
                for edit in edits {
                    edit(&mut settings);
                }
                settings
            }
            None => previous.clone(),
        };
        if let Some(edit) = edit {
            edit(&mut next);
        }
        if next == previous {
            return Ok(());
        }
        if let Err(error) = data_file::write_json(&path, &next) {
            self.failed.insert(
                account.clone(),
                Failure {
                    error: error.kind(),
                    pending: Unsaved::Edited(Box::new(next)),
                },
            );
            return Err(error);
        }
        self.saved
            .settings
            .lock()
            .unwrap()
            .insert(account.clone(), next);
        Ok(())
    }

    fn move_folder(&self, from: &AccountId, to: &AccountId) -> io::Result<()> {
        if from == to {
            return Ok(());
        }
        let (old, new) = (self.saved.folder(from)?, self.saved.folder(to)?);
        if new.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if old.try_exists()? {
            fs::rename(old, new)?;
        }
        Ok(())
    }

    fn take_source(&mut self, account: &AccountId) -> AccountId {
        match self.moves.iter().position(|m| &m.to == account) {
            Some(index) => self.moves.remove(index).from,
            None => account.clone(),
        }
    }

    fn rename(&mut self, from: &AccountId, to: &AccountId) -> io::Result<()> {
        if self.removals.remove(from).is_some()
            && let Err(error) = self.save(from, None)
        {
            tracing::error!(%error, "couldn't reload the restored character's settings");
        }
        let restore_destination = self.removals.remove(to).is_some();
        let source = self.take_source(from);
        if self.moves.iter().any(|m| m.from == source) || self.failed.contains_key(to) {
            return Ok(());
        }
        let moved = self.move_folder(&source, to);
        if let Err(error) = &moved {
            if error.kind() == io::ErrorKind::AlreadyExists
                && !self.failed.contains_key(from)
                && !self.moves.iter().any(|m| &m.from == to)
            {
                // A previous character already owns this folder. Keep both files intact.
                if restore_destination {
                    self.save(to, None)?;
                }
                return Ok(());
            }
            self.moves.push(FolderMove {
                from: source,
                to: to.clone(),
                error: error.kind(),
            });
        }
        if let Some(pending) = self.failed.remove(from) {
            self.failed.insert(to.clone(), pending);
        }
        let mut saved = self.saved.settings.lock().unwrap();
        if let Some(settings) = saved.remove(from) {
            saved.insert(to.clone(), settings);
        } else {
            saved.remove(to);
        }
        moved
    }

    fn forget(&mut self, account: &AccountId) -> io::Result<()> {
        self.failed.remove(account);
        self.saved.settings.lock().unwrap().remove(account);
        let source = self.take_source(account);
        if self.moves.iter().any(|m| m.from == source) {
            return Ok(());
        }
        self.removals.remove(&source);
        let result = self
            .saved
            .folder(&source)
            .and_then(|folder| data_file::remove_folder(&folder));
        if let Err(error) = &result {
            self.removals.insert(source, error.kind());
        }
        result
    }

    fn retry(&mut self, current: Option<&HashSet<AccountId>>) {
        for mut pending in std::mem::take(&mut self.moves) {
            if let Err(error) = self.move_folder(&pending.from, &pending.to) {
                tracing::error!(%error, "couldn't move the character folder");
                pending.error = error.kind();
                self.moves.push(pending);
            }
        }
        let mut retry: Vec<_> = self.failed.keys().cloned().collect();
        if let Some(current) = current {
            for account in std::mem::take(&mut self.removals).into_keys() {
                if current.contains(&account) {
                    // A partial removal may have left settings on disk. Read them again.
                    retry.push(account);
                } else if let Err(error) = self.forget(&account) {
                    tracing::error!(%error, "couldn't remove the character folder");
                }
            }
        }
        for account in retry {
            if let Err(error) = self.save(&account, None) {
                tracing::error!(%error, "couldn't retry account settings");
            }
        }
    }

    fn problem(&self) -> Option<io::ErrorKind> {
        self.retryable_problem()
            .or_else(|| self.moves.first().map(|m| m.error))
    }

    fn taken_username(&self) -> Option<&AccountId> {
        match self.retryable_problem() {
            Some(_) => None,
            None => self.moves.first().map(|m| &m.to),
        }
    }

    fn retryable_problem(&self) -> Option<io::ErrorKind> {
        let moving = |id: &AccountId| self.moves.iter().any(|m| &m.from == id || &m.to == id);
        self.moves
            .iter()
            .map(|m| m.error)
            .find(|error| *error != io::ErrorKind::AlreadyExists)
            .or_else(|| self.removals.values().next().copied())
            .or_else(|| {
                let mut failed = self.failed.iter().filter(|(id, _)| !moving(id));
                failed.next().map(|(_, failure)| failure.error)
            })
    }

    fn move_auto_attack_profile(&mut self, from: &str, to: Option<&str>) {
        let uses = |settings: &AccountSettings| {
            settings
                .options
                .auto_attack_profile
                .as_deref()
                .is_some_and(|name| same_name(name, from))
        };
        let using: Vec<_> = self
            .saved
            .settings
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, settings)| !self.failed.contains_key(id) && uses(settings))
            .map(|(id, _)| id.clone())
            .chain(
                self.failed
                    .iter()
                    .filter_map(|(id, failure)| match &failure.pending {
                        Unsaved::Edited(settings) if !uses(settings) => None,
                        _ => Some(id.clone()),
                    }),
            )
            .collect();
        for account in using {
            let (from, to) = (from.to_owned(), to.map(str::to_owned));
            if let Err(error) = self.change(&account, move |settings| {
                let profile = &mut settings.options.auto_attack_profile;
                if profile
                    .as_deref()
                    .is_some_and(|name| same_name(name, &from))
                {
                    *profile = to;
                }
            }) {
                tracing::error!(%error, "couldn't update the auto attack profile in account settings");
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn init(root: PathBuf, cx: &mut App) {
    AccountSettingsStore::open(root).install(cx);
}

pub(crate) fn folder(account_id: &AccountId, cx: &App) -> io::Result<PathBuf> {
    cx.global::<AccountSettingsStore>().folder(account_id)
}

pub(crate) fn get(account: &AccountId, cx: &App) -> AccountSettings {
    cx.global::<AccountSettingsStore>().saved.get(account)
}

pub(crate) fn client_mode(account: &AccountId, cx: &App) -> ClientMode {
    cx.global::<AccountSettingsStore>()
        .saved
        .settings
        .lock()
        .unwrap()
        .get(account)
        .map_or(ClientMode::Standard, |settings| settings.client_mode)
}

pub(crate) fn save_state(cx: &App) -> SaveState {
    cx.try_global::<AccountSettingsStore>()
        .map_or(SaveState::Saved, |store| match store.writer.state() {
            SaveState::Failed(error) if store.deferred_retry => SaveState::Retrying(error),
            state => state,
        })
}

pub(crate) fn taken_username(cx: &App) -> Option<AccountId> {
    let store = cx.try_global::<AccountSettingsStore>()?;
    store.saved.taken.lock().unwrap().clone()
}

fn submit(cx: &App, operation: impl FnOnce(&mut Files) + Send + 'static) {
    cx.global::<AccountSettingsStore>()
        .writer
        .submit(Box::new(operation));
}

fn change_folders(cx: &mut App, operation: impl FnOnce(&mut Files) + Send + 'static) {
    let (done, pending) = oneshot::channel();
    cx.global_mut::<AccountSettingsStore>().folders = Some(pending.shared());
    submit(cx, move |files| {
        operation(files);
        let blocked = files
            .moves
            .iter()
            .flat_map(|m| [m.from.clone(), m.to.clone()])
            .collect();
        let _ = done.send(blocked);
    });
}

pub(crate) fn pending_folders(cx: &App) -> Option<impl Future<Output = ()> + use<>> {
    let folders = cx.try_global::<AccountSettingsStore>()?.folders.as_ref()?;
    folders
        .peek()
        .is_none()
        .then(|| folders.clone().map(|_| ()))
}

pub(crate) fn move_failed(account: &AccountId, cx: &App) -> bool {
    cx.try_global::<AccountSettingsStore>()
        .and_then(|store| store.folders.as_ref()?.peek())
        .is_some_and(|result| {
            result
                .as_ref()
                .map_or(true, |failed| failed.contains(account))
        })
}

pub(crate) fn retry(cx: &mut App) {
    if matches!(save_state(cx), SaveState::Failed(_)) {
        cx.global_mut::<AccountSettingsStore>().deferred_retry = true;
        retry_after_account_saves(cx);
    }
}

fn retry_after_account_saves(cx: &mut App) {
    let accounts = cx.try_global::<AccountsStore>();
    // Account names change in memory before the save queues the corresponding folder moves.
    if accounts.is_some_and(AccountsStore::is_saving) {
        AccountsStore::after_save(cx, retry_after_account_saves);
        AccountsStore::on_failure(cx, |_, cx| retry_files(None, cx));
        return;
    }
    let current = accounts
        .and_then(AccountsStore::loaded)
        .map(|accounts| accounts.list().iter().map(|account| account.id()).collect());
    retry_files(current, cx);
}

fn retry_files(current: Option<HashSet<AccountId>>, cx: &mut App) {
    cx.global_mut::<AccountSettingsStore>().deferred_retry = false;
    change_folders(cx, move |store| store.retry(current.as_ref()));
}

pub(crate) fn change(
    account: &AccountId,
    cx: &App,
    edit: impl FnOnce(&mut AccountSettings) + Send + 'static,
) {
    let account = account.clone();
    submit(cx, move |store| {
        if let Err(error) = store.change(&account, edit) {
            tracing::error!(%error, "couldn't save account settings");
        }
    });
}

pub(crate) fn rename(from: &AccountId, to: &AccountId, cx: &mut App) {
    let (from, to) = (from.clone(), to.clone());
    change_folders(cx, move |store| match store.rename(&from, &to) {
        Ok(()) => store.retry(None),
        Err(error) => {
            tracing::error!(%error, "couldn't move a character's settings and shared objects to the new username")
        }
    });
}

pub(crate) fn forget(account: &AccountId, cx: &mut App) {
    let account = account.clone();
    change_folders(cx, move |store| match store.forget(&account) {
        Ok(()) => store.retry(None),
        Err(error) => {
            tracing::error!(%error, "couldn't delete a removed account's settings and shared objects")
        }
    });
}

pub(crate) fn move_auto_attack_profile(from: &str, to: Option<&str>, cx: &App) {
    let (from, to) = (from.to_owned(), to.map(str::to_owned));
    submit(cx, move |store| {
        store.move_auto_attack_profile(&from, to.as_deref())
    });
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;
    use crate::{
        automation::game_settings::RenderingMode,
        domain::rooms::{PrivateRoom, Rooms},
        ids::RunId,
        test_support::{names, scratch},
    };

    #[test]
    fn existing_character_settings_open_in_standard_mode() {
        let settings: AccountSettings = from_value(json!({
            "options": { "game": { "walkSpeed": 14 } }
        }))
        .unwrap();
        assert_eq!(settings.client_mode, ClientMode::Standard);
        assert_eq!(settings.options.game.walk_speed, 14);
        assert_eq!(
            ClientMode::ALL.map(|mode| json!(mode)),
            [json!("headed"), json!("headless")]
        );
    }

    #[test]
    fn each_account_keeps_its_own_settings_file_across_restarts() {
        let folder = scratch("characters");
        let mut store = AccountSettingsStore::open(folder.clone());
        let alice = AccountId::of("Alice");
        let bob = AccountId::of("bob");
        assert_eq!(
            store.saved.get(&alice).scripts,
            scripts::Settings::default()
        );
        assert!(store.saved.get(&alice).scripts.safe_start_stop);
        assert_eq!(
            store.saved.get(&alice).scripts.rooms,
            Rooms::Private { room: None }
        );
        store
            .change(&alice, |settings| {
                settings.client_mode = ClientMode::Lite;
                settings.scripts.restart_after_reconnect = true;
                settings.scripts.rooms = Rooms::Private {
                    room: PrivateRoom::parse("4242"),
                };
                settings.options.game.hide_players = true;
                settings.options.game.rendering.set(RenderingMode::Minimal);
                settings.options.frame_rate = Some(30);
                settings.options.relogin.delay_seconds = 20;
            })
            .unwrap();
        assert_eq!(names(&folder), ["alice"]);
        store
            .change(&bob, |settings| settings.scripts.safe_start_stop = false)
            .unwrap();
        assert_eq!(names(&folder), ["alice", "bob"]);
        assert_eq!(names(&folder.join("alice")), ["settings.json"]);
        let reopened = AccountSettingsStore::open(folder.clone());
        let saved = reopened.saved.get(&AccountId::of("ALICE"));
        assert_eq!(saved.client_mode, ClientMode::Lite);
        assert!(saved.scripts.restart_after_reconnect);
        assert_eq!(
            saved.scripts.rooms,
            Rooms::Private {
                room: PrivateRoom::parse("4242")
            }
        );
        assert!(saved.options.game.hide_players);
        assert!(saved.options.game.rendering.minimal());
        assert_eq!(saved.options.frame_rate, Some(30));
        assert_eq!(saved.options.relogin.delay_seconds, 20);
        let bob = reopened.saved.get(&bob);
        assert!(!bob.scripts.safe_start_stop);
        assert!(!bob.scripts.restart_after_reconnect);
        assert!(!bob.options.game.hide_players);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_unchanged_value_does_not_write() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("new");
        let mut store = AccountSettingsStore::open(folder.clone());
        store
            .change(&AccountId::of("alice"), |settings| {
                settings.scripts.safe_start_stop = true
            })
            .unwrap();
        assert!(!folder.exists());
    }

    #[test]
    fn an_unchanged_edit_keeps_settings_recovered_after_startup() {
        let folder = tempfile::tempdir().unwrap();
        let alice = AccountId::of("alice");
        let mut store = AccountSettingsStore::open(folder.path().to_owned());
        let account = store.saved.folder(&alice).unwrap();
        fs::create_dir_all(&account).unwrap();
        let path = account.join(SETTINGS);
        let saved = r#"{"options":{"frameRate":30}}"#;
        fs::write(&path, saved).unwrap();

        store
            .change(&alice, |settings| settings.options.frame_rate = Some(30))
            .unwrap();
        assert_eq!(store.saved.get(&alice).options.frame_rate, Some(30));
        assert_eq!(fs::read_to_string(path).unwrap(), saved);
    }

    #[test]
    fn a_failed_save_can_be_retried_with_the_same_edit() {
        let folder = scratch("characters");
        let mut store = AccountSettingsStore::open(folder.clone());
        let alice = AccountId::of("alice");
        store
            .change(&alice, |settings| settings.options.frame_rate = Some(30))
            .unwrap();
        let path = store.saved.folder(&alice).unwrap().join(SETTINGS);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();

        let edit = |settings: &mut AccountSettings| settings.options.frame_rate = Some(60);
        store.change(&alice, edit).unwrap_err();
        assert_eq!(store.saved.get(&alice).options.frame_rate, Some(30));

        fs::remove_dir(path).unwrap();
        store.change(&alice, edit).unwrap();
        assert_eq!(store.saved.get(&alice).options.frame_rate, Some(60));
        assert_eq!(
            AccountSettingsStore::open(folder.clone())
                .saved
                .get(&alice)
                .options
                .frame_rate,
            Some(60)
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn retry_applies_blocked_edits_to_the_recovered_file(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let alice = AccountId::of("alice");
        let path = dir.path().join("alice/settings.json");
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&path, "{").unwrap();
        let lock = data_file::block_replacement(&path);
        cx.update(|cx| {
            init(dir.path().into(), cx);
            change(&alice, cx, |s| s.options.frame_rate = Some(30));
            change(&alice, cx, |s| s.options.frame_rate = Some(60));
            move_auto_attack_profile("Boss", Some("Raid"), cx);
        });
        cx.run_until_parked();
        assert!(matches!(cx.read(save_state), SaveState::Failed(_)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        drop(lock);
        fs::write(
            &path,
            r#"{"scripts":{"safeStartStop":false},"options":{"autoAttackProfile":"Boss"}}"#,
        )
        .unwrap();
        cx.update(retry);
        cx.run_until_parked();
        assert_eq!(cx.read(save_state), SaveState::Saved);
        let saved = AccountSettingsStore::open(dir.path().into())
            .saved
            .get(&alice);
        assert_eq!(saved.options.frame_rate, Some(60));
        assert_eq!(saved.options.auto_attack_profile.as_deref(), Some("Raid"));
        assert!(!saved.scripts.safe_start_stop);
    }

    #[gpui::test]
    fn retry_keeps_the_latest_edits_and_profile_moves_for_each_account(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let alice = AccountId::of("alice");
        let bob = AccountId::of("bob");
        cx.update(|cx| {
            init(dir.path().into(), cx);
            change(&alice, cx, |s| {
                s.options.frame_rate = Some(30);
                s.options.auto_attack_profile = Some("Boss".into());
            });
        });
        cx.run_until_parked();
        let lock = data_file::block_replacement(dir.path().join("alice/settings.json"));
        cx.update(|cx| {
            change(&alice, cx, |s| s.options.frame_rate = Some(40));
            change(&alice, cx, |s| s.scripts.safe_start_stop = false);
            move_auto_attack_profile("Boss", Some("Raid"), cx);
            move_auto_attack_profile("Raid", Some("Solo"), cx);
            change(&bob, cx, |s| s.options.frame_rate = Some(15));
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(get(&bob, cx).options.frame_rate, Some(15));
            assert_eq!(get(&alice, cx).options.frame_rate, Some(30));
            assert!(get(&alice, cx).scripts.safe_start_stop);
            assert!(matches!(save_state(cx), SaveState::Failed(_)));
        });
        drop(lock);
        cx.update(|cx| {
            retry(cx);
            change(&alice, cx, |s| s.options.frame_rate = Some(60));
            retry(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.read(save_state), SaveState::Saved);
        let saved = AccountSettingsStore::open(dir.path().into())
            .saved
            .get(&alice);
        assert_eq!(saved.options.frame_rate, Some(60));
        assert_eq!(saved.options.auto_attack_profile.as_deref(), Some("Solo"));
        assert!(!saved.scripts.safe_start_stop);
    }

    #[gpui::test]
    fn retry_follows_a_rename_and_cannot_recreate_a_forgotten_account(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            AccountId::of("alice"),
            AccountId::of("bob"),
            AccountId::of("carol"),
        );
        cx.update(|cx| {
            init(dir.path().into(), cx);
            for id in [&a, &b] {
                change(id, cx, |s| s.options.frame_rate = Some(24));
            }
        });
        cx.run_until_parked();
        let locks = ["alice", "bob"]
            .map(|name| data_file::block_replacement(dir.path().join(name).join(SETTINGS)));
        cx.update(|cx| {
            for id in [&a, &b] {
                change(id, cx, |s| s.options.frame_rate = Some(48));
            }
        });
        cx.run_until_parked();
        drop(locks);
        cx.update(|cx| {
            rename(&a, &c, cx);
            forget(&b, cx);
        });
        cx.run_until_parked();
        cx.update(retry);
        cx.run_until_parked();
        assert_eq!(names(dir.path()), ["carol"]);
        assert_eq!(
            AccountSettingsStore::open(dir.path().into())
                .saved
                .get(&c)
                .options
                .frame_rate,
            Some(48)
        );
        assert_eq!(cx.read(save_state), SaveState::Saved);
    }

    #[test]
    fn retry_moves_folders_in_order_when_another_character_takes_the_old_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = AccountSettingsStore::open(dir.path().into());
        let alice = AccountId::of("alice");
        let bob = AccountId::of("bob");
        let carol = AccountId::of("carol");
        store
            .change(&alice, |s| s.options.frame_rate = Some(24))
            .unwrap();
        store
            .change(&bob, |s| s.options.frame_rate = Some(48))
            .unwrap();
        let lock = data_file::block_replacement(dir.path().join("alice"));
        store.rename(&alice, &carol).unwrap_err();
        store.rename(&bob, &alice).unwrap_err();
        store
            .change(&alice, |s| s.scripts.safe_start_stop = false)
            .unwrap_err();
        drop(lock);
        store.retry(None);
        assert!(store.problem().is_none());
        let saved = AccountSettingsStore::open(dir.path().into());
        assert_eq!(saved.saved.get(&carol).options.frame_rate, Some(24));
        assert_eq!(saved.saved.get(&alice).options.frame_rate, Some(48));
        assert!(!saved.saved.get(&alice).scripts.safe_start_stop);
        assert!(!dir.path().join("bob").exists());
    }

    #[test]
    fn a_damaged_file_resets_only_its_account_and_survives_a_save() {
        let folder = scratch("characters");
        for (name, contents) in [
            (
                "alice",
                r#"{"scripts": {"rooms": {"kind": "private", "room": 1000}}}"#,
            ),
            (
                "bob",
                r#"{"scripts": {"safeStartStop": false}, "unknown": 1}"#,
            ),
            ("carol", "{ not json"),
        ] {
            fs::create_dir_all(folder.join(name)).unwrap();
            fs::write(folder.join(name).join(SETTINGS), contents).unwrap();
        }
        let lock = data_file::block_replacement(folder.join("carol").join(SETTINGS));
        let mut store = AccountSettingsStore::open(folder.clone());
        assert_eq!(
            store.saved.get(&AccountId::of("alice")),
            AccountSettings::default()
        );
        assert!(
            !store
                .saved
                .get(&AccountId::of("bob"))
                .scripts
                .safe_start_stop
        );
        assert_eq!(
            store.saved.get(&AccountId::of("carol")),
            AccountSettings::default()
        );
        let carol = AccountId::of("carol");
        let edit = |settings: &mut AccountSettings| settings.scripts.safe_start_stop = false;
        assert!(store.change(&carol, edit).is_err());
        drop(lock);
        store.change(&carol, edit).unwrap();
        assert!(data_file::backed_up(&folder.join("carol"), "{ not json"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_username_that_cant_name_a_file_is_not_saved() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("new");
        let mut store = AccountSettingsStore::open(folder.clone());
        let error = store
            .change(&AccountId::of("../escape"), |settings| {
                settings.scripts.safe_start_stop = false
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!folder.exists());
    }

    #[test]
    fn a_character_folder_follows_a_username_change_and_goes_away_with_the_account() {
        let folder = scratch("characters");
        let shared = folder.join("alice/shared-objects/localhost/AQLite_Data.sol");
        fs::create_dir_all(shared.parent().unwrap()).unwrap();
        fs::write(&shared, "alice's own").unwrap();
        fs::create_dir_all(folder.join("robert")).unwrap();
        fs::write(
            folder.join("robert").join(SETTINGS),
            r#"{"options": {"frameRate": 12}}"#,
        )
        .unwrap();
        let mut store = AccountSettingsStore::open(folder.clone());
        let (alice, alicia, bob, robert) = (
            AccountId::of("alice"),
            AccountId::of("alicia"),
            AccountId::of("bob"),
            AccountId::of("robert"),
        );
        store
            .change(&alice, |settings| settings.options.frame_rate = Some(30))
            .unwrap();
        store.rename(&alice, &alicia).unwrap();
        store.rename(&bob, &robert).unwrap();
        assert_eq!(store.saved.get(&alicia).options.frame_rate, Some(30));
        assert_eq!(store.saved.get(&robert).options.frame_rate, Some(12));
        assert_eq!(names(&folder), ["alicia", "robert"]);
        assert_eq!(
            fs::read_to_string(folder.join("alicia/shared-objects/localhost/AQLite_Data.sol"))
                .unwrap(),
            "alice's own"
        );
        assert_eq!(
            AccountSettingsStore::open(folder.clone())
                .saved
                .get(&alicia)
                .options
                .frame_rate,
            Some(30)
        );
        store.forget(&alicia).unwrap();
        store.forget(&alicia).unwrap();
        assert_eq!(store.saved.get(&alicia), AccountSettings::default());
        assert_eq!(names(&folder), ["robert"]);
        assert!(store.saved.folder(&AccountId::of("..")).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn choosing_a_free_username_saves_every_edit_the_taken_one_held_back(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let [alice, bob, carol, dave] = ["alice", "bob", "carol", "dave"].map(AccountId::of);
        let rate = |id: &AccountId, fps: u32, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| change(id, cx, move |s| s.options.frame_rate = Some(fps)));
            cx.run_until_parked();
        };
        cx.update(|cx| init(dir.path().into(), cx));
        for id in [&alice, &bob, &carol] {
            rate(id, 24, cx);
        }
        let locks = ["alice", "bob"]
            .map(|name| data_file::block_replacement(dir.path().join(name).join(SETTINGS)));
        rate(&alice, 30, cx);
        rate(&bob, 48, cx);
        assert_eq!(cx.read(taken_username), None);
        drop(locks);

        cx.update(|cx| {
            rename(&bob, &carol, cx);
            rename(&alice, &bob, cx);
        });
        cx.run_until_parked();
        cx.update(retry);
        cx.run_until_parked();
        assert_eq!(cx.read(taken_username), Some(carol.clone()));

        cx.update(|cx| rename(&carol, &dave, cx));
        cx.run_until_parked();
        assert_eq!(cx.read(taken_username), None);
        assert_eq!(cx.read(save_state), SaveState::Saved);
        let reopened = AccountSettingsStore::open(dir.path().into());
        let saved = [&bob, &carol, &dave].map(|id| reopened.saved.get(id).options.frame_rate);
        assert_eq!(saved, [Some(30), Some(24), Some(48)]);
        assert!(!dir.path().join("alice").exists());
    }

    #[test]
    fn a_username_change_keeps_settings_already_under_the_new_name() {
        let folder = scratch("characters");
        fs::create_dir_all(folder.join("bob")).unwrap();
        fs::write(
            folder.join("bob").join(SETTINGS),
            r#"{"options": {"frameRate": 12}}"#,
        )
        .unwrap();
        let mut store = AccountSettingsStore::open(folder.clone());
        let (alice, bob) = (AccountId::of("alice"), AccountId::of("bob"));
        store
            .change(&alice, |settings| settings.options.frame_rate = Some(30))
            .unwrap();
        store.rename(&alice, &bob).unwrap();
        assert_eq!(store.saved.get(&bob).options.frame_rate, Some(12));
        let reopened = AccountSettingsStore::open(folder.clone());
        assert_eq!(reopened.saved.get(&bob).options.frame_rate, Some(12));
        assert_eq!(reopened.saved.get(&alice).options.frame_rate, Some(30));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn signing_in_keeps_run_settings_and_restores_the_edited_character_preferences() {
        let tab = Automation::default();
        let run = RunId(1);
        let configure =
            |settings| tab.update_game_settings_for_run(run, from_value(settings).unwrap());
        configure(json!({ "hidePlayers": false, "customName": null }));
        configure(json!({ "walkSpeed": 20, "rendering": "minimal", "frameRate": 48 }));
        tab.settle_frame_rate(48);

        let mut options: GameOptions = from_value(json!({
            "game": {
                "hidePlayers": true, "customName": "Alice", "walkSpeed": 14,
                "rendering": "interface-only", "skipCutscenes": true
            },
            "frameRate": 30
        }))
        .unwrap();
        let folder = scratch("characters");
        let alice = AccountId::of("Alice");
        let mut store = AccountSettingsStore::open(folder.clone());
        let initial = options.clone();
        store
            .change(&alice, |account| account.options = initial)
            .unwrap();
        store.saved.get(&alice).options.apply_to(&tab);
        let live = tab.game_settings();
        assert!(!live.hide_players);
        assert_eq!(live.custom_name, None);
        assert_eq!(live.walk_speed, 20);
        assert!(live.rendering.minimal());
        assert!(live.skip_cutscenes);
        assert_eq!(live.run_frame_rate, Some(48));
        assert_eq!(tab.frame_rate(), Some(48));
        assert_eq!(*tab.watch_frame_rate_requests().borrow(), Some(30));

        let saved = tab.update_game_settings(|game| {
            game.anti_afk = true;
            game.walk_speed = 18;
        });
        options.game.anti_afk = true;
        options.game.walk_speed = 18;
        assert_eq!(saved, options.game);
        store
            .change(&alice, |account| account.options.game = saved)
            .unwrap();
        assert_eq!(
            AccountSettingsStore::open(folder.clone())
                .saved
                .get(&alice)
                .options,
            options
        );
        configure(json!({ "ads": false }));
        assert_eq!(tab.game_settings().walk_speed, 18);
        assert!(tab.game_settings().anti_afk);
        assert!(!tab.game_settings().hide_players);
        tab.update_game_settings(|game| game.rendering.resume());
        assert_eq!(
            tab.game_settings().rendering.mode(),
            RenderingMode::InterfaceOnly
        );
        tab.end_run(run);
        assert_eq!(tab.game_settings(), options.game);
        assert_eq!(
            AccountSettingsStore::open(folder.clone())
                .saved
                .get(&alice)
                .options,
            options
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn signing_in_does_not_revive_run_settings_replaced_by_session_edits() {
        let tab = Automation::default();
        let run = RunId(1);
        tab.update_game_settings_for_run(
            run,
            from_value(json!({ "walkSpeed": 20, "frameRate": 48, "antiAfk": true })).unwrap(),
        );
        tab.update_game_settings(|settings| settings.walk_speed = 12);
        tab.set_frame_rate(40);
        let options: GameOptions = from_value(json!({
            "game": { "walkSpeed": 16 }, "frameRate": 30
        }))
        .unwrap();
        options.apply_to(&tab);
        let live = tab.game_settings();
        assert_eq!(live.walk_speed, 16);
        assert_eq!(live.run_frame_rate, None);
        assert_eq!(tab.frame_rate(), Some(30));
        assert!(live.anti_afk);
        tab.end_run(run);
        assert_eq!(tab.game_settings(), options.game);
    }

    #[test]
    fn auto_relogin_stays_off_and_keeps_its_server_when_an_account_loads() {
        let automation = Automation::default();
        automation.update_auto_relogin(|settings| settings.server = Some("Twilly".into()));
        let mut options = GameOptions::default();
        options.relogin.enabled = true;
        options.relogin.server = Some("Yorumi".into());
        options.relogin.retries = 7;
        options.game.walk_speed = 20;
        options.apply_to(&automation);
        let relogin = automation.auto_relogin();
        assert!(!relogin.enabled);
        assert_eq!(relogin.server.as_deref(), Some("Twilly"));
        assert_eq!(relogin.retries, 7);
        assert_eq!(automation.game_settings().walk_speed, 20);
    }

    #[test]
    fn renaming_or_deleting_a_profile_follows_every_account_that_uses_it() {
        let folder = scratch("characters");
        let mut store = AccountSettingsStore::open(folder.clone());
        let (alice, bob, carol) = (
            AccountId::of("alice"),
            AccountId::of("bob"),
            AccountId::of("carol"),
        );
        for (account, profile) in [(&alice, "Boss"), (&bob, "boss"), (&carol, "Solo")] {
            store
                .change(account, move |settings| {
                    settings.options.auto_attack_profile = Some(profile.into())
                })
                .unwrap();
        }
        store.move_auto_attack_profile("BOSS", Some("Raid"));
        store.move_auto_attack_profile("Solo", None);
        let reopened = AccountSettingsStore::open(folder.clone());
        let profile = |account| reopened.saved.get(account).options.auto_attack_profile;
        assert_eq!(profile(&alice).as_deref(), Some("Raid"));
        assert_eq!(profile(&bob).as_deref(), Some("Raid"));
        assert_eq!(profile(&carol), None);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn one_locked_file_does_not_stop_a_profile_rename_for_other_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = AccountSettingsStore::open(dir.path().into());
        for name in ["alice", "bob"] {
            store
                .change(&AccountId::of(name), |s| {
                    s.options.auto_attack_profile = Some("Boss".into())
                })
                .unwrap();
        }
        let first = store
            .saved
            .settings
            .lock()
            .unwrap()
            .keys()
            .next()
            .unwrap()
            .clone();
        let _lock =
            data_file::block_replacement(store.saved.folder(&first).unwrap().join(SETTINGS));
        store.move_auto_attack_profile("Boss", Some("Raid"));
        let reopened = AccountSettingsStore::open(dir.path().into());
        for account in store.saved.settings.lock().unwrap().keys() {
            let expected = if account == &first { "Boss" } else { "Raid" };
            assert_eq!(
                reopened
                    .saved
                    .get(account)
                    .options
                    .auto_attack_profile
                    .as_deref(),
                Some(expected)
            );
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_new_account_does_not_inherit_the_previous_accounts_frame_rate() {
        use crate::automation::game_settings::tests::{drain, frame_rates, set, ticks};

        let (sent, tab) = frame_rates(|| true);
        tab.observe_frame_rate(48.0);
        GameOptions::default().apply_to(&tab);
        ticks(1).await;
        assert!(drain(&sent).is_empty());

        GameOptions {
            frame_rate: Some(10),
            ..Default::default()
        }
        .apply_to(&tab);
        ticks(1).await;
        assert_eq!(drain(&sent), [set(10.0)]);
        GameOptions::default().apply_to(&tab);
        ticks(2).await;
        assert_eq!(drain(&sent), [set(24.0)]);
        assert_eq!(tab.frame_rate(), Some(24));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_saved_minimal_account_keeps_its_login_rate_until_the_world_is_ready() {
        use crate::automation::game_settings::tests::{drain, frame_rates, set, stage, ticks};

        for saved in [2, 15] {
            let (sent, automation) = frame_rates(|| true);
            automation.set_online(false);
            let options: GameOptions = from_value(json!({
                "game": { "rendering": "minimal" }, "frameRate": saved
            }))
            .unwrap();
            automation.observe_frame_rate(24.0);
            options.apply_to(&automation);
            ticks(24).await;
            assert!(drain(&sent).is_empty(), "a saved rate throttled sign-in");
            assert_eq!(automation.frame_rate(), Some(24));
            automation.set_online(true);
            tokio::task::yield_now().await;
            assert_eq!(
                drain(&sent),
                [if saved == 2 { set(2.0) } else { stage(2.0) }]
            );
            automation.set_online(false);
            ticks(1).await;
            assert_eq!(automation.frame_rate(), Some(saved));
            automation.set_online(true);
            ticks(1).await;
            assert_eq!(automation.frame_rate(), Some(2));
            automation.update_game_settings(|settings| settings.rendering.resume());
            ticks(1).await;
            assert_eq!(automation.frame_rate(), Some(saved));
        }
    }
}
