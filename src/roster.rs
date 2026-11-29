use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::Serialize;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct TabId(u64);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub(crate) username: String,
    pub(crate) place: Option<Place>,
    pub(crate) script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Place {
    pub(crate) server: String,
    pub(crate) map: String,
    pub(crate) room: Option<u32>,
    pub(crate) house: Option<String>,
    pub(crate) cell: String,
    pub(crate) pad: String,
}

impl Place {
    pub(crate) fn area(&self) -> String {
        match self.room {
            Some(room) => format!("{}-{room}", self.map),
            None => self.map.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Listed {
    #[serde(flatten)]
    pub(crate) status: Status,
    #[serde(rename = "self")]
    pub(crate) own: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Held {
    tab: TabId,
    status: Status,
}

#[derive(Debug, Default)]
struct Entry {
    version: u64,
    held: Option<Held>,
}

impl Entry {
    fn set(&mut self, held: Option<Held>) -> bool {
        if self.held == held {
            return false;
        }
        self.held = held;
        self.version += 1;
        true
    }
}

#[derive(Clone, Default)]
pub(crate) struct Roster(Arc<Shared>);

#[derive(Default)]
struct Shared {
    tabs: AtomicU64,
    entries: Mutex<HashMap<String, watch::Sender<Entry>>>,
}

fn key(username: &str) -> String {
    username.trim().to_lowercase()
}

impl Roster {
    pub(crate) fn seat(&self) -> Seat {
        Seat {
            roster: self.clone(),
            tab: TabId(self.0.tabs.fetch_add(1, Ordering::Relaxed)),
            key: None,
        }
    }

    fn update(&self, key: &str, change: impl FnOnce(&mut Entry) -> bool) {
        self.0
            .entries
            .lock()
            .unwrap()
            .entry(key.to_owned())
            .or_insert_with(|| watch::Sender::new(Entry::default()))
            .send_if_modified(change);
    }
}

pub(crate) struct Seat {
    roster: Roster,
    tab: TabId,
    key: Option<String>,
}

impl Seat {
    pub(crate) fn viewer(&self) -> Viewer {
        Viewer {
            roster: self.roster.clone(),
            tab: self.tab,
        }
    }

    pub(crate) fn publish(&mut self, status: Option<Status>) {
        let key = status.as_ref().map(|status| key(&status.username));
        if let Some(old) = self.key.take_if(|old| key.as_ref() != Some(old)) {
            let tab = self.tab;
            self.roster.update(&old, |entry| {
                entry.held.as_ref().is_some_and(|held| held.tab == tab) && entry.set(None)
            });
        }
        if let (Some(key), Some(status)) = (&key, status) {
            let held = Held {
                tab: self.tab,
                status,
            };
            self.roster.update(key, |entry| entry.set(Some(held)));
        }
        self.key = key;
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.publish(None);
    }
}

#[derive(Clone)]
pub(crate) struct Viewer {
    roster: Roster,
    tab: TabId,
}

impl Viewer {
    fn listed(&self, entry: &Entry) -> Option<Listed> {
        entry.held.as_ref().map(|held| Listed {
            status: held.status.clone(),
            own: held.tab == self.tab,
        })
    }

    pub(crate) fn all(&self) -> Vec<Listed> {
        let entries = self.roster.0.entries.lock().unwrap();
        let mut held: Vec<_> = entries
            .values()
            .filter_map(|entry| {
                let entry = entry.borrow();
                Some((entry.held.as_ref()?.tab, self.listed(&entry)?))
            })
            .collect();
        held.sort_by_key(|(tab, _)| *tab);
        held.into_iter().map(|(_, listed)| listed).collect()
    }

    pub(crate) fn get(&self, username: &str) -> Option<Listed> {
        let entries = self.roster.0.entries.lock().unwrap();
        self.listed(&entries.get(&key(username))?.borrow())
    }

    pub(crate) async fn changed(
        &self,
        username: &str,
        after: Option<u64>,
    ) -> (u64, Option<Listed>) {
        let key = key(username);
        let mut changes = {
            let mut entries = self.roster.0.entries.lock().unwrap();
            entries
                .entry(key)
                .or_insert_with(|| watch::Sender::new(Entry::default()))
                .subscribe()
        };
        loop {
            {
                let entry = changes.borrow_and_update();
                if Some(entry.version) != after {
                    return (entry.version, self.listed(&entry));
                }
            }
            if changes.changed().await.is_err() {
                let entry = changes.borrow();
                return (entry.version, self.listed(&entry));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn status(username: &str, cell: &str) -> Status {
        Status {
            username: username.into(),
            place: Some(Place {
                server: "Twilly".into(),
                map: "battleon".into(),
                room: Some(1234),
                house: None,
                cell: cell.into(),
                pad: "Spawn".into(),
            }),
            script: None,
        }
    }

    fn cell(listed: Option<Listed>) -> Option<String> {
        Some(listed?.status.place?.cell)
    }

    #[test]
    fn a_tab_reads_another_tabs_status_by_username_and_knows_its_own() {
        let roster = Roster::default();
        let mut leader = roster.seat();
        let mut follower = roster.seat();
        leader.publish(Some(status("Leader", "Enter")));
        follower.publish(Some(status("Follower", "Enter")));
        let viewer = follower.viewer();
        assert_eq!(cell(viewer.get(" leader ")), Some("Enter".into()));
        assert_eq!(viewer.get("Leader").map(|listed| listed.own), Some(false));
        assert_eq!(
            viewer
                .all()
                .into_iter()
                .map(|listed| (listed.status.username, listed.own))
                .collect::<Vec<_>>(),
            [("Leader".into(), false), ("Follower".into(), true)]
        );
        assert_eq!(viewer.get("Nobody"), None);
    }

    #[test]
    fn switching_characters_or_closing_the_tab_removes_the_old_name() {
        let roster = Roster::default();
        let viewer = roster.seat().viewer();
        let mut tab = roster.seat();
        tab.publish(Some(status("First", "Enter")));
        tab.publish(Some(status("Second", "Enter")));
        assert_eq!(viewer.get("First"), None);
        assert_eq!(cell(viewer.get("Second")), Some("Enter".into()));
        drop(tab);
        assert_eq!(viewer.get("Second"), None);
        assert!(viewer.all().is_empty());
    }

    #[test]
    fn a_tab_leaving_a_name_keeps_the_tab_that_took_it_over() {
        let roster = Roster::default();
        let viewer = roster.seat().viewer();
        let mut old = roster.seat();
        let mut new = roster.seat();
        old.publish(Some(status("Leader", "Enter")));
        new.publish(Some(status("Leader", "Boss")));
        old.publish(None);
        assert_eq!(cell(viewer.get("Leader")), Some("Boss".into()));
    }

    #[tokio::test(start_paused = true)]
    async fn watching_returns_at_once_then_waits_for_a_real_change() {
        let roster = Roster::default();
        let viewer = roster.seat().viewer();
        let mut leader = roster.seat();

        let (version, listed) = viewer.changed("Leader", None).await;
        assert_eq!(listed, None);

        let waiting = tokio::spawn({
            let viewer = viewer.clone();
            async move { viewer.changed("Leader", Some(version)).await }
        });
        tokio::time::sleep(Duration::from_millis(1)).await;
        leader.publish(Some(status("Leader", "Enter")));
        let (version, listed) = waiting.await.unwrap();
        assert_eq!(cell(listed), Some("Enter".into()));

        let waiting = tokio::spawn({
            let viewer = viewer.clone();
            async move { viewer.changed("Leader", Some(version)).await }
        });
        leader.publish(Some(status("Leader", "Enter")));
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(!waiting.is_finished());
        leader.publish(Some(status("Leader", "Boss")));
        leader.publish(Some(status("Leader", "Exit")));
        let (_, listed) = waiting.await.unwrap();
        assert_eq!(cell(listed), Some("Exit".into()));
    }
}
