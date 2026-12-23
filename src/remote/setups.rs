#[cfg(test)]
use std::path::Path;
use std::{
    collections::VecDeque,
    pin::pin,
    time::{Duration, Instant},
};

use futures::future::{Either, select};
use gpui::{App, AsyncApp, SharedString, Task};
use serde::Serialize;
use tokio::sync::oneshot;

use super::{RemoteService, devices::DeviceId, now};
use crate::{
    accounts::{AccountsStore, setups::SetupId},
    fleet::{
        commands::{self, Attention, SavedSetup, SetupLaunchRequest, Unstarted},
        view::SetupView,
    },
    tabs::{
        access::PendingRuns,
        setup::{BusyMembers, DispatchOutcome},
    },
};

const CONFIRMATION_LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_CONFIRMATIONS: usize = 64;

struct Confirmation {
    token: String,
    device: DeviceId,
    setup: SetupId,
    busy: BusyMembers,
    at: Instant,
    claimed: bool,
}

#[derive(Default)]
pub(super) struct Confirmations(VecDeque<Confirmation>);

impl Confirmations {
    fn issue(
        &mut self,
        device: DeviceId,
        setup: SetupId,
        busy: BusyMembers,
        now: Instant,
    ) -> String {
        self.expire(now);
        if self.0.len() == MAX_CONFIRMATIONS {
            self.0.pop_front();
        }
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).expect("the system random source works");
        let token = hex::encode(random);
        self.0.push_back(Confirmation {
            token: token.clone(),
            device,
            setup,
            busy,
            at: now,
            claimed: false,
        });
        token
    }

    fn claim(
        &mut self,
        token: &str,
        device: &DeviceId,
        setup: SetupId,
        now: Instant,
    ) -> Option<BusyMembers> {
        self.expire(now);
        let confirmation = self.0.iter_mut().find(|pending| {
            !pending.claimed
                && pending.token == token
                && pending.device == *device
                && pending.setup == setup
        })?;
        confirmation.claimed = true;
        Some(confirmation.busy.clone())
    }

    fn release(&mut self, token: &str) {
        if let Some(confirmation) = self.0.iter_mut().find(|pending| pending.token == token) {
            confirmation.claimed = false;
        }
    }

    fn spend(&mut self, token: &str) {
        self.0.retain(|pending| pending.token != token);
    }

    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|pending| now.duration_since(pending.at) < CONFIRMATION_LIFETIME);
    }
}

pub(super) enum Conflicts {
    Replace(String),
    Enqueue,
    Skip,
}

pub(super) enum Order {
    Start { conflicts: Option<Conflicts> },
    Stop,
}

pub(super) struct Command {
    pub(super) device: DeviceId,
    pub(super) id: SetupId,
    pub(super) name: String,
    pub(super) order: Order,
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Revoked,
    Gone,
    NoScript,
    NoMembers,
    PlayersFailed,
    Conflicts { names: Vec<String>, confirm: String },
    Broken,
    DotnetUnavailable,
    Inputs,
    InputsUnreadable,
    Window,
    Unreadable,
}

fn refuse(unstarted: Unstarted, device: &DeviceId, id: SetupId, cx: &mut App) -> Refusal {
    match unstarted {
        Unstarted::Withdrawn => Refusal::Revoked,
        Unstarted::Unreadable => Refusal::Unreadable,
        Unstarted::Gone => Refusal::Gone,
        Unstarted::NoScript => Refusal::NoScript,
        Unstarted::NoMembers => Refusal::NoMembers,
        Unstarted::PlayersFailed => Refusal::PlayersFailed,
        Unstarted::DotnetUnavailable { .. } => Refusal::DotnetUnavailable,
        Unstarted::ScriptBroken(_) => Refusal::Broken,
        Unstarted::Conflicts(busy) => {
            let names = busy.names();
            let now = cx.background_executor().now();
            let remote = cx.global_mut::<RemoteService>();
            let confirm = remote.confirmations.issue(device.clone(), id, busy, now);
            Refusal::Conflicts { names, confirm }
        }
        Unstarted::NeedsInputs(_) => Refusal::Inputs,
        Unstarted::InputsUnreadable(_) => Refusal::InputsUnreadable,
    }
}

pub(super) type Reply = oneshot::Sender<Result<(), Refusal>>;

pub(super) fn handle(command: Command, mut reply: Reply, cx: &mut App) {
    if !cx.has_global::<RemoteService>() {
        return;
    }
    cx.spawn(async move |cx| {
        let Some(dispatched) = dispatch_unless_abandoned(command, &mut reply, cx).await else {
            cx.update(PendingRuns::settle);
            return;
        };
        let done = match dispatched {
            Ok(reached) => match reached.await {
                DispatchOutcome::Reached | DispatchOutcome::Withdrawn => Ok(()),
                DispatchOutcome::Unreached => Err(Refusal::Window),
            },
            Err(refusal) => Err(refusal),
        };
        let _ = reply.send(done);
    })
    .detach();
}

async fn dispatch_unless_abandoned(
    command: Command,
    reply: &mut Reply,
    cx: &mut AsyncApp,
) -> Option<Result<Task<DispatchOutcome>, Refusal>> {
    let (claimed, confirmed) = cx.update(|cx| claim(&command, cx)).unzip();
    let dispatched = {
        let abandoned = pin!(reply.closed());
        let dispatched = pin!(dispatch(command, confirmed, cx));
        match select(abandoned, dispatched).await {
            Either::Left(_) => None,
            Either::Right((dispatched, _)) => Some(dispatched),
        }
    };
    if let Some(token) = claimed {
        cx.update(|cx| {
            let confirmations = &mut cx.global_mut::<RemoteService>().confirmations;
            if dispatched.is_some() {
                confirmations.spend(&token);
            } else {
                confirmations.release(&token);
            }
        });
    }
    dispatched
}

fn claim(command: &Command, cx: &mut App) -> Option<(String, BusyMembers)> {
    let Order::Start {
        conflicts: Some(Conflicts::Replace(token)),
    } = &command.order
    else {
        return None;
    };
    let now = cx.background_executor().now();
    let confirmations = &mut cx.global_mut::<RemoteService>().confirmations;
    let busy = confirmations.claim(token, &command.device, command.id, now)?;
    Some((token.clone(), busy))
}

async fn dispatch(
    command: Command,
    confirmed: Option<BusyMembers>,
    cx: &mut AsyncApp,
) -> Result<Task<DispatchOutcome>, Refusal> {
    let Command {
        device,
        id,
        name,
        order,
    } = command;
    let setup = SavedSetup::Displayed { id, name: &name };
    let conflicts = match order {
        Order::Stop => {
            let _ = AccountsStore::sync(cx).await;
            return cx.update(|cx| {
                stop(&device, setup, cx)
                    .map(|()| Task::ready(DispatchOutcome::Reached))
                    .map_err(|unstarted| refuse(unstarted, &device, id, cx))
            });
        }
        Order::Start { conflicts } => match conflicts {
            None => commands::Conflicts::Ask,
            Some(Conflicts::Replace(_)) => {
                confirmed.map_or(commands::Conflicts::Ask, commands::Conflicts::Confirmed)
            }
            Some(Conflicts::Enqueue) => commands::Conflicts::Enqueue,
            Some(Conflicts::Skip) => commands::Conflicts::Skip,
        },
    };
    commands::start_setup(
        SetupLaunchRequest {
            setup,
            conflicts,
            attention: Attention::Front,
        },
        |cx| holds(&device, cx),
        cx,
    )
    .await
    .map_err(|unstarted| cx.update(|cx| refuse(unstarted, &device, id, cx)))
}

fn stop(device: &DeviceId, setup: SavedSetup<'_>, cx: &mut App) -> Result<(), Unstarted> {
    if !holds(device, cx) {
        return Err(Unstarted::Withdrawn);
    }
    let setup = setup.resolve(cx)?.clone();
    commands::stop_setup(&setup, cx);
    Ok(())
}

fn holds(device: &DeviceId, cx: &App) -> bool {
    super::devices(cx).is_some_and(|devices| devices.holds(device, now()))
}

#[cfg(test)]
pub(crate) struct Sent(oneshot::Receiver<Result<(), Refusal>>);

#[cfg(test)]
impl Sent {
    pub(crate) fn reply(&mut self) -> Option<Result<(), String>> {
        let reply = self.0.try_recv().ok()?;
        Some(reply.map_err(|refusal| format!("{refusal:?}")))
    }
}

#[cfg(test)]
pub(crate) fn start_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    send(0, id, name, Order::Start { conflicts: None }, cx)
}

#[cfg(test)]
pub(crate) fn stop_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    send(0, id, name, Order::Stop, cx)
}

#[cfg(test)]
fn send(paired: usize, id: SetupId, name: &str, order: Order, cx: &mut App) -> Sent {
    let devices = super::devices(cx).expect("the remote is set up");
    let command = Command {
        device: devices.list(now())[paired].id.clone(),
        id,
        name: name.into(),
        order,
    };
    let (reply, replied) = oneshot::channel();
    handle(command, reply, cx);
    Sent(replied)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Row {
    id: SetupId,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<SharedString>,
    members: usize,
    running: usize,
    #[serde(skip_serializing_if = "is_zero")]
    waiting: usize,
    done: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

pub(super) fn rows(setups: &[SetupView]) -> Vec<Row> {
    setups
        .iter()
        .map(|view| Row {
            id: view.setup.id(),
            name: view.setup.name.clone(),
            script: view.summary.clone(),
            members: view.members.len(),
            running: view.running,
            waiting: view.waiting,
            done: view.done,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

    use gpui::{Global, Task, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::{
        accounts::{
            self, AccountId,
            setups::{Setup, Step},
        },
        fleet::view::MemberView,
        remote,
        tabs::{
            access::{PendingRuns, Validation},
            jobs::{BatchMode, ScriptPhase},
            presence::{MemberStatus, Presence, fixtures::online},
            registry::TabRegistry,
        },
    };

    const PHONE: [(&str, &str, u64); 1] = [("Phone", "https://phone.test", 0)];
    const MEMBERS: [&str; 2] = ["main", "alt2"];
    const NEEDS_KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#;

    fn save_setups(folder: &Path, setups: &[(u128, &str, Vec<PathBuf>)]) {
        std::fs::write(
            folder.join("accounts.json"),
            json!({ "accounts": MEMBERS.map(|name| {
                json!({ "name": name, "username": name, "password": "saved" })
            }) })
            .to_string(),
        )
        .unwrap();
        let setups = setups.iter().map(|(id, name, scripts)| {
            let queue = scripts.iter().map(Step::of).collect();
            Setup::new((*name).into(), MEMBERS.map(AccountId::of).to_vec(), queue)
                .with_id(SetupId::numbered(*id))
        });
        accounts::write_setups(folder, setups.collect());
    }

    #[derive(Default)]
    struct Dispatched(Vec<(BatchMode, Vec<AccountId>)>);

    impl Global for Dispatched {}

    struct Farm<'a> {
        folder: PathBuf,
        working: Rc<RefCell<HashMap<AccountId, Presence>>>,
        cx: &'a mut TestAppContext,
    }

    impl<'a> Farm<'a> {
        fn open(cx: &'a mut TestAppContext) -> Self {
            let folder = crate::test_support::scratch("remote-setups-confirm");
            let hunt = folder.join("hunt.ts");
            std::fs::write(&hunt, "export default function* () {}").unwrap();
            save_setups(
                &folder,
                &[(1, "Farm", vec![hunt.clone()]), (2, "Daily", vec![hunt])],
            );
            let working = Rc::<RefCell<HashMap<AccountId, Presence>>>::default();
            cx.update(|cx| {
                cx.set_global(Dispatched::default());
                TabRegistry::bind_commands(
                    |dispatch, cx| {
                        let targets = dispatch.targets.iter();
                        let accounts = targets.map(|target| target.account.id()).collect();
                        let sent = &mut cx.global_mut::<Dispatched>().0;
                        sent.push((dispatch.mode, accounts));
                        Task::ready(DispatchOutcome::Reached)
                    },
                    |_, _| None,
                    |_, _| {},
                    cx,
                );
                let presences = working.clone();
                TabRegistry::supply_presences(
                    move |account| {
                        let working = presences.borrow().get(account).cloned();
                        working.unwrap_or(Presence::Closed(None))
                    },
                    cx,
                );
                crate::script_inputs::init(folder.join("script-inputs.json"), cx);
                let paired = [PHONE[0], ("Tablet", "https://tablet.test", 0)];
                remote::fake(&folder, &paired, None, None, cx);
            });
            Self {
                folder,
                working,
                cx,
            }
        }

        fn runs(&self, account: &str, script: &str) {
            let running = online(script, ScriptPhase::Running);
            let mut working = self.working.borrow_mut();
            working.insert(AccountId::of(account), running);
        }

        fn send(
            &mut self,
            paired: usize,
            (id, name): (u128, &str),
            conflicts: Option<Conflicts>,
        ) -> Result<(), Refusal> {
            let id = SetupId::numbered(id);
            let order = Order::Start { conflicts };
            let mut sent = self.cx.update(|cx| send(paired, id, name, order, cx));
            self.cx.run_until_parked();
            sent.0.try_recv().unwrap()
        }

        fn request(&mut self, order: Order) -> Sent {
            self.cx
                .update(|cx| send(0, SetupId::numbered(1), "Farm", order, cx))
        }

        fn validates(&mut self, account: &str) -> Validation {
            self.cx.update(|cx| {
                let runs = PendingRuns::edit(cx);
                let accepted = runs.accept();
                runs.validate(&AccountId::of(account), accepted)
            })
        }

        fn waits(&self, account: &str) -> bool {
            self.cx
                .read(|cx| PendingRuns::pending_script(&AccountId::of(account), cx).is_some())
        }

        fn asks(&mut self) -> (Vec<String>, String) {
            asked(self.send(0, (1, "Farm"), None))
        }

        fn replaces(&mut self, confirm: &str) -> Result<(), Refusal> {
            let conflicts = Some(Conflicts::Replace(confirm.into()));
            self.send(0, (1, "Farm"), conflicts)
        }

        fn dispatched(&mut self) -> Vec<(BatchMode, Vec<AccountId>)> {
            self.cx
                .update(|cx| std::mem::take(&mut cx.global_mut::<Dispatched>().0))
        }
    }

    impl Drop for Farm<'_> {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn asked(reply: Result<(), Refusal>) -> (Vec<String>, String) {
        match reply {
            Err(Refusal::Conflicts { names, confirm }) => (names, confirm),
            other => panic!("expected a prompt, got {other:?}"),
        }
    }

    fn replaced_everyone() -> Vec<(BatchMode, Vec<AccountId>)> {
        vec![(BatchMode::Replace, MEMBERS.map(AccountId::of).to_vec())]
    }

    #[gpui::test]
    fn a_confirmed_dashboard_start_replaces_the_work_it_asked_about(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (names, confirm) = farm.asks();
        assert_eq!(names, ["main"]);
        assert_eq!(farm.dispatched(), []);

        assert_eq!(farm.replaces(&confirm), Ok(()));
        assert_eq!(farm.dispatched(), replaced_everyone());
    }

    #[test]
    fn a_dashboard_start_asks_again_when_work_changed_since_its_prompt() {
        for (account, busy) in [("alt2", &["main", "alt2"][..]), ("main", &["main"])] {
            let mut cx = TestAppContext::single();
            let mut farm = Farm::open(&mut cx);
            farm.runs("main", "/s/other.ts");
            let (_, stale) = farm.asks();

            farm.runs(account, "/s/daily.ts");
            let (names, confirm) = asked(farm.replaces(&stale));
            assert_eq!(names, busy);
            assert_ne!(confirm, stale);
            assert_eq!(farm.dispatched(), [], "{account}");

            assert_eq!(farm.replaces(&confirm), Ok(()));
            assert_eq!(farm.dispatched(), replaced_everyone());
            drop(farm);
            cx.quit();
        }
    }

    #[gpui::test]
    fn a_confirmation_works_once_for_the_device_and_setup_it_was_given_to(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (_, confirm) = farm.asks();
        let replace = |confirm: &str| Some(Conflicts::Replace(confirm.into()));

        for refused in [
            farm.send(0, (1, "Farm"), replace("unknown")),
            farm.send(1, (1, "Farm"), replace(&confirm)),
            farm.send(0, (2, "Daily"), replace(&confirm)),
        ] {
            let (names, fresh) = asked(refused);
            assert_eq!(names, ["main"]);
            assert_ne!(fresh, confirm);
        }
        assert_eq!(farm.dispatched(), []);

        assert_eq!(farm.replaces(&confirm), Ok(()));
        assert_eq!(farm.dispatched(), replaced_everyone());
        asked(farm.replaces(&confirm));
        assert_eq!(farm.dispatched(), []);
    }

    #[gpui::test]
    fn a_confirmation_expires_after_ten_minutes(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        for (seconds, accepted) in [(599, true), (600, false)] {
            let (_, confirm) = farm.asks();
            farm.cx
                .executor()
                .advance_clock(Duration::from_secs(seconds));
            let reply = farm.replaces(&confirm);
            assert_eq!(reply.is_ok(), accepted, "{seconds}: {reply:?}");
            assert_eq!(!farm.dispatched().is_empty(), accepted);
        }
    }

    #[gpui::test]
    fn only_the_latest_64_prompts_can_be_confirmed(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let prompts: Vec<_> = (0..65).map(|_| farm.asks().1).collect();
        assert_eq!(farm.replaces(&prompts[1]), Ok(()));
        assert_eq!(farm.dispatched(), replaced_everyone());
        asked(farm.replaces(&prompts[0]));
        assert_eq!(farm.dispatched(), []);
    }

    #[gpui::test]
    fn turning_remote_access_off_forgets_its_prompts(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (_, confirm) = farm.asks();
        let settings = farm.folder.join("settings.json");
        let devices = farm.cx.update(|cx| {
            crate::settings::init(settings, cx);
            let devices = remote::devices(cx).unwrap();
            remote::sync(cx);
            devices
        });
        farm.cx.run_until_parked();
        farm.cx.update(|cx| {
            cx.global_mut::<RemoteService>().owner = remote::Owner::Ready(devices);
        });
        asked(farm.replaces(&confirm));
        assert_eq!(farm.dispatched(), []);
    }

    #[gpui::test]
    fn an_unknown_confirmation_starts_idle_members_without_replacing(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        assert_eq!(farm.replaces("unknown"), Ok(()));
        assert_eq!(
            farm.dispatched(),
            [(BatchMode::Enqueue, MEMBERS.map(AccountId::of).to_vec())]
        );
    }

    #[gpui::test]
    fn an_add_to_queue_that_timed_out_never_runs_beside_its_retry(cx: &mut TestAppContext) {
        let enqueue = || Order::Start {
            conflicts: Some(Conflicts::Enqueue),
        };
        let mut farm = Farm::open(cx);
        for times_out_as_the_wait_ends in [false, true] {
            let earlier = farm.validates("main");
            let mut timed_out = farm.request(enqueue());
            farm.cx.run_until_parked();
            assert_eq!(timed_out.reply(), None);
            assert!(farm.waits("alt2"));

            drop(timed_out);
            if !times_out_as_the_wait_ends {
                farm.cx.run_until_parked();
                assert!(!farm.waits("alt2"));
            }
            let mut retry = farm.request(enqueue());
            drop(earlier);
            farm.cx.run_until_parked();
            assert_eq!(retry.reply(), Some(Ok(())));
            assert_eq!(
                farm.dispatched(),
                [(BatchMode::Enqueue, MEMBERS.map(AccountId::of).to_vec())],
                "{times_out_as_the_wait_ends}"
            );
        }
    }

    #[gpui::test]
    fn a_replacement_that_timed_out_leaves_its_confirmation_for_the_retry(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        for times_out_while_it_waits in [false, true] {
            let (_, confirm) = farm.asks();
            let earlier = farm.validates("main");
            let conflicts = Some(Conflicts::Replace(confirm.clone()));
            let mut timed_out = farm.request(Order::Start { conflicts });
            if times_out_while_it_waits {
                farm.cx.run_until_parked();
                assert_eq!(timed_out.reply(), None);
            }
            drop(timed_out);
            farm.cx.run_until_parked();
            drop(earlier);
            farm.cx.run_until_parked();
            assert_eq!(farm.dispatched(), []);

            assert_eq!(farm.replaces(&confirm), Ok(()));
            assert_eq!(farm.dispatched(), replaced_everyone());
        }
    }

    #[gpui::test]
    fn a_confirmation_in_use_cannot_be_used_again(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (_, confirm) = farm.asks();
        let earlier = farm.validates("main");
        let [mut first, mut second] = [(); 2].map(|()| {
            let conflicts = Some(Conflicts::Replace(confirm.clone()));
            farm.request(Order::Start { conflicts })
        });
        farm.cx.run_until_parked();
        assert_eq!((first.reply(), second.reply()), (None, None));

        drop(earlier);
        farm.cx.run_until_parked();
        assert_eq!(first.reply(), Some(Ok(())));
        asked(second.0.try_recv().unwrap());
        assert_eq!(farm.dispatched(), replaced_everyone());
    }

    #[gpui::test]
    fn a_stop_that_timed_out_leaves_a_later_start_alone(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        for timed_out in [true, false] {
            let mut stop = Some(farm.request(Order::Stop));
            let _start = farm.validates("main");
            stop.take_if(|_| timed_out);
            farm.cx.run_until_parked();
            assert_eq!(farm.waits("main"), timed_out);
            if let Some(stop) = &mut stop {
                assert_eq!(stop.reply(), Some(Ok(())));
            }
        }
    }

    #[gpui::test]
    fn a_setup_whose_script_would_fail_to_start_is_refused_before_anything_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-setups");
        let script = |name: &str, source: &str| {
            let path = folder.join(name);
            std::fs::write(&path, source).unwrap();
            path
        };
        let broken = script("broken.ts", "Army.\nexport default function* () {}");
        let hunt = script("hunt.ts", NEEDS_KILLS);
        let daily = script("daily.ts", "export default function* () {}");
        save_setups(
            &folder,
            &[
                (1, "Broken", vec![broken.clone()]),
                (2, "Hunt", vec![hunt.clone()]),
                (3, "Later", vec![daily, broken]),
                (4, "Empty", vec![]),
            ],
        );
        cx.update(|cx| {
            crate::script_inputs::init(folder.join("script-inputs.json"), cx);
            crate::remote::fake(&folder, &PHONE, None, None, cx);
        });
        let start = |id, name: &str, cx: &mut gpui::TestAppContext| {
            let mut sent = cx.update(|cx| start_setup(SetupId::numbered(id), name, cx));
            cx.run_until_parked();
            sent.0.try_recv().unwrap()
        };

        assert_eq!(start(1, "Broken", cx), Err(Refusal::Broken));
        assert_eq!(start(2, "Hunt", cx), Err(Refusal::Inputs));
        assert_eq!(start(3, "Later", cx), Err(Refusal::Broken));
        assert_eq!(start(4, "Empty", cx), Err(Refusal::NoScript));
        cx.update(|cx| {
            let kills = json!({ "kills": 5 }).as_object().unwrap().clone();
            crate::script_inputs::save(&hunt, kills, cx);
        });
        assert_eq!(
            start(2, "Hunt", cx),
            Err(Refusal::Window),
            "a ready script reaches the start, which has no game client to open"
        );
        let damaged = folder.join("damaged.json");
        std::fs::write(&damaged, "{").unwrap();
        cx.update(|cx| crate::script_inputs::init(damaged, cx));
        assert_eq!(start(2, "Hunt", cx), Err(Refusal::InputsUnreadable));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn edited_at_each_moment_before_a_dashboard_start(
        name: &str,
        edit: impl Fn(&Path),
        refusal: Refusal,
    ) {
        for moment in 0.. {
            let cx = gpui::TestAppContext::single();
            let folder = crate::test_support::scratch(&format!("remote-setups-{name}-{moment}"));
            let hunt = folder.join("hunt.ts");
            std::fs::write(&hunt, "export default function* () {}").unwrap();
            save_setups(&folder, &[(1, "Hunt", vec![hunt])]);
            let mut replied = cx.update(|cx| {
                crate::script_inputs::init(folder.join("script-inputs.json"), cx);
                crate::remote::fake(&folder, &PHONE, None, None, cx);
                start_setup(SetupId::numbered(1), "Hunt", cx).0
            });
            for _ in 0..moment {
                assert!(cx.executor().tick());
            }
            let started = replied.try_recv();
            if started.is_err() {
                edit(&folder);
                cx.update(AccountsStore::reload);
                cx.run_until_parked();
                assert_eq!(
                    replied.try_recv().unwrap().as_ref(),
                    Err(&refusal),
                    "edited after {moment} ticks"
                );
            }
            cx.quit();
            std::fs::remove_dir_all(&folder).unwrap();
            if let Ok(started) = started {
                assert_eq!(started, Err(Refusal::Window));
                assert!(moment > 1);
                return;
            }
        }
    }

    #[test]
    fn a_setup_deleted_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "deleted",
            |folder| save_setups(folder, &[]),
            Refusal::Gone,
        );
    }

    #[test]
    fn a_setup_renamed_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "renamed",
            |folder| save_setups(folder, &[(1, "Boss", vec![folder.join("hunt.ts")])]),
            Refusal::Gone,
        );
    }

    #[test]
    fn a_setup_given_another_script_before_its_dashboard_start_checks_the_new_one() {
        edited_at_each_moment_before_a_dashboard_start(
            "rescripted",
            |folder| {
                let legion = folder.join("legion.ts");
                std::fs::write(&legion, NEEDS_KILLS).unwrap();
                save_setups(folder, &[(1, "Hunt", vec![legion])]);
            },
            Refusal::Inputs,
        );
    }

    #[gpui::test]
    fn a_setup_row_names_its_scripts_and_leaves_out_what_it_lacks(cx: &mut gpui::TestAppContext) {
        let setup = |id, name: &str, scripts: &[&str]| {
            let queue = scripts.iter().map(Step::of).collect();
            Setup::new(name.into(), vec![AccountId::of("main")], queue)
                .with_id(SetupId::numbered(id))
        };
        let setups = [
            setup(1, "Daily", &["/s/daily.ts"]),
            setup(2, "Farm", &["/s/hunt.ts", "/s/boss.ts", "/s/hunt.ts"]),
            setup(3, "Empty", &[]),
        ];
        let closed = MemberView {
            presence: Presence::Closed(None),
            status: MemberStatus::NotOpen,
        };
        let accounts = [(AccountId::of("main"), closed)].into();
        let rows =
            cx.update(|cx| rows(&setups.map(|setup| SetupView::read(&setup, &accounts, cx))));
        assert_eq!(
            serde_json::to_value(rows).unwrap(),
            json!([
                { "id": "00000000-0000-4000-8000-000000000001", "name": "Daily",
                  "script": "daily.ts", "members": 1, "running": 0, "done": 0 },
                { "id": "00000000-0000-4000-8000-000000000002", "name": "Farm",
                  "script": "hunt.ts + 2 more", "members": 1, "running": 0, "done": 0 },
                { "id": "00000000-0000-4000-8000-000000000003", "name": "Empty",
                  "members": 1, "running": 0, "done": 0 },
            ])
        );
    }
}
