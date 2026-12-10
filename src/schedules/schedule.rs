use std::collections::BTreeMap;

use chrono::{
    DateTime, Datelike as _, NaiveDateTime, NaiveTime, SubsecRound as _, TimeDelta, TimeZone, Utc,
    Weekday, WeekdaySet,
};
use chrono_tz::America::New_York;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Schedule {
    pub(super) enabled: bool,
    pub(super) trigger: Trigger,
    pub(super) grace_minutes: u32,
    pub(super) through: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last: Option<Outcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Trigger {
    Daily { at: NaiveTime, days: Days },
    Once { at: DateTime<Utc> },
    Reset { after_minutes: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Weekday>", into = "Vec<Weekday>")]
pub(crate) struct Days(WeekdaySet);

#[derive(Debug, thiserror::Error)]
#[error("a daily schedule needs at least one day")]
pub(crate) struct NoDays;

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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Outcome {
    pub(crate) at: DateTime<Utc>,
    pub(crate) result: RunResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RunResult {
    Started,
    Missed,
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
            Trigger::Daily { at, days } => daily(local, at, days.0, TimeDelta::zero(), around),
            Trigger::Once { at } => vec![at],
            Trigger::Reset { after_minutes } => daily(
                &New_York,
                NaiveTime::MIN,
                WeekdaySet::ALL,
                TimeDelta::minutes(after_minutes.into()),
                around,
            ),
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
    after: TimeDelta,
    around: DateTime<Utc>,
) -> Vec<DateTime<Utc>> {
    let anchor = (around - after).with_timezone(zone).date_naive();
    (-8..=8)
        .map(|offset| anchor + TimeDelta::days(offset))
        .filter(|day| days.contains(day.weekday()))
        .map(|day| instant(zone, day.and_time(at)) + after)
        .collect()
}

pub(super) fn instant(zone: &impl TimeZone, wall: NaiveDateTime) -> DateTime<Utc> {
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

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Due {
    pub(super) setup: String,
    pub(super) at: DateTime<Utc>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub(super) due: Vec<Due>,
    pub(super) changed: bool,
    pub(super) wake: Option<DateTime<Utc>>,
}

pub(super) fn step(
    schedules: &mut BTreeMap<String, Schedule>,
    now: DateTime<Utc>,
    local: &impl TimeZone,
) -> Step {
    let mut step = Step {
        due: Vec::new(),
        changed: false,
        wake: None,
    };
    for (setup, schedule) in schedules
        .iter_mut()
        .filter(|(_, schedule)| schedule.enabled)
    {
        let trigger = schedule.trigger;
        if let Some(at) = trigger
            .latest(now, local)
            .filter(|at| *at > schedule.through)
        {
            schedule.through = at;
            step.changed = true;
            if now - at <= TimeDelta::minutes(schedule.grace_minutes.max(1).into()) {
                step.due.push(Due {
                    setup: setup.clone(),
                    at,
                });
            } else {
                schedule.last = Some(Outcome {
                    at,
                    result: RunResult::Missed,
                });
            }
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
    use std::iter;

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

    fn schedule(trigger: Trigger, grace_minutes: u32, through: DateTime<Utc>) -> Schedule {
        Schedule {
            enabled: true,
            trigger,
            grace_minutes,
            through,
            last: None,
        }
    }

    fn fired(step: &Step) -> Vec<(&str, DateTime<Utc>)> {
        step.due
            .iter()
            .map(|due| (due.setup.as_str(), due.at))
            .collect()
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
    fn the_reset_follows_new_york_midnight_whatever_the_viewers_zone_does() {
        let trigger = Trigger::Reset { after_minutes: 30 };
        assert_eq!(
            upcoming(trigger, &London, "2026-03-07 00:00", 3),
            [
                "Sat 2026-03-07 05:30 +00:00",
                "Sun 2026-03-08 05:30 +00:00",
                "Mon 2026-03-09 04:30 +00:00",
            ]
        );
        assert_eq!(
            upcoming(trigger, &London, "2026-03-28 00:00", 2),
            ["Sat 2026-03-28 04:30 +00:00", "Sun 2026-03-29 05:30 +01:00"]
        );
        assert_eq!(
            upcoming(trigger, &London, "2026-10-24 00:00", 2),
            ["Sat 2026-10-24 05:30 +01:00", "Sun 2026-10-25 04:30 +00:00"]
        );
        assert_eq!(
            upcoming(trigger, &London, "2026-11-01 00:00", 2),
            ["Sun 2026-11-01 04:30 +00:00", "Mon 2026-11-02 05:30 +00:00"]
        );
    }

    #[test]
    fn once_runs_at_one_instant_whatever_zone_the_mac_moves_to() {
        let due = at(&London, "2026-12-10 03:00");
        let once = Trigger::Once { at: due };
        assert_eq!(
            upcoming(once, &London, "2026-12-01 00:00", 2),
            ["Thu 2026-12-10 03:00 +00:00"]
        );
        let mut schedules = BTreeMap::from([(
            "Once".to_owned(),
            schedule(once, 15, due - TimeDelta::days(1)),
        )]);
        assert_eq!(fired(&step(&mut schedules, due, &London)), [("Once", due)]);
        let three_in_new_york = at(&New_York, "2026-12-10 03:00");
        let moved = step(&mut schedules, three_in_new_york, &New_York);
        assert!(moved.due.is_empty());
        assert_eq!(moved.wake, None);
    }

    #[test]
    fn a_daily_schedule_needs_a_day() {
        let parsed =
            serde_json::from_str::<Trigger>(r#"{"kind":"daily","at":"03:00:00","days":[]}"#);
        assert!(parsed.is_err());
        let parsed = serde_json::from_str::<Trigger>(
            r#"{"kind":"daily","at":"03:00:00","days":["Mon","Fri"]}"#,
        );
        assert_eq!(parsed.unwrap(), daily_at("03:00", &[Mon, Fri]));
    }

    #[test]
    fn evaluating_twice_at_one_instant_fires_once() {
        let now = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            "Daily".to_owned(),
            schedule(daily_at("03:00", &[Thu]), 15, now - TimeDelta::days(1)),
        )]);
        let first = step(&mut schedules, now, &London);
        assert_eq!(fired(&first), [("Daily", now)]);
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
        let mut schedules = BTreeMap::from([(
            "Daily".to_owned(),
            schedule(daily_at("03:00", &[Thu, Fri]), 15, created),
        )]);
        let today = step(&mut schedules, created, &London);
        assert!(today.due.is_empty());
        let tomorrow = at(&London, "2026-12-11 03:00");
        assert_eq!(today.wake, Some(tomorrow));
        assert_eq!(
            fired(&step(&mut schedules, tomorrow, &London)),
            [("Daily", tomorrow)]
        );
    }

    #[test]
    fn a_grace_of_zero_still_fires_an_occurrence_reached_a_moment_late() {
        let due = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            "Daily".to_owned(),
            schedule(daily_at("03:00", &[Thu]), 0, due - TimeDelta::days(1)),
        )]);
        let woken = due + TimeDelta::milliseconds(13);
        assert_eq!(
            fired(&step(&mut schedules, woken, &London)),
            [("Daily", due)]
        );
    }

    #[test]
    fn a_late_occurrence_fires_inside_the_grace_period_and_is_missed_past_it() {
        let due = at(&London, "2026-12-10 03:00");
        let through = due - TimeDelta::days(1);
        let mut schedules = BTreeMap::from([
            (
                "Inside".to_owned(),
                schedule(daily_at("03:00", &[Thu]), 15, through),
            ),
            (
                "Outside".to_owned(),
                schedule(daily_at("03:00", &[Thu]), 10, through),
            ),
        ]);
        let late = due + TimeDelta::minutes(15);
        let step_now = step(&mut schedules, late, &London);
        assert_eq!(fired(&step_now), [("Inside", due)]);
        assert_eq!(schedules["Inside"].last, None);
        assert_eq!(
            schedules["Outside"].last,
            Some(Outcome {
                at: due,
                result: RunResult::Missed,
            })
        );
        assert!(step(&mut schedules, late, &London).due.is_empty());
    }

    #[test]
    fn three_missed_days_fire_once_for_the_latest() {
        let latest = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            "Daily".to_owned(),
            schedule(
                daily_at("03:00", &[Mon, Tue, Wed, Thu, Fri, Sat, Sun]),
                15,
                latest - TimeDelta::days(3) - TimeDelta::hours(1),
            ),
        )]);
        let now = latest + TimeDelta::minutes(5);
        assert_eq!(
            fired(&step(&mut schedules, now, &London)),
            [("Daily", latest)]
        );
        assert!(step(&mut schedules, now, &London).due.is_empty());
        assert_eq!(schedules["Daily"].last, None);
    }

    #[test]
    fn the_clock_moving_backwards_fires_nothing_again() {
        let due = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            "Daily".to_owned(),
            schedule(
                daily_at("03:00", &[Wed, Thu]),
                15,
                due - TimeDelta::hours(1),
            ),
        )]);
        assert_eq!(fired(&step(&mut schedules, due, &London)), [("Daily", due)]);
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

    #[test]
    fn a_disabled_schedule_never_fires_and_arms_no_wake_up() {
        let now = at(&London, "2026-12-10 03:00");
        let mut disabled = schedule(daily_at("03:00", &[Thu]), 15, now - TimeDelta::days(1));
        disabled.enabled = false;
        let mut schedules = BTreeMap::from([("Daily".to_owned(), disabled.clone())]);
        let step_now = step(&mut schedules, now, &London);
        assert_eq!(
            step_now,
            Step {
                due: Vec::new(),
                changed: false,
                wake: None,
            }
        );
        assert_eq!(schedules["Daily"], disabled);
    }

    #[test]
    fn a_settled_once_arms_no_wake_up() {
        let due = at(&London, "2026-12-10 03:00");
        let mut schedules = BTreeMap::from([(
            "Once".to_owned(),
            schedule(Trigger::Once { at: due }, 15, due - TimeDelta::days(1)),
        )]);
        let before = step(&mut schedules, due - TimeDelta::hours(1), &London);
        assert_eq!(before.wake, Some(due));
        let firing = step(&mut schedules, due, &London);
        assert_eq!(fired(&firing), [("Once", due)]);
        assert_eq!(firing.wake, None);
    }
}
