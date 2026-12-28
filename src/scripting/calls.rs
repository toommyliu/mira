use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, mpsc},
};

use futures::FutureExt;
use serde::{Deserialize, Serialize};

use super::{
    army, auth, automation, bank, combat, drops, environment, events,
    feeds::{self, Feeds},
    flash, follow, fs,
    fs::watch as file_watch,
    house, http, inventory, items, packets, player, players, quests,
    runtime::Command,
    script, session, shops, skua, world,
};
use crate::{
    army::Armies,
    automation::settings::Automation,
    bridge::{Bridge, BridgeError},
    domain::{
        CombatCooldown, auth::Logins, counter_attack::CounterAttacks, profiles::ProfileLibrary,
        roster::Viewer,
    },
    ids::RunId,
    worker::LocalTasks,
};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CallId(pub(super) u64);

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "domain", rename_all = "camelCase")]
pub(crate) enum ScriptRequest {
    Army(army::Request),
    Auth(auth::Request),
    AutoRelogin(automation::ReloginRequest),
    Settings(automation::SettingsRequest),
    ScriptOptions(automation::ScriptOptionsRequest),
    QuestRegistry(environment::QuestRequest),
    DropRegistry(environment::DropRequest),
    BoostRegistry(environment::BoostRequest),
    Player(player::Request),
    Follow(follow::Request),
    Players(players::Request),
    World(world::Request),
    Combat(combat::Request),
    Inventory(inventory::Request),
    TempInventory(inventory::TempRequest),
    Bank(bank::Request),
    House(house::Request),
    Items(items::Request),
    Quests(quests::Request),
    Drops(drops::Request),
    Shops(shops::Request),
    Packets(packets::Request),
    Events(events::Request),
    Feeds(feeds::Request),
    Flash(flash::Request),
    Fs(fs::Request),
    FileWatch(file_watch::Request),
    Http(http::Request),
    Script(script::Request),
    Session(session::Request),
    #[serde(skip)]
    Skua(skua::Request),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum OperationError {
    #[error(transparent)]
    Bridge(#[from] BridgeError),
    #[error("the subscription is closed")]
    Closed,
    #[error("Mira doesn't expose {0} to Skua scripts")]
    NotExposed(String),
    #[error("Flash.{method}({path:?}) failed: {message}")]
    Flash {
        method: &'static str,
        path: String,
        message: String,
    },
    #[error(transparent)]
    Army(#[from] crate::army::ArmyError),
    #[error("{0}")]
    Refused(&'static str),
    #[error(transparent)]
    Profile(#[from] crate::domain::profiles::ProfileError),
}

pub(crate) type CallResult = Result<serde_json::Value, OperationError>;

pub(crate) enum ToPlayer {
    Call(Call),
    Cancel { run: RunId, id: CallId },
    Ended(RunId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScriptRun {
    Mira(RunId),
    Skua(RunId),
}

impl ScriptRun {
    pub(super) fn id(self) -> RunId {
        match self {
            Self::Mira(id) | Self::Skua(id) => id,
        }
    }

    pub(super) fn owner(self, temporary: bool) -> Option<RunId> {
        match self {
            Self::Skua(id) => Some(id),
            Self::Mira(id) => temporary.then_some(id),
        }
    }
}

pub(crate) struct Call {
    pub(super) run: ScriptRun,
    pub(crate) id: CallId,
    pub(crate) request: ScriptRequest,
    pub(crate) reply: Replier,
}

pub(crate) struct Replier {
    id: CallId,
    commands: Option<mpsc::Sender<Command>>,
}

impl Replier {
    pub(super) fn new(id: CallId, commands: mpsc::Sender<Command>) -> Self {
        Self {
            id,
            commands: Some(commands),
        }
    }

    pub(crate) fn send(mut self, reply: CallResult) {
        self.deliver(reply);
    }

    fn deliver(&mut self, reply: CallResult) {
        if let Some(commands) = self.commands.take() {
            let _ = commands.send(Command::Reply { id: self.id, reply });
        }
    }
}

impl Drop for Replier {
    fn drop(&mut self) {
        // A panic inside the call unwinds this reply before the player can
        // report its failure. Let that failure stop the script.
        if self.commands.is_some() && !std::thread::panicking() {
            self.deliver(Err(BridgeError::Stopped.into()));
        }
    }
}

pub(crate) struct Calls {
    local: Rc<LocalTasks>,
    automation: Automation,
    runs: HashMap<RunId, RunCalls>,
}

struct RunCalls {
    tasks: Rc<RefCell<HashMap<CallId, async_task::Task<()>>>>,
    state: Rc<RunState>,
}

impl Drop for RunCalls {
    fn drop(&mut self) {
        self.state.automation.end_run(self.state.run.id());
    }
}

pub(crate) struct RunState {
    run: ScriptRun,
    automation: Automation,
    feeds: Feeds,
    army: army::Membership,
    following: follow::Following,
    files: fs::Queue,
    file_watches: file_watch::Listeners,
    http: http::Client,
}

impl Calls {
    pub(crate) fn new(local: Rc<LocalTasks>, automation: Automation) -> Self {
        Self {
            local,
            automation,
            runs: HashMap::new(),
        }
    }

    pub(crate) fn handle<F: Future<Output = ()> + 'static>(
        &mut self,
        message: ToPlayer,
        answer: impl FnOnce(Call, Rc<RunState>) -> F,
    ) {
        match message {
            ToPlayer::Call(call) => {
                let run = self.runs.entry(call.run.id()).or_insert_with(|| RunCalls {
                    tasks: Rc::default(),
                    state: Rc::new(RunState {
                        run: call.run,
                        automation: self.automation.clone(),
                        feeds: Feeds::new(self.local.clone()),
                        army: army::Membership::default(),
                        following: follow::Following::default(),
                        files: fs::Queue::default(),
                        file_watches: file_watch::Listeners::default(),
                        http: http::Client::default(),
                    }),
                });
                let id = call.id;
                let tasks = Rc::downgrade(&run.tasks);
                let future = answer(call, run.state.clone()).map(move |()| {
                    if let Some(tasks) = tasks.upgrade()
                        && let Some(task) = tasks.borrow_mut().remove(&id)
                    {
                        task.detach();
                    }
                });
                let (runnable, task) = self.local.prepare(future);
                run.tasks.borrow_mut().insert(id, task);
                runnable.schedule();
            }
            ToPlayer::Cancel { run, id } => {
                if let Some(run) = self.runs.get(&run)
                    && run.tasks.borrow_mut().remove(&id).is_none()
                {
                    // The call can finish on the player before its reply reaches the script.
                    run.state.following.cancel(id);
                    run.state.army.cancel(id);
                }
            }
            ToPlayer::Ended(run) => {
                self.runs.remove(&run);
            }
        }
    }
}

pub(crate) struct GameSession {
    pub(crate) bridge: Bridge,
    pub(crate) logins: Rc<Logins>,
    pub(crate) armies: Armies,
    pub(crate) roster: Viewer,
    pub(crate) counter_attacks: CounterAttacks,
    pub(crate) cooldown: CombatCooldown,
    pub(crate) profiles: watch::Receiver<Arc<ProfileLibrary>>,
}

pub(crate) async fn answer(session: Rc<GameSession>, state: Rc<RunState>, call: Call) {
    let Call {
        id, request, reply, ..
    } = call;
    if !matches!(
        request,
        ScriptRequest::Feeds(feeds::Request::Close { .. })
            | ScriptRequest::FileWatch(file_watch::Request::Close { .. })
    ) {
        session.bridge.ready().await;
    }
    reply.send(serve(&session, &state, id, request).await);
}

async fn serve(
    session: &GameSession,
    state: &RunState,
    id: CallId,
    request: ScriptRequest,
) -> CallResult {
    let GameSession {
        bridge,
        logins,
        armies,
        roster,
        counter_attacks,
        cooldown,
        profiles,
    } = session;
    let automation = &state.automation;
    let run = state.run;
    let feeds = &state.feeds;
    let subscribe = |wants| bridge.subscribe(wants);
    match request {
        ScriptRequest::Army(request) => {
            army::serve(
                armies,
                bridge,
                subscribe,
                run.id(),
                &state.army,
                id,
                request,
            )
            .await
        }
        ScriptRequest::Auth(request) => auth::serve(bridge, logins, request).await,
        ScriptRequest::AutoRelogin(request) => automation::serve_relogin(automation, run, request),
        ScriptRequest::Settings(request) => automation::serve_settings(automation, run, request),
        ScriptRequest::ScriptOptions(request) => {
            automation::serve_script_options(automation, request)
        }
        ScriptRequest::QuestRegistry(request) => {
            environment::serve_quests(automation, run, request)
        }
        ScriptRequest::DropRegistry(request) => environment::serve_drops(automation, run, request),
        ScriptRequest::BoostRegistry(request) => {
            environment::serve_boosts(automation, run, request)
        }
        ScriptRequest::Packets(request) => packets::serve(
            bridge,
            |wants| bridge.subscribe_unbounded(wants),
            feeds,
            request,
        ),
        ScriptRequest::Events(request) => events::serve(
            bridge,
            |wants| bridge.subscribe_unbounded(wants),
            counter_attacks,
            feeds,
            request,
        ),
        ScriptRequest::Feeds(request) => feeds::serve(feeds, request).await,
        ScriptRequest::Flash(request) => flash::serve(bridge, request),
        ScriptRequest::Fs(request) => Ok(fs::serve(&state.files, request).await),
        ScriptRequest::FileWatch(request) => {
            Ok(file_watch::serve(&state.file_watches, request).await)
        }
        ScriptRequest::Http(request) => Ok(http::serve(&state.http, request).await),
        ScriptRequest::Script(request) => Ok(script::serve(request).await),
        ScriptRequest::Session(request) => Ok(session::serve(roster, request).await),
        ScriptRequest::Skua(request) => {
            skua::serve(
                bridge,
                bridge.loaded(),
                |wants| bridge.subscribe_unbounded(wants),
                counter_attacks,
                feeds,
                request,
            )
            .await
        }
        ScriptRequest::Player(request) => {
            player::serve(
                bridge,
                subscribe,
                automation.scripts().rooms,
                roster,
                request,
            )
            .await
        }
        ScriptRequest::Follow(request) => {
            follow::serve(
                bridge,
                subscribe,
                roster,
                logins,
                &state.following,
                id,
                request,
            )
            .await
        }
        ScriptRequest::Players(request) => players::serve(bridge, request),
        ScriptRequest::World(request) => world::serve(bridge, subscribe, request).await,
        ScriptRequest::Combat(request) => {
            combat::serve(
                bridge,
                subscribe,
                crate::domain::combat::AttackGuard {
                    counters: counter_attacks,
                    pause_on_counter: &|| feeds.protects_combat(),
                },
                profiles,
                request,
            )
            .await
        }
        ScriptRequest::Inventory(request) => {
            inventory::serve(bridge, subscribe, cooldown, request).await
        }
        ScriptRequest::TempInventory(request) => inventory::serve_temp(bridge, request),
        ScriptRequest::Bank(request) => bank::serve(bridge, subscribe, request).await,
        ScriptRequest::House(request) => house::serve(bridge, request),
        ScriptRequest::Items(request) => items::serve(bridge, subscribe, request).await,
        ScriptRequest::Quests(request) => quests::serve(bridge, subscribe, request).await,
        ScriptRequest::Drops(request) => drops::serve(bridge, subscribe, request).await,
        ScriptRequest::Shops(request) => {
            shops::serve(bridge, subscribe, automation.scripts().rooms, request).await
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Settled<T> {
    Success { ok: T },
    Failure { error: String },
}

pub(super) fn encode(reply: CallResult) -> String {
    let settled = match reply {
        Ok(ok) => Settled::Success { ok },
        Err(error) => Settled::Failure {
            error: error.to_string(),
        },
    };
    serde_json::to_string(&settled).expect("settled script calls contain JSON data")
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use serde_json::json;

    use super::*;

    #[test]
    fn losing_a_skua_run_restores_its_settings_and_keeps_user_edits() {
        use crate::domain::{roster::Roster, testing::FakeLoader};
        let tab = Automation::default();
        tab.update_boosts(|state| state.config.enabled = false);
        tab.update_drops(|state| {
            state
                .items
                .push(crate::domain::inventory::ItemQuery::Name("Gem".into()))
        });
        let session = Rc::new(GameSession {
            bridge: Bridge::with_loader(Rc::new(FakeLoader::new(|_, _| {
                panic!("unexpected game call")
            }))),
            logins: Default::default(),
            armies: Armies::new(Default::default()),
            roster: Roster::default().seat().viewer(),
            counter_attacks: Default::default(),
            cooldown: Default::default(),
            profiles: watch::channel(Default::default()).1,
        });
        let mut calls = Calls::new(
            LocalTasks::new(|task| {
                task.run();
            }),
            tab.clone(),
        );
        let run = RunId(12);
        for request in [
            json!({"domain":"settings","op":"update","hidePlayers":true}),
            json!({"domain":"autoRelogin","op":"update","enabled":true}),
            json!({"domain":"questRegistry","op":"register","quests":[{"questId":17}]}),
            json!({"domain":"dropRegistry","op":"unregister","items":["Gem"]}),
            json!({"domain":"boostRegistry","op":"configure","enabled":true}),
        ] {
            let (commands, reply) = mpsc::channel();
            let call = Call {
                run: ScriptRun::Skua(run),
                id: CallId(1),
                request: serde_json::from_value(request).unwrap(),
                reply: Replier::new(CallId(1), commands),
            };
            calls.handle(ToPlayer::Call(call), |call, state| {
                answer(session.clone(), state, call)
            });
            assert!(matches!(
                reply.try_recv(),
                Ok(Command::Reply { reply: Ok(_), .. })
            ));
        }
        tab.update_auto_relogin(|settings| settings.retries = 7);
        calls.handle(ToPlayer::Ended(RunId(11)), |_, _| async { unreachable!() });
        assert!(tab.game_settings().hide_players && tab.auto_relogin().enabled);
        assert!(tab.drops().items.is_empty() && tab.boosts().config.enabled);
        assert_eq!(tab.quests().quests[0].quest_id, 17);
        calls.handle(ToPlayer::Ended(run), |_, _| async { unreachable!() });
        assert!(!tab.game_settings().hide_players && !tab.auto_relogin().enabled);
        assert_eq!(tab.auto_relogin().retries, 7);
        assert_eq!(json!(tab.drops().items), json!(["Gem"]));
        assert!(tab.quests().quests.is_empty() && !tab.boosts().config.enabled);
    }

    struct Dropped(Rc<Cell<bool>>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    fn call(run: u64, id: u64) -> (ToPlayer, mpsc::Receiver<Command>) {
        let (commands, replies) = mpsc::channel();
        let message = ToPlayer::Call(Call {
            run: ScriptRun::Mira(RunId(run)),
            id: CallId(id),
            request: ScriptRequest::Player(player::Request::Hp),
            reply: Replier::new(CallId(id), commands),
        });
        (message, replies)
    }

    fn start(calls: &mut Calls, message: ToPlayer) -> Rc<Cell<bool>> {
        let dropped = Rc::new(Cell::new(false));
        let guard = Dropped(dropped.clone());
        calls.handle(message, |call, _| async move {
            let _guard = guard;
            let _call = call;
            std::future::pending::<()>().await;
        });
        dropped
    }

    #[test]
    fn script_requests_reject_unknown_fields_and_invalid_registrations() {
        for request in [
            json!({ "domain": "autoRelogin", "op": "update", "delay": 3 }),
            json!({ "domain": "scriptOptions", "op": "update", "stalled": { "enabled": true } }),
            json!({ "domain": "scriptOptions", "op": "update", "stalled": { "action": "reboot" } }),
            json!({ "domain": "settings", "op": "update", "temporary": true, "walk": 14 }),
            json!({ "domain": "dropRegistry", "op": "register", "temporary": true, "items": [1] }),
            json!({ "domain": "questRegistry", "op": "register", "temporary": true, "quests": [7] }),
            json!({ "domain": "boostRegistry", "op": "configure", "temporary": true, "acceptRewards": false }),
            json!({ "domain": "questRegistry", "op": "configure", "temporary": "yes" }),
            json!({ "domain": "dropRegistry", "op": "unregister", "items": [], "temporary": true }),
        ] {
            assert!(
                serde_json::from_value::<ScriptRequest>(request.clone()).is_err(),
                "{request}"
            );
        }
    }

    #[test]
    fn completed_calls_are_released_without_waiting_for_another_call() {
        let (schedule, ready) = mpsc::channel();
        let mut calls = Calls::new(
            LocalTasks::new(move |task| schedule.send(task).unwrap()),
            Automation::default(),
        );
        let mut queued = Vec::new();
        for id in 0..64 {
            let (message, replies) = call(1, id);
            calls.handle(message, |call, _| async move {
                call.reply.send(Ok(json!(id)));
            });
            queued.push((id, ready.try_recv().unwrap(), replies));
        }
        while let Some((id, task, replies)) = queued.pop() {
            task.run();
            let Ok(Command::Reply { id: replied, reply }) = replies.try_recv() else {
                panic!("expected a reply");
            };
            assert_eq!(replied, CallId(id));
            assert_eq!(reply, Ok(json!(id)));
            assert_eq!(calls.runs[&RunId(1)].tasks.borrow().len(), queued.len());
        }
        assert!(ready.try_recv().is_err());
    }

    #[tokio::test]
    async fn cancelling_an_acquisition_after_commit_releases_only_that_acquisition() {
        use crate::{
            bridge::{Events, Value},
            domain::{roster::Roster, testing::FakeLoader},
        };

        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("solo.yaml"), "players: [me]\nroom: 7\n").unwrap();
        let armies = Armies::new(folder.path().to_owned());
        let loader = Rc::new(FakeLoader::new(|callback, _| {
            Ok(match callback {
                "flash.getGameObjectS" => Value::from("\"me\""),
                "auth.isLoggedIn" => Value::Bool(true),
                "world.findMonster" => crate::bridge::from_json(json!({
                    "monMapId": 7, "name": "Boss", "cell": "r1", "hp": 100, "state": 1
                })),
                other => panic!("unexpected game call {other}"),
            })
        }));
        let events = Rc::new(Events::default());
        let (schedule, ready) = mpsc::channel();
        let local = LocalTasks::new(move |task| schedule.send(task).unwrap());
        let mut calls = Calls::new(local.clone(), Automation::default());
        let run = RunId(1);
        let cancel = |calls: &mut Calls, id| {
            calls.handle(ToPlayer::Cancel { run, id }, |_, _| async {
                unreachable!()
            });
        };
        let mut last_id = 0;
        let mut acquire = |calls: &mut Calls, request: &ScriptRequest| {
            last_id += 1;
            let id = CallId(last_id);
            let (commands, replies) = mpsc::channel();
            let call = Call {
                run: ScriptRun::Mira(run),
                id,
                request: request.clone(),
                reply: Replier::new(id, commands),
            };
            let (armies, loader, events) = (armies.clone(), loader.clone(), events.clone());
            calls.handle(ToPlayer::Call(call), |call, state| async move {
                let subscribe = |wants: fn(&crate::bridge::Event) -> bool| events.subscribe(wants);
                let result = match call.request {
                    ScriptRequest::Army(request) => {
                        army::serve(
                            &armies,
                            &loader,
                            subscribe,
                            run,
                            &state.army,
                            call.id,
                            request,
                        )
                        .await
                    }
                    ScriptRequest::Follow(request) => {
                        follow::serve(
                            &loader,
                            subscribe,
                            &Roster::default().seat().viewer(),
                            &Logins::default(),
                            &state.following,
                            call.id,
                            request,
                        )
                        .await
                    }
                    _ => unreachable!(),
                };
                call.reply.send(result);
            });
            (id, replies)
        };
        let finish = |replies: mpsc::Receiver<Command>| {
            while !local.is_empty() {
                ready
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap()
                    .run();
            }
            let Command::Reply { reply, .. } = replies.try_recv().unwrap() else {
                unreachable!()
            };
            reply
        };
        for request in [
            json!({"domain":"follow", "op":"start", "username":"Leader"}),
            json!({"domain":"army", "op":"start", "name":"solo"}),
            json!({"domain":"army", "op":"rotate", "label":"heal", "players":[1]}),
            json!({"domain":"army", "op":"loopTaunt", "plan":[[{
                "target":"Boss", "players":[1], "on":{"type":"focus"}, "skips":false
            }]]}),
        ] {
            let request: ScriptRequest = serde_json::from_value(request).unwrap();
            let (aborted, reply) = acquire(&mut calls, &request);
            cancel(&mut calls, aborted);
            assert_eq!(finish(reply), Err(BridgeError::Stopped.into()));

            let (id, reply) = acquire(&mut calls, &request);
            let first = finish(reply).unwrap();
            cancel(&mut calls, id);
            let (_, retry) = acquire(&mut calls, &request);
            assert_eq!(finish(retry), Ok(first), "{request:?}");

            cancel(&mut calls, id);
            let (_, duplicate) = acquire(&mut calls, &request);
            assert!(finish(duplicate).is_err(), "{request:?}");
        }
        // Two starts each for follow and army (login and name), plus two taunt lookups.
        assert_eq!(loader.total_calls(), 10);
        assert_eq!(events.subscribers(), 2);
        calls.handle(ToPlayer::Ended(run), |_, _| async { unreachable!() });
        assert_eq!(events.subscribers(), 0);
        assert!(armies.start("solo", RunId(2), "me", None).await.is_ok());
    }

    #[test]
    fn ending_a_run_cancels_only_that_runs_calls() {
        let tab = Automation::default();
        let mut calls = Calls::new(
            LocalTasks::new(|task| {
                task.run();
            }),
            tab.clone(),
        );
        tab.update_game_settings_for_run(
            RunId(1),
            serde_json::from_value(json!({ "hidePlayers": true })).unwrap(),
        );
        let first = start(&mut calls, call(1, 1).0);
        let second = start(&mut calls, call(1, 2).0);
        let other = start(&mut calls, call(2, 1).0);
        calls.handle(
            ToPlayer::Cancel {
                run: RunId(1),
                id: CallId(2),
            },
            |_, _| async { unreachable!() },
        );
        assert!(!first.get() && second.get() && !other.get());
        assert!(tab.game_settings().hide_players);
        calls.handle(ToPlayer::Ended(RunId(1)), |_, _| async { unreachable!() });
        assert!(first.get() && !other.get());
        assert!(!tab.game_settings().hide_players);
    }

    #[test]
    fn a_panic_inside_a_call_leaves_stopping_the_script_to_the_player_exit() {
        let (message, replies) = call(1, 7);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _call = message;
            panic!("game call failed");
        }));
        assert!(result.is_err());
        assert!(matches!(
            replies.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn a_call_dropped_unanswered_replies_that_the_player_stopped() {
        let (message, replies) = call(1, 7);
        drop(message);
        let Ok(Command::Reply { id, reply }) = replies.try_recv() else {
            panic!("the dropped call replied");
        };
        assert_eq!(id, CallId(7));
        assert_eq!(reply, Err(BridgeError::Stopped.into()));
    }
}
