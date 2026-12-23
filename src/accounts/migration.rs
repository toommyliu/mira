use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{
    Account, AccountId, Accounts,
    setups::{Launch, Setup, SetupId, Setups, Step, unused_name},
    store::persist,
};
use crate::data_file;

const LAST_ID: u64 = (1 << 53) - 1;
const NO_SCRIPT: &str = "No script";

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

pub(super) fn split_setups(folder: &Path) -> Result<(), String> {
    let accounts = folder.join("accounts.json");
    let setups = folder.join("setups.json");
    let read = |error: io::Error| format!("couldn't read {}: {error}", accounts.display());
    if setups.try_exists().map_err(read)? {
        return Ok(());
    }
    let invalid = |error: io::Error| match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
            format!("{} isn't valid: {error}", accounts.display())
        }
        _ => read(error),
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
    rekey(&schedules, &ids, Keep::OldKeys).map_err(moved)?;
    persist(&setups, &migrated).map_err(moved)?;
    let cleaned = persist(&accounts, &Accounts::from_list(old.accounts))
        .and_then(|()| rekey(&schedules, &ids, Keep::NewKeys));
    if let Err(error) = cleaned {
        tracing::warn!(%error, "couldn't clear the moved setups out of the old files");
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
        let split = split(old, &mut names);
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

fn split(old: OldSetup, names: &mut Vec<String>) -> Vec<Setup> {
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
    let setup = |name: String, group: Group| {
        let mut setup = Setup::new(name, group.members, group.step.into_iter().collect());
        setup.launch = old.launch;
        setup
    };
    let mut split = vec![setup(old.name.clone(), main)];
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
        split.push(setup(name, group));
    }
    split
}

#[derive(PartialEq, Eq)]
enum Keep {
    OldKeys,
    NewKeys,
}

fn rekey(path: &Path, ids: &NewIds, keep: Keep) -> io::Result<()> {
    let mut file: Map<String, Value> = match data_file::read_json(path) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(()),
        Err(error) => {
            tracing::warn!(%error, "left the unreadable schedules as they are");
            return Ok(());
        }
    };
    let Some(schedules) = file.get_mut("setups").and_then(Value::as_object_mut) else {
        return Ok(());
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
    Ok(())
}

#[cfg(test)]
mod tests;
