#[cfg(test)]
use crate::tabs::registry::TabPlayer;
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui::{App, AppContext as _, Entity, SharedString, Subscription, Task, WeakEntity};
use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::{oneshot, watch};

use super::{
    API, RemoteService, Request,
    commands::{self, Action},
    setups,
};
use crate::{
    accounts::{Accounts, setups::Setup},
    tabs::{
        access::{TabObserver, TabSummary},
        jobs::ScriptPhase,
        presence::{Login, Summary},
        registry::TabRegistry,
        script_catalog::ScriptCatalog,
        script_log::ScriptLog,
        setup::SetupCoordinator,
    },
};

const FLUSH: Duration = Duration::from_millis(100);

pub(super) struct Watching {
    snapshots: watch::Sender<Bytes>,
    revision: u64,
    viewers: usize,
    projector: Option<Projector>,
    feeds: HashMap<u64, Feed>,
}

impl Watching {
    pub(super) fn new(snapshots: watch::Sender<Bytes>) -> Self {
        Self {
            snapshots,
            revision: 0,
            viewers: 0,
            projector: None,
            feeds: HashMap::new(),
        }
    }
}

struct Projector {
    last: Option<(Vec<Row>, Vec<setups::Row>)>,
    clock: Clock,
    setups: Vec<Setup>,
    loading: Option<Vec<oneshot::Sender<()>>>,
    tabs: Option<TabObserver>,
    flush: Option<Task<()>>,
    _saved: Task<()>,
    _runs: Subscription,
    _script_catalog: Subscription,
}

struct Feed {
    followers: usize,
    log: WeakEntity<ScriptLog>,
    tick: watch::Sender<()>,
    _changes: Subscription,
    _released: Subscription,
}

pub(super) fn handle(request: Request, cx: &mut App) {
    match request {
        Request::Paired => super::changed(cx),
        Request::Attach(reply) => {
            let ready = with_watching(cx, |watching, cx| {
                watching.viewers += 1;
                let projector = watching.projector.get_or_insert_with(|| Projector::new(cx));
                match &mut projector.loading {
                    Some(waiting) => {
                        waiting.push(reply);
                        None
                    }
                    None => Some(reply),
                }
            });
            if let Some(Some(reply)) = ready {
                flush(cx);
                let _ = reply.send(());
            }
        }
        Request::Detach => {
            with_watching(cx, |watching, _| {
                watching.viewers = watching.viewers.saturating_sub(1);
                if watching.viewers == 0 {
                    watching.projector = None;
                }
            });
        }
        Request::Follow { tab, reply } => {
            let view = TabRegistry::find(tab, cx);
            let tick = with_watching(cx, |watching, cx| {
                let view = view?;
                let feed = watching
                    .feeds
                    .entry(tab)
                    .or_insert_with(|| Feed::new(tab, &view.log, cx));
                feed.followers += 1;
                Some(feed.tick.subscribe())
            });
            let _ = reply.send(tick.flatten());
        }
        Request::Unfollow { tab } => {
            with_watching(cx, |watching, _| {
                if let Some(feed) = watching.feeds.get_mut(&tab) {
                    feed.followers = feed.followers.saturating_sub(1);
                    if feed.followers == 0 {
                        watching.feeds.remove(&tab);
                    }
                }
            });
        }
        Request::Read { tab, after, reply } => {
            let log = with_watching(cx, |watching, _| {
                watching.feeds.get(&tab).and_then(|feed| feed.log.upgrade())
            });
            let page = log.flatten().map(|log| log.read(cx).page(after));
            let _ = reply.send(page);
        }
        Request::Command { command, reply } => commands::handle(command, reply, cx),
        Request::Scripts(reply) => super::catalog::list(reply, cx),
        Request::Setup { command, reply } => setups::handle(command, reply, cx),
    }
}

#[cfg(test)]
pub(super) fn published(cx: &App) -> Bytes {
    watching(cx).unwrap().read(cx).snapshots.borrow().clone()
}

fn watching(cx: &App) -> Option<&Entity<Watching>> {
    Some(&cx.try_global::<RemoteService>()?.running.as_ref()?.watching)
}

fn with_watching<R>(cx: &mut App, f: impl FnOnce(&mut Watching, &mut App) -> R) -> Option<R> {
    Some(
        watching(cx)?
            .clone()
            .update(cx, |watching, cx| f(watching, cx)),
    )
}

fn mark(cx: &mut App) {
    with_watching(cx, |watching, cx| {
        let projector = watching.projector.as_mut()?;
        if projector.flush.is_none() {
            projector.flush = Some(cx.spawn(async |cx| {
                cx.background_executor().timer(FLUSH).await;
                cx.update(flush);
            }));
        }
        Some(())
    });
}

fn flush(cx: &mut App) {
    let Some(instance) = cx
        .try_global::<RemoteService>()
        .map(|remote| remote.instance.clone())
    else {
        return;
    };
    with_watching(cx, |watching, cx| {
        let Some(projector) = watching.projector.as_mut() else {
            return;
        };
        projector.flush = None;
        let tabs = projector
            .tabs
            .as_mut()
            .map_or_else(Vec::new, |observer| observer.summaries(cx));
        let rows = tabs
            .into_iter()
            .map(|tab| tab_row(&instance, tab, &projector.clock))
            .collect();
        if let Some(saved) = TabRegistry::saved_setups(cx)
            && projector.setups != saved
        {
            projector.setups = saved.to_vec();
        }
        let setups = setups::rows(&projector.setups, cx);
        let last = (rows, setups);
        if projector.last.as_ref() == Some(&last) {
            return;
        }
        watching.revision += 1;
        let json = serde_json::to_vec(&Body {
            api: API,
            revision: watching.revision,
            tabs: &last.0,
            setups: &last.1,
        })
        .expect("rows serialize");
        projector.last = Some(last);
        watching.snapshots.send_replace(Bytes::from(json));
    });
}

fn tab_row(instance: &str, tab: TabSummary, clock: &Clock) -> Row {
    row(
        format!("{instance}-{}", tab.id.number()),
        (tab.setup, tab.title),
        tab.status,
        (tab.controls.revision, commands::actions(&tab.controls)),
        clock,
    )
}

#[cfg(test)]
pub(crate) fn sent(view: &impl TabPlayer, cx: &App) -> serde_json::Value {
    let mut tab = TabSummary::read(view, None, cx);
    tab.title = "".into();
    serde_json::to_value(tab_row("test", tab, &Clock::now())).expect("rows serialize")
}

impl Projector {
    fn new(cx: &mut App) -> Self {
        SetupCoordinator::refresh_finished(cx);
        let path = cx
            .try_global::<RemoteService>()
            .map(|remote| remote.accounts.clone());
        let read = cx.background_spawn(async move { Accounts::open(path?).ok() });
        Self {
            last: None,
            clock: Clock::now(),
            setups: Vec::new(),
            loading: Some(Vec::new()),
            tabs: TabRegistry::observe(mark, cx),
            flush: None,
            _saved: cx.spawn(async move |cx| {
                let accounts = read.await;
                cx.update(|cx| {
                    let waiting = with_watching(cx, |watching, _| {
                        let projector = watching.projector.as_mut()?;
                        if let Some(mut accounts) = accounts {
                            match accounts.save_setup_ids() {
                                Ok(()) => projector.setups = accounts.setups().to_vec(),
                                Err(error) => {
                                    tracing::warn!(%error, "couldn't save the setups' ids")
                                }
                            }
                        }
                        projector.loading.take()
                    });
                    flush(cx);
                    for reply in waiting.flatten().into_iter().flatten() {
                        let _ = reply.send(());
                    }
                });
            }),
            _runs: cx.observe_global::<SetupCoordinator>(mark),
            _script_catalog: cx.observe_global::<ScriptCatalog>(mark),
        }
    }
}

impl Feed {
    fn new(tab: u64, log: &Entity<ScriptLog>, cx: &mut App) -> Self {
        let tick = watch::Sender::new(());
        let notify = tick.clone();
        Self {
            followers: 0,
            log: log.downgrade(),
            tick,
            _changes: cx.observe(log, move |_, _| {
                notify.send_replace(());
            }),
            _released: cx.observe_release(log, move |_, cx| {
                with_watching(cx, |watching, _| watching.feeds.remove(&tab));
            }),
        }
    }
}

#[derive(Serialize)]
struct Body<'a> {
    api: u32,
    revision: u64,
    tabs: &'a [Row],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    setups: &'a [setups::Row],
}

#[derive(Clone, Copy)]
struct Clock {
    instant: Instant,
    unix_ms: u64,
}

impl Clock {
    fn now() -> Self {
        Self {
            instant: Instant::now(),
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        }
    }

    fn unix_ms(&self, at: Instant) -> u64 {
        match at.checked_duration_since(self.instant) {
            Some(after) => self.unix_ms + after.as_millis() as u64,
            None => self
                .unix_ms
                .saturating_sub(self.instant.duration_since(at).as_millis() as u64),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup: Option<SharedString>,
    title: SharedString,
    login: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt: Option<[u32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<SharedString>,
    #[serde(skip_serializing_if = "Option::is_none")]
    area: Option<SharedString>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell: Option<SharedString>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<SharedString>,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<Script>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queue: Option<Queue>,
    revision: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    actions: Vec<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct Queue {
    waiting: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    paused: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Script {
    name: SharedString,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<SharedString>,
    phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Queued,
    Running,
    NeedsInput,
    Stopping,
    Finished,
    Stopped,
    Failed,
}

impl Phase {
    fn of(phase: &ScriptPhase) -> Self {
        match phase {
            ScriptPhase::Queued | ScriptPhase::Held => Phase::Queued,
            ScriptPhase::Starting | ScriptPhase::Running => Phase::Running,
            ScriptPhase::Asking | ScriptPhase::NeedsInput => Phase::NeedsInput,
            ScriptPhase::Stopping => Phase::Stopping,
            ScriptPhase::Finished | ScriptPhase::Exited => Phase::Finished,
            ScriptPhase::Loaded | ScriptPhase::Stopped => Phase::Stopped,
            ScriptPhase::Failed(_) | ScriptPhase::Killed(_) => Phase::Failed,
        }
    }
}

fn row(
    id: String,
    (setup, title): (Option<SharedString>, SharedString),
    summary: Summary,
    (revision, actions): (u64, Vec<Action>),
    clock: &Clock,
) -> Row {
    let (login, percent, attempt) = match summary.login {
        Login::Loading(percent) => ("loading", percent, None),
        Login::LoggingIn { attempt, of } => ("loggingIn", None, Some([attempt, of])),
        Login::Retrying { attempt, of } => ("retrying", None, Some([attempt, of])),
        Login::ChooseServer => ("chooseServer", None, None),
        Login::Online => ("online", None, None),
        Login::Reconnecting => ("reconnecting", None, None),
        Login::Disconnected => ("disconnected", None, None),
        Login::Failed(_) => ("failed", None, None),
        Login::Broken(_) => ("broken", None, None),
    };
    let place = summary.place;
    let character = summary.character;
    let script = summary.script;
    Row {
        id,
        setup,
        title,
        login,
        percent,
        attempt,
        server: place.as_ref().and_then(|place| place.server.clone()),
        area: place.as_ref().and_then(|place| place.area.clone()),
        cell: place.and_then(|place| place.cell),
        class: character
            .as_ref()
            .and_then(|character| character.class.clone()),
        level: character.and_then(|character| character.level),
        script: script
            .shown
            .as_ref()
            .zip(summary.name)
            .map(|(shown, name)| Script {
                name,
                phase: Phase::of(&shown.phase),
                activity: summary.activity,
                since: shown.since.map(|since| clock.unix_ms(since)),
            }),
        queue: (script.waiting > 0).then_some(Queue {
            waiting: script.waiting,
            paused: !script.playing,
        }),
        revision,
        actions,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::{
        tabs::jobs::ScriptStatus,
        tabs::presence::{Character, Place},
    };

    #[gpui::test]
    fn a_viewer_hears_back_once_the_saved_setups_are_in_the_snapshot(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-first-snapshot");
        std::fs::write(
            folder.join("accounts.json"),
            serde_json::to_vec(&json!({
                "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
                "setups": [{ "name": "Daily", "members": [{ "username": "main" }] }],
            }))
            .unwrap(),
        )
        .unwrap();
        cx.update(|cx| {
            super::super::fake(&folder, &[], Some(super::super::Reach::Checking), None, cx)
        });
        let (reply, mut replied) = oneshot::channel();
        let mut heard = |cx: &mut gpui::TestAppContext| {
            replied.try_recv().ok()?;
            let snapshot: serde_json::Value =
                cx.update(|cx| serde_json::from_slice(&published(cx)).unwrap());
            Some(snapshot["setups"].clone())
        };
        cx.update(|cx| handle(Request::Attach(reply), cx));
        let first = heard(cx).or_else(|| {
            cx.run_until_parked();
            heard(cx)
        });

        assert_eq!(
            first,
            Some(json!([{ "id": 1, "name": "Daily", "members": 1, "running": 0, "done": 0 }]))
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(folder.join("accounts.json")).unwrap()).unwrap();
        assert_eq!(saved["setups"][0]["id"], 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_dashboard_omits_setups_if_their_ids_cannot_be_saved(cx: &mut gpui::TestAppContext) {
        let folder = crate::test_support::scratch("remote-unsaved-ids");
        std::fs::write(
            folder.join("accounts.json"),
            r#"{"accounts":[],"setups":[{"name":"Daily","members":[]}]}"#,
        )
        .unwrap();
        let blocked = crate::data_file::block_replacement(folder.join("accounts.json"));
        cx.update(|cx| crate::remote::watch(&folder, cx));
        cx.run_until_parked();
        let snapshot = cx.read(crate::remote::published);
        assert!(snapshot.get("setups").is_none());
        drop(blocked);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_row_sends_only_what_the_tab_has_and_never_error_text() {
        let clock = Clock::now();
        let online = Summary {
            login: Login::Online,
            activity: Some("18/50 Bone Dust".into()),
            place: Some(Place {
                server: Some("Artix".into()),
                area: Some("battleon-2".into()),
                cell: Some("Enter".into()),
            }),
            character: Some(Character {
                level: Some(100),
                class: Some("ArchPaladin".into()),
            }),
            script: Arc::new(ScriptStatus {
                waiting: 2,
                playing: true,
                ..ScriptStatus::showing(
                    "/Users/me/Mira/scripts/hunt.ts",
                    ScriptPhase::Running,
                    Some(clock.instant + Duration::from_secs(90)),
                )
            }),
            name: Some("Hunt".into()),
        };
        let encoded = serde_json::to_value(row(
            "abc-3".into(),
            (Some("Farm".into()), "Main".into()),
            online,
            (7, vec![Action::Stop]),
            &clock,
        ))
        .unwrap();
        assert_eq!(
            encoded,
            json!({
                "id": "abc-3",
                "setup": "Farm",
                "title": "Main",
                "login": "online",
                "server": "Artix",
                "area": "battleon-2",
                "cell": "Enter",
                "class": "ArchPaladin",
                "level": 100,
                "script": {"name": "Hunt", "phase": "running", "activity": "18/50 Bone Dust", "since": clock.unix_ms + 90_000},
                "queue": {"waiting": 2},
                "revision": 7,
                "actions": ["stop"],
            })
        );

        let failed = Summary {
            activity: None,
            login: Login::Failed("Wrong password for alt@example.com".into()),
            place: None,
            character: None,
            script: Arc::new(ScriptStatus {
                waiting: 1,
                ..ScriptStatus::showing(
                    "/Users/me/Mira/scripts/hunt.ts",
                    ScriptPhase::Failed("TypeError at /Users/me/hunt.ts:3".into()),
                    None,
                )
            }),
            name: Some("Hunt".into()),
        };
        let encoded = serde_json::to_value(row(
            "abc-4".into(),
            (None, "Alt".into()),
            failed,
            (8, Vec::new()),
            &clock,
        ))
        .unwrap();
        assert_eq!(
            encoded,
            json!({
                "id": "abc-4",
                "title": "Alt",
                "login": "failed",
                "script": {"name": "Hunt", "phase": "failed"},
                "queue": {"waiting": 1, "paused": true},
                "revision": 8,
            })
        );

        let loading = Summary::test(Login::LoggingIn { attempt: 2, of: 3 }, None);
        let encoded = serde_json::to_value(row(
            "abc-5".into(),
            (None, "New tab".into()),
            loading,
            (9, Vec::new()),
            &clock,
        ))
        .unwrap();
        assert_eq!(
            encoded,
            json!({"id": "abc-5", "title": "New tab", "login": "loggingIn", "attempt": [2, 3], "revision": 9})
        );
    }

    #[test]
    fn a_row_sends_only_the_phases_the_web_client_parses() {
        fn after(phase: Option<Phase>) -> Option<Phase> {
            match phase {
                None => Some(Phase::Queued),
                Some(Phase::Queued) => Some(Phase::Running),
                Some(Phase::Running) => Some(Phase::NeedsInput),
                Some(Phase::NeedsInput) => Some(Phase::Stopping),
                Some(Phase::Stopping) => Some(Phase::Finished),
                Some(Phase::Finished) => Some(Phase::Stopped),
                Some(Phase::Stopped) => Some(Phase::Failed),
                Some(Phase::Failed) => None,
            }
        }
        let mut sent: Vec<String> = std::iter::successors(after(None), |phase| after(Some(*phase)))
            .map(|phase| {
                serde_json::to_value(phase)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        let api = include_str!("../../packages/web/src/api.ts");
        let (_, list) = api
            .split_once("export const Phase = Schema.Literals([")
            .expect("api.ts lists the phases it parses");
        let (list, _) = list.split_once("]);").expect("the list of phases ends");
        let mut parsed: Vec<String> = list
            .split(',')
            .map(|phase| phase.trim().trim_matches('"').to_owned())
            .filter(|phase| !phase.is_empty())
            .collect();
        sent.sort();
        parsed.sort();
        assert_eq!(sent, parsed);
    }
}
