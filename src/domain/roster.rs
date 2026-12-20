use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::Serialize;
use tokio::sync::watch;

use crate::ids::TabId;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlayerPresence {
    pub(crate) username: String,
    pub(crate) place: Option<PlayerPlace>,
    pub(crate) script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct PlayerPlace {
    pub(crate) server: String,
    pub(crate) map: String,
    pub(crate) room: Option<u32>,
    pub(crate) house: Option<String>,
    pub(crate) cell: String,
    pub(crate) pad: String,
}

impl PlayerPlace {
    pub(crate) fn area(&self) -> String {
        match self.room {
            Some(room) => format!("{}-{room}", self.map),
            None => self.map.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ListedPlayer {
    #[serde(flatten)]
    pub(crate) status: PlayerPresence,
    #[serde(rename = "self")]
    pub(crate) own: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Held {
    tab: TabId,
    status: PlayerPresence,
}

const ABSENT_VERSION: u64 = 0;

#[derive(Debug)]
struct RosterEntry {
    version: u64,
    held: Option<Held>,
}

impl RosterEntry {
    fn set(&mut self, held: Option<Held>, version: u64) -> bool {
        if self.held == held {
            return false;
        }
        self.version = if held.is_some() {
            version
        } else {
            ABSENT_VERSION
        };
        self.held = held;
        true
    }
}

#[derive(Clone, Default)]
pub(crate) struct Roster(Arc<RosterInner>);

#[derive(Default)]
struct RosterInner {
    versions: AtomicU64,
    entries: Mutex<HashMap<String, watch::Sender<RosterEntry>>>,
}

fn key(username: &str) -> String {
    username.trim().to_lowercase()
}

impl Roster {
    pub(crate) fn seat(&self) -> Seat {
        Seat {
            roster: self.clone(),
            tab: TabId::next(),
            key: None,
        }
    }

    fn version(&self) -> u64 {
        self.0.versions.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn entry<'a>(
        entries: &'a mut HashMap<String, watch::Sender<RosterEntry>>,
        key: &str,
    ) -> &'a watch::Sender<RosterEntry> {
        entries.entry(key.to_owned()).or_insert_with(|| {
            watch::Sender::new(RosterEntry {
                version: ABSENT_VERSION,
                held: None,
            })
        })
    }

    fn update(&self, key: &str, change: impl FnOnce(&mut RosterEntry, u64) -> bool) {
        let mut entries = self.0.entries.lock().unwrap();
        let version = self.version();
        Self::entry(&mut entries, key).send_if_modified(|entry| change(entry, version));
        prune(&mut entries, key);
    }
}

fn prune(entries: &mut HashMap<String, watch::Sender<RosterEntry>>, key: &str) {
    if entries
        .get(key)
        .is_some_and(|entry| entry.receiver_count() == 0 && entry.borrow().held.is_none())
    {
        entries.remove(key);
    }
}

struct Pruning<'a> {
    roster: &'a Roster,
    key: &'a str,
}

impl Drop for Pruning<'_> {
    fn drop(&mut self) {
        prune(&mut self.roster.0.entries.lock().unwrap(), self.key);
    }
}

pub(crate) struct Seat {
    roster: Roster,
    tab: TabId,
    key: Option<String>,
}

impl Seat {
    pub(crate) fn tab(&self) -> TabId {
        self.tab
    }

    pub(crate) fn viewer(&self) -> Viewer {
        Viewer {
            roster: self.roster.clone(),
            tab: self.tab,
        }
    }

    pub(crate) fn publish(&mut self, status: Option<PlayerPresence>) {
        let key = status.as_ref().map(|status| key(&status.username));
        if let Some(old) = self.key.take_if(|old| key.as_ref() != Some(old)) {
            let tab = self.tab;
            self.roster.update(&old, |entry, version| {
                entry.held.as_ref().is_some_and(|held| held.tab == tab) && entry.set(None, version)
            });
        }
        if let (Some(key), Some(status)) = (&key, status) {
            let held = Held {
                tab: self.tab,
                status,
            };
            self.roster
                .update(key, |entry, version| entry.set(Some(held), version));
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
    fn listed(&self, entry: &RosterEntry) -> Option<ListedPlayer> {
        entry.held.as_ref().map(|held| ListedPlayer {
            status: held.status.clone(),
            own: held.tab == self.tab,
        })
    }

    pub(crate) fn all(&self) -> Vec<ListedPlayer> {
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

    pub(crate) fn get(&self, username: &str) -> Option<ListedPlayer> {
        let entries = self.roster.0.entries.lock().unwrap();
        self.listed(&entries.get(&key(username))?.borrow())
    }

    pub(crate) fn version(&self, username: &str) -> u64 {
        let entries = self.roster.0.entries.lock().unwrap();
        entries
            .get(&key(username))
            .map_or(ABSENT_VERSION, |entry| entry.borrow().version)
    }

    pub(crate) async fn changed(
        &self,
        username: &str,
        after: Option<u64>,
    ) -> (u64, Option<ListedPlayer>) {
        let key = key(username);
        let _pruning = Pruning {
            roster: &self.roster,
            key: &key,
        };
        let mut changes = {
            let mut entries = self.roster.0.entries.lock().unwrap();
            Roster::entry(&mut entries, &key).subscribe()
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

    fn status(username: &str, cell: &str) -> PlayerPresence {
        PlayerPresence {
            username: username.into(),
            place: Some(PlayerPlace {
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

    fn cell(listed: Option<ListedPlayer>) -> Option<String> {
        Some(listed?.status.place?.cell)
    }

    #[test]
    fn listed_players_serialize_with_the_session_fields() {
        let mut tab = Roster::default().seat();
        tab.publish(Some(status("Leader", "Enter")));
        assert_eq!(
            serde_json::to_value(tab.viewer().all()).unwrap(),
            serde_json::json!([{
                "username": "Leader",
                "place": {
                    "server": "Twilly", "map": "battleon", "room": 1234,
                    "house": null, "cell": "Enter", "pad": "Spawn"
                },
                "script": null,
                "self": true
            }])
        );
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

    #[tokio::test(start_paused = true)]
    async fn names_no_tab_holds_or_watches_are_forgotten() {
        let roster = Roster::default();
        let viewer = roster.seat().viewer();
        let remembered = || roster.0.entries.lock().unwrap().len();

        let (version, _) = viewer.changed("Nobody", None).await;
        let waited = tokio::time::timeout(
            Duration::from_secs(1),
            viewer.changed("Nobody", Some(version)),
        )
        .await;
        assert!(waited.is_err(), "a watch on a name no tab holds returned");
        assert_eq!(remembered(), 0);

        let mut tab = roster.seat();
        tab.publish(Some(status("Leader", "Enter")));
        assert_eq!(remembered(), 1);
        drop(tab);
        assert_eq!(remembered(), 0);
    }

    #[tokio::test]
    async fn a_pending_watch_reports_a_tab_closing_once_then_waits_for_it_to_reopen() {
        let roster = Roster::default();
        let viewer = roster.seat().viewer();
        let mut leader = roster.seat();
        leader.publish(Some(status("Leader", "Enter")));
        let (seen, _) = viewer.changed("Leader", None).await;

        let mut closing = std::pin::pin!(viewer.changed("Leader", Some(seen)));
        assert!(futures::poll!(&mut closing).is_pending());
        drop(leader);
        let (closed, listed) = closing.await;
        assert_eq!(listed, None);

        let mut reopening = std::pin::pin!(viewer.changed("Leader", Some(closed)));
        assert!(futures::poll!(&mut reopening).is_pending());
        let mut leader = roster.seat();
        leader.publish(Some(status("Leader", "Enter")));
        let (reopened, listed) = reopening.await;
        assert_ne!(reopened, seen);
        assert_eq!(cell(listed), Some("Enter".into()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_from_before_a_name_was_forgotten_sees_the_next_status() {
        let roster = Roster::default();
        let viewer = roster.seat().viewer();
        let mut first = roster.seat();
        first.publish(Some(status("Leader", "Enter")));
        let (seen, _) = viewer.changed("Leader", None).await;
        drop(first);
        let mut second = roster.seat();
        second.publish(Some(status("Leader", "Boss")));
        let (_, listed) = viewer.changed("Leader", Some(seen)).await;
        assert_eq!(cell(listed), Some("Boss".into()));
    }
}
