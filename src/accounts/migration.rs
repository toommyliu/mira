use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::{
    Account, AccountId, Accounts, SetupsStore,
    setups::{Launch, Setup, SetupId, Setups, Step, unused_name},
    store::persist,
};
use crate::data_file;

const LAST_ID: u64 = (1 << 53) - 1;
const NO_SCRIPT: &str = "No script";
const ID_NAMESPACE: &[u8] = b"mira split setup";

#[derive(Deserialize)]
struct Probe {
    setups: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OldAccounts {
    accounts: Vec<Account>,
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

static REKEYED: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());

fn in_real_folder(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => data_file::canonical(folder).join(name),
        _ => path.to_owned(),
    }
}

impl SetupsStore {
    pub(crate) fn schedules_rekeyed(path: &Path) -> u64 {
        let path = in_real_folder(path);
        let rekeyed = REKEYED.lock().unwrap_or_else(PoisonError::into_inner);
        rekeyed.get(&path).copied().unwrap_or_default()
    }

    pub(crate) fn write_schedules<E>(
        path: &Path,
        expected_rekeyed: u64,
        write: impl FnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        let folder = in_real_folder(path);
        let rekeyed = REKEYED.lock().unwrap_or_else(PoisonError::into_inner);
        if rekeyed.get(&folder).copied().unwrap_or_default() != expected_rekeyed {
            return Ok(false);
        }
        write()?;
        Ok(true)
    }
}

pub(super) fn split_setups(folder: &Path) -> Result<(), String> {
    let accounts = folder.join("accounts.json");
    let setups = folder.join("setups.json");
    let split = || {
        setups
            .try_exists()
            .map_err(|error| format!("couldn't read {}: {error}", setups.display()))
    };
    let in_use = || REKEYED.try_lock().is_err();
    if split()? && !in_use() {
        return Ok(());
    }
    let mut rekeyed = REKEYED.lock().unwrap_or_else(PoisonError::into_inner);
    if split()? {
        return Ok(());
    }
    let invalid = |error: io::Error| {
        if data_file::is_damaged(&error) {
            format!("{} isn't valid: {error}", accounts.display())
        } else {
            format!("couldn't read {}: {error}", accounts.display())
        }
    };
    let old = data_file::read_json::<Probe>(&accounts).map_err(invalid)?;
    if old.is_none_or(|old| old.setups.is_none()) {
        return Ok(());
    }
    let Some(old) = data_file::read_json::<OldAccounts>(&accounts).map_err(invalid)? else {
        return Ok(());
    };
    let (migrated, ids) = converted(old.setups, old.next_setup_id);
    let schedules = folder.join("schedules.json");
    let moved = |error: io::Error| {
        format!(
            "couldn't move the setups from {} to {}: {error}",
            accounts.display(),
            setups.display()
        )
    };
    // The old keys stay until setups.json exists, so an interrupted move can start over.
    let copied = match rekey(&schedules, &ids, Keep::OldKeys) {
        Ok(copied) => copied,
        Err(error) if data_file::is_damaged(&error) => {
            tracing::warn!(%error, "left the unreadable schedules as they are");
            false
        }
        Err(error) => return Err(moved(error)),
    };
    if copied {
        *rekeyed.entry(in_real_folder(&schedules)).or_default() += 1;
    }
    persist(&setups, &migrated).map_err(moved)?;
    if let Err(error) = persist(&accounts, &Accounts::from_list(old.accounts)) {
        tracing::warn!(%error, "couldn't clear the moved setups out of accounts.json");
    }
    if copied && let Err(error) = rekey(&schedules, &ids, Keep::NewKeys) {
        tracing::warn!(%error, "couldn't clear the moved setups' old schedules");
    }
    Ok(())
}

type NewIds = HashMap<String, Vec<SetupId>>;

fn converted(old: Vec<OldSetup>, counter: Option<u64>) -> (Setups, NewIds) {
    let old_ids = numbered(&old, counter);
    let mut names: Vec<String> = old.iter().map(|setup| setup.name.clone()).collect();
    let mut list = Vec::with_capacity(old.len());
    let mut ids = NewIds::new();
    for (old, id) in old.into_iter().zip(old_ids) {
        let split = split(old, id, &mut names);
        ids.insert(id.to_string(), split.iter().map(Setup::id).collect());
        list.extend(split);
    }
    (Setups::from_list(list), ids)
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

#[derive(PartialEq, Eq)]
enum Keep {
    OldKeys,
    NewKeys,
}

fn rekey(path: &Path, ids: &NewIds, keep: Keep) -> io::Result<bool> {
    let Some(mut file) = data_file::read_json::<Map<String, Value>>(path)? else {
        return Ok(false);
    };
    let Some(schedules) = file.get_mut("setups").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let mut changed = false;
    for (old, new) in ids {
        let schedule = match keep {
            Keep::OldKeys => schedules.get(old).cloned(),
            Keep::NewKeys => schedules.remove(old),
        };
        let Some(schedule) = schedule else {
            continue;
        };
        changed = true;
        if keep == Keep::OldKeys {
            for id in new {
                if let Value::String(key) = serde_json::to_value(id)? {
                    schedules.insert(key, schedule.clone());
                }
            }
        }
    }
    if changed {
        data_file::write_json(path, &file)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests;
