pub(crate) mod account_settings;
pub(crate) mod combat_profiles;
pub(crate) mod core_bots;
pub(crate) mod setups;
mod store;

#[cfg(test)]
pub(crate) use store::READS;
pub(crate) use store::{AccountsStore, load};

#[cfg(test)]
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    fmt, io,
};

use gpui::{App, SharedString};
use serde::{Deserialize, Serialize};

use self::setups::{Setup, Setups};
use crate::domain::auth::Credentials;

const VERSION: u32 = 3;

fn supported(version: u32) -> bool {
    matches!(version, 2 | VERSION)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String")]
pub(crate) struct AccountId(SharedString);

impl From<String> for AccountId {
    fn from(username: String) -> Self {
        Self::of(&username)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Account {
    #[serde(rename = "name", skip_serializing_if = "Option::is_none")]
    pub(crate) custom_name: Option<String>,
    pub(crate) username: String,
    pub(crate) password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) server: Option<String>,
}

impl AccountId {
    pub(crate) fn of(username: &str) -> Self {
        if username
            .bytes()
            .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
        {
            return Self(username.into());
        }
        Self(username.to_lowercase().into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Account {
    pub(crate) fn display_name(&self) -> &str {
        self.custom_name.as_deref().unwrap_or(&self.username)
    }

    fn normalize_name(&mut self) {
        if let Some(name) = &self.custom_name
            && (name.trim().is_empty() || name == &self.username)
        {
            self.custom_name = None;
        }
    }

    pub(crate) fn id(&self) -> AccountId {
        AccountId::of(&self.username)
    }

    pub(crate) fn has_credentials(&self) -> bool {
        !self.username.trim().is_empty() && !self.password.is_empty()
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
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) server: Option<String>,
    pub(crate) client_mode: Option<account_settings::ClientMode>,
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("custom_name", &self.custom_name)
            .field("username", &self.username)
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl Draft {
    pub(crate) fn of(account: &Account) -> Self {
        Self {
            username: account.username.clone(),
            password: account.password.clone(),
            server: account.server.clone(),
            client_mode: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Invalid {
    #[error("This account no longer exists.")]
    Missing,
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
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    accounts: Vec<Account>,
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
    #[error("unsupported accounts format: {0}")]
    Unsupported(String),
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
        let mut saved: Saved = serde_json::from_slice(bytes).map_err(|error| {
            #[derive(Deserialize)]
            struct Header {
                version: Option<u32>,
            }
            if error.is_data()
                && serde_json::from_slice::<Header>(bytes)
                    .is_ok_and(|header| !header.version.is_some_and(supported))
            {
                Unparsed::Unsupported(error.to_string())
            } else {
                Unparsed::Damaged(error.to_string())
            }
        })?;
        if !supported(saved.version) {
            return Err(Unparsed::Unsupported(format!("version {}", saved.version)));
        }
        for account in &mut saved.accounts {
            account.normalize_name();
        }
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
        let previous = editing
            .map(|old| self.by_id.get(old).copied().ok_or(Invalid::Missing))
            .transpose()?;
        let mut account = Account {
            custom_name: previous.and_then(|index| self.list[index].custom_name.take()),
            username,
            password: draft.password,
            server: server_name(draft.server),
        };
        account.normalize_name();
        match previous {
            Some(index) => self.list[index] = account,
            None => self.list.push(account),
        }
        self.by_id = index(&self.list);
        if let Some(old) = editing.filter(|old| **old != id) {
            self.setups.rename_member(old, &id);
        }
        Ok(id)
    }

    fn set_display_name(&mut self, id: &AccountId, name: &str) -> Result<(), Invalid> {
        let index = self.by_id.get(id).ok_or(Invalid::Missing)?;
        let account = &mut self.list[*index];
        account.custom_name = Some(name.trim().to_owned());
        account.normalize_name();
        Ok(())
    }

    fn set_server(&mut self, ids: &HashSet<AccountId>, server: Option<String>) {
        let server = server_name(server);
        for account in &mut self.list {
            if ids.contains(&account.id()) {
                account.server = server.clone();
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
        ids.iter()
            .filter_map(|id| self.account(id).cloned())
            .collect()
    }

    pub(crate) fn save_account(
        editing: Option<&AccountId>,
        draft: Draft,
        cx: &mut App,
    ) -> Result<AccountId, SaveError> {
        let mode = draft.client_mode;
        let id = Self::edit(cx, |accounts| {
            Ok::<_, SaveError>(accounts.save(editing, draft)?)
        })?;
        if let Some(old) = editing.filter(|old| **old != id) {
            let (old, new) = (old.clone(), id.clone());
            Self::after_save(cx, move |cx| account_settings::rename(&old, &new, cx));
        }
        if let Some(mode) = mode {
            let saved = id.clone();
            Self::after_save(cx, move |cx| {
                account_settings::change(&saved, cx, move |settings| settings.client_mode = mode);
            });
        }
        Ok(id)
    }

    pub(crate) fn set_display_name(
        id: &AccountId,
        name: &str,
        cx: &mut App,
    ) -> Result<(), SaveError> {
        Self::edit(cx, |accounts| Ok(accounts.set_display_name(id, name)?))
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

    pub(crate) fn set_server(
        ids: &HashSet<AccountId>,
        server: Option<String>,
        cx: &mut App,
    ) -> io::Result<()> {
        Self::edit(cx, |accounts| {
            accounts.set_server(ids, server);
            Ok(())
        })
    }
}

#[cfg(test)]
pub(crate) fn install_from(folder: &Path, cx: &mut App) {
    AccountsStore::open(folder.join("accounts.json")).install(cx);
}

#[cfg(test)]
pub(crate) fn write_accounts(folder: &Path, usernames: &[&str]) {
    let accounts: Vec<_> = usernames
        .iter()
        .map(|name| serde_json::json!({ "username": name, "password": "hunter2" }))
        .collect();
    let saved = serde_json::json!({ "version": VERSION, "accounts": accounts, "setups": [] });
    std::fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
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
