pub(crate) mod account_settings;
pub(crate) mod combat_profiles;
pub(crate) mod core_bots;
mod migration;
pub(crate) mod setups;
mod store;

pub(crate) use setups::SetupsStore;
#[cfg(test)]
pub(crate) use store::READS;

#[cfg(test)]
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    fmt, io,
};

use gpui::{App, AsyncApp};
use serde::{Deserialize, Serialize, de::IgnoredAny};

use self::store::{Document, Store};
use crate::domain::auth::Credentials;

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
    #[error("couldn't save the accounts: {0}")]
    Io(#[from] io::Error),
    #[error(
        "Mira can't open or save your setups, so it can't update the ones this account is in. Fix setups.json, then try again."
    )]
    SetupsUnreadable,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    accounts: Vec<Account>,
    #[serde(default, rename = "setups")]
    _setups: IgnoredAny,
    #[serde(default, rename = "nextSetupId")]
    _next_setup_id: IgnoredAny,
}

#[derive(Serialize)]
struct File<'a> {
    accounts: &'a [Account],
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum NoChange {}

#[derive(Clone, Default)]
pub(crate) struct Accounts {
    list: Vec<Account>,
    by_id: HashMap<AccountId, usize>,
}

impl Document for Accounts {
    const NAME: &'static str = "accounts";

    type Change = NoChange;

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice::<Saved>(bytes)
            .map(|saved| Self::from_list(saved.accounts))
            .map_err(|error| error.to_string())
    }

    fn encode(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec_pretty(&File {
            accounts: &self.list,
        })
    }

    fn apply(&mut self, change: &NoChange) -> bool {
        match *change {}
    }
}

impl Accounts {
    fn from_list(list: Vec<Account>) -> Self {
        Self {
            by_id: index(&list),
            list,
        }
    }

    #[cfg(test)]
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        store::read(path.as_ref())
    }

    pub(crate) fn list(&self) -> &[Account] {
        &self.list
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

pub(crate) type AccountsStore = Store<Accounts>;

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
        let setups = SetupsStore::read(cx);
        let refused = setups.blocked() || editing.is_some() && setups.open_error().is_some();
        let id = Self::edit(cx, |accounts| {
            let id = accounts.save(editing, draft)?;
            if refused && editing != Some(&id) {
                return Err(SaveError::SetupsUnreadable);
            }
            Ok(id)
        })?;
        if let Some(old) = editing.filter(|old| **old != id) {
            let (old, new) = (old.clone(), id.clone());
            Self::after_save(cx, move |cx| {
                account_settings::rename(&old, &new, cx);
                SetupsStore::rename_member(old, new, cx);
            });
        }
        Ok(id)
    }

    pub(crate) fn remove_account(id: &AccountId, cx: &mut App) -> Result<(), SaveError> {
        let setups = SetupsStore::read(cx);
        if setups.blocked() || setups.open_error().is_some() {
            return Err(SaveError::SetupsUnreadable);
        }
        Self::edit(cx, |accounts| {
            accounts.remove(id);
            io::Result::Ok(())
        })?;
        let id = id.clone();
        Self::after_save(cx, move |cx| {
            if Self::read(cx).account(&id).is_none() {
                account_settings::forget(&id, cx);
                SetupsStore::forget_member(id, cx);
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

pub(crate) fn install(accounts: AccountsStore, setups: SetupsStore, cx: &mut App) {
    cx.set_global(accounts);
    cx.set_global(setups);
    cx.on_app_quit(|cx| {
        AccountsStore::drain(cx);
        SetupsStore::drain(cx);
        async {}
    })
    .detach();
}

#[cfg(test)]
pub(crate) fn install_from(folder: &Path, cx: &mut App) {
    let accounts = AccountsStore::open(folder.join("accounts.json"));
    let setups = SetupsStore::open(folder.join("setups.json"));
    install(accounts, setups, cx);
}

pub(crate) fn reload(cx: &mut App) {
    AccountsStore::reload(cx);
    SetupsStore::reload(cx);
}

pub(crate) async fn sync(cx: &mut AsyncApp) -> io::Result<()> {
    let accounts = AccountsStore::sync(cx).await;
    accounts.and(SetupsStore::sync(cx).await)
}

#[cfg(test)]
mod tests;
