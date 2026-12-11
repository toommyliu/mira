use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::accounts::AccountId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct SetupId(u64);

impl SetupId {
    pub(crate) const FIRST: Self = Self(1);

    pub(crate) fn next(self) -> Self {
        Self(self.0 + 1)
    }

    #[cfg(test)]
    pub(crate) const fn numbered(number: u64) -> Self {
        Self(number)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Setup {
    id: SetupId,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) script: Option<PathBuf>,
    pub(crate) members: Vec<Member>,
    #[serde(skip_serializing_if = "Launch::is_default")]
    pub(crate) launch: Launch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Saved {
    #[serde(default)]
    id: Option<SetupId>,
    name: String,
    #[serde(default)]
    script: Option<PathBuf>,
    members: Vec<Member>,
    #[serde(default)]
    launch: Launch,
}

pub(crate) fn identified(saved: Vec<Saved>, next: Option<SetupId>) -> (Vec<Setup>, SetupId) {
    let mut seen = HashSet::new();
    let ids: Vec<Option<SetupId>> = saved
        .iter()
        .map(|setup| setup.id.filter(|id| seen.insert(*id)))
        .collect();
    let mut next = ids
        .iter()
        .flatten()
        .map(|id| id.next())
        .chain(next)
        .max()
        .unwrap_or(SetupId::FIRST);
    let setups = saved
        .into_iter()
        .zip(ids)
        .map(|(saved, id)| Setup {
            id: id.unwrap_or_else(|| {
                let id = next;
                next = next.next();
                id
            }),
            name: saved.name,
            script: saved.script,
            members: saved.members,
            launch: saved.launch,
        })
        .collect();
    (setups, next)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Member {
    pub(crate) username: String,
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

impl Member {
    pub(crate) fn id(&self) -> AccountId {
        AccountId::of(&self.username)
    }
}

impl Setup {
    pub(crate) fn new(
        id: SetupId,
        name: String,
        script: Option<PathBuf>,
        members: Vec<Member>,
    ) -> Self {
        Self {
            id,
            name,
            script,
            members,
            launch: Launch::default(),
        }
    }

    pub(crate) fn id(&self) -> SetupId {
        self.id
    }

    pub(crate) fn copy(&self, id: SetupId, name: String) -> Self {
        Self {
            id,
            name,
            ..self.clone()
        }
    }

    pub(crate) fn member(&self, account: &AccountId) -> Option<&Member> {
        self.members.iter().find(|member| &member.id() == account)
    }

    pub(crate) fn add(&mut self, usernames: impl IntoIterator<Item = String>) {
        for username in usernames {
            if self.member(&AccountId::of(&username)).is_none() {
                self.members.push(Member { username });
            }
        }
    }

    pub(crate) fn remove(&mut self, accounts: &[AccountId]) {
        self.members
            .retain(|member| !accounts.contains(&member.id()));
    }

    pub(crate) fn move_member(&mut self, from: usize, to: usize) {
        if from < self.members.len() && to < self.members.len() {
            let member = self.members.remove(from);
            self.members.insert(to, member);
        }
    }
}

pub(crate) const NEW: &str = "New setup";

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Invalid {
    #[error("Enter a name.")]
    NoName,
    #[error("Another setup is already called {0}.")]
    Taken(String),
}

pub(crate) fn renamed_setup(
    setups: &[Setup],
    id: SetupId,
    name: &str,
) -> Result<Vec<Setup>, Invalid> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Invalid::NoName);
    }
    let taken = setups
        .iter()
        .any(|other| other.id != id && other.name.eq_ignore_ascii_case(name));
    if taken {
        return Err(Invalid::Taken(name.to_owned()));
    }
    let mut list = setups.to_vec();
    if let Some(setup) = list.iter_mut().find(|setup| setup.id == id) {
        name.clone_into(&mut setup.name);
    }
    Ok(list)
}

pub(crate) fn unused_name(setups: &[Setup], name: &str) -> String {
    (1..)
        .map(|number| match number {
            1 => name.to_owned(),
            number => format!("{name} {number}"),
        })
        .find(|candidate| {
            !setups
                .iter()
                .any(|other| other.name.eq_ignore_ascii_case(candidate))
        })
        .unwrap_or_default()
}

pub(crate) fn renamed(setups: &[Setup], old: &AccountId, username: &str) -> Vec<Setup> {
    let mut list = setups.to_vec();
    for member in list
        .iter_mut()
        .flat_map(|setup| setup.members.iter_mut())
        .filter(|member| &member.id() == old)
    {
        member.username = username.to_owned();
    }
    list
}

pub(crate) fn forgotten(setups: &[Setup], account: &AccountId) -> Vec<Setup> {
    let mut list = setups.to_vec();
    for setup in &mut list {
        setup.members.retain(|member| &member.id() != account);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(username: &str) -> Member {
        Member {
            username: username.into(),
        }
    }

    fn setup(number: u64, name: &str, members: Vec<Member>) -> Setup {
        Setup::new(
            SetupId(number),
            name.into(),
            Some("/scripts/daily.ts".into()),
            members,
        )
    }

    #[test]
    fn a_renamed_setup_needs_a_name_no_other_setup_has() {
        let (dailies, bosses) = (SetupId(1), SetupId(2));
        let list = vec![
            setup(1, "Dailies", vec![member("main")]),
            setup(2, "Bosses", Vec::new()),
        ];
        assert_eq!(renamed_setup(&list, dailies, "  "), Err(Invalid::NoName));
        assert_eq!(
            renamed_setup(&list, bosses, "DAILIES")
                .unwrap_err()
                .to_string(),
            "Another setup is already called DAILIES."
        );
        assert!(renamed_setup(&list, bosses, "bosses").is_ok());
        let list = renamed_setup(&list, dailies, " Daily quests ").unwrap();
        let names: Vec<_> = list
            .iter()
            .map(|setup| (setup.id, setup.name.as_str()))
            .collect();
        assert_eq!(names, [(dailies, "Daily quests"), (bosses, "Bosses")]);
    }

    fn saved(setups: serde_json::Value) -> Vec<Saved> {
        serde_json::from_value(setups).unwrap()
    }

    fn ids(setups: &[Setup]) -> Vec<u64> {
        setups.iter().map(|setup| setup.id.0).collect()
    }

    #[test]
    fn setups_saved_without_ids_get_the_same_ids_every_time_they_load() {
        let file = serde_json::json!([
            { "name": "Dailies", "members": [] },
            { "name": "Bosses", "members": [] },
        ]);
        let (first, next) = identified(saved(file.clone()), None);
        assert_eq!(ids(&first), [1, 2]);
        assert_eq!(next, SetupId(3));
        assert_eq!(identified(saved(file), None).0, first);
    }

    #[test]
    fn a_new_id_is_one_no_setup_has_held_before() {
        let file = serde_json::json!([
            { "id": 7, "name": "Dailies", "members": [] },
            { "name": "Bosses", "members": [] },
            { "id": 7, "name": "Dailies copy", "members": [] },
            { "id": 3, "name": "Farm", "members": [] },
        ]);
        let (setups, next) = identified(saved(file.clone()), None);
        assert_eq!(ids(&setups), [7, 8, 9, 3]);
        assert_eq!(next, SetupId(10));

        let (setups, next) = identified(saved(file), Some(SetupId(20)));
        assert_eq!(ids(&setups), [7, 20, 21, 3]);
        assert_eq!(next, SetupId(22));
    }

    #[test]
    fn a_new_name_takes_the_next_free_number() {
        let list = vec![
            setup(1, "New setup", Vec::new()),
            setup(2, "Dailies copy", Vec::new()),
        ];
        assert_eq!(unused_name(&list, "New setup"), "New setup 2");
        assert_eq!(unused_name(&list, "Dailies copy"), "Dailies copy 2");
        assert_eq!(unused_name(&list, "Bosses copy"), "Bosses copy");
    }

    #[test]
    fn members_are_added_once_and_keep_the_order_they_launch_in() {
        let mut dailies = setup(1, "Dailies", vec![member("main")]);
        dailies.add(["Main".to_owned(), "alt1".to_owned(), "alt2".to_owned()]);
        dailies.move_member(2, 0);
        dailies.move_member(0, 9);
        assert_eq!(
            dailies.members,
            [member("alt2"), member("main"), member("alt1")]
        );
        dailies.remove(&[AccountId::of("main")]);
        assert_eq!(dailies.members, [member("alt2"), member("alt1")]);
    }
}
