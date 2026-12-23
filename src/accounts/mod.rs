pub(crate) mod account_settings;
pub(crate) mod combat_profiles;
pub(crate) mod core_bots;
pub(crate) mod setups;
mod store;

pub(crate) use store::AccountsStore;

use std::{
    collections::{HashMap, HashSet},
    fmt, fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{data_file, domain::auth::Credentials};
use setups::{Setup, SetupId, Setups};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct AccountId(String);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Account {
    pub(crate) name: String,
    pub(crate) username: String,
    pub(crate) password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) server: Option<String>,
}

impl AccountId {
    pub(crate) fn of(username: &str) -> Self {
        Self(username.to_lowercase())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Account {
    pub(crate) fn id(&self) -> AccountId {
        AccountId::of(&self.username)
    }

    pub(crate) fn credentials(&self) -> Credentials {
        Credentials {
            username: self.username.clone(),
            password: self.password.clone(),
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) name: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) server: Option<String>,
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("name", &self.name)
            .field("username", &self.username)
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Draft")
            .field("name", &self.name)
            .field("username", &self.username)
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl Draft {
    pub(crate) fn of(account: &Account) -> Self {
        Self {
            name: account.name.clone(),
            username: account.username.clone(),
            password: account.password.clone(),
            server: account.server.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) server: Option<Option<String>>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Invalid {
    #[error("Enter a username.")]
    NoUsername,
    #[error("Enter a password.")]
    NoPassword,
    #[error("You've already added {0}. Edit that account instead.")]
    Taken(String),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SaveError {
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("couldn't save the accounts: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SetupError {
    #[error(transparent)]
    Invalid(#[from] setups::Invalid),
    #[error("couldn't save the setups: {0}")]
    Io(#[from] io::Error),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    accounts: Vec<Account>,
    setups: Vec<setups::Saved>,
    #[serde(default)]
    next_setup_id: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct File<'a> {
    accounts: &'a [Account],
    setups: &'a [Setup],
    next_setup_id: u64,
}

#[derive(Clone)]
pub(crate) struct Accounts {
    list: Vec<Account>,
    by_id: HashMap<AccountId, usize>,
    setups: Setups,
    unsaved_ids: bool,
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

#[cfg(test)]
thread_local! {
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Accounts {
    pub(crate) fn open(path: PathBuf) -> Result<Self, String> {
        #[cfg(test)]
        READS.set(READS.get() + 1);
        let (list, (setups, unsaved_ids)) = match fs::read(&path) {
            Ok(bytes) => {
                let file = serde_json::from_slice::<Saved>(&bytes)
                    .map_err(|error| format!("{} isn't valid: {error}", path.display()))?;
                let setups = Setups::identified(file.setups, file.next_setup_id);
                (file.accounts, setups)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (Vec::new(), (Setups::default(), false))
            }
            Err(error) => return Err(format!("couldn't read {}: {error}", path.display())),
        };
        let mut accounts = Self {
            by_id: index(&list),
            list,
            setups,
            unsaved_ids,
        };
        accounts.sort_members();
        Ok(accounts)
    }

    fn sort_members(&mut self) {
        self.setups.sort_members(|id| self.by_id.get(id).copied());
    }

    pub(crate) fn list(&self) -> &[Account] {
        &self.list
    }

    pub(crate) fn setups(&self) -> &[Setup] {
        self.setups.list()
    }

    pub(crate) fn setup(&self, id: SetupId) -> Option<&Setup> {
        self.setups.get(id)
    }

    pub(crate) fn setup_ids_saved(&self) -> bool {
        !self.unsaved_ids
    }

    #[cfg(test)]
    pub(crate) fn setup_named(&self, name: &str) -> Option<&Setup> {
        self.setups().iter().find(|setup| setup.name == name)
    }

    pub(crate) fn get(&self, id: &AccountId) -> Option<&Account> {
        self.by_id.get(id).map(|&index| &self.list[index])
    }

    pub(crate) fn named(&self, ids: &[AccountId]) -> Vec<Account> {
        ids.iter().filter_map(|id| self.get(id).cloned()).collect()
    }

    pub(crate) fn check(&self, editing: Option<&AccountId>, draft: &Draft) -> Result<(), Invalid> {
        let username = draft.username.trim();
        if username.is_empty() {
            return Err(Invalid::NoUsername);
        }
        if draft.password.is_empty() {
            return Err(Invalid::NoPassword);
        }
        let id = AccountId::of(username);
        if editing != Some(&id) && self.get(&id).is_some() {
            return Err(Invalid::Taken(username.to_owned()));
        }
        Ok(())
    }

    fn save(&mut self, editing: Option<&AccountId>, draft: Draft) -> Result<AccountId, Invalid> {
        self.check(editing, &draft)?;
        let username = draft.username.trim().to_owned();
        let id = AccountId::of(&username);
        let name = draft.name.trim();
        let account = Account {
            name: if name.is_empty() {
                username.clone()
            } else {
                name.to_owned()
            },
            username,
            password: draft.password,
            server: server_name(draft.server),
        };
        if let Some(old) = editing.filter(|old| **old != id) {
            self.setups.rename_member(old, &account.username);
        }
        match editing.and_then(|editing| self.by_id.get(editing).copied()) {
            Some(index) => self.list[index] = account,
            None => self.list.push(account),
        }
        self.by_id = index(&self.list);
        Ok(id)
    }

    fn change(&mut self, ids: &HashSet<AccountId>, change: Change) {
        if let Some(server) = change.server.map(server_name) {
            for account in &mut self.list {
                if ids.contains(&account.id()) {
                    account.server = server.clone();
                }
            }
        }
    }

    fn remove(&mut self, id: &AccountId) {
        self.list.retain(|account| &account.id() != id);
        self.by_id = index(&self.list);
        self.setups.forget_member(id);
    }
}

fn index(list: &[Account]) -> HashMap<AccountId, usize> {
    let mut by_id = HashMap::with_capacity(list.len());
    for (index, account) in list.iter().enumerate() {
        by_id.entry(account.id()).or_insert(index);
    }
    by_id
}

fn server_name(server: Option<String>) -> Option<String> {
    server
        .map(|server| server.trim().to_owned())
        .filter(|server| !server.is_empty())
}

fn persist(path: &Path, saved: &Accounts, next: &Accounts) -> io::Result<()> {
    if next.setups().iter().any(Setup::customized)
        && !saved.setups().iter().any(Setup::customized)
        && path.try_exists()?
    {
        let backup = path.with_extension("before-presets.json");
        if !backup.try_exists()? {
            data_file::write_secret(&backup, &fs::read(path)?)?;
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&File {
        accounts: next.list(),
        setups: next.setups(),
        next_setup_id: next.setups.counter(),
    })
    .map_err(io::Error::other)?;
    bytes.push(b'\n');
    data_file::write_secret(path, &bytes)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use setups::Member;

    fn install(path: &Path, cx: &mut gpui::App) {
        AccountsStore::open(path.to_owned()).install(cx);
        account_settings::init(path.with_extension("characters"), cx);
    }

    fn draft(username: &str) -> Draft {
        Draft {
            username: username.into(),
            password: "secret".into(),
            ..Draft::default()
        }
    }

    #[test]
    fn debug_output_hides_the_password() {
        let draft = draft("Artix");
        let account = Account {
            name: draft.name.clone(),
            username: draft.username.clone(),
            password: draft.password.clone(),
            server: None,
        };
        for debugged in [format!("{draft:?}"), format!("{account:?}")] {
            assert!(debugged.contains("Artix"), "{debugged}");
            assert!(!debugged.contains("secret"), "{debugged}");
        }
    }

    #[gpui::test]
    fn saved_accounts_come_back_after_a_restart_in_a_file_only_the_owner_can_read(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        cx.update(|cx| {
            install(&path, cx);
            AccountsStore::save_account(
                None,
                Draft {
                    name: " Farmer ".into(),
                    username: " player1 ".into(),
                    password: " pass word ".into(),
                    server: Some(" Twilly ".into()),
                },
                cx,
            )
            .unwrap();
            AccountsStore::save_account(None, draft("player2"), cx).unwrap();
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path.clone()).unwrap();
        assert_eq!(
            reopened.list(),
            [
                Account {
                    name: "Farmer".into(),
                    username: "player1".into(),
                    password: " pass word ".into(),
                    server: Some("Twilly".into()),
                },
                Account {
                    name: "player2".into(),
                    username: "player2".into(),
                    password: "secret".into(),
                    server: None,
                },
            ]
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_username_belongs_to_one_account_whatever_its_case() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut accounts = Accounts::open(path.clone()).unwrap();
        let first = accounts.save(None, draft("Player1")).unwrap();
        let second = accounts.save(None, draft("player2")).unwrap();
        assert_eq!(
            accounts
                .save(None, draft("PLAYER1"))
                .unwrap_err()
                .to_string(),
            "You've already added PLAYER1. Edit that account instead."
        );
        assert!(matches!(
            accounts.save(Some(&second), draft("player1")),
            Err(Invalid::Taken(_))
        ));
        let renamed = accounts.save(Some(&first), draft("player1")).unwrap();
        assert_eq!(renamed, first);
        assert_eq!(accounts.list().len(), 2);
        assert_eq!(accounts.list()[0].username, "player1");
        accounts.remove(&first);
        assert_eq!(accounts.list().len(), 1);
    }

    #[gpui::test]
    fn a_change_applies_only_to_the_chosen_accounts(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        cx.update(|cx| {
            install(&path, cx);
            let first = AccountsStore::save_account(None, draft("player1"), cx).unwrap();
            let second = AccountsStore::save_account(None, draft("player2"), cx).unwrap();
            AccountsStore::save_account(None, draft("player3"), cx).unwrap();
            AccountsStore::change_accounts(
                &HashSet::from([first.clone(), second]),
                Change {
                    server: Some(Some(" Twig ".into())),
                },
                cx,
            )
            .unwrap();
            AccountsStore::change_accounts(
                &HashSet::from([first]),
                Change {
                    server: Some(Some(" ".into())),
                },
                cx,
            )
            .unwrap();
        });
        cx.run_until_parked();
        let saved: Vec<_> = Accounts::open(path.clone())
            .unwrap()
            .list()
            .iter()
            .map(|account| account.server.clone())
            .collect();
        assert_eq!(saved, [None, Some("Twig".into()), None]);
    }

    #[test]
    fn an_account_needs_a_username_and_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut accounts = Accounts::open(path.clone()).unwrap();
        assert!(matches!(
            accounts.save(None, draft("  ")),
            Err(Invalid::NoUsername)
        ));
        let no_password = Draft {
            password: String::new(),
            ..draft("player1")
        };
        assert!(matches!(
            accounts.save(None, no_password),
            Err(Invalid::NoPassword)
        ));
        assert!(accounts.list().is_empty());
        assert!(!path.exists());
    }

    fn setup(number: u64, name: &str, members: &[&str]) -> Setup {
        Setup::new(
            SetupId::numbered(number),
            name.into(),
            Some("/scripts/daily.ts".into()),
            members
                .iter()
                .map(|username| Member {
                    assignment: None,
                    username: (*username).into(),
                })
                .collect(),
        )
    }

    fn add_setup(cx: &mut gpui::App, setup: Setup) -> SetupId {
        let id = AccountsStore::create_setup(setup.script, setup.members, cx).unwrap();
        AccountsStore::rename_setup(id, &setup.name, cx).unwrap();
        id
    }

    #[gpui::test]
    fn renaming_or_removing_an_account_updates_its_setups_in_the_same_save(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        cx.update(|cx| {
            install(&path, cx);
            let main = AccountsStore::save_account(None, draft("main"), cx).unwrap();
            let alt = AccountsStore::save_account(None, draft("alt1"), cx).unwrap();
            add_setup(cx, setup(1, "Dailies", &["main", "alt1"]));
            add_setup(cx, setup(2, "Bosses", &["Alt1"]));
            AccountsStore::save_account(Some(&alt), draft("alt-one"), cx).unwrap();
            AccountsStore::remove_account(&main, cx).unwrap();
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path.clone()).unwrap();
        assert_eq!(
            reopened.setups(),
            [
                setup(1, "Dailies", &["alt-one"]),
                setup(2, "Bosses", &["alt-one"])
            ]
        );
    }

    #[gpui::test]
    fn setups_are_created_renamed_edited_duplicated_and_removed(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let (second, copy) = cx.update(|cx| {
            install(&path, cx);
            AccountsStore::save_account(None, draft("main"), cx).unwrap();
            let dailies = AccountsStore::create_setup(None, Vec::new(), cx).unwrap();
            let second = AccountsStore::create_setup(None, Vec::new(), cx).unwrap();
            assert_eq!(
                AccountsStore::read(cx).setup(dailies).unwrap().name,
                "New setup"
            );
            assert_eq!(
                AccountsStore::read(cx).setup(second).unwrap().name,
                "New setup 2"
            );
            assert!(matches!(
                AccountsStore::rename_setup(dailies, " ", cx),
                Err(SetupError::Invalid(setups::Invalid::NoName))
            ));
            AccountsStore::rename_setup(dailies, " Dailies ", cx).unwrap();
            assert_eq!(
                AccountsStore::read(cx).setup(dailies).unwrap().name,
                "Dailies"
            );
            AccountsStore::edit_setup(
                dailies,
                |setup| {
                    setup.add(["main".to_owned()]);
                    setup.launch.grid = true;
                },
                cx,
            )
            .unwrap();
            let copy = AccountsStore::duplicate_setup(dailies, cx)
                .unwrap()
                .unwrap();
            AccountsStore::remove_setup(dailies, cx).unwrap();
            (second, copy)
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path.clone()).unwrap();
        let names: Vec<_> = reopened
            .setups()
            .iter()
            .map(|setup| (setup.id(), setup.name.as_str()))
            .collect();
        assert_eq!(names, [(second, "New setup 2"), (copy, "Dailies copy")]);
        let copy = reopened.setup(copy).unwrap();
        assert_eq!(
            copy.members,
            [Member {
                assignment: None,
                username: "main".into(),
            }]
        );
        assert!(copy.launch.grid);
    }

    #[gpui::test]
    fn setup_members_follow_the_account_list(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let account = |name| serde_json::json!({ "name": name, "username": name, "password": "p" });
        fs::write(
            &path,
            serde_json::json!({
                "accounts": (["main", "alt1", "alt2"].map(account)),
                "setups": [{
                    "id": 1,
                    "name": "Dailies",
                    "members": [{ "username": "alt2" }, { "username": "Main" }],
                }],
            })
            .to_string(),
        )
        .unwrap();
        let members = |setups: &[Setup]| -> Vec<Vec<String>> {
            setups
                .iter()
                .map(|setup| setup.members.iter().map(|m| m.username.clone()).collect())
                .collect()
        };
        cx.update(|cx| {
            install(&path, cx);
            assert_eq!(
                members(AccountsStore::read(cx).setups()),
                [["Main", "alt2"]]
            );
            let dailies = SetupId::numbered(1);
            AccountsStore::edit_setup(dailies, |setup| setup.add(["alt1".to_owned()]), cx).unwrap();
            add_setup(cx, setup(2, "Bosses", &["alt2", "main"]));
            assert_eq!(
                members(AccountsStore::read(cx).setups()),
                [vec!["Main", "alt1", "alt2"], vec!["main", "alt2"]]
            );
        });
        cx.run_until_parked();
        let setups = cx.read(|cx| serde_json::to_value(AccountsStore::read(cx).setups()).unwrap());
        assert_eq!(saved_setups(&path), setups);
    }

    fn saved_setups(path: &Path) -> serde_json::Value {
        let file: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        file["setups"].clone()
    }

    #[gpui::test]
    fn a_file_saved_without_setup_ids_loads_and_saves_them_on_the_next_write(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let without_ids = serde_json::json!({
            "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
            "setups": [
                { "name": "Dailies", "members": [{ "username": "main" }] },
                { "name": "Bosses", "script": "/scripts/boss.ts", "members": [] },
            ],
        })
        .to_string();
        fs::write(&path, &without_ids).unwrap();

        let accounts = Accounts::open(path.clone()).unwrap();
        let ids: Vec<_> = accounts.setups().iter().map(Setup::id).collect();
        assert_ne!(ids[0], ids[1]);
        assert_eq!(fs::read_to_string(&path).unwrap(), without_ids);
        let again = Accounts::open(path.clone()).unwrap();
        assert_eq!(again.setups(), accounts.setups());

        cx.update(|cx| {
            cx.set_global(AccountsStore::open(path.clone()));
            AccountsStore::rename_setup(ids[1], "Weekly bosses", cx).unwrap();
        });
        cx.run_until_parked();
        assert_eq!(
            saved_setups(&path),
            serde_json::json!([
                { "id": ids[0], "name": "Dailies", "members": [{ "username": "main" }] },
                { "id": ids[1], "name": "Weekly bosses", "script": "/scripts/boss.ts", "members": [] },
            ])
        );
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            cx.read(|cx| AccountsStore::read(cx).setups().to_vec())
        );
    }

    #[gpui::test]
    fn a_setup_never_gets_an_id_another_setup_has_or_had(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut seen = HashSet::new();
        cx.update(|cx| {
            install(&path, cx);
            let daily = add_setup(cx, setup(0, "Daily", &[]));
            assert!(seen.insert(daily));
            assert!(seen.insert(AccountsStore::duplicate_setup(daily, cx).unwrap().unwrap()));
            AccountsStore::remove_setup(daily, cx).unwrap();
            let recreated = add_setup(cx, setup(0, "Daily", &[]));
            assert!(seen.insert(recreated));
            AccountsStore::remove_setup(recreated, cx).unwrap();
        });
        cx.run_until_parked();
        cx.update(|cx| {
            AccountsStore::reload(cx);
            assert!(seen.insert(add_setup(cx, setup(0, "Daily", &[]))));
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_edit_that_swaps_in_another_setup_keeps_the_id_of_the_one_edited(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let (daily, farm) = cx.update(|cx| {
            install(&path, cx);
            let daily = add_setup(cx, setup(0, "Daily", &["main"]));
            let farm = add_setup(cx, setup(0, "Farm", &[]));
            let other = AccountsStore::read(cx).setup(daily).unwrap().clone();
            AccountsStore::edit_setup(farm, |setup| *setup = other, cx).unwrap();
            (daily, farm)
        });
        cx.run_until_parked();
        let reopened = Accounts::open(path).unwrap();
        let ids: Vec<_> = reopened.setups().iter().map(Setup::id).collect();
        assert_eq!(ids, [daily, farm]);
        assert_eq!(reopened.setup(farm).unwrap().members.len(), 1);
    }

    #[gpui::test]
    fn a_file_with_the_largest_number_as_an_id_loads_and_its_setups_stay_apart(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(
            &path,
            serde_json::json!({
                "accounts": [],
                "setups": [
                    { "id": u64::MAX, "name": "Dailies", "members": [] },
                    { "id": u64::MAX, "name": "Bosses", "members": [] },
                ],
                "nextSetupId": u64::MAX,
            })
            .to_string(),
        )
        .unwrap();
        cx.update(|cx| install(&path, cx));
        cx.run_until_parked();
        assert_eq!(ids_and_counter(&path), (vec![1, 2], 1 << 53));
        assert!(
            cx.update(|cx| AccountsStore::create_setup(None, Vec::new(), cx))
                .is_err()
        );
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            cx.read(|cx| AccountsStore::read(cx).setups().to_vec())
        );
    }

    fn ids_and_counter(path: &Path) -> (Vec<u64>, u64) {
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let ids = saved["setups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|setup| setup["id"].as_u64().unwrap())
            .collect();
        (ids, saved["nextSetupId"].as_u64().unwrap())
    }

    #[gpui::test]
    fn the_last_id_is_handed_out_once_and_then_creating_a_setup_fails(
        cx: &mut gpui::TestAppContext,
    ) {
        let last = (1_u64 << 53) - 1;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(
            &path,
            serde_json::json!({
                "accounts": [],
                "setups": [{ "id": 1, "name": "Alpha", "members": [] }],
                "nextSetupId": last,
            })
            .to_string(),
        )
        .unwrap();
        let created = cx.update(|cx| {
            install(&path, cx);
            let alpha = AccountsStore::read(cx).setups()[0].id();
            AccountsStore::remove_setup(alpha, cx).unwrap();
            AccountsStore::create_setup(None, Vec::new(), cx).unwrap()
        });
        cx.run_until_parked();
        assert_eq!(ids_and_counter(&path), (vec![last], last + 1));
        let written = fs::read(&path).unwrap();
        for reload in [false, true] {
            cx.update(|cx| {
                if reload {
                    AccountsStore::reload(cx);
                }
                let full = AccountsStore::create_setup(None, Vec::new(), cx).unwrap_err();
                assert_eq!(full.to_string(), "no setup ids are left");
                assert!(AccountsStore::duplicate_setup(created, cx).is_err());
                assert_eq!(AccountsStore::read(cx).setups().len(), 1);
                AccountsStore::rename_setup(created, "Kept", cx).unwrap();
                AccountsStore::rename_setup(created, "New setup", cx).unwrap();
            });
            cx.run_until_parked();
            assert_eq!(fs::read(&path).unwrap(), written);
        }
    }

    #[gpui::test]
    fn a_setup_with_no_id_in_a_file_with_no_ids_left_takes_one_no_setup_holds(
        cx: &mut gpui::TestAppContext,
    ) {
        let last = (1_u64 << 53) - 1;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(
            &path,
            serde_json::json!({
                "accounts": [],
                "setups": [
                    { "id": 1, "name": "Dailies", "members": [] },
                    { "name": "Farm", "members": [] },
                    { "id": 3, "name": "Bosses", "members": [] },
                    { "id": last + 1, "name": "Hunt", "members": [] },
                ],
                "nextSetupId": last + 1,
            })
            .to_string(),
        )
        .unwrap();
        cx.update(|cx| install(&path, cx));
        cx.run_until_parked();
        assert_eq!(ids_and_counter(&path), (vec![1, 2, 3, 4], last + 1));
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            cx.read(|cx| AccountsStore::read(cx).setups().to_vec())
        );
    }

    #[test]
    fn a_file_that_cant_be_read_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(&path, "{ not json").unwrap();
        assert!(Accounts::open(path.clone()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
    }
}
