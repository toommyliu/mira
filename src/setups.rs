use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::accounts::AccountId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct SetupId(u64);

impl SetupId {
    const FIRST: Self = Self(1);
    // A reader that holds numbers as doubles keeps whole numbers exact only up to here.
    const LAST: Self = Self((1 << 53) - 1);
    const NONE_LEFT: u64 = Self::LAST.0 + 1;

    fn counted(counter: u64) -> Option<Self> {
        (Self::FIRST.0..=Self::LAST.0)
            .contains(&counter)
            .then_some(Self(counter))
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) preset: Option<Uuid>,
    pub(crate) members: Vec<Member>,
    #[serde(skip_serializing_if = "Launch::is_default")]
    pub(crate) launch: Launch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Saved {
    #[serde(default)]
    id: Option<u64>,
    name: String,
    #[serde(default)]
    script: Option<PathBuf>,
    #[serde(default)]
    preset: Option<Uuid>,
    members: Vec<Member>,
    #[serde(default)]
    launch: Launch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Setups {
    list: Vec<Setup>,
    next: Option<SetupId>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("no setup ids are left")]
pub(crate) struct Full;

impl Default for Setups {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            next: Some(SetupId::FIRST),
        }
    }
}

impl Setups {
    pub(crate) fn identified(saved: Vec<Saved>, counter: Option<u64>) -> (Self, bool) {
        let mut held = HashSet::new();
        let ids: Vec<Option<SetupId>> = saved
            .iter()
            .map(|setup| {
                let id = setup.id.and_then(SetupId::counted)?;
                held.insert(id).then_some(id)
            })
            .collect();
        let unsaved = ids.contains(&None);
        let counter = ids
            .iter()
            .flatten()
            .map(|id| id.0 + 1)
            .chain(counter)
            .max()
            .unwrap_or(SetupId::FIRST.0)
            .clamp(SetupId::FIRST.0, SetupId::NONE_LEFT);
        let mut next = SetupId::counted(counter);
        let mut spare = SetupId::FIRST;
        let mut list = Vec::with_capacity(saved.len());
        for (saved, id) in saved.into_iter().zip(ids) {
            let id = id.unwrap_or_else(|| {
                let id = match next {
                    Some(id) => {
                        next = SetupId::counted(id.0 + 1);
                        id
                    }
                    None => {
                        while held.contains(&spare) {
                            spare = SetupId(spare.0 + 1);
                        }
                        spare
                    }
                };
                held.insert(id);
                id
            });
            list.push(Setup {
                id,
                name: saved.name,
                script: saved.script,
                preset: saved.preset,
                members: saved.members,
                launch: saved.launch,
            });
        }
        (Self { list, next }, unsaved)
    }

    pub(crate) fn list(&self) -> &[Setup] {
        &self.list
    }

    pub(crate) fn counter(&self) -> u64 {
        self.next.map_or(SetupId::NONE_LEFT, |id| id.0)
    }

    pub(crate) fn get(&self, id: SetupId) -> Option<&Setup> {
        self.list.iter().find(|setup| setup.id == id)
    }

    pub(crate) fn keep_ahead_of(&mut self, other: &Self) {
        self.next = SetupId::counted(self.counter().max(other.counter()));
    }

    fn take_id(&mut self) -> Result<SetupId, Full> {
        let id = self.next.ok_or(Full)?;
        self.next = SetupId::counted(id.0 + 1);
        Ok(id)
    }

    pub(crate) fn create(
        &mut self,
        script: Option<PathBuf>,
        members: Vec<Member>,
    ) -> Result<SetupId, Full> {
        let id = self.take_id()?;
        self.list.push(Setup {
            id,
            name: unused_name(&self.list, NEW),
            script,
            preset: None,
            members,
            launch: Launch::default(),
        });
        Ok(id)
    }

    pub(crate) fn duplicate(&mut self, id: SetupId) -> Result<Option<SetupId>, Full> {
        let Some(original) = self.get(id).cloned() else {
            return Ok(None);
        };
        let id = self.take_id()?;
        self.list.push(Setup {
            id,
            name: unused_name(&self.list, &format!("{} copy", original.name)),
            ..original
        });
        Ok(Some(id))
    }

    pub(crate) fn rename(&mut self, id: SetupId, name: &str) -> Result<(), Invalid> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Invalid::NoName);
        }
        let taken = self
            .list
            .iter()
            .any(|other| other.id != id && other.name.eq_ignore_ascii_case(name));
        if taken {
            return Err(Invalid::Taken(name.to_owned()));
        }
        if let Some(setup) = self.list.iter_mut().find(|setup| setup.id == id) {
            name.clone_into(&mut setup.name);
        }
        Ok(())
    }

    pub(crate) fn edit(&mut self, id: SetupId, edit: impl FnOnce(&mut Setup)) {
        if let Some(setup) = self.list.iter_mut().find(|setup| setup.id == id) {
            edit(setup);
            setup.id = id;
        }
    }

    pub(crate) fn remove(&mut self, id: SetupId) {
        self.list.retain(|setup| setup.id != id);
    }

    pub(crate) fn rename_member(&mut self, old: &AccountId, username: &str) {
        for member in self
            .list
            .iter_mut()
            .flat_map(|setup| setup.members.iter_mut())
            .filter(|member| &member.id() == old)
        {
            member.username = username.to_owned();
        }
    }

    pub(crate) fn forget_member(&mut self, account: &AccountId) {
        for setup in &mut self.list {
            setup.members.retain(|member| &member.id() != account);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Assignment {
    pub(crate) script: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) preset: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Member {
    pub(crate) username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) assignment: Option<Assignment>,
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
    pub(crate) fn set_script(&mut self, script: Option<PathBuf>) {
        if self.script != script {
            self.preset = None;
            self.script = script;
        }
    }

    pub(crate) fn assignment(&self, member: &Member) -> Option<Assignment> {
        member.assignment.clone().or_else(|| {
            Some(Assignment {
                script: self.script.clone()?,
                preset: self.preset,
            })
        })
    }

    pub(crate) fn assignments(&self) -> impl Iterator<Item = (&str, Assignment)> {
        self.members
            .iter()
            .filter_map(|member| Some((member.username.as_str(), self.assignment(member)?)))
            .chain(
                self.script
                    .as_ref()
                    .filter(|_| self.members.is_empty())
                    .map(|script| {
                        (
                            self.name.as_str(),
                            Assignment {
                                script: script.clone(),
                                preset: self.preset,
                            },
                        )
                    }),
            )
    }

    pub(crate) fn uses(&self, id: Uuid) -> bool {
        self.preset == Some(id)
            || self
                .members
                .iter()
                .any(|m| m.assignment.as_ref().and_then(|a| a.preset) == Some(id))
    }

    pub(crate) fn customized(&self) -> bool {
        self.preset.is_some() || self.members.iter().any(|m| m.assignment.is_some())
    }
    #[cfg(test)]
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
            preset: None,
            members,
            launch: Launch::default(),
        }
    }

    pub(crate) fn id(&self) -> SetupId {
        self.id
    }

    pub(crate) fn member(&self, account: &AccountId) -> Option<&Member> {
        self.members.iter().find(|member| &member.id() == account)
    }

    pub(crate) fn add(&mut self, usernames: impl IntoIterator<Item = String>) {
        for username in usernames {
            if self.member(&AccountId::of(&username)).is_none() {
                self.members.push(Member {
                    username,
                    assignment: None,
                });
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

const NEW: &str = "New setup";

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Invalid {
    #[error("Enter a name.")]
    NoName,
    #[error("Another setup is already called {0}.")]
    Taken(String),
}

fn unused_name(setups: &[Setup], name: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn member(username: &str) -> Member {
        Member {
            assignment: None,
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
        let mut setups = Setups {
            list: vec![
                setup(1, "Dailies", vec![member("main")]),
                setup(2, "Bosses", Vec::new()),
            ],
            next: Some(SetupId(3)),
        };
        let before = setups.clone();
        assert_eq!(setups.rename(dailies, "  "), Err(Invalid::NoName));
        assert_eq!(
            setups.rename(bosses, "DAILIES").unwrap_err().to_string(),
            "Another setup is already called DAILIES."
        );
        assert_eq!(setups, before);
        assert!(setups.rename(bosses, "bosses").is_ok());
        setups.rename(dailies, " Daily quests ").unwrap();
        let names: Vec<_> = setups
            .list
            .iter()
            .map(|setup| (setup.id, setup.name.as_str()))
            .collect();
        assert_eq!(names, [(dailies, "Daily quests"), (bosses, "bosses")]);
    }

    fn saved(setups: serde_json::Value) -> Vec<Saved> {
        serde_json::from_value(setups).unwrap()
    }

    fn identified(saved: Vec<Saved>, next: Option<u64>) -> Setups {
        Setups::identified(saved, next).0
    }

    fn ids(setups: &Setups) -> Vec<u64> {
        setups.list.iter().map(|setup| setup.id.0).collect()
    }

    #[test]
    fn setups_saved_without_ids_get_the_same_ids_every_time_they_load() {
        let file = serde_json::json!([
            { "name": "Dailies", "members": [] },
            { "name": "Bosses", "members": [] },
        ]);
        let first = identified(saved(file.clone()), None);
        assert_eq!(ids(&first), [1, 2]);
        assert_eq!(first.counter(), 3);
        assert_eq!(identified(saved(file.clone()), None), first);
        assert!(Setups::identified(saved(file), None).1);
    }

    #[test]
    fn a_new_id_is_one_no_setup_has_held_before() {
        let file = serde_json::json!([
            { "id": 7, "name": "Dailies", "members": [] },
            { "name": "Bosses", "members": [] },
            { "id": 7, "name": "Dailies copy", "members": [] },
            { "id": 3, "name": "Farm", "members": [] },
        ]);
        let setups = identified(saved(file.clone()), None);
        assert_eq!(ids(&setups), [7, 8, 9, 3]);
        assert_eq!(setups.counter(), 10);

        let setups = identified(saved(file), Some(20));
        assert_eq!(ids(&setups), [7, 20, 21, 3]);
        assert_eq!(setups.counter(), 22);

        let file = serde_json::json!([{ "id": 7, "name": "Dailies", "members": [] }]);
        assert!(!Setups::identified(saved(file), None).1);
    }

    #[test]
    fn an_id_or_counter_past_the_last_id_is_replaced_and_no_setup_is_lost() {
        let top = u64::MAX;
        let last = SetupId::LAST.0;
        let file = serde_json::json!([
            { "id": top, "name": "Dailies", "members": [] },
            { "id": 0, "name": "Bosses", "members": [] },
            { "id": last + 1, "name": "Farm", "members": [] },
            { "id": 5, "name": "Hunt", "members": [] },
        ]);
        for counter in [None, Some(0), Some(4)] {
            let setups = identified(saved(file.clone()), counter);
            assert_eq!(ids(&setups), [6, 7, 8, 5], "{counter:?}");
            assert_eq!(setups.counter(), 9, "{counter:?}");
        }
        for counter in [last + 1, last + 2, top] {
            let setups = identified(saved(file.clone()), Some(counter));
            assert_eq!(ids(&setups), [1, 2, 3, 5], "{counter}");
            assert_eq!(setups.counter(), last + 1, "{counter}");
        }
        assert_eq!(identified(Vec::new(), Some(0)).counter(), 1);
    }

    #[test]
    fn the_last_id_is_the_last_one_handed_out() {
        let last = SetupId::LAST.0;
        let file = serde_json::json!([
            { "name": "Dailies", "members": [] },
            { "name": "Bosses", "members": [] },
            { "id": 1, "name": "Farm", "members": [] },
        ]);
        let mut setups = identified(saved(file.clone()), Some(last));
        assert_eq!(ids(&setups), [last, 2, 1]);
        assert_eq!(setups.counter(), last + 1);
        let before = setups.clone();
        assert_eq!(setups.create(None, Vec::new()), Err(Full));
        assert_eq!(setups.duplicate(SetupId(1)), Err(Full));
        assert_eq!(setups.duplicate(SetupId(9)), Ok(None));
        assert_eq!(setups, before);

        let mut behind = identified(saved(file), Some(3));
        behind.keep_ahead_of(&setups);
        assert_eq!(behind.counter(), last + 1);
        setups.keep_ahead_of(&identified(Vec::new(), None));
        assert_eq!(setups.counter(), last + 1);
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
