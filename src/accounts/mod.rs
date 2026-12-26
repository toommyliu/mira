pub(crate) mod account_settings;
pub(crate) mod combat_profiles;
pub(crate) mod core_bots;
mod migration;
pub(crate) mod setups;
mod store;

pub(crate) use migration::{with_migrated_schedules, with_schedule_lock};
pub(crate) use store::AccountsStore;
#[cfg(test)]
pub(crate) use store::READS;

#[cfg(test)]
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    fmt, io,
};

use gpui::App;
use serde::{Deserialize, Serialize, de::IgnoredAny};

use self::setups::{Setup, Setups};
use crate::domain::auth::Credentials;

const VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String")]
pub(crate) struct AccountId(String);

impl From<String> for AccountId {
    fn from(username: String) -> Self {
        Self::of(&username)
    }
}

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
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Format {
    version: Option<u32>,
    #[serde(default)]
    setups: Vec<IgnoredAny>,
    next_setup_id: Option<IgnoredAny>,
}

impl Format {
    fn is_old(&self) -> bool {
        self.version.is_none() && (!self.setups.is_empty() || self.next_setup_id.is_some())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    #[serde(default, rename = "version")]
    _version: IgnoredAny,
    accounts: Vec<Account>,
    #[serde(default)]
    setups: Vec<Setup>,
}

#[derive(Serialize)]
struct File<'a> {
    version: u32,
    accounts: &'a [Account],
    setups: &'a [Setup],
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum Unparsed {
    #[error("its version is {0}, and this Mira reads version {VERSION}")]
    OtherVersion(u32),
    #[error("{0}")]
    Damaged(String),
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Accounts {
    list: Vec<Account>,
    by_id: HashMap<AccountId, usize>,
    setups: Setups,
}

impl Accounts {
    fn new(list: Vec<Account>, setups: Setups) -> Self {
        let mut accounts = Self {
            by_id: index(&list),
            list,
            setups,
        };
        accounts.sort_members();
        accounts
    }

    fn sort_members(&mut self) {
        self.setups
            .sort_members(|id| self.by_id.get(id).copied().unwrap_or(usize::MAX));
    }

    fn parse(bytes: &[u8]) -> Result<Self, Unparsed> {
        let invalid = |error: serde_json::Error| Unparsed::Damaged(error.to_string());
        let format: Format = serde_json::from_slice(bytes).map_err(invalid)?;
        if let Some(version) = format.version.filter(|version| *version != VERSION) {
            return Err(Unparsed::OtherVersion(version));
        }
        if format.is_old() {
            return Err(Unparsed::Damaged(
                "it still has setups from an older Mira".into(),
            ));
        }
        let saved: Saved = serde_json::from_slice(bytes).map_err(invalid)?;
        let setups = Setups::parse(saved.setups).map_err(Unparsed::Damaged)?;
        Ok(Self::new(saved.accounts, setups))
    }

    fn encode(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec_pretty(&File {
            version: VERSION,
            accounts: &self.list,
            setups: self.setups.list(),
        })
    }

    #[cfg(test)]
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        store::read(path.as_ref())
    }

    pub(crate) fn list(&self) -> &[Account] {
        &self.list
    }

    #[cfg(test)]
    pub(crate) fn setups(&self) -> &Setups {
        &self.setups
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
        match editing.and_then(|editing| self.by_id.get(editing).copied()) {
            Some(index) => self.list[index] = account,
            None => self.list.push(account),
        }
        self.by_id = index(&self.list);
        if let Some(old) = editing.filter(|old| **old != id) {
            self.setups.rename_member(old, &id);
        }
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
        self.setups.remove_member(id);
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

impl AccountsStore {
    pub(crate) fn accounts(&self) -> &[Account] {
        self.loaded().map(Accounts::list).unwrap_or_default()
    }

    pub(crate) fn account(&self, id: &AccountId) -> Option<&Account> {
        self.loaded()?.get(id)
    }

    pub(crate) fn named(&self, ids: &[AccountId]) -> Vec<Account> {
        self.loaded()
            .map(|accounts| accounts.named(ids))
            .unwrap_or_default()
    }

    pub(crate) fn save_account(
        editing: Option<&AccountId>,
        draft: Draft,
        cx: &mut App,
    ) -> Result<AccountId, SaveError> {
        let id = Self::edit(cx, |accounts| {
            Ok::<_, SaveError>(accounts.save(editing, draft)?)
        })?;
        if let Some(old) = editing.filter(|old| **old != id) {
            let (old, new) = (old.clone(), id.clone());
            Self::after_save(cx, move |cx| account_settings::rename(&old, &new, cx));
        }
        Ok(id)
    }

    pub(crate) fn remove_account(id: &AccountId, cx: &mut App) -> Result<(), SaveError> {
        Self::edit(cx, |accounts| {
            accounts.remove(id);
            io::Result::Ok(())
        })?;
        let id = id.clone();
        Self::after_save(cx, move |cx| {
            if Self::read(cx).account(&id).is_none() {
                account_settings::forget(&id, cx);
            }
        });
        Ok(())
    }

    pub(crate) fn change_accounts(
        ids: &HashSet<AccountId>,
        change: Change,
        cx: &mut App,
    ) -> io::Result<()> {
        Self::edit(cx, |accounts| {
            accounts.change(ids, change);
            Ok(())
        })
    }
}

#[cfg(test)]
pub(crate) fn install_from(folder: &Path, cx: &mut App) {
    AccountsStore::open(folder.join("accounts.json")).install(cx);
}

#[cfg(test)]
pub(crate) fn write_setups(folder: &Path, setups: Vec<Setup>) {
    let path = folder.join("accounts.json");
    let mut accounts = Accounts::open(&path).unwrap();
    accounts.setups = Setups::parse(setups).unwrap();
    store::persist(&path, &accounts).unwrap();
}

#[cfg(test)]
mod tests;
