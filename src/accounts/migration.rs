use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::{
    Account, AccountId, Accounts, Format,
    setups::{Launch, Setup, SetupId, Setups, Step, unused_name},
    store::{WriteError, write},
};
use crate::data_file::{self, FileRevision};

const LAST_ID: u64 = (1 << 53) - 1;
const NO_SCRIPT: &str = "No script";
const ID_NAMESPACE: &[u8] = b"mira split setup";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OldAccounts {
    accounts: Vec<Account>,
    #[serde(default)]
    setups: Vec<OldSetup>,
    #[serde(default)]
    next_setup_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldSetup {
    #[serde(default)]
    id: Option<u64>,
    name: String,
    #[serde(default)]
    script: Option<PathBuf>,
    #[serde(default)]
    preset: Option<Uuid>,
    members: Vec<OldMember>,
    #[serde(default)]
    launch: Launch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldMember {
    username: String,
    #[serde(default)]
    assignment: Option<Step>,
}

static MIGRATING: Mutex<()> = Mutex::new(());

pub(crate) fn with_schedule_lock<T>(f: impl FnOnce() -> T) -> T {
    let _migrating = MIGRATING.lock().unwrap_or_else(PoisonError::into_inner);
    f()
}

pub(crate) fn with_migrated_schedules<T>(
    schedules: &Path,
    read: impl FnOnce() -> T,
) -> Result<T, String> {
    with_schedule_lock(|| {
        if let Some(folder) = schedules.parent() {
            migrate(&folder.join("accounts.json"), schedules)?;
        }
        Ok(read())
    })
}

pub(crate) fn migrate_if_needed(folder: &Path) -> Result<bool, String> {
    let accounts = folder.join("accounts.json");
    if !is_old(&accounts)? {
        return Ok(false);
    }
    with_schedule_lock(|| migrate(&accounts, &folder.join("schedules.json")))
}

fn is_old(accounts: &Path) -> Result<bool, String> {
    let format = data_file::read_json::<Format>(accounts).map_err(|e| unread(accounts, &e))?;
    Ok(format.is_some_and(|format| format.is_old()))
}

fn unread(path: &Path, error: &io::Error) -> String {
    if data_file::is_damaged(error) {
        format!("{} isn't valid: {error}", path.display())
    } else {
        format!("couldn't read {}: {error}", path.display())
    }
}

fn migrate(accounts: &Path, schedules: &Path) -> Result<bool, String> {
    let before = FileRevision::of(accounts).map_err(|e| unread(accounts, &e))?;
    if before.is_none() || !is_old(accounts)? {
        return Ok(false);
    }
    let Some(old) =
        data_file::read_json::<OldAccounts>(accounts).map_err(|e| unread(accounts, &e))?
    else {
        return Ok(false);
    };
    let (setups, ids) = converted(old.setups, old.next_setup_id);
    let unmoved = |error: io::Error| {
        format!(
            "couldn't update the setups in {}: {error}",
            accounts.display()
        )
    };
    // The old keys stay until accounts.json is saved, so an interrupted migration can start over.
    let copied = match rekey(schedules, &ids, Keep::OldKeys) {
        Ok(copied) => copied,
        Err(error) if data_file::is_damaged(&error) => {
            tracing::warn!(%error, "left the unreadable schedules as they are");
            None
        }
        Err(error) => return Err(unmoved(error)),
    };
    let migrated = Accounts::new(old.accounts, Setups::parse(setups)?);
    write(accounts, before, &migrated).map_err(|error| match error {
        WriteError::ChangedOutside => format!(
            "couldn't update the setups in {}: {error}",
            accounts.display()
        ),
        WriteError::Io(error) => unmoved(error),
    })?;
    if let Some(expected) = copied
        && let Err(error) = rekey(schedules, &ids, Keep::NewKeys(expected))
    {
        tracing::warn!(%error, "couldn't clear the setups' old schedules");
    }
    Ok(copied.is_some())
}

type NewIds = HashMap<String, Vec<SetupId>>;

fn converted(old: Vec<OldSetup>, counter: Option<u64>) -> (Vec<Setup>, NewIds) {
    let old_ids = numbered(&old, counter);
    let mut names: Vec<String> = old.iter().map(|setup| setup.name.clone()).collect();
    let mut list = Vec::with_capacity(old.len());
    let mut ids = NewIds::new();
    for (old, id) in old.into_iter().zip(old_ids) {
        let split = split(old, id, &mut names);
        ids.insert(id.to_string(), split.iter().map(Setup::id).collect());
        list.extend(split);
    }
    (list, ids)
}

fn numbered(old: &[OldSetup], counter: Option<u64>) -> Vec<u64> {
    let mut held = HashSet::new();
    let saved: Vec<Option<u64>> = old
        .iter()
        .map(|setup| {
            let id = setup.id.filter(|id| (1..=LAST_ID).contains(id))?;
            held.insert(id).then_some(id)
        })
        .collect();
    let mut next = saved
        .iter()
        .flatten()
        .map(|id| id + 1)
        .chain(counter)
        .max()
        .unwrap_or(1)
        .clamp(1, LAST_ID + 1);
    saved
        .into_iter()
        .map(|id| {
            id.unwrap_or_else(|| {
                let id = if next <= LAST_ID {
                    next += 1;
                    next - 1
                } else {
                    (1..).find(|spare| !held.contains(spare)).unwrap_or(LAST_ID)
                };
                held.insert(id);
                id
            })
        })
        .collect()
}

struct Group {
    step: Option<Step>,
    members: Vec<AccountId>,
}

fn split_id(old: u64, index: usize) -> SetupId {
    let digest = Sha256::new()
        .chain_update(ID_NAMESPACE)
        .chain_update(old.to_be_bytes())
        .chain_update((index as u64).to_be_bytes())
        .finalize();
    SetupId::from_random(*digest.first_chunk().expect("SHA-256 is 32 bytes"))
}

fn split(old: OldSetup, id: u64, names: &mut Vec<String>) -> Vec<Setup> {
    let default = old.script.map(|script| Step {
        script,
        preset: old.preset,
    });
    let mut groups: Vec<Group> = Vec::new();
    let mut seen = HashSet::new();
    for member in old.members {
        let account = AccountId::of(&member.username);
        if !seen.insert(account.clone()) {
            continue;
        }
        let step = member.assignment.or_else(|| default.clone());
        match groups.iter_mut().find(|group| group.step == step) {
            Some(group) => group.members.push(account),
            None => groups.push(Group {
                step,
                members: vec![account],
            }),
        }
    }
    let main = groups
        .iter()
        .position(|group| default.is_some() && group.step == default)
        .or_else(|| {
            let largest = groups.iter().map(|group| group.members.len()).max()?;
            groups
                .iter()
                .position(|group| group.members.len() == largest)
        });
    let main = main.map_or_else(
        || Group {
            step: default,
            members: Vec::new(),
        },
        |main| groups.remove(main),
    );
    let setup = |index: usize, name: String, group: Group| {
        let mut setup = Setup::new(name, group.members, group.step.into_iter().collect())
            .with_id(split_id(id, index));
        setup.launch = old.launch;
        setup
    };
    let mut split = vec![setup(0, old.name.clone(), main)];
    for group in groups {
        let script = group
            .step
            .as_ref()
            .and_then(|step| step.script.file_name())
            .map_or(NO_SCRIPT.into(), |name| name.to_string_lossy());
        let name = unused_name(
            &format!("{} - {script}", old.name),
            names.iter().map(String::as_str),
        );
        names.push(name.clone());
        split.push(setup(split.len(), name, group));
    }
    split
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    OldKeys,
    NewKeys(Option<FileRevision>),
}

#[derive(Serialize, Deserialize)]
struct ScheduleFile {
    #[serde(default)]
    setups: Value,
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl ScheduleFile {
    fn read(path: &Path) -> io::Result<Option<Self>> {
        let file = data_file::read_json::<Self>(path)?;
        if file
            .as_ref()
            .is_some_and(|file| file.other.contains_key("version"))
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported schedules.json version",
            ));
        }
        Ok(file)
    }
}

pub(crate) fn read_schedules(path: &Path) -> io::Result<Option<Map<String, Value>>> {
    match ScheduleFile::read(path)?.map(|file| file.setups) {
        None => Ok(None),
        Some(Value::Object(setups)) => Ok(Some(setups)),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or missing setups",
        )),
    }
}

fn rekey(path: &Path, ids: &NewIds, keep: Keep) -> io::Result<Option<Option<FileRevision>>> {
    if let Keep::NewKeys(expected) = keep
        && FileRevision::contents_changed(path, expected)?
    {
        return Ok(None);
    }
    let Some(mut file) = ScheduleFile::read(path)? else {
        return Ok(None);
    };
    let Some(schedules) = file.setups.as_object_mut() else {
        return Ok(None);
    };
    let mut changed = false;
    for (old, new) in ids {
        match keep {
            Keep::OldKeys => {
                let Some(schedule) = schedules.get(old).cloned() else {
                    continue;
                };
                changed = true;
                for id in new {
                    if let Value::String(key) = serde_json::to_value(id)? {
                        schedules.insert(key, schedule.clone());
                    }
                }
            }
            Keep::NewKeys(_) => {
                let Some(schedule) = schedules.get(old) else {
                    continue;
                };
                let mut copied = true;
                for id in new {
                    let Value::String(key) = serde_json::to_value(id)? else {
                        copied = false;
                        break;
                    };
                    if schedules.get(&key) != Some(schedule) {
                        copied = false;
                        break;
                    }
                }
                if copied {
                    schedules.remove(old);
                    changed = true;
                }
            }
        }
    }
    if changed {
        data_file::write_json(path, &file)?;
        return Ok(Some(FileRevision::of(path).ok().flatten()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
