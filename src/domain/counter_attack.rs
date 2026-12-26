use std::{
    cell::{Cell, RefCell},
    future::poll_fn,
    pin::pin,
    rc::{Rc, Weak},
    sync::LazyLock,
    task::{Poll, Waker},
    time::Duration,
};

use regex::Regex;
use tokio::time::Instant;

use super::{
    auras,
    combat::CtPacket,
    events::{GameEvent, GameEventKind, LocalPlayerIdentity, TargetType, targets},
    world::MonMapId,
};
use crate::bridge::{BridgeError, Event, Loader, UnboundedSubscription, packets::disconnected};

const GRACE: Duration = Duration::from_secs(7);
const LONGEST: Duration = Duration::from_secs(30);
const SUNS_HEAT: &str = "Sun's Heat";

struct Triggers {
    warnings: Vec<Regex>,
    monster_auras: Vec<Regex>,
}

static TRIGGERS: LazyLock<Triggers> = LazyLock::new(|| {
    let patterns = |sources: &[&str]| {
        sources
            .iter()
            .map(|source| Regex::new(&format!("(?i){source}")).expect("a valid trigger pattern"))
            .collect()
    };
    Triggers {
        warnings: patterns(&[r"prepares\s+a\s+counter\s+attack"]),
        monster_auras: patterns(&[r"\bcounter\b.*\battack\b"]),
    }
});

fn matches(patterns: &[Regex], text: &str) -> bool {
    patterns.iter().any(|pattern| pattern.is_match(text))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Signal {
    Begin {
        mon_map_id: MonMapId,
        lasts: Duration,
    },
    End {
        mon_map_id: MonMapId,
    },
    SelfAuraFaded,
    Reset,
}

pub(crate) fn wants(event: &Event) -> bool {
    match event {
        Event::Connection { .. } => true,
        Event::ExtensionResponse { packet } => {
            packet.is::<CtPacket>()
                || GameEventKind::MonsterRespawn.wants(event)
                || GameEventKind::MapJoined.wants(event)
        }
        _ => false,
    }
}

pub(crate) fn signals(event: &Event, me: &impl LocalPlayerIdentity) -> Vec<Signal> {
    let Event::ExtensionResponse { packet } = event else {
        return match event {
            Event::Connection { .. } => vec![Signal::Reset],
            _ => Vec::new(),
        };
    };
    let Some(fight) = packet.read::<CtPacket>() else {
        let mut read = Vec::new();
        GameEventKind::MonsterRespawn.read(event, me, &mut read);
        GameEventKind::MapJoined.read(event, me, &mut read);
        return read
            .into_iter()
            .filter_map(|event| match event {
                GameEvent::MonsterRespawn { mon_map_id } => Some(Signal::End { mon_map_id }),
                GameEvent::MapJoined { .. } => Some(Signal::Reset),
                _ => None,
            })
            .collect();
    };

    let mut signals = Vec::new();
    for (text, mon_map_id) in fight.messages() {
        if let Some(mon_map_id) = mon_map_id
            && matches(&TRIGGERS.warnings, text)
        {
            signals.push(Signal::Begin {
                mon_map_id,
                lasts: cast_time(&fight, mon_map_id) + GRACE,
            });
        }
    }
    for (kind, id, aura) in fight.auras(true) {
        if kind == TargetType::Monster && matches(&TRIGGERS.monster_auras, &aura.name) {
            signals.push(Signal::Begin {
                mon_map_id: MonMapId(id),
                lasts: seconds(aura.duration) + GRACE,
            });
        }
    }
    for (kind, id, aura) in fight.auras(false) {
        match kind {
            TargetType::Monster if matches(&TRIGGERS.monster_auras, &aura.name) => {
                signals.push(Signal::End {
                    mon_map_id: MonMapId(id),
                });
            }
            TargetType::Player
                if aura.name.eq_ignore_ascii_case(SUNS_HEAT) && me.user_id(packet) == Some(id) =>
            {
                signals.push(Signal::SelfAuraFaded);
            }
            _ => {}
        }
    }
    signals.extend(
        fight
            .deaths()
            .into_iter()
            .map(|mon_map_id| Signal::End { mon_map_id }),
    );
    signals
}

fn seconds(value: Option<f64>) -> Duration {
    value
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .map_or(Duration::ZERO, |seconds| {
            Duration::from_secs_f64(seconds.min(LONGEST.as_secs_f64()))
        })
}

fn cast_time(fight: &CtPacket, mon_map_id: MonMapId) -> Duration {
    let longest = fight
        .sara
        .iter()
        .flatten()
        .filter_map(|cast| cast.result.as_ref())
        .filter(|result| {
            targets(&result.caster).any(|target| target == (TargetType::Monster, mon_map_id.0))
        })
        .filter_map(|result| result.milliseconds)
        .fold(0.0, f64::max);
    seconds(Some(longest / 1000.0))
}

#[derive(Clone, Copy)]
pub(crate) enum CounterAttackChange {
    Start(MonMapId),
    Stop(MonMapId),
    Disconnected,
}

pub(crate) struct Observer {
    _events: Rc<UnboundedSubscription>,
    notify: Box<dyn Fn(usize, CounterAttackChange)>,
}

#[derive(Clone)]
pub(crate) struct CounterAttacks {
    state: Rc<RefCell<CounterAttackState>>,
}

struct CounterAttackState {
    processed: usize,
    first_warning: usize,
    subscribe: Box<dyn Fn() -> UnboundedSubscription>,
    events: Weak<UnboundedSubscription>,
    enabled: Option<Rc<UnboundedSubscription>>,
    waiting: Option<Waker>,
    countering: Vec<Hold>,
    observers: Vec<Weak<Observer>>,
    skills_held_since: Option<Instant>,
}

struct Hold {
    _events: Rc<UnboundedSubscription>,
    mon_map_id: MonMapId,
    since: Instant,
    until: Instant,
}

#[cfg(test)]
impl Default for CounterAttacks {
    fn default() -> Self {
        Self::new(true, || {
            crate::bridge::Events::default().subscribe_unbounded(wants)
        })
    }
}

impl CounterAttackState {
    fn recording(&self) -> bool {
        self.enabled.is_some() || self.observers.iter().any(|entry| entry.strong_count() > 0)
    }

    fn subscribe(&mut self) -> Rc<UnboundedSubscription> {
        if let Some(events) = self.events.upgrade() {
            if !self.recording() {
                self.first_warning = self.processed + events.pending() + 1;
            }
            return events;
        }
        self.first_warning = 0;
        let events = Rc::new((self.subscribe)());
        self.events = Rc::downgrade(&events);
        if let Some(waiting) = self.waiting.take() {
            waiting.wake();
        }
        events
    }

    fn end_where(&mut self, packet: usize, ended: impl Fn(&Hold) -> bool) {
        for hold in self.countering.extract_if(.., |hold| ended(hold)) {
            notify(
                &self.observers,
                packet,
                CounterAttackChange::Stop(hold.mon_map_id),
            );
        }
    }
}

fn notify(observers: &[Weak<Observer>], packet: usize, change: CounterAttackChange) {
    for observer in observers.iter().filter_map(Weak::upgrade) {
        (observer.notify)(packet, change);
    }
}

impl CounterAttacks {
    pub(crate) fn new(
        enabled: bool,
        subscribe: impl Fn() -> UnboundedSubscription + 'static,
    ) -> Self {
        let events = enabled.then(|| Rc::new(subscribe()));
        Self {
            state: Rc::new(RefCell::new(CounterAttackState {
                processed: 0,
                first_warning: 0,
                events: events.as_ref().map(Rc::downgrade).unwrap_or_default(),
                enabled: events,
                subscribe: Box::new(subscribe),
                waiting: None,
                countering: Vec::new(),
                observers: Vec::new(),
                skills_held_since: None,
            })),
        }
    }

    pub(crate) fn next_packet(&self) -> usize {
        let state = self.state.borrow();
        state.processed + state.events.upgrade().map_or(0, |events| events.pending()) + 1
    }

    async fn receive(&self) -> Event {
        poll_fn(|cx| {
            let mut state = self.state.borrow_mut();
            if let Some(events) = state.events.upgrade()
                && let Poll::Ready(event) = pin!(events.next()).poll(cx)
            {
                return Poll::Ready(event);
            }
            state.waiting = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    pub(crate) async fn next(&self) -> Event {
        let event = loop {
            tokio::select! {
                biased;
                event = self.receive() => break event,
                () = self.expire() => {}
            }
        };
        let mut state = self.state.borrow_mut();
        state.processed += 1;
        if disconnected(&event) {
            notify(
                &state.observers,
                state.processed,
                CounterAttackChange::Disconnected,
            );
        }
        event
    }

    pub(crate) fn observe(
        &self,
        observer: impl Fn(usize, CounterAttackChange) + 'static,
    ) -> Rc<Observer> {
        let mut state = self.state.borrow_mut();
        let observer = Rc::new(Observer {
            _events: state.subscribe(),
            notify: Box::new(observer),
        });
        state.observers.retain(|entry| entry.strong_count() > 0);
        state.observers.push(Rc::downgrade(&observer));
        observer
    }

    /// Skua pauses on the first counter and resumes when the last one ends.
    pub(crate) fn observe_active(&self, changed: impl Fn(bool) + 'static) -> Rc<Observer> {
        let count = {
            let mut state = self.state.borrow_mut();
            let packet = state.processed;
            let now = Instant::now();
            state.end_where(packet, |hold| hold.until <= now);
            Cell::new(state.countering.len())
        };
        changed(count.get() != 0);
        self.observe(move |_, change| {
            let before = count.get();
            let after = match change {
                CounterAttackChange::Start(_) => before + 1,
                CounterAttackChange::Stop(_) => before - 1,
                // The reset that follows closes each outstanding counter.
                CounterAttackChange::Disconnected => return,
            };
            count.set(after);
            if before == 0 || after == 0 {
                changed(after != 0);
            }
        })
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        let mut state = self.state.borrow_mut();
        if enabled && state.enabled.is_none() {
            state.enabled = Some(state.subscribe());
        } else if !enabled {
            state.enabled = None;
            state.skills_held_since = None;
        }
    }

    async fn expire(&self) {
        let deadline = self
            .state
            .borrow()
            .countering
            .iter()
            .map(|hold| hold.until)
            .min();
        let Some(deadline) = deadline else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until(deadline).await;
        let now = Instant::now();
        let packet = self.next_packet();
        self.state
            .borrow_mut()
            .end_where(packet, |hold| hold.until <= now);
    }

    pub(crate) fn apply(&self, signal: Signal) -> Option<MonMapId> {
        let mut state = self.state.borrow_mut();
        let packet = state.processed;
        match signal {
            Signal::Begin { mon_map_id, lasts } => {
                let now = Instant::now();
                state.end_where(packet, |hold| {
                    hold.mon_map_id == mon_map_id && hold.until <= now
                });
                let until = now + lasts.min(LONGEST);
                if let Some(hold) = state
                    .countering
                    .iter_mut()
                    .find(|hold| hold.mon_map_id == mon_map_id)
                {
                    hold.until = hold.until.max(until).min(hold.since + LONGEST);
                } else {
                    if packet < state.first_warning || !state.recording() {
                        return None;
                    }
                    let events = state.subscribe();
                    state.countering.push(Hold {
                        _events: events,
                        mon_map_id,
                        since: now,
                        until,
                    });
                    notify(
                        &state.observers,
                        packet,
                        CounterAttackChange::Start(mon_map_id),
                    );
                }
                (state.enabled.is_some() && packet >= state.first_warning).then_some(mon_map_id)
            }
            Signal::End { mon_map_id } => {
                state.end_where(packet, |hold| hold.mon_map_id == mon_map_id);
                None
            }
            Signal::SelfAuraFaded => {
                state.skills_held_since = None;
                None
            }
            Signal::Reset => {
                state.end_where(packet, |_| true);
                state.skills_held_since = None;
                None
            }
        }
    }

    pub(crate) fn countering(&self, mon_map_id: MonMapId) -> bool {
        self.enabled() && self.live(|hold| hold.mon_map_id == mon_map_id)
    }

    pub(crate) fn any(&self) -> bool {
        self.enabled() && self.active()
    }

    pub(crate) fn active(&self) -> bool {
        self.live(|_| true)
    }

    fn live(&self, matches: impl Fn(&Hold) -> bool) -> bool {
        let now = Instant::now();
        self.state
            .borrow()
            .countering
            .iter()
            .any(|hold| hold.until > now && matches(hold))
    }

    pub(super) fn enabled(&self) -> bool {
        self.state.borrow().enabled.is_some()
    }

    pub(crate) fn holds_skills(&self, loader: &impl Loader) -> Result<bool, BridgeError> {
        Ok(self.enabled() && self.skill_hold(auras::has(loader, SUNS_HEAT)?))
    }

    pub(super) fn held_by(&self, auras: &[auras::Aura]) -> bool {
        if !self.enabled() {
            return false;
        }
        self.skill_hold(auras.iter().any(|aura| aura.is_named(SUNS_HEAT)))
    }

    fn skill_hold(&self, on: bool) -> bool {
        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        if !on {
            state.skills_held_since = None;
            return false;
        }
        now < *state.skills_held_since.get_or_insert(now) + LONGEST
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::time::advance;

    use super::*;
    use crate::{
        bridge::Value,
        domain::{
            events::{LoaderIdentity, PlayerIdentity},
            testing::FakeLoader,
        },
    };

    fn read(event: &Event) -> Vec<Signal> {
        signals(
            event,
            &PlayerIdentity {
                username: Some("Player1"),
                user_id: Some(1),
            },
        )
    }

    fn server(packet: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": packet })
                .to_string()
                .into(),
        }
    }

    fn warning(mon_map_id: i32, text: &str) -> serde_json::Value {
        json!({ "cmd": "ct", "anims": [
            { "msg": text, "cInf": format!("m:{mon_map_id}"), "tInf": "p:1" },
        ] })
    }

    fn aura(cmd: &str, target: &str, name: &str) -> Event {
        server(json!({ "cmd": "ct", "a": [
            { "cmd": cmd, "tInf": target, "auras": [{ "nam": name, "dur": 5 }] },
        ] }))
    }

    fn begin(mon_map_id: i32, seconds: u64) -> Signal {
        Signal::Begin {
            mon_map_id: MonMapId(mon_map_id),
            lasts: Duration::from_secs(seconds),
        }
    }

    #[test]
    fn warnings_and_counter_auras_on_monsters_begin_a_counter() {
        assert_eq!(
            read(&server(warning(1, "<mon> prepares   a Counter Attack!"))),
            [begin(1, 7)]
        );
        assert_eq!(
            read(&aura("aura++", "m:2", "Empowered Counter Attack")),
            [begin(2, 12)]
        );
        assert!(read(&server(warning(1, "<mon> prepares an attack"))).is_empty());
        assert!(read(&aura("aura+", "m:2", "Focus")).is_empty());
        assert!(read(&aura("aura+", "p:1", "Counter Attack")).is_empty());
    }

    #[test]
    fn only_a_self_trigger_fading_needs_the_player_id() {
        let mut replies = [
            Err(BridgeError::Stopped),
            Ok(Value::Number(1.0)),
            Ok(Value::Number(3.0)),
        ]
        .into_iter();
        let loader = FakeLoader::new(move |callback, _| {
            assert_eq!(callback, "player.getUserId");
            replies.next().unwrap()
        });
        let me = LoaderIdentity(&loader);
        let irrelevant = server(json!({ "cmd": "ct", "a": [
            { "cmd": "aura+", "tInf": "p:1", "auras": [{"nam": "Sun's Heat"}] },
            { "cmd": "aura-", "tInf": "p:1", "aura": {"nam": "Focus"} },
            { "cmd": "aura--", "tInf": "p:1", "aura": {"nam": "Sun's Heat", "stk": 1} }
        ] }));
        assert!(signals(&irrelevant, &me).is_empty());
        assert_eq!(loader.total_calls(), 0);

        for is_self in [false, true, false] {
            let event = aura("aura-", "p:1,p:2", "Sun's Heat");
            assert_eq!(
                signals(&event, &me),
                is_self.then_some(Signal::SelfAuraFaded).as_slice()
            );
            let mut read = Vec::new();
            GameEventKind::AuraRemoved.read(&event, &me, &mut read);
            let removed = |target_id, is_self| GameEvent::AuraRemoved {
                name: "Sun's Heat".into(),
                target_type: TargetType::Player,
                target_id,
                is_self,
            };
            assert_eq!(read, [removed(1, is_self), removed(2, false)]);
        }
        assert_eq!(loader.total_calls(), 3);
    }

    #[test]
    fn a_warning_lasts_through_the_monster_s_own_cast() {
        let mut packet = warning(3, "<mon> prepares a counter attack!");
        packet["sara"] = json!([
            { "actionResult": { "cInf": "m:3", "ct": 4500 } },
            { "actionResult": { "cInf": "m:4", "ct": 9000 } },
            { "actionResult": null },
        ]);
        assert_eq!(
            read(&server(packet)),
            [Signal::Begin {
                mon_map_id: MonMapId(3),
                lasts: Duration::from_millis(11_500),
            }]
        );
    }

    #[test]
    fn a_fade_death_or_respawn_ends_it_and_a_new_map_or_connection_resets_all() {
        assert_eq!(
            read(&aura("aura--", "m:2", "Counter Attack")),
            [Signal::End {
                mon_map_id: MonMapId(2)
            }]
        );
        assert_eq!(
            read(&server(
                json!({ "cmd": "ct", "m": { "2": { "intState": 0 } } })
            )),
            [Signal::End {
                mon_map_id: MonMapId(2)
            }]
        );
        assert_eq!(
            read(&Event::ExtensionResponse {
                packet: json!({ "type": "str", "dataObj": ["respawnMon", "-1", "2"] })
                    .to_string()
                    .into()
            }),
            [Signal::End {
                mon_map_id: MonMapId(2)
            }]
        );
        assert_eq!(
            read(&server(
                json!({ "cmd": "moveToArea", "strMapName": "ultraezrajal" })
            )),
            [Signal::Reset]
        );
        for status in ["OnConnection", "OnConnectionFailed", "OnConnectionLost"] {
            let event = Event::Connection {
                status: status.into(),
            };
            assert!(wants(&event));
            assert_eq!(read(&event), [Signal::Reset]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_counter_holds_until_it_ends_or_its_time_runs_out() {
        let attacks = CounterAttacks::default();
        assert_eq!(attacks.apply(begin(1, 7)), Some(MonMapId(1)));
        assert_eq!(attacks.apply(begin(2, 7)), Some(MonMapId(2)));
        assert!(
            attacks.countering(MonMapId(1))
                && attacks.countering(MonMapId(2))
                && !attacks.countering(MonMapId(3))
        );
        attacks.apply(Signal::End {
            mon_map_id: MonMapId(2),
        });
        assert!(!attacks.countering(MonMapId(2)));
        advance(Duration::from_secs(6)).await;
        attacks.apply(begin(1, 3));
        advance(Duration::from_secs(2)).await;
        assert!(attacks.countering(MonMapId(1)));
        advance(Duration::from_secs(1)).await;
        assert!(!attacks.any());
        attacks.apply(begin(1, 7));
        attacks.apply(Signal::Reset);
        assert!(!attacks.any());
    }

    #[tokio::test(start_paused = true)]
    async fn no_counter_holds_a_monster_past_thirty_seconds() {
        let attacks = CounterAttacks::default();
        let endless = server(json!({ "cmd": "ct", "a": [
            { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Counter Attack", "dur": 1e300 }] },
        ] }));
        for signal in read(&endless) {
            attacks.apply(signal);
        }
        for _ in 0..5 {
            advance(Duration::from_secs(5)).await;
            attacks.apply(begin(1, 7));
        }
        assert!(attacks.countering(MonMapId(1)));
        advance(Duration::from_secs(5)).await;
        assert!(!attacks.countering(MonMapId(1)));
        attacks.apply(begin(1, 7));
        assert!(attacks.countering(MonMapId(1)));
    }

    #[test]
    fn turning_it_off_releases_combat_and_ignores_new_counters_without_listeners() {
        let attacks = CounterAttacks::default();
        attacks.apply(begin(1, 7));
        attacks.set_enabled(false);
        assert!(!attacks.any());
        assert_eq!(attacks.apply(begin(2, 7)), None);
        assert!(!attacks.any());
        attacks.set_enabled(true);
        assert!(attacks.countering(MonMapId(1)));
        assert!(!attacks.countering(MonMapId(2)));
    }

    #[tokio::test(start_paused = true)]
    async fn sun_s_heat_on_you_holds_skills_while_it_is_on_for_at_most_thirty_seconds() {
        let auras = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| (*name).into()).collect();
            FakeLoader::new(move |callback, args| {
                assert_eq!(callback, "player.hasAura");
                assert_eq!(args, [Value::String("Sun's Heat".into())]);
                Ok(Value::Bool(
                    names
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case("Sun's Heat")),
                ))
            })
        };
        let attacks = CounterAttacks::default();
        assert_eq!(attacks.holds_skills(&auras(&["Focus"])), Ok(false));
        assert_eq!(
            attacks.holds_skills(&auras(&["Focus", "Sun's Heat"])),
            Ok(true)
        );
        advance(LONGEST).await;
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(false));
        assert_eq!(attacks.holds_skills(&auras(&[])), Ok(false));
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(true));
        advance(Duration::from_secs(25)).await;
        assert_eq!(read(&aura("aura++", "p:1", "Sun's Heat")), []);
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(true));
        advance(Duration::from_secs(5)).await;
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(false));
        assert_eq!(read(&aura("aura-", "p:2", "Sun's Heat")), []);
        for signal in read(&aura("aura-", "p:1", "Sun's Heat")) {
            attacks.apply(signal);
        }
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(true));
        advance(LONGEST).await;
        attacks.apply(Signal::Reset);
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(true));
        attacks.set_enabled(false);
        assert_eq!(attacks.holds_skills(&auras(&["Sun's Heat"])), Ok(false));
    }
}
