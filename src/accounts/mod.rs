pub(crate) mod account_settings;
pub(crate) mod combat_profiles;
pub(crate) mod core_bots;
pub(crate) mod setups;

use std::{
    collections::{HashMap, HashSet},
    fmt, fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{AppContext as _, AsyncApp, Global};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::{data_file, domain::auth::Credentials};
use setups::{Member, Setup, SetupId, Setups};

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
    path: PathBuf,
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
    changed: (i64, i64),
}

impl Revision {
    fn of(path: &Path) -> Result<Option<Self>, String> {
        match fs::metadata(path) {
            Ok(file) => Ok(Some(Self {
                device: file.dev(),
                inode: file.ino(),
                size: file.len(),
                modified: (file.mtime(), file.mtime_nsec()),
                changed: (file.ctime(), file.ctime_nsec()),
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("couldn't read {}: {error}", path.display())),
        }
    }
}

struct Snapshot {
    revision: Revision,
    accounts: Rc<Accounts>,
}

#[derive(Default)]
struct LaunchAccounts(Rc<Mutex<Option<Snapshot>>>);

impl Global for LaunchAccounts {}

#[cfg(test)]
thread_local! {
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Accounts {
    pub(crate) async fn for_launch(path: &Path, cx: &AsyncApp) -> Result<Option<Rc<Self>>, String> {
        let cache = cx.update(|cx| cx.default_global::<LaunchAccounts>().0.clone());
        let mut saved = cache.lock().await;
        loop {
            let Some(revision) = Revision::of(path)? else {
                *saved = None;
                return Ok(None);
            };
            if let Some(snapshot) = &*saved
                && snapshot.accounts.path() == path
                && snapshot.revision == revision
            {
                return Ok(Some(snapshot.accounts.clone()));
            }
            *saved = None;
            let file = path.to_owned();
            let loaded = cx.background_spawn(async move { Self::open(file) }).await;
            if Revision::of(path)? == Some(revision) {
                let accounts = Rc::new(loaded?);
                *saved = Some(Snapshot {
                    revision,
                    accounts: accounts.clone(),
                });
                return Ok(Some(accounts));
            }
        }
    }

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
        Ok(Self {
            path,
            by_id: index(&list),
            list,
            setups,
            unsaved_ids,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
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

    pub(crate) fn create_setup(
        &mut self,
        script: Option<PathBuf>,
        members: Vec<Member>,
    ) -> io::Result<SetupId> {
        self.commit(None, |setups| {
            setups.create(script, members).map_err(io::Error::other)
        })
    }

    pub(crate) fn rename_setup(&mut self, id: SetupId, name: &str) -> Result<(), SetupError> {
        self.commit(None, |setups| Ok(setups.rename(id, name)?))
    }

    pub(crate) fn edit_setup(
        &mut self,
        id: SetupId,
        edit: impl FnOnce(&mut Setup),
    ) -> io::Result<()> {
        self.commit(None, |setups| {
            setups.edit(id, edit);
            Ok(())
        })
    }

    pub(crate) fn save_chosen_script(
        &mut self,
        saved: &Self,
        id: SetupId,
        script: PathBuf,
    ) -> io::Result<()> {
        let mut updated = saved.clone();
        updated.setups.keep_ahead_of(&self.setups);
        updated
            .setups
            .edit(id, |setup| setup.set_script(Some(script)));
        write(&updated.path, &updated.list, &updated.setups)?;
        updated.unsaved_ids = false;
        *self = updated;
        Ok(())
    }

    pub(crate) fn duplicate_setup(&mut self, id: SetupId) -> io::Result<Option<SetupId>> {
        if self.setup(id).is_none() {
            return Ok(None);
        }
        self.commit(None, |setups| {
            setups.duplicate(id).map_err(io::Error::other)
        })
    }

    pub(crate) fn remove_setup(&mut self, id: SetupId) -> io::Result<()> {
        self.commit(None, |setups| {
            setups.remove(id);
            Ok(())
        })
    }

    pub(crate) fn save_setup_ids(&mut self) -> io::Result<()> {
        if self.unsaved_ids {
            let mut current = Self::open(self.path.clone()).map_err(io::Error::other)?;
            if current.unsaved_ids {
                write(&current.path, &current.list, &current.setups)?;
                current.unsaved_ids = false;
            }
            *self = current;
        }
        Ok(())
    }

    fn commit<T, E: From<io::Error>>(
        &mut self,
        list: Option<Vec<Account>>,
        change: impl FnOnce(&mut Setups) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut setups = self.setups.clone();
        let saved = Self::open(self.path.clone()).map_err(io::Error::other)?;
        setups.keep_ahead_of(&saved.setups);
        let changed = change(&mut setups)?;
        if setups.list().iter().any(Setup::customized)
            && !saved.setups().iter().any(Setup::customized)
            && self.path.try_exists()?
        {
            let backup = self.path.with_extension("before-presets.json");
            if !backup.try_exists()? {
                data_file::write_secret(&backup, &std::fs::read(&self.path)?)?;
            }
        }
        write(&self.path, list.as_deref().unwrap_or(&self.list), &setups)?;
        if let Some(list) = list {
            self.by_id = index(&list);
            self.list = list;
        }
        self.setups = setups;
        self.unsaved_ids = false;
        Ok(changed)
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

    pub(crate) fn save(
        &mut self,
        editing: Option<&AccountId>,
        draft: Draft,
    ) -> Result<AccountId, SaveError> {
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
        let renamed = editing
            .filter(|editing| **editing != id)
            .map(|old| (old, account.username.clone()));
        let mut list = self.list.clone();
        match editing.and_then(|editing| self.by_id.get(editing).copied()) {
            Some(index) => list[index] = account,
            None => list.push(account),
        }
        self.commit(Some(list), |setups| {
            if let Some((old, username)) = &renamed {
                setups.rename_member(old, username);
            }
            io::Result::Ok(())
        })?;
        Ok(id)
    }

    pub(crate) fn change(&mut self, ids: &HashSet<AccountId>, change: Change) -> io::Result<()> {
        let server = change.server.map(server_name);
        let mut list = self.list.clone();
        for account in list
            .iter_mut()
            .filter(|account| ids.contains(&account.id()))
        {
            if let Some(server) = &server {
                account.server = server.clone();
            }
        }
        self.commit(Some(list), |_| Ok(()))
    }

    pub(crate) fn remove(&mut self, id: &AccountId) -> io::Result<()> {
        let list: Vec<_> = self
            .list
            .iter()
            .filter(|account| &account.id() != id)
            .cloned()
            .collect();
        self.commit(Some(list), |setups| {
            setups.forget_member(id);
            Ok(())
        })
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

fn write(path: &Path, accounts: &[Account], setups: &Setups) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(&File {
        accounts,
        setups: setups.list(),
        next_setup_id: setups.counter(),
    })
    .map_err(io::Error::other)?;
    bytes.push(b'\n');
    data_file::write_secret(path, &bytes)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn temporary_path() -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        std::env::temp_dir().join(format!(
            "mira-accounts-{:x}.json",
            u64::from_ne_bytes(random)
        ))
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

    #[test]
    fn saved_accounts_come_back_after_a_restart_in_a_file_only_the_owner_can_read() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        accounts
            .save(
                None,
                Draft {
                    name: " Farmer ".into(),
                    username: " player1 ".into(),
                    password: " pass word ".into(),
                    server: Some(" Twilly ".into()),
                },
            )
            .unwrap();
        accounts.save(None, draft("player2")).unwrap();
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
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_username_belongs_to_one_account_whatever_its_case() {
        let path = temporary_path();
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
            Err(SaveError::Invalid(Invalid::Taken(_)))
        ));
        let renamed = accounts.save(Some(&first), draft("player1")).unwrap();
        assert_eq!(renamed, first);
        assert_eq!(accounts.list().len(), 2);
        assert_eq!(accounts.list()[0].username, "player1");
        accounts.remove(&first).unwrap();
        assert_eq!(Accounts::open(path.clone()).unwrap().list().len(), 1);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_change_applies_only_to_the_chosen_accounts() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        let first = accounts.save(None, draft("player1")).unwrap();
        let second = accounts.save(None, draft("player2")).unwrap();
        accounts.save(None, draft("player3")).unwrap();
        accounts
            .change(
                &HashSet::from([first.clone(), second]),
                Change {
                    server: Some(Some(" Twig ".into())),
                },
            )
            .unwrap();
        accounts
            .change(
                &HashSet::from([first]),
                Change {
                    server: Some(Some(" ".into())),
                },
            )
            .unwrap();
        let saved: Vec<_> = Accounts::open(path.clone())
            .unwrap()
            .list()
            .iter()
            .map(|account| account.server.clone())
            .collect();
        assert_eq!(saved, [None, Some("Twig".into()), None]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_account_needs_a_username_and_password() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        assert!(matches!(
            accounts.save(None, draft("  ")),
            Err(SaveError::Invalid(Invalid::NoUsername))
        ));
        let no_password = Draft {
            password: String::new(),
            ..draft("player1")
        };
        assert!(matches!(
            accounts.save(None, no_password),
            Err(SaveError::Invalid(Invalid::NoPassword))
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

    fn add_setup(accounts: &mut Accounts, setup: Setup) -> SetupId {
        let id = accounts.create_setup(setup.script, setup.members).unwrap();
        accounts.rename_setup(id, &setup.name).unwrap();
        id
    }

    #[test]
    fn renaming_or_removing_an_account_updates_its_setups_in_the_same_save() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        let main = accounts.save(None, draft("main")).unwrap();
        let alt = accounts.save(None, draft("alt1")).unwrap();
        add_setup(&mut accounts, setup(1, "Dailies", &["main", "alt1"]));
        add_setup(&mut accounts, setup(2, "Bosses", &["Alt1"]));
        accounts.save(Some(&alt), draft("alt-one")).unwrap();
        accounts.remove(&main).unwrap();
        let reopened = Accounts::open(path.clone()).unwrap();
        assert_eq!(
            reopened.setups(),
            [
                setup(1, "Dailies", &["alt-one"]),
                setup(2, "Bosses", &["alt-one"])
            ]
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn setups_are_created_renamed_edited_duplicated_and_removed() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        accounts.save(None, draft("main")).unwrap();
        let dailies = accounts.create_setup(None, Vec::new()).unwrap();
        let second = accounts.create_setup(None, Vec::new()).unwrap();
        assert_eq!(accounts.setup(dailies).unwrap().name, "New setup");
        assert_eq!(accounts.setup(second).unwrap().name, "New setup 2");
        assert!(matches!(
            accounts.rename_setup(dailies, " "),
            Err(SetupError::Invalid(setups::Invalid::NoName))
        ));
        accounts.rename_setup(dailies, " Dailies ").unwrap();
        assert_eq!(accounts.setup(dailies).unwrap().name, "Dailies");
        accounts
            .edit_setup(dailies, |setup| {
                setup.add(["main".to_owned()]);
                setup.launch.grid = true;
            })
            .unwrap();
        let copy = accounts.duplicate_setup(dailies).unwrap().unwrap();
        accounts.remove_setup(dailies).unwrap();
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
        fs::remove_file(path).unwrap();
    }

    fn saved_setups(path: &Path) -> serde_json::Value {
        let file: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        file["setups"].clone()
    }

    #[test]
    fn a_file_saved_without_setup_ids_loads_and_saves_them_on_the_next_write() {
        let path = temporary_path();
        let without_ids = serde_json::json!({
            "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
            "setups": [
                { "name": "Dailies", "members": [{ "username": "main" }] },
                { "name": "Bosses", "script": "/scripts/boss.ts", "members": [] },
            ],
        })
        .to_string();
        fs::write(&path, &without_ids).unwrap();

        let mut accounts = Accounts::open(path.clone()).unwrap();
        let ids: Vec<_> = accounts.setups().iter().map(Setup::id).collect();
        assert_ne!(ids[0], ids[1]);
        assert_eq!(fs::read_to_string(&path).unwrap(), without_ids);
        let again = Accounts::open(path.clone()).unwrap();
        assert_eq!(again.setups(), accounts.setups());

        accounts.rename_setup(ids[1], "Weekly bosses").unwrap();
        assert_eq!(
            saved_setups(&path),
            serde_json::json!([
                { "id": ids[0], "name": "Dailies", "members": [{ "username": "main" }] },
                { "id": ids[1], "name": "Weekly bosses", "script": "/scripts/boss.ts", "members": [] },
            ])
        );
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            accounts.setups()
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn saving_ids_after_another_edit_keeps_the_newer_setups() {
        let path = temporary_path();
        fs::write(
            &path,
            r#"{"accounts":[],"setups":[{"name":"Daily","members":[]}]}"#,
        )
        .unwrap();
        let mut loading = Accounts::open(path.clone()).unwrap();
        let mut manager = Accounts::open(path.clone()).unwrap();
        manager
            .rename_setup(manager.setups()[0].id(), "Farm")
            .unwrap();

        loading.save_setup_ids().unwrap();
        assert_eq!(loading.setups(), manager.setups());
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            manager.setups()
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_setup_never_gets_an_id_another_setup_has_or_had() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        let mut seen = HashSet::new();
        let daily = add_setup(&mut accounts, setup(0, "Daily", &[]));
        assert!(seen.insert(daily));
        assert!(seen.insert(accounts.duplicate_setup(daily).unwrap().unwrap()));

        accounts.remove_setup(daily).unwrap();
        let recreated = add_setup(&mut accounts, setup(0, "Daily", &[]));
        assert!(seen.insert(recreated), "a deleted setup's id came back");

        accounts.remove_setup(recreated).unwrap();
        let mut reopened = Accounts::open(path.clone()).unwrap();
        let after_reopening = add_setup(&mut reopened, setup(0, "Daily", &[]));
        assert!(
            seen.insert(after_reopening),
            "a deleted setup's id came back after the file was reopened"
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_edit_that_swaps_in_another_setup_keeps_the_id_of_the_one_edited() {
        let path = temporary_path();
        let mut accounts = Accounts::open(path.clone()).unwrap();
        let daily = add_setup(&mut accounts, setup(0, "Daily", &["main"]));
        let farm = add_setup(&mut accounts, setup(0, "Farm", &[]));
        let other = accounts.setup(daily).unwrap().clone();
        accounts.edit_setup(farm, |setup| *setup = other).unwrap();
        let ids =
            |accounts: &Accounts| -> Vec<_> { accounts.setups().iter().map(Setup::id).collect() };
        assert_eq!(ids(&accounts), [daily, farm]);
        assert_eq!(accounts.setup(farm).unwrap().members.len(), 1);
        assert_eq!(ids(&Accounts::open(path.clone()).unwrap()), [daily, farm]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_file_with_the_largest_number_as_an_id_loads_and_its_setups_stay_apart() {
        let path = temporary_path();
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
        let mut accounts = Accounts::open(path.clone()).unwrap();
        accounts.save_setup_ids().unwrap();
        assert_eq!(ids_and_counter(&path), (vec![1, 2], 1 << 53));
        assert!(accounts.create_setup(None, Vec::new()).is_err());
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            accounts.setups()
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn two_stores_writing_in_turn_never_hand_out_an_id_twice() {
        let path = temporary_path();
        let create = |accounts: &mut Accounts| accounts.create_setup(None, Vec::new()).unwrap();
        let mut first = Accounts::open(path.clone()).unwrap();
        let mut second = Accounts::open(path.clone()).unwrap();
        let mut seen = HashSet::new();
        let deleted = create(&mut first);
        assert!(seen.insert(deleted));
        first.remove_setup(deleted).unwrap();
        assert!(seen.insert(create(&mut second)), "a deleted id came back");

        let mut stale = Accounts::open(path.clone()).unwrap();
        let deleted = create(&mut first);
        assert!(seen.insert(deleted));
        first.remove_setup(deleted).unwrap();
        stale.save(None, draft("main")).unwrap();
        let mut reopened = Accounts::open(path.clone()).unwrap();
        assert!(
            seen.insert(create(&mut reopened)),
            "a store that allocated nothing wrote the counter back down"
        );
        fs::remove_file(path).unwrap();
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

    #[test]
    fn the_last_id_is_handed_out_once_and_then_creating_a_setup_fails() {
        let last = (1_u64 << 53) - 1;
        let path = temporary_path();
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
        let mut accounts = Accounts::open(path.clone()).unwrap();
        let alpha = accounts.setups()[0].id();
        accounts.remove_setup(alpha).unwrap();
        let created = accounts.create_setup(None, Vec::new()).unwrap();
        assert_eq!(ids_and_counter(&path), (vec![last], last + 1));
        let reopened = Accounts::open(path.clone()).unwrap();
        assert_eq!(reopened.setups()[0].id(), created);

        let written = fs::read(&path).unwrap();
        for accounts in [&mut accounts, &mut Accounts::open(path.clone()).unwrap()] {
            let full = accounts.create_setup(None, Vec::new()).unwrap_err();
            assert_eq!(full.to_string(), "no setup ids are left");
            assert!(accounts.duplicate_setup(created).is_err());
            assert_eq!(accounts.setups().len(), 1);
            accounts.rename_setup(created, "Kept").unwrap();
            accounts.rename_setup(created, "New setup").unwrap();
            assert_eq!(fs::read(&path).unwrap(), written);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_setup_with_no_id_in_a_file_with_no_ids_left_takes_one_no_setup_holds() {
        let last = (1_u64 << 53) - 1;
        let path = temporary_path();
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
        let mut accounts = Accounts::open(path.clone()).unwrap();
        accounts.save_setup_ids().unwrap();
        assert_eq!(ids_and_counter(&path), (vec![1, 2, 3, 4], last + 1));
        assert_eq!(
            Accounts::open(path.clone()).unwrap().setups(),
            accounts.setups()
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_store_that_cant_read_the_file_again_writes_nothing_over_it() {
        let path = temporary_path();
        let mut stale = Accounts::open(path.clone()).unwrap();
        let mut writer = Accounts::open(path.clone()).unwrap();
        let used = writer.create_setup(None, Vec::new()).unwrap();
        writer.remove_setup(used).unwrap();
        let written = fs::read(&path).unwrap();

        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = stale.change(&HashSet::new(), Change::default());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(unreadable.is_err());
        assert_eq!(fs::read(&path).unwrap(), written);

        fs::write(&path, "{ not json").unwrap();
        assert!(stale.save(None, draft("main")).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
        assert!(stale.list().is_empty());

        fs::write(&path, &written).unwrap();
        assert_ne!(stale.create_setup(None, Vec::new()).unwrap(), used);
        fs::remove_file(&path).unwrap();
        stale.save(None, draft("main")).unwrap();
        assert_eq!(Accounts::open(path.clone()).unwrap().list().len(), 1);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_read_is_reported_and_left_alone() {
        let path = temporary_path();
        fs::write(&path, "{ not json").unwrap();
        assert!(Accounts::open(path.clone()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
        fs::remove_file(path).unwrap();
    }
}
