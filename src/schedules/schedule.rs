use std::{collections::BTreeMap, iter};

use chrono::{
    DateTime, Datelike as _, NaiveDateTime, NaiveTime, SubsecRound as _, TimeDelta, TimeZone, Utc,
    Weekday, WeekdaySet,
};
use chrono_tz::America::New_York;
use serde::{Deserialize, Deserializer, Serialize};

use crate::setups::SetupId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Schedule {
    pub(super) trigger: Trigger,
    pub(super) through: DateTime<Utc>,
    #[serde(
        default,
        deserialize_with = "readable",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) last: Option<Outcome>,
}

fn readable<'de, D: Deserializer<'de>>(saved: D) -> Result<Option<Outcome>, D::Error> {
    Ok(Outcome::deserialize(serde_json::Value::deserialize(saved)?).ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Trigger {
    Daily {
        at: NaiveTime,
        days: Days,
    },
    Reset {
        #[serde(default)]
        days: Days,
    },
}

// A Mac clock a little ahead of the game server would otherwise start the run before the reset.
const RESET_MARGIN: TimeDelta = TimeDelta::minutes(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Weekday>", into = "Vec<Weekday>")]
pub(crate) struct Days(WeekdaySet);

#[derive(Debug, thiserror::Error)]
#[error("a schedule needs at least one day")]
pub(crate) struct NoDays;

impl Default for Days {
    fn default() -> Self {
        Self(WeekdaySet::ALL)
    }
}

impl Days {
    pub(crate) fn of(days: WeekdaySet) -> Option<Self> {
        (!days.is_empty()).then_some(Self(days))
    }

    pub(crate) fn set(self) -> WeekdaySet {
        self.0
    }
}

impl TryFrom<Vec<Weekday>> for Days {
    type Error = NoDays;

    fn try_from(days: Vec<Weekday>) -> Result<Self, NoDays> {
        Self::of(days.into_iter().collect()).ok_or(NoDays)
    }
}

impl From<Days> for Vec<Weekday> {
    fn from(days: Days) -> Self {
        days.0.iter(Weekday::Mon).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Outcome {
    pub(crate) at: DateTime<Utc>,
    pub(crate) result: RunResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RunResult {
    Started,
    NoSetup,
    AccountsUnreadable,
    NoScript,
    ScriptBroken,
    NeedsInputs,
    InputsUnreadable,
    Unavailable,
}

impl Trigger {
    fn near(self, around: DateTime<Utc>, local: &impl TimeZone) -> Vec<DateTime<Utc>> {
        match self {
            Trigger::Daily { at, days } => daily(local, at, days.0, around),
            Trigger::Reset { days } => daily(&New_York, NaiveTime::MIN, WeekdaySet::ALL, around)
                .into_iter()
                .map(|midnight| midnight + RESET_MARGIN)
                .filter(|at| days.0.contains(at.with_timezone(local).weekday()))
                .collect(),
        }
    }

    fn latest(self, now: DateTime<Utc>, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        self.near(now, local)
            .into_iter()
            .filter(|at| *at <= now)
            .max()
    }

    pub(super) fn after(self, from: DateTime<Utc>, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        self.near(from, local)
            .into_iter()
            .filter(|at| *at > from)
            .min()
    }
}

fn daily(
    zone: &impl TimeZone,
    at: NaiveTime,
    days: WeekdaySet,
    around: DateTime<Utc>,
) -> Vec<DateTime<Utc>> {
    let anchor = around.with_timezone(zone).date_naive();
    (-8..=8)
        .map(|offset| anchor + TimeDelta::days(offset))
        .filter(|day| days.contains(day.weekday()))
        .map(|day| instant(zone, day.and_time(at)))
        .collect()
}

fn instant(zone: &impl TimeZone, wall: NaiveDateTime) -> DateTime<Utc> {
    if let Some(at) = zone.from_local_datetime(&wall).earliest() {
        return at.to_utc();
    }
    let reaches = |at: DateTime<Utc>| at.with_timezone(zone).naive_local() >= wall;
    let start = wall.and_utc().trunc_subsecs(0);
    let (mut before, mut after) = (start - TimeDelta::days(1), start + TimeDelta::days(1));
    while after - before > TimeDelta::seconds(1) {
        let middle = before + TimeDelta::seconds((after - before).num_seconds() / 2);
        if reaches(middle) {
            after = middle;
        } else {
            before = middle;
        }
    }
    after
}

pub(super) fn first_shared(
    one: Trigger,
    other: Trigger,
    from: DateTime<Utc>,
    within: TimeDelta,
    local: &impl TimeZone,
) -> Option<DateTime<Utc>> {
    let until = from + within;
    let runs = |trigger: Trigger| {
        iter::successors(trigger.after(from, local), move |at| {
            trigger.after(*at, local)
        })
        .take_while(move |at| *at <= until)
    };
    let others: Vec<_> = runs(other).collect();
    runs(one).find(|at| others.contains(at))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Due {
    pub(super) setup: SetupId,
    pub(super) at: DateTime<Utc>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) due: Vec<Due>,
    pub(super) changed: bool,
    pub(super) wake: Option<DateTime<Utc>>,
}

pub(super) fn step(
    schedules: &mut BTreeMap<SetupId, Schedule>,
    now: DateTime<Utc>,
    local: &impl TimeZone,
) -> Step {
    let mut step = Step {
        due: Vec::new(),
        changed: false,
        wake: None,
    };
    for (setup, schedule) in schedules.iter_mut() {
        let trigger = schedule.trigger;
        if let Some(at) = trigger
            .latest(now, local)
            .filter(|at| *at > schedule.through)
        {
            schedule.through = at;
            step.changed = true;
            step.due.push(Due { setup: *setup, at });
        }
        step.wake = step
            .wake
            .into_iter()
            .chain(trigger.after(schedule.through, local))
            .min();
    }
    step
}

#[cfg(test)]
mod tests {
    use chrono::Weekday::*;
    use chrono_tz::{America::Los_Angeles, Europe::London, Tz};

    use super::*;

    fn days(days: &[Weekday]) -> Days {
        Days::try_from(days.to_vec()).unwrap()
    }

    fn wall(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    fn at(zone: &Tz, text: &str) -> DateTime<Utc> {
        zone.from_local_datetime(&wall(text))
            .single()
            .unwrap()
            .to_utc()
    }

    fn shown(zone: &Tz, at: DateTime<Utc>) -> String {
        at.with_timezone(zone)
            .format("%a %Y-%m-%d %H:%M %:z")
            .to_string()
    }

    fn upcoming(trigger: Trigger, local: &Tz, from: &str, count: usize) -> Vec<String> {
        iter::successors(trigger.after(at(local, from), local), |previous| {
            trigger.after(*previous, local)
        })
        .take(count)
        .map(|at| shown(local, at))
        .collect()
    }

    fn daily_at(time: &str, on: &[Weekday]) -> Trigger {
        Trigger::Daily {
            at: NaiveTime::parse_from_str(time, "%H:%M").unwrap(),
            days: days(on),
        }
    }

    fn schedule(trigger: Trigger, through: DateTime<Utc>) -> Schedule {
        Schedule {
            trigger,
            through,
            last: None,
        }
    }

    const DAILY: SetupId = SetupId::numbered(1);

    fn fired(step: &Step) -> Vec<(SetupId, DateTime<Utc>)> {
        step.due.iter().map(|due| (due.setup, due.at)).collect()
    }

    #[test]
    fn a_daily_time_skipped_by_spring_forward_runs_when_the_clock_resumes() {
        let trigger = daily_at("02:30", &[Sat, Sun, Mon]);
        assert_eq!(
            upcoming(trigger, &Los_Angeles, "2026-03-06 12:00", 4),
            [
                "Sat 2026-03-07 02:30 -08:00",
                "Sun 2026-03-08 03:00 -07:00",
                "Mon 2026-03-09 02:30 -07:00",
                "Sat 2026-03-14 02:30 -07:00",
            ]
        );
    }

    #[test]
    fn a_daily_time_repeated_by_fall_back_runs_once_at_the_first() {
        let trigger = daily_at("01:30", &[Sat, Sun, Mon]);
        assert_eq!(
            upcoming(trigger, &Los_Angeles, "2026-10-30 12:00", 4),
            [
                "Sat 2026-10-31 01:30 -07:00",
                "Sun 2026-11-01 01:30 -07:00",
                "Mon 2026-11-02 01:30 -08:00",
                "Sat 2026-11-07 01:30 -08:00",
            ]
        );
    }

    #[test]
    fn the_reset_runs_two_minutes_after_new_york_midnight_whatever_the_viewers_zone_does() {
        let trigger = Trigger::Reset {
            days: Days::default(),
        };
        assert_eq!(
            upcoming(trigger, &London, "2026-03-07 00:00", 3),
            [
                "Sat 2026-03-07 05:02 +00:00",
                "Sun 2026-03-08 05:02 +00:00",
                "Mon 2026-03-09 04:02 +00:00",
            ]
        );
        assert_eq!(
            upcoming(trigger, &London, "2026-03-28 00:00", 2),
            ["Sat 2026-03-28 04:02 +00:00", "Sun 2026-03-29 05:02 +01:00"]
        );
        assert_eq!(
            upcoming(trigger, &London, "2026-10-24 00:00", 2),
            ["Sat 2026-10-24 05:02 +01:00", "Sun 2026-10-25 04:02 +00:00"]
        );
        assert_eq!(
            upcoming(trigger, &London, "2026-11-01 00:00", 2),
            ["Sun 2026-11-01 04:02 +00:00", "Mon 2026-11-02 05:02 +00:00"]
        );
    }

    #[test]
    fn a_reset_day_is_the_weekday_on_the_macs_clock_when_the_run_starts() {
        let thursday = Trigger::Reset { days: days(&[Thu]) };
        let runs = iter::successors(
            thursday.after(at(&Los_Angeles, "2026-12-07 12:00"), &Los_Angeles),
            |previous| thursday.after(*previous, &Los_Angeles),
        )
        .take(2)
        .collect::<Vec<_>>();
        let shown_in = |zone| runs.iter().map(|run| shown(zone, *run)).collect::<Vec<_>>();
        assert_eq!(
            shown_in(&Los_Angeles),
            ["Thu 2026-12-10 21:02 -08:00", "Thu 2026-12-17 21:02 -08:00"]
        );
        assert_eq!(
            shown_in(&New_York),
            ["Fri 2026-12-11 00:02 -05:00", "Fri 2026-12-18 00:02 -05:00"]
        );
    }

    #[test]
    fn a_schedule_needs_a_day_and_a_reset_without_days_runs_every_day() {
        let parsed =
            serde_json::from_str::<Trigger>(r#"{"kind":"daily","at":"03:00:00","days":[]}"#);
        assert!(parsed.is_err());
        let parsed = serde_json::from_str::<Trigger>(r#"{"kind":"reset","days":[]}"#);
        assert!(parsed.is_err());
        let parsed = serde_json::from_str::<Trigger>(
            r#"{"kind":"daily","at":"03:00:00","days":["Mon","Fri"]}"#,
        );
        assert_eq!(parsed.unwrap(), daily_at("03:00", &[Mon, Fri]));
        let parsed = serde_json::from_str::<Trigger>(r#"{"kind":"reset"}"#);
        assert_eq!(
            parsed.unwrap(),
            Trigger::Reset {
                days: days(&[Mon, Tue, Wed, Thu, Fri, Sat, Sun])
            }
        );
    }

    #[test]
    fn evaluating_twice_at_one_instant_fires_once() {
        let now = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            DAILY,
            schedule(daily_at("03:00", &[Thu]), now - TimeDelta::days(1)),
        )]);
        let first = step(&mut schedules, now, &London);
        assert_eq!(fired(&first), [(DAILY, now)]);
        assert!(first.changed);
        assert_eq!(first.wake, Some(at(&London, "2026-12-17 03:00")));
        let second = step(&mut schedules, now, &London);
        assert!(second.due.is_empty());
        assert!(!second.changed);
        assert_eq!(second.wake, first.wake);
    }

    #[test]
    fn a_schedule_created_after_todays_time_first_fires_tomorrow() {
        let created = at(&London, "2026-12-10 09:00");
        let mut schedules =
            BTreeMap::from([(DAILY, schedule(daily_at("03:00", &[Thu, Fri]), created))]);
        let today = step(&mut schedules, created, &London);
        assert!(today.due.is_empty());
        let tomorrow = at(&London, "2026-12-11 03:00");
        assert_eq!(today.wake, Some(tomorrow));
        assert_eq!(
            fired(&step(&mut schedules, tomorrow, &London)),
            [(DAILY, tomorrow)]
        );
    }

    #[test]
    fn an_occurrence_reached_hours_late_still_fires() {
        let due = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            DAILY,
            schedule(daily_at("03:00", &[Thu]), due - TimeDelta::days(1)),
        )]);
        let woken = due + TimeDelta::hours(9);
        assert_eq!(fired(&step(&mut schedules, woken, &London)), [(DAILY, due)]);
        assert!(step(&mut schedules, woken, &London).due.is_empty());
    }

    #[test]
    fn days_of_missed_occurrences_fire_once_for_the_latest() {
        let latest = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            DAILY,
            schedule(
                daily_at("03:00", &[Mon, Tue, Wed, Thu, Fri, Sat, Sun]),
                latest - TimeDelta::days(30),
            ),
        )]);
        let now = latest + TimeDelta::hours(5);
        assert_eq!(
            fired(&step(&mut schedules, now, &London)),
            [(DAILY, latest)]
        );
        assert!(step(&mut schedules, now, &London).due.is_empty());
        assert_eq!(schedules[&DAILY].last, None);
    }

    #[test]
    fn the_clock_moving_backwards_fires_nothing_again() {
        let due = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            DAILY,
            schedule(daily_at("03:00", &[Wed, Thu]), due - TimeDelta::hours(1)),
        )]);
        assert_eq!(fired(&step(&mut schedules, due, &London)), [(DAILY, due)]);
        for now in [
            due - TimeDelta::hours(1),
            due - TimeDelta::days(1),
            due,
            due + TimeDelta::minutes(1),
        ] {
            let again = step(&mut schedules, now, &London);
            assert!(again.due.is_empty());
            assert_eq!(again.wake, Some(at(&London, "2026-12-16 03:00")));
        }
    }
}
