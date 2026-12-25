use std::{
    collections::{HashMap, hash_map::Entry},
    fs, io,
    path::PathBuf,
};

use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::{
    accounts::AccountId,
    automation::{auto_relogin, game_settings, scripts, settings::Automation},
    data_file,
    domain::same_name,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct AccountSettings {
    pub(crate) scripts: scripts::Settings,
    pub(crate) options: GameOptions,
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

pub(crate) struct AccountSettingsStore {
    root: PathBuf,
    settings: HashMap<AccountId, AccountSettings>,
}

impl Global for AccountSettingsStore {}

impl AccountSettingsStore {
    pub(crate) fn open(root: PathBuf) -> Self {
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, folder = %root.display(), "couldn't read character settings");
                }
                return Self {
                    root,
                    settings: HashMap::new(),
                };
            }
        };
        let settings = entries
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
        Self { root, settings }
    }

    pub(crate) fn get(&self, account_id: &AccountId) -> AccountSettings {
        self.settings.get(account_id).cloned().unwrap_or_default()
    }

    pub(crate) fn change(
        &mut self,
        account_id: &AccountId,
        edit: impl FnOnce(&mut AccountSettings),
    ) -> io::Result<()> {
        let path = self.folder(account_id)?.join(SETTINGS);
        let previous = match self.settings.entry(account_id.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(data_file::load_json(&path)?),
        };
        let mut settings = previous.clone();
        edit(&mut settings);
        if settings != *previous {
            data_file::write_json(&path, &settings)?;
            *previous = settings;
        }
        Ok(())
    }

    pub(crate) fn rename(&mut self, from: &AccountId, to: &AccountId) -> io::Result<()> {
        let (old, new) = (self.folder(from)?, self.folder(to)?);
        if !old.try_exists()? || new.try_exists()? {
            return Ok(());
        }
        fs::rename(old, &new)?;
        if let Some(settings) = self.settings.remove(from) {
            self.settings.insert(to.clone(), settings);
        } else {
            self.settings.remove(to);
        }
        Ok(())
    }

    pub(crate) fn forget(&mut self, account_id: &AccountId) -> io::Result<()> {
        self.settings.remove(account_id);
        data_file::remove_folder(&self.folder(account_id)?)
    }

    pub(crate) fn folder(&self, account_id: &AccountId) -> io::Result<PathBuf> {
        let name = account_id.as_str();
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name:?} can't name a folder"),
            ));
        }
        Ok(self.root.join(name))
    }

    fn move_auto_attack_profile(&mut self, from: &str, to: Option<&str>) {
        let using: Vec<AccountId> = self
            .settings
            .iter()
            .filter(|(_, settings)| {
                settings
                    .options
                    .auto_attack_profile
                    .as_deref()
                    .is_some_and(|name| same_name(name, from))
            })
            .map(|(account, _)| account.clone())
            .collect();
        for account in using {
            if let Err(error) = self.change(&account, |settings| {
                settings.options.auto_attack_profile = to.map(str::to_owned);
            }) {
                tracing::error!(%error, "couldn't update the auto attack profile in account settings");
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn init(root: PathBuf, cx: &mut App) {
    cx.set_global(AccountSettingsStore::open(root));
}

pub(crate) fn folder(account_id: &AccountId, cx: &App) -> io::Result<PathBuf> {
    cx.global::<AccountSettingsStore>().folder(account_id)
}

pub(crate) fn get(account: &AccountId, cx: &App) -> AccountSettings {
    cx.global::<AccountSettingsStore>().get(account)
}

pub(crate) fn change(account: &AccountId, cx: &mut App, edit: impl FnOnce(&mut AccountSettings)) {
    if let Err(error) = cx
        .global_mut::<AccountSettingsStore>()
        .change(account, edit)
    {
        tracing::error!(%error, "couldn't save account settings");
    }
}

pub(crate) fn rename(from: &AccountId, to: &AccountId, cx: &mut App) {
    if let Err(error) = cx.global_mut::<AccountSettingsStore>().rename(from, to) {
        tracing::error!(%error, "couldn't move a character's settings and shared objects to the new username");
    }
}

pub(crate) fn forget(account: &AccountId, cx: &mut App) {
    if let Err(error) = cx.global_mut::<AccountSettingsStore>().forget(account) {
        tracing::error!(%error, "couldn't delete a removed account's settings and shared objects");
    }
}

pub(crate) fn move_auto_attack_profile(from: &str, to: Option<&str>, cx: &mut App) {
    cx.global_mut::<AccountSettingsStore>()
        .move_auto_attack_profile(from, to);
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};
    use std::path::Path;

    use super::*;
    use crate::{
        automation::game_settings::RenderingMode,
        domain::rooms::{PrivateRoom, Rooms},
        ids::RunId,
    };

    fn temporary_folder() -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        std::env::temp_dir().join(format!("mira-characters-{:x}", u64::from_ne_bytes(random)))
    }

    fn files(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn each_account_keeps_its_own_settings_file_across_restarts() {
        let folder = temporary_folder();
        let mut store = AccountSettingsStore::open(folder.clone());
        let alice = AccountId::of("Alice");
        let bob = AccountId::of("bob");
        assert_eq!(store.get(&alice).scripts, scripts::Settings::default());
        assert!(store.get(&alice).scripts.safe_start_stop);
        assert_eq!(
            store.get(&alice).scripts.rooms,
            Rooms::Private { room: None }
        );
        store
            .change(&alice, |settings| {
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
        assert_eq!(files(&folder), ["alice"]);
        store
            .change(&bob, |settings| settings.scripts.safe_start_stop = false)
            .unwrap();
        assert_eq!(files(&folder), ["alice", "bob"]);
        assert_eq!(files(&folder.join("alice")), ["settings.json"]);
        let reopened = AccountSettingsStore::open(folder.clone());
        let saved = reopened.get(&AccountId::of("ALICE"));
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
        let bob = reopened.get(&bob);
        assert!(!bob.scripts.safe_start_stop);
        assert!(!bob.scripts.restart_after_reconnect);
        assert!(!bob.options.game.hide_players);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_unchanged_value_does_not_write() {
        let folder = temporary_folder();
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
        let account = store.folder(&alice).unwrap();
        fs::create_dir_all(&account).unwrap();
        let path = account.join(SETTINGS);
        let saved = r#"{"options":{"frameRate":30}}"#;
        fs::write(&path, saved).unwrap();

        store
            .change(&alice, |settings| settings.options.frame_rate = Some(30))
            .unwrap();
        assert_eq!(store.get(&alice).options.frame_rate, Some(30));
        assert_eq!(fs::read_to_string(path).unwrap(), saved);
    }

    #[test]
    fn a_failed_save_can_be_retried_with_the_same_edit() {
        let folder = temporary_folder();
        let mut store = AccountSettingsStore::open(folder.clone());
        let alice = AccountId::of("alice");
        store
            .change(&alice, |settings| settings.options.frame_rate = Some(30))
            .unwrap();
        let path = store.folder(&alice).unwrap().join(SETTINGS);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();

        let edit = |settings: &mut AccountSettings| settings.options.frame_rate = Some(60);
        store.change(&alice, edit).unwrap_err();
        assert_eq!(store.get(&alice).options.frame_rate, Some(30));

        fs::remove_dir(path).unwrap();
        store.change(&alice, edit).unwrap();
        assert_eq!(store.get(&alice).options.frame_rate, Some(60));
        assert_eq!(
            AccountSettingsStore::open(folder.clone())
                .get(&alice)
                .options
                .frame_rate,
            Some(60)
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_damaged_file_resets_only_its_account_and_survives_a_save() {
        let folder = temporary_folder();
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
            store.get(&AccountId::of("alice")),
            AccountSettings::default()
        );
        assert!(!store.get(&AccountId::of("bob")).scripts.safe_start_stop);
        assert_eq!(
            store.get(&AccountId::of("carol")),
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
        let folder = temporary_folder();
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
        let folder = temporary_folder();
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
        assert_eq!(store.get(&alicia).options.frame_rate, Some(30));
        assert_eq!(store.get(&robert).options.frame_rate, Some(12));
        assert_eq!(files(&folder), ["alicia", "robert"]);
        assert_eq!(
            fs::read_to_string(folder.join("alicia/shared-objects/localhost/AQLite_Data.sol"))
                .unwrap(),
            "alice's own"
        );
        assert_eq!(
            AccountSettingsStore::open(folder.clone())
                .get(&alicia)
                .options
                .frame_rate,
            Some(30)
        );
        store.forget(&alicia).unwrap();
        store.forget(&alicia).unwrap();
        assert_eq!(store.get(&alicia), AccountSettings::default());
        assert_eq!(files(&folder), ["robert"]);
        assert!(store.folder(&AccountId::of("..")).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_username_change_keeps_settings_already_under_the_new_name() {
        let folder = temporary_folder();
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
        assert_eq!(store.get(&bob).options.frame_rate, Some(12));
        let reopened = AccountSettingsStore::open(folder.clone());
        assert_eq!(reopened.get(&bob).options.frame_rate, Some(12));
        assert_eq!(reopened.get(&alice).options.frame_rate, Some(30));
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
        let folder = temporary_folder();
        let alice = AccountId::of("Alice");
        let mut store = AccountSettingsStore::open(folder.clone());
        store
            .change(&alice, |account| account.options = options.clone())
            .unwrap();
        store.get(&alice).options.apply_to(&tab);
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
        let folder = temporary_folder();
        let mut store = AccountSettingsStore::open(folder.clone());
        let (alice, bob, carol) = (
            AccountId::of("alice"),
            AccountId::of("bob"),
            AccountId::of("carol"),
        );
        for (account, profile) in [(&alice, "Boss"), (&bob, "boss"), (&carol, "Solo")] {
            store
                .change(account, |settings| {
                    settings.options.auto_attack_profile = Some(profile.into())
                })
                .unwrap();
        }
        store.move_auto_attack_profile("BOSS", Some("Raid"));
        store.move_auto_attack_profile("Solo", None);
        let reopened = AccountSettingsStore::open(folder.clone());
        let profile = |account| reopened.get(account).options.auto_attack_profile;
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
        let first = store.settings.keys().next().unwrap().clone();
        let _lock = data_file::block_replacement(store.folder(&first).unwrap().join(SETTINGS));
        store.move_auto_attack_profile("Boss", Some("Raid"));
        let reopened = AccountSettingsStore::open(dir.path().into());
        for account in store.settings.keys() {
            let expected = if account == &first { "Boss" } else { "Raid" };
            assert_eq!(
                reopened.get(account).options.auto_attack_profile.as_deref(),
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
