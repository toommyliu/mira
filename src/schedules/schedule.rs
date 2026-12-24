use std::{collections::BTreeMap, iter};

use chrono::{
    DateTime, Datelike as _, NaiveDate, NaiveDateTime, NaiveTime, SubsecRound as _, TimeDelta,
    TimeZone, Utc, Weekday, WeekdaySet,
};
use chrono_tz::America::New_York;
use serde::{Deserialize, Deserializer, Serialize};

use crate::accounts::setups::SetupId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Schedule {
    pub(super) trigger: ScheduleTrigger,
    pub(super) through: DateTime<Utc>,
    #[serde(
        default,
        deserialize_with = "readable",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) last: Option<ScheduleOutcome>,
}

fn readable<'de, D: Deserializer<'de>>(saved: D) -> Result<Option<ScheduleOutcome>, D::Error> {
    Ok(ScheduleOutcome::deserialize(serde_json::Value::deserialize(saved)?).ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    expecting = "internally tagged enum Trigger",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ScheduleTrigger {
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
pub(super) const RESET_MARGIN: TimeDelta = TimeDelta::minutes(2);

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
pub(crate) struct ScheduleOutcome {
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
    NoMembers,
    ScriptBroken,
    DotnetUnavailable,
    NeedsInputs,
    InputsUnreadable,
    Unavailable,
}

impl ScheduleTrigger {
    fn on(self, day: NaiveDate, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        match self {
            ScheduleTrigger::Daily { at, days } if days.0.contains(day.weekday()) => {
                instant(local, day.and_time(at))
            }
            ScheduleTrigger::Daily { .. } => None,
            ScheduleTrigger::Reset { days } => {
                let midnight = instant(&New_York, day.and_time(NaiveTime::MIN))?;
                let at = midnight.checked_add_signed(RESET_MARGIN)?;
                days.0
                    .contains(at.with_timezone(local).weekday())
                    .then_some(at)
            }
        }
    }

    // A local date can differ from UTC by one day. Walk from that outer date until
    // a match, since a New York reset can skip a local weekday across a clock change.
    fn latest(self, now: DateTime<Utc>, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        let day = now.date_naive();
        iter::successors(Some(day.succ_opt().unwrap_or(day)), NaiveDate::pred_opt)
            .filter_map(|day| self.on(day, local))
            .find(|at| *at <= now)
    }

    pub(super) fn after(self, from: DateTime<Utc>, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        let day = from.date_naive();
        iter::successors(Some(day.pred_opt().unwrap_or(day)), NaiveDate::succ_opt)
            .filter_map(|day| self.on(day, local))
            .find(|at| *at > from)
    }
}

fn instant(zone: &impl TimeZone, wall: NaiveDateTime) -> Option<DateTime<Utc>> {
    if let Some(at) = zone.from_local_datetime(&wall).earliest() {
        return Some(at.to_utc());
    }
    let reaches = |at: DateTime<Utc>| at.with_timezone(zone).naive_local() >= wall;
    let start = wall.and_utc().trunc_subsecs(0);
    let mut before = start.checked_sub_signed(TimeDelta::days(1))?;
    let mut after = start.checked_add_signed(TimeDelta::days(1))?;
    while after - before > TimeDelta::seconds(1) {
        let middle = before + TimeDelta::seconds((after - before).num_seconds() / 2);
        if reaches(middle) {
            after = middle;
        } else {
            before = middle;
        }
    }
    Some(after)
}

pub(super) fn first_shared(
    one: ScheduleTrigger,
    other: ScheduleTrigger,
    from: DateTime<Utc>,
    within: TimeDelta,
    local: &impl TimeZone,
) -> Option<DateTime<Utc>> {
    let runs = |trigger: ScheduleTrigger| {
        iter::successors(trigger.after(from, local), move |at| {
            trigger.after(*at, local)
        })
        .take_while(move |at| *at - from <= within)
    };
    let others: Vec<_> = runs(other).collect();
    runs(one).find(|at| others.contains(at))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub(crate) setup: SetupId,
    pub(super) at: DateTime<Utc>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ScheduleStep {
    pub(super) due: Vec<Due>,
    pub(super) changed: bool,
    pub(super) wake: Option<DateTime<Utc>>,
}

pub(super) fn step(
    schedules: &mut BTreeMap<SetupId, Schedule>,
    now: DateTime<Utc>,
    local: &impl TimeZone,
) -> ScheduleStep {
    let mut step = ScheduleStep {
        due: Vec::new(),
        changed: false,
        wake: None,
    };
    for (setup, schedule) in schedules.iter_mut() {
        let trigger = schedule.trigger;
        if schedule.through < now
            && let Some(at) = trigger.latest(now, local)
            && at > schedule.through
        {
            schedule.through = at;
            step.changed = true;
            step.due.push(Due { setup: *setup, at });
        }
        step.wake = step
            .wake
            .into_iter()
            .chain(trigger.after(now.max(schedule.through), local))
            .min();
    }
    step
}

#[cfg(test)]
mod tests {
    use chrono::Weekday::*;
    use chrono_tz::{
        America::{Bogota, Los_Angeles},
        Europe::London,
        Tz,
    };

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

    fn upcoming(trigger: ScheduleTrigger, local: &Tz, from: &str, count: usize) -> Vec<String> {
        iter::successors(trigger.after(at(local, from), local), |previous| {
            trigger.after(*previous, local)
        })
        .take(count)
        .map(|at| shown(local, at))
        .collect()
    }

    fn daily_at(time: &str, on: &[Weekday]) -> ScheduleTrigger {
        ScheduleTrigger::Daily {
            at: NaiveTime::parse_from_str(time, "%H:%M").unwrap(),
            days: days(on),
        }
    }

    fn schedule(trigger: ScheduleTrigger, through: DateTime<Utc>) -> Schedule {
        Schedule {
            trigger,
            through,
            last: None,
        }
    }

    const DAILY: SetupId = SetupId::numbered(1);

    fn fired(step: &ScheduleStep) -> Vec<(SetupId, DateTime<Utc>)> {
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
        let trigger = ScheduleTrigger::Reset {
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
        let thursday = ScheduleTrigger::Reset { days: days(&[Thu]) };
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
    fn a_missed_sunday_reset_catches_up_once_across_the_fall_time_change() {
        let trigger = ScheduleTrigger::Reset { days: days(&[Sun]) };
        let mut schedules =
            BTreeMap::from([(DAILY, schedule(trigger, at(&Bogota, "2026-10-20 12:00")))]);
        let now = at(&Bogota, "2026-11-04 12:00");
        let missed = at(&Bogota, "2026-10-25 23:02");
        let next = at(&Bogota, "2026-11-08 00:02");
        let catch_up = step(&mut schedules, now, &Bogota);
        assert_eq!(fired(&catch_up), [(DAILY, missed)]);
        assert!(catch_up.changed);
        assert_eq!(catch_up.wake, Some(next));
        let again = step(&mut schedules, now, &Bogota);
        assert!(again.due.is_empty());
        assert!(!again.changed);
        assert_eq!(again.wake, Some(next));
    }

    #[test]
    fn sunday_resets_keep_waking_when_new_york_skips_a_local_sunday() {
        let trigger = ScheduleTrigger::Reset { days: days(&[Sun]) };
        let mut schedules =
            BTreeMap::from([(DAILY, schedule(trigger, at(&Bogota, "2026-10-20 12:00")))]);
        let first = at(&Bogota, "2026-10-25 23:02");
        let next = at(&Bogota, "2026-11-08 00:02");
        let october = step(&mut schedules, first, &Bogota);
        assert_eq!(fired(&october), [(DAILY, first)]);
        assert_eq!(october.wake, Some(next));
        let november = step(&mut schedules, next, &Bogota);
        assert_eq!(fired(&november), [(DAILY, next)]);
        assert_eq!(november.wake, Some(at(&Bogota, "2026-11-15 00:02")));
    }

    #[test]
    fn both_new_york_resets_on_the_same_local_sunday_count() {
        let trigger = ScheduleTrigger::Reset { days: days(&[Sun]) };
        assert_eq!(
            upcoming(trigger, &Bogota, "2026-03-07 12:00", 3),
            [
                "Sun 2026-03-08 00:02 -05:00",
                "Sun 2026-03-08 23:02 -05:00",
                "Sun 2026-03-15 23:02 -05:00",
            ]
        );
    }

    #[test]
    fn occurrence_search_stops_at_the_limits_of_utc() {
        let first = DateTime::<Utc>::MIN_UTC;
        let last = DateTime::<Utc>::MAX_UTC;
        let reset = ScheduleTrigger::Reset {
            days: Days::default(),
        };
        assert_eq!(reset.latest(first, &Bogota), None);
        assert_eq!(reset.after(last, &Bogota), None);
        let last_reset = reset.latest(last, &Bogota).unwrap();
        assert_eq!(
            first_shared(
                reset,
                reset,
                last - TimeDelta::days(1),
                TimeDelta::days(7),
                &Bogota
            ),
            Some(last_reset)
        );

        let midnight = daily_at("00:00", &[first.weekday()]);
        assert_eq!(midnight.latest(first, &chrono_tz::Asia::Tokyo), None);
        let late = daily_at("23:00", &[last.weekday()]);
        assert_eq!(late.after(last, &Los_Angeles), None);
    }

    #[test]
    fn a_schedule_needs_a_day_and_a_reset_without_days_runs_every_day() {
        let parsed = serde_json::from_str::<ScheduleTrigger>(
            r#"{"kind":"daily","at":"03:00:00","days":[]}"#,
        );
        assert!(parsed.is_err());
        let parsed = serde_json::from_str::<ScheduleTrigger>(r#"{"kind":"reset","days":[]}"#);
        assert!(parsed.is_err());
        let parsed = serde_json::from_str::<ScheduleTrigger>(
            r#"{"kind":"daily","at":"03:00:00","days":["Mon","Fri"]}"#,
        );
        assert_eq!(parsed.unwrap(), daily_at("03:00", &[Mon, Fri]));
        let parsed = serde_json::from_str::<ScheduleTrigger>(r#"{"kind":"reset"}"#);
        assert_eq!(
            parsed.unwrap(),
            ScheduleTrigger::Reset {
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
