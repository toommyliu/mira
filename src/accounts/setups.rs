#[cfg(test)]
use std::path::Path;
use std::{collections::HashSet, io, path::PathBuf};

use gpui::App;
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use super::{
    AccountId,
    store::{Document, Store, Write},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct SetupId(Uuid);

impl SetupId {
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub(super) fn from_random(bytes: [u8; 16]) -> Self {
        Self(uuid::Builder::from_random_bytes(bytes).into_uuid())
    }

    #[cfg(test)]
    pub(crate) const fn numbered(number: u128) -> Self {
        Self(Uuid::from_u128(0x4000_8000_0000_0000_0000 | number))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Setup {
    id: SetupId,
    pub(crate) name: String,
    #[serde(deserialize_with = "distinct")]
    pub(crate) members: Vec<AccountId>,
    pub(crate) queue: Vec<Step>,
    #[serde(default, skip_serializing_if = "Launch::is_default")]
    pub(crate) launch: Launch,
}

fn distinct<'de, D: Deserializer<'de>>(members: D) -> Result<Vec<AccountId>, D::Error> {
    let mut members = Vec::deserialize(members)?;
    let mut seen = HashSet::new();
    members.retain(|member: &AccountId| seen.insert(member.clone()));
    Ok(members)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Step {
    pub(crate) script: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) preset: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Launch {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) new_window: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) grid: bool,
}

impl Launch {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Step {
    pub(crate) fn of(script: impl Into<PathBuf>) -> Self {
        Self {
            script: script.into(),
            preset: None,
        }
    }
}

impl Setup {
    pub(crate) fn new(name: String, members: Vec<AccountId>, queue: Vec<Step>) -> Self {
        let mut setup = Self {
            id: SetupId::new(),
            name,
            members: Vec::new(),
            queue,
            launch: Launch::default(),
        };
        setup.add(members);
        setup
    }

    pub(crate) fn with_id(self, id: SetupId) -> Self {
        Self { id, ..self }
    }

    pub(crate) fn id(&self) -> SetupId {
        self.id
    }

    pub(crate) fn uses(&self, preset: Uuid) -> bool {
        self.queue.iter().any(|step| step.preset == Some(preset))
    }

    pub(crate) fn has(&self, account: &AccountId) -> bool {
        self.members.contains(account)
    }

    pub(crate) fn add(&mut self, accounts: impl IntoIterator<Item = AccountId>) {
        for account in accounts {
            if !self.has(&account) {
                self.members.push(account);
            }
        }
    }

    pub(crate) fn remove(&mut self, account: &AccountId) {
        self.members.retain(|member| member != account);
    }

    fn rename_member(&mut self, old: &AccountId, new: &AccountId) {
        if self.has(new) {
            self.remove(old);
        } else if let Some(member) = self.members.iter_mut().find(|member| *member == old) {
            *member = new.clone();
        }
    }
}

const NEW: &str = "New setup";
const VERSION: u32 = 1;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Invalid {
    #[error("Enter a name.")]
    NoName,
    #[error("Another setup is already called {0}.")]
    Taken(String),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SetupError {
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("couldn't save the setups: {0}")]
    Io(#[from] io::Error),
}

pub(super) fn unused_name<'a>(name: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    (1..)
        .map(|number| match number {
            1 => name.to_owned(),
            number => format!("{name} {number}"),
        })
        .find(|candidate| {
            !taken
                .clone()
                .any(|other| other.eq_ignore_ascii_case(candidate))
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Setups(Vec<Setup>);

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum MemberOp {
    Rename { from: AccountId, to: AccountId },
    Remove { account: AccountId },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    setups: Vec<Setup>,
}

#[derive(Serialize)]
struct File<'a> {
    version: u32,
    setups: &'a [Setup],
}

impl Document for Setups {
    const NAME: &'static str = "setups";

    type Change = MemberOp;

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let saved: Saved = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if saved.version != VERSION {
            return Err(format!(
                "its version is {}, and this Mira reads version {VERSION}",
                saved.version
            ));
        }
        let mut ids = HashSet::new();
        match saved.setups.iter().find(|setup| !ids.insert(setup.id)) {
            Some(setup) => Err(format!("{} has the same id as another setup", setup.name)),
            None => Ok(Self(saved.setups)),
        }
    }

    fn encode(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec_pretty(&File {
            version: VERSION,
            setups: &self.0,
        })
    }

    fn apply(&mut self, change: &MemberOp) -> bool {
        match change {
            MemberOp::Rename { from, to } => {
                self.change_member(from, |setup| setup.rename_member(from, to))
            }
            MemberOp::Remove { account } => {
                self.change_member(account, |setup| setup.remove(account))
            }
        }
    }
}

impl Setups {
    pub(crate) fn from_list(list: Vec<Setup>) -> Self {
        Self(list)
    }

    #[cfg(test)]
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        super::store::read(path.as_ref())
    }

    #[cfg(test)]
    pub(crate) fn save(&self, path: &Path) {
        super::store::persist(path, self).unwrap();
    }

    pub(crate) fn list(&self) -> &[Setup] {
        &self.0
    }

    pub(crate) fn get(&self, id: SetupId) -> Option<&Setup> {
        self.0.iter().find(|setup| setup.id == id)
    }

    fn names(&self) -> impl Iterator<Item = &str> + Clone {
        self.0.iter().map(|setup| setup.name.as_str())
    }

    fn create(&mut self, members: Vec<AccountId>, queue: Vec<Step>) -> SetupId {
        let setup = Setup::new(unused_name(NEW, self.names()), members, queue);
        let id = setup.id;
        self.0.push(setup);
        id
    }

    fn duplicate(&mut self, id: SetupId) -> Option<SetupId> {
        let original = self.get(id)?.clone();
        let copy = SetupId::new();
        self.0.push(Setup {
            id: copy,
            name: unused_name(&format!("{} copy", original.name), self.names()),
            ..original
        });
        Some(copy)
    }

    fn rename(&mut self, id: SetupId, name: &str) -> Result<(), Invalid> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Invalid::NoName);
        }
        let taken = self
            .0
            .iter()
            .any(|other| other.id != id && other.name.eq_ignore_ascii_case(name));
        if taken {
            return Err(Invalid::Taken(name.to_owned()));
        }
        self.edit(id, |setup| name.clone_into(&mut setup.name));
        Ok(())
    }

    fn edit(&mut self, id: SetupId, edit: impl FnOnce(&mut Setup)) {
        if let Some(setup) = self.0.iter_mut().find(|setup| setup.id == id) {
            edit(setup);
            setup.id = id;
        }
    }

    fn remove(&mut self, id: SetupId) {
        self.0.retain(|setup| setup.id != id);
    }

    fn change_member(&mut self, account: &AccountId, change: impl Fn(&mut Setup)) -> bool {
        let mut changed = false;
        for setup in self.0.iter_mut().filter(|setup| setup.has(account)) {
            change(setup);
            changed = true;
        }
        changed
    }
}

pub(crate) type SetupsStore = Store<Setups>;

impl SetupsStore {
    pub(crate) fn setups(&self) -> &[Setup] {
        self.loaded().map(Setups::list).unwrap_or_default()
    }

    pub(crate) fn setup(&self, id: SetupId) -> Option<&Setup> {
        self.loaded()?.get(id)
    }

    pub(crate) fn create_setup(
        members: Vec<AccountId>,
        queue: Vec<Step>,
        cx: &mut App,
    ) -> io::Result<SetupId> {
        Self::edit(cx, |setups| Ok(setups.create(members, queue)))
    }

    pub(crate) fn save_setup(
        id: Option<SetupId>,
        name: &str,
        edit: impl FnOnce(&mut Setup),
        cx: &mut App,
    ) -> Result<(SetupId, Write), SetupError> {
        let id = Self::edit(cx, |setups| -> Result<_, SetupError> {
            let id = id.unwrap_or_else(|| setups.create(Vec::new(), Vec::new()));
            setups.rename(id, name)?;
            setups.edit(id, edit);
            Ok(id)
        })?;
        Ok((id, Self::latest_write(cx)))
    }

    pub(crate) fn rename_setup(id: SetupId, name: &str, cx: &mut App) -> Result<(), SetupError> {
        Self::edit(cx, |setups| Ok(setups.rename(id, name)?))
    }

    pub(crate) fn edit_setup(
        id: SetupId,
        edit: impl FnOnce(&mut Setup),
        cx: &mut App,
    ) -> io::Result<()> {
        Self::edit(cx, |setups| {
            setups.edit(id, edit);
            Ok(())
        })
    }

    pub(crate) fn duplicate_setup(id: SetupId, cx: &mut App) -> io::Result<Option<SetupId>> {
        Self::edit(cx, |setups| Ok(setups.duplicate(id)))
    }

    pub(crate) fn remove_setup(id: SetupId, cx: &mut App) -> io::Result<()> {
        Self::edit(cx, |setups| {
            setups.remove(id);
            Ok(())
        })
    }

    pub(super) fn rename_member(from: AccountId, to: AccountId, cx: &mut App) {
        Self::edit_or_replay(MemberOp::Rename { from, to }, cx);
    }

    pub(super) fn forget_member(account: AccountId, cx: &mut App) {
        Self::edit_or_replay(MemberOp::Remove { account }, cx);
    }
}

#[cfg(test)]
mod tests;
