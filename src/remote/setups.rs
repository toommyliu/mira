use std::{
    collections::VecDeque,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gpui::{App, AsyncApp, Task};
use serde::Deserialize;

use super::{RemoteService, commands::Refusal, devices::DeviceId};
use crate::{
    accounts::{AccountsStore, setups::SetupId},
    fleet::commands::{self, Attention, SavedSetup, SetupLaunchRequest, Unstarted},
    tabs::setup::{BusyMembers, DispatchOutcome},
};

const CONFIRMATION_LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_CONFIRMATIONS: usize = 64;

struct Confirmation {
    token: String,
    device: DeviceId,
    setup: SetupId,
    busy: BusyMembers,
    at: Instant,
    claim: Weak<()>,
}

struct Claim {
    token: String,
    busy: BusyMembers,
    _held: Rc<()>,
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
            claim: Weak::new(),
        });
        token
    }

    fn claim(
        &mut self,
        token: String,
        device: &DeviceId,
        setup: SetupId,
        now: Instant,
    ) -> Option<Claim> {
        self.expire(now);
        let confirmation = self.0.iter_mut().find(|pending| {
            pending.claim.strong_count() == 0
                && pending.token == token
                && pending.device == *device
                && pending.setup == setup
        })?;
        let held = Rc::new(());
        confirmation.claim = Rc::downgrade(&held);
        Some(Claim {
            token,
            busy: confirmation.busy.clone(),
            _held: held,
        })
    }

    fn spend(&mut self, claim: Claim) {
        self.0.retain(|pending| pending.token != claim.token);
    }

    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|pending| now.duration_since(pending.at) < CONFIRMATION_LIFETIME);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Conflicts {
    Replace,
    Enqueue,
    Skip,
}

pub(super) fn refuse(
    unstarted: Unstarted,
    device: &DeviceId,
    id: SetupId,
    cx: &mut App,
) -> Refusal {
    match unstarted {
        Unstarted::Withdrawn => Refusal::Revoked,
        Unstarted::Unreadable => Refusal::Unreadable,
        Unstarted::Gone => Refusal::SetupGone,
        Unstarted::NoScript => Refusal::NoScript,
        Unstarted::NoMembers => Refusal::NoMembers,
        Unstarted::PlayersFailed => Refusal::PlayersFailed,
        Unstarted::DotnetUnavailable { .. } => Refusal::DotnetUnavailable,
        Unstarted::ScriptBroken(_) => Refusal::Broken,
        Unstarted::NeedsInputs(_) => Refusal::Inputs,
        Unstarted::InputsUnreadable(_) => Refusal::InputsUnreadable,
        Unstarted::Conflicts(busy) => {
            let names = busy.names();
            let now = cx.background_executor().now();
            let confirmations = &mut cx.global_mut::<RemoteService>().confirmations;
            let confirm = confirmations.issue(device.clone(), id, busy, now);
            Refusal::Conflicts { names, confirm }
        }
    }
}

pub(super) async fn start(
    device: &DeviceId,
    id: SetupId,
    name: &str,
    conflicts: Option<Conflicts>,
    confirm: Option<String>,
    cx: &mut AsyncApp,
) -> Result<Task<DispatchOutcome>, Refusal> {
    let claim = confirm
        .filter(|_| conflicts == Some(Conflicts::Replace))
        .and_then(|token| {
            cx.update(|cx| {
                let now = cx.background_executor().now();
                let confirmations = &mut cx.global_mut::<RemoteService>().confirmations;
                confirmations.claim(token, device, id, now)
            })
        });
    let started = commands::start_setup(
        SetupLaunchRequest {
            setup: SavedSetup::Displayed { id, name },
            conflicts: match conflicts {
                None | Some(Conflicts::Replace) => {
                    claim.as_ref().map_or(commands::Conflicts::Ask, |claim| {
                        commands::Conflicts::Confirmed(claim.busy.clone())
                    })
                }
                Some(Conflicts::Enqueue) => commands::Conflicts::Enqueue,
                Some(Conflicts::Skip) => commands::Conflicts::Skip,
            },
            attention: Attention::Front,
        },
        |_| true,
        cx,
    )
    .await;
    cx.update(|cx| {
        if let Some(claim) = claim {
            cx.global_mut::<RemoteService>().confirmations.spend(claim);
        }
        started.map_err(|unstarted| refuse(unstarted, device, id, cx))
    })
}

pub(super) async fn stop(
    device: &DeviceId,
    id: SetupId,
    name: &str,
    cx: &mut AsyncApp,
) -> Result<(), Refusal> {
    let _ = AccountsStore::sync(cx).await;
    cx.update(|cx| {
        let setup = SavedSetup::Displayed { id, name }
            .resolve(cx)
            .cloned()
            .map_err(|unstarted| refuse(unstarted, device, id, cx))?;
        commands::stop_setup(&setup, cx);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        path::{Path, PathBuf},
    };

    use gpui::{Global, TestAppContext};
    use serde_json::json;
    use tokio::sync::oneshot;

    use super::*;
    use crate::{
        accounts::{
            self, AccountId,
            setups::{Setup, Step},
        },
        remote::{
            self,
            commands::{Sent, start_setup, start_setup_as, stop_setup},
        },
        tabs::{
            access::{PendingRuns, Validation},
            jobs::{BatchMode, ScriptPhase},
            presence::{Presence, fixtures::online},
            registry::TabRegistry,
        },
    };

    const PHONE: [(&str, &str, u64); 1] = [("Phone", "https://phone.test", 0)];
    const MEMBERS: [&str; 2] = ["main", "alt2"];
    const FARM: (u128, &str) = (1, "Farm");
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
    struct Dispatched {
        sent: Vec<(BatchMode, Vec<AccountId>)>,
        opening: Option<oneshot::Receiver<()>>,
        opened: usize,
    }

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
                        let dispatched = cx.global_mut::<Dispatched>();
                        dispatched.sent.push((dispatch.mode, accounts));
                        let Some(opening) = dispatched.opening.take() else {
                            return Task::ready(DispatchOutcome::Reached);
                        };
                        cx.spawn(async move |cx| {
                            let _ = opening.await;
                            cx.update(|cx| cx.global_mut::<Dispatched>().opened += 1);
                            DispatchOutcome::Reached
                        })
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

        fn request(
            &mut self,
            paired: usize,
            (id, name): (u128, &str),
            conflicts: Option<Conflicts>,
            confirm: Option<&str>,
        ) -> Sent {
            let id = SetupId::numbered(id);
            self.cx
                .update(|cx| start_setup_as(paired, id, name, conflicts, confirm, cx))
        }

        fn send(
            &mut self,
            paired: usize,
            setup: (u128, &str),
            conflicts: Option<Conflicts>,
            confirm: Option<&str>,
        ) -> Result<(), Refusal> {
            let mut sent = self.request(paired, setup, conflicts, confirm);
            self.cx.run_until_parked();
            sent.refusal().unwrap()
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
            asked(self.send(0, FARM, None, None))
        }

        fn replaces(&mut self, confirm: &str) -> Result<(), Refusal> {
            self.send(0, FARM, Some(Conflicts::Replace), Some(confirm))
        }

        fn dispatched(&mut self) -> Vec<(BatchMode, Vec<AccountId>)> {
            self.cx
                .update(|cx| std::mem::take(&mut cx.global_mut::<Dispatched>().sent))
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

    fn everyone(mode: BatchMode) -> Vec<(BatchMode, Vec<AccountId>)> {
        vec![(mode, MEMBERS.map(AccountId::of).to_vec())]
    }

    #[gpui::test]
    fn a_confirmed_dashboard_start_replaces_the_work_it_asked_about(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (names, confirm) = farm.asks();
        assert_eq!(names, ["main"]);
        assert_eq!(farm.dispatched(), []);

        assert_eq!(farm.replaces(&confirm), Ok(()));
        assert_eq!(farm.dispatched(), everyone(BatchMode::Replace));
    }

    #[gpui::test]
    fn a_dashboard_start_beside_busy_accounts_queues_or_skips_without_a_prompt(
        cx: &mut TestAppContext,
    ) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        assert_eq!(farm.send(0, FARM, Some(Conflicts::Enqueue), None), Ok(()));
        assert_eq!(farm.dispatched(), everyone(BatchMode::Enqueue));

        assert_eq!(farm.send(0, FARM, Some(Conflicts::Skip), None), Ok(()));
        let idle = vec![AccountId::of("alt2")];
        assert_eq!(farm.dispatched(), [(BatchMode::Enqueue, idle)]);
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
            assert_eq!(farm.dispatched(), everyone(BatchMode::Replace));
            drop(farm);
            cx.quit();
        }
    }

    #[gpui::test]
    fn a_confirmation_works_once_for_the_device_and_setup_it_was_given_to(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (_, confirm) = farm.asks();
        let replace = Some(Conflicts::Replace);

        for refused in [
            farm.send(0, FARM, replace, None),
            farm.send(0, FARM, replace, Some("unknown")),
            farm.send(1, FARM, replace, Some(&confirm)),
            farm.send(0, (2, "Daily"), replace, Some(&confirm)),
        ] {
            let (names, fresh) = asked(refused);
            assert_eq!(names, ["main"]);
            assert_ne!(fresh, confirm);
        }
        assert_eq!(farm.dispatched(), []);

        assert_eq!(farm.replaces(&confirm), Ok(()));
        assert_eq!(farm.dispatched(), everyone(BatchMode::Replace));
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
        assert_eq!(farm.dispatched(), everyone(BatchMode::Replace));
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
        assert_eq!(farm.dispatched(), everyone(BatchMode::Enqueue));
    }

    #[gpui::test]
    fn an_add_to_queue_that_timed_out_never_runs_beside_its_retry(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        for times_out_as_the_wait_ends in [false, true] {
            let earlier = farm.validates("main");
            let mut timed_out = farm.request(0, FARM, Some(Conflicts::Enqueue), None);
            farm.cx.run_until_parked();
            assert_eq!(timed_out.reply(), None);
            assert!(farm.waits("alt2"));

            drop(timed_out);
            if !times_out_as_the_wait_ends {
                farm.cx.run_until_parked();
                assert!(!farm.waits("alt2"));
            }
            let mut retry = farm.request(0, FARM, Some(Conflicts::Enqueue), None);
            drop(earlier);
            farm.cx.run_until_parked();
            assert_eq!(retry.reply(), Some(Ok(())));
            assert_eq!(
                farm.dispatched(),
                everyone(BatchMode::Enqueue),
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
            let replace = Some(Conflicts::Replace);
            let mut timed_out = farm.request(0, FARM, replace, Some(&confirm));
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
            assert_eq!(farm.dispatched(), everyone(BatchMode::Replace));
        }
    }

    #[gpui::test]
    fn a_start_from_a_device_revoked_while_it_waits_never_runs(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (_, confirm) = farm.asks();
        let earlier = farm.validates("main");
        let replace = Some(Conflicts::Replace);
        let mut sent = farm.request(0, FARM, replace, Some(&confirm));
        farm.cx.run_until_parked();
        assert_eq!(sent.reply(), None);
        assert!(farm.waits("alt2"));

        farm.cx.update(|cx| {
            let phone = remote::paired(cx)[0].id.clone();
            remote::revoke(Some(phone), cx);
        });
        drop(earlier);
        farm.cx.run_until_parked();
        assert_eq!(sent.reply(), Some(Err("Revoked".into())));
        assert_eq!(farm.dispatched(), []);
        assert!(!farm.waits("alt2"));
    }

    #[gpui::test]
    fn viewers_hear_when_a_start_that_timed_out_stops_waiting(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        let _earlier = farm.validates("main");
        let shown = Rc::new(Cell::new(false));
        let _viewer = farm.cx.update(|cx| {
            let shown = shown.clone();
            cx.observe_global::<PendingRuns>(move |cx| {
                let alt = AccountId::of("alt2");
                shown.set(PendingRuns::pending_script(&alt, cx).is_some());
            })
        });
        let timed_out = farm.request(0, FARM, None, None);
        farm.cx.run_until_parked();
        assert!(shown.get());
        drop(timed_out);
        farm.cx.run_until_parked();
        assert!(!shown.get());
    }

    #[gpui::test]
    fn a_start_that_timed_out_while_its_client_opens_still_finishes(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        let (opened, opening) = oneshot::channel();
        farm.cx
            .update(|cx| cx.global_mut::<Dispatched>().opening = Some(opening));
        let mut timed_out = farm.request(0, FARM, None, None);
        farm.cx.run_until_parked();
        assert_eq!(timed_out.reply(), None);
        assert_eq!(farm.dispatched(), everyone(BatchMode::Enqueue));

        drop(timed_out);
        farm.cx.run_until_parked();
        opened.send(()).unwrap();
        farm.cx.run_until_parked();
        assert_eq!(farm.cx.read(|cx| cx.global::<Dispatched>().opened), 1);
    }

    #[gpui::test]
    fn a_confirmation_in_use_cannot_be_used_again(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        farm.runs("main", "/s/other.ts");
        let (_, confirm) = farm.asks();
        let earlier = farm.validates("main");
        let [mut first, mut second] =
            [(); 2].map(|()| farm.request(0, FARM, Some(Conflicts::Replace), Some(&confirm)));
        farm.cx.run_until_parked();
        assert_eq!((first.reply(), second.reply()), (None, None));

        drop(earlier);
        farm.cx.run_until_parked();
        assert_eq!(first.reply(), Some(Ok(())));
        asked(second.refusal().unwrap());
        assert_eq!(farm.dispatched(), everyone(BatchMode::Replace));
    }

    #[gpui::test]
    fn a_stop_that_timed_out_leaves_a_later_start_alone(cx: &mut TestAppContext) {
        let mut farm = Farm::open(cx);
        for timed_out in [true, false] {
            let mut stop = Some(
                farm.cx
                    .update(|cx| stop_setup(SetupId::numbered(1), "Farm", cx)),
            );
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
        cx: &mut TestAppContext,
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
            remote::fake(&folder, &PHONE, None, None, cx);
        });
        let start = |id, name: &str, cx: &mut TestAppContext| {
            let mut sent = cx.update(|cx| start_setup(SetupId::numbered(id), name, cx));
            cx.run_until_parked();
            sent.refusal().unwrap()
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
            let cx = TestAppContext::single();
            let folder = crate::test_support::scratch(&format!("remote-setups-{name}-{moment}"));
            let hunt = folder.join("hunt.ts");
            std::fs::write(&hunt, "export default function* () {}").unwrap();
            save_setups(&folder, &[(1, "Hunt", vec![hunt])]);
            let mut sent = cx.update(|cx| {
                crate::script_inputs::init(folder.join("script-inputs.json"), cx);
                remote::fake(&folder, &PHONE, None, None, cx);
                start_setup(SetupId::numbered(1), "Hunt", cx)
            });
            for _ in 0..moment {
                assert!(cx.executor().tick());
            }
            let started = sent.refusal();
            if started.is_none() {
                edit(&folder);
                cx.update(AccountsStore::reload);
                cx.run_until_parked();
                assert_eq!(
                    sent.refusal().unwrap().as_ref(),
                    Err(&refusal),
                    "edited after {moment} ticks"
                );
            }
            cx.quit();
            std::fs::remove_dir_all(&folder).unwrap();
            if let Some(started) = started {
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
            Refusal::SetupGone,
        );
    }

    #[test]
    fn a_setup_renamed_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "renamed",
            |folder| save_setups(folder, &[(1, "Boss", vec![folder.join("hunt.ts")])]),
            Refusal::SetupGone,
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
}
