use std::{future::pending, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use super::scripts;
use crate::{
    bridge::{Event, Subscription},
    domain::{
        drops::DropItemPacket,
        inventory::AddItemsPacket,
        player::{GoldExpPacket, MoveToAreaPacket},
        quests::CompleteQuestPacket,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", expecting = "enum Action")]
pub(crate) enum WatchdogAction {
    Restart,
    Relogin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Rule {
    pub(crate) action: Option<WatchdogAction>,
    pub(crate) minutes: u32,
}

impl Rule {
    pub(crate) const MAX_MINUTES: u32 = 1440;

    pub(crate) const fn off(minutes: u32) -> Self {
        Self {
            action: None,
            minutes,
        }
    }

    pub(crate) fn normalized(self) -> Self {
        Self {
            minutes: self.minutes.clamp(1, Self::MAX_MINUTES),
            ..self
        }
    }

    fn armed(
        self,
        run: std::time::Instant,
        trigger: WatchdogTrigger,
        from: Instant,
    ) -> Option<(Instant, Fired)> {
        let action = self.action?;
        let after = Duration::from_secs(u64::from(self.minutes) * 60);
        Some((
            from + after,
            Fired {
                run,
                trigger,
                action,
                minutes: self.minutes,
            },
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchdogTrigger {
    Stalled,
    Elapsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fired {
    pub(crate) run: std::time::Instant,
    pub(crate) trigger: WatchdogTrigger,
    pub(crate) action: WatchdogAction,
    pub(crate) minutes: u32,
}

fn progress(event: &Event) -> bool {
    let Event::ExtensionResponse { packet } = event else {
        return false;
    };
    packet.is::<GoldExpPacket>()
        || packet.is::<DropItemPacket>()
        || packet.is::<AddItemsPacket>()
        || packet.is::<MoveToAreaPacket>()
        || packet
            .read::<CompleteQuestPacket>()
            .is_some_and(|completed| completed.success)
}

async fn progressed(events: Option<&Subscription>) {
    match events {
        Some(events) => drop(events.next().await),
        None => pending().await,
    }
}

pub(crate) async fn run(
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    mut settings: watch::Receiver<scripts::Settings>,
    mut started: watch::Receiver<Option<std::time::Instant>>,
    report: impl Fn(Fired),
) {
    loop {
        let run = *started.borrow_and_update();
        let open = match run {
            Some(run) => watch_run(run, &subscribe, &mut settings, &mut started, &report).await,
            None => started.changed().await.ok(),
        };
        if open.is_none() {
            return;
        }
    }
}

async fn watch_run(
    started: std::time::Instant,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    settings: &mut watch::Receiver<scripts::Settings>,
    run: &mut watch::Receiver<Option<std::time::Instant>>,
    report: &impl Fn(Fired),
) -> Option<()> {
    let mut last_progress = Instant::now();
    let mut fired = false;
    let mut events = None;
    loop {
        let rules = *settings.borrow_and_update();
        let watching = !fired && rules.stalled.action.is_some();
        if watching != events.is_some() {
            last_progress = Instant::now();
            events = watching.then(|| subscribe(progress));
        }
        let due = [
            rules
                .stalled
                .armed(started, WatchdogTrigger::Stalled, last_progress),
            rules.every.armed(
                started,
                WatchdogTrigger::Elapsed,
                Instant::from_std(started),
            ),
        ]
        .into_iter()
        .flatten()
        .filter(|_| !fired)
        .min_by_key(|(at, _)| *at);
        tokio::select! {
            changed = run.changed() => return changed.ok(),
            changed = settings.changed() => changed.ok()?,
            () = progressed(events.as_ref()) => last_progress = Instant::now(),
            () = sleep_until(due.map_or_else(Instant::now, |(at, _)| at)), if due.is_some() => {
                if let Some((_, fire)) = due {
                    fired = true;
                    report(fire);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::{Value, json};
    use tokio::{task::LocalSet, time::sleep};

    use super::*;
    use crate::bridge::Events;

    struct Watchdog {
        events: Rc<Events>,
        settings: watch::Sender<scripts::Settings>,
        started: watch::Sender<Option<std::time::Instant>>,
        fired: Rc<RefCell<Vec<Fired>>>,
    }

    impl Watchdog {
        fn start(
            stalled: Option<(WatchdogAction, u32)>,
            every: Option<(WatchdogAction, u32)>,
        ) -> Self {
            let rule = |rule: Option<(WatchdogAction, u32)>, default: Rule| match rule {
                Some((action, minutes)) => Rule {
                    action: Some(action),
                    minutes,
                },
                None => default,
            };
            let defaults = scripts::Settings::default();
            let (settings, rules) = watch::channel(scripts::Settings {
                stalled: rule(stalled, defaults.stalled),
                every: rule(every, defaults.every),
                ..defaults
            });
            let (started, receiver) = watch::channel(None);
            let events = Rc::new(Events::default());
            let fired = Rc::new(RefCell::new(Vec::new()));
            let (subscriber, reports) = (events.clone(), fired.clone());
            tokio::task::spawn_local(run(
                move |wants| subscriber.subscribe(wants),
                rules,
                receiver,
                move |fire| reports.borrow_mut().push(fire),
            ));
            Self {
                events,
                settings,
                started,
                fired,
            }
        }

        async fn start_script(&self) -> std::time::Instant {
            let started = Instant::now().into_std();
            self.resume(started).await;
            started
        }

        async fn resume(&self, started: std::time::Instant) {
            self.started.send_replace(Some(started));
            settle().await;
        }

        async fn pause(&self) {
            self.started.send_replace(None);
            settle().await;
        }

        fn publish(&self, body: &Value) {
            let packet = json!({ "type": "json", "dataObj": body });
            self.events.publish(&Event::ExtensionResponse {
                packet: packet.to_string().into(),
            });
        }

        async fn packet(&self, body: Value) {
            self.publish(&body);
            settle().await;
        }

        fn fired(&self) -> Vec<Fired> {
            self.fired.borrow().clone()
        }
    }

    async fn settle() {
        sleep(Duration::from_millis(1)).await;
    }

    async fn minutes(minutes: u64) {
        sleep(Duration::from_secs(minutes * 60)).await;
    }

    async fn seconds(seconds: u64) {
        sleep(Duration::from_secs(seconds)).await;
    }

    fn stalled(run: std::time::Instant, action: WatchdogAction, minutes: u32) -> Fired {
        Fired {
            run,
            trigger: WatchdogTrigger::Stalled,
            action,
            minutes,
        }
    }

    fn elapsed(run: std::time::Instant, action: WatchdogAction, minutes: u32) -> Fired {
        Fired {
            run,
            trigger: WatchdogTrigger::Elapsed,
            action,
            minutes,
        }
    }

    fn progress_packets() -> [Value; 5] {
        [
            json!({ "cmd": "addGoldExp", "intGold": 12, "intExp": 40, "typ": "m" }),
            json!({ "cmd": "dropItem", "items": { "5": { "ItemID": 5, "sName": "Gem" } } }),
            json!({ "cmd": "addItems", "items": { "88": { "ItemID": 5, "iQty": 1 } } }),
            json!({ "cmd": "ccqr", "QuestID": 7, "sName": "Hunt", "bSuccess": 1 }),
            json!({ "cmd": "moveToArea", "strMapName": "battleon" }),
        ]
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_run_fires_once_no_progress_arrives_for_its_minutes() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(Some((WatchdogAction::Restart, 15)), None);
                let started = watchdog.start_script().await;
                for packet in progress_packets() {
                    minutes(10).await;
                    watchdog.packet(packet).await;
                }
                minutes(10).await;
                watchdog
                    .packet(json!({ "cmd": "ccqr", "QuestID": 7, "bSuccess": 0 }))
                    .await;
                assert!(watchdog.fired().is_empty());
                seconds(4 * 60 + 55).await;
                assert!(watchdog.fired().is_empty());
                seconds(10).await;
                assert_eq!(
                    watchdog.fired(),
                    [stalled(started, WatchdogAction::Restart, 15)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_flood_of_progress_too_fast_to_read_still_counts() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(Some((WatchdogAction::Restart, 15)), None);
                let started = watchdog.start_script().await;
                minutes(10).await;
                for _ in 0..300 {
                    watchdog.publish(&progress_packets()[0]);
                }
                settle().await;
                minutes(14).await;
                assert!(watchdog.fired().is_empty());
                minutes(2).await;
                assert_eq!(
                    watchdog.fired(),
                    [stalled(started, WatchdogAction::Restart, 15)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_flood_of_refused_quest_turn_ins_is_not_progress() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(Some((WatchdogAction::Restart, 15)), None);
                let started = watchdog.start_script().await;
                minutes(10).await;
                for _ in 0..300 {
                    watchdog.publish(&json!({ "cmd": "ccqr", "QuestID": 7, "bSuccess": 0 }));
                }
                settle().await;
                minutes(6).await;
                assert_eq!(
                    watchdog.fired(),
                    [stalled(started, WatchdogAction::Restart, 15)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_timer_fires_its_minutes_after_the_start_even_with_steady_progress() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(
                    Some((WatchdogAction::Restart, 15)),
                    Some((WatchdogAction::Relogin, 30)),
                );
                let started = watchdog.start_script().await;
                for _ in 0..5 {
                    minutes(5).await;
                    watchdog.packet(progress_packets()[0].clone()).await;
                }
                seconds(4 * 60 + 55).await;
                assert!(watchdog.fired().is_empty());
                seconds(10).await;
                assert_eq!(
                    watchdog.fired(),
                    [elapsed(started, WatchdogAction::Relogin, 30)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_listens_for_packets_only_while_a_script_runs_with_the_stalled_rule_on() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(
                    Some((WatchdogAction::Restart, 15)),
                    Some((WatchdogAction::Restart, 30)),
                );
                settle().await;
                assert_eq!(watchdog.events.subscribers(), 0);
                minutes(180).await;
                assert!(watchdog.fired().is_empty(), "nothing runs");

                watchdog.start_script().await;
                assert_eq!(watchdog.events.subscribers(), 1);
                watchdog
                    .settings
                    .send_modify(|rules| rules.stalled.action = None);
                settle().await;
                assert_eq!(watchdog.events.subscribers(), 0);
                watchdog
                    .settings
                    .send_modify(|rules| rules.stalled.action = Some(WatchdogAction::Restart));
                settle().await;
                assert_eq!(watchdog.events.subscribers(), 1);
                watchdog.pause().await;
                assert_eq!(watchdog.events.subscribers(), 0);
                minutes(180).await;
                assert!(watchdog.fired().is_empty(), "the run ended first");
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_settings_change_mid_run_keeps_the_start_and_last_progress() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(Some((WatchdogAction::Restart, 60)), None);
                let started = watchdog.start_script().await;
                minutes(10).await;
                watchdog.settings.send_modify(|rules| {
                    rules.stalled = Rule {
                        action: Some(WatchdogAction::Relogin),
                        minutes: 15,
                    }
                });
                seconds(4 * 60 + 55).await;
                assert!(watchdog.fired().is_empty());
                seconds(10).await;
                assert_eq!(
                    watchdog.fired(),
                    [stalled(started, WatchdogAction::Relogin, 15)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn each_run_reports_at_most_once_and_names_its_run() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(
                    Some((WatchdogAction::Restart, 10)),
                    Some((WatchdogAction::Relogin, 10)),
                );
                let runs = |watchdog: &Watchdog| {
                    watchdog
                        .fired()
                        .iter()
                        .map(|fired| fired.run)
                        .collect::<Vec<_>>()
                };
                let first = watchdog.start_script().await;
                minutes(11).await;
                assert_eq!(runs(&watchdog), [first]);
                minutes(120).await;
                assert_eq!(runs(&watchdog), [first]);

                let second = watchdog.start_script().await;
                minutes(11).await;
                assert_eq!(
                    runs(&watchdog),
                    [first, second],
                    "the next run started at once"
                );
                watchdog.pause().await;
                let third = watchdog.start_script().await;
                minutes(11).await;
                assert_eq!(runs(&watchdog), [first, second, third]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_keeps_the_timer_and_restarts_the_stall_clock() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(
                    Some((WatchdogAction::Relogin, 5)),
                    Some((WatchdogAction::Restart, 10)),
                );
                let started = watchdog.start_script().await;
                minutes(4).await;
                watchdog.pause().await;
                minutes(3).await;
                assert!(watchdog.fired().is_empty(), "nothing fires while paused");
                watchdog.resume(started).await;
                seconds(2 * 60 + 55).await;
                assert!(watchdog.fired().is_empty(), "the stall clock began again");
                seconds(10).await;
                assert_eq!(
                    watchdog.fired(),
                    [elapsed(started, WatchdogAction::Restart, 10)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_past_its_timer_fires_as_soon_as_it_resumes() {
        LocalSet::new()
            .run_until(async {
                let watchdog = Watchdog::start(None, Some((WatchdogAction::Restart, 10)));
                let started = watchdog.start_script().await;
                minutes(8).await;
                watchdog.pause().await;
                minutes(30).await;
                assert!(watchdog.fired().is_empty());
                watchdog.resume(started).await;
                assert_eq!(
                    watchdog.fired(),
                    [elapsed(started, WatchdogAction::Restart, 10)]
                );
            })
            .await;
    }
}
