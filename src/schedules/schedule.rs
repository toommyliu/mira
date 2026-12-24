use std::{collections::BTreeMap, iter};

use chrono::{
    DateTime, Datelike as _, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Offset as _,
    SubsecRound as _, TimeDelta, TimeZone, Utc, Weekday, WeekdaySet,
};
use chrono_tz::America::New_York;
use serde::{Deserialize, Deserializer, Serialize};

use crate::accounts::setups::SetupId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Schedule {
    pub(super) trigger: ScheduleTrigger,
    pub(super) through: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last: Option<ScheduleOutcome>,
}

fn readable<'de, D: Deserializer<'de>>(saved: D) -> Result<Option<ScheduleOutcome>, D::Error> {
    Ok(ScheduleOutcome::deserialize(serde_json::Value::deserialize(saved)?).ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename = "daily")]
pub(crate) struct ScheduleTrigger {
    pub(crate) at: NaiveTime,
    pub(crate) days: Days,
}

#[derive(Deserialize)]
pub(super) struct SavedSchedule {
    trigger: SavedTrigger,
    through: DateTime<Utc>,
    #[serde(default, deserialize_with = "readable")]
    last: Option<ScheduleOutcome>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SavedTrigger {
    Daily(ScheduleTrigger),
    Reset {
        #[serde(default)]
        days: Days,
    },
}

impl SavedSchedule {
    pub(super) fn follows_the_reset(&self) -> bool {
        matches!(self.trigger, SavedTrigger::Reset { .. })
    }

    pub(super) fn at_a_fixed_time(
        self,
        taken: &[NaiveTime],
        local: &impl TimeZone,
    ) -> Option<Schedule> {
        let (trigger, through) = match self.trigger {
            SavedTrigger::Daily(trigger) => (trigger, self.through),
            SavedTrigger::Reset { days } => after_each_refresh(days, self.through, taken, local)?,
        };
        Some(Schedule {
            trigger,
            through,
            last: self.last,
        })
    }
}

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
    pub(crate) fn every_day(at: NaiveTime) -> Self {
        Self {
            at,
            days: Days::default(),
        }
    }

    fn on(self, day: NaiveDate, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        if !self.days.0.contains(day.weekday()) {
            return None;
        }
        instant(local, day.and_time(self.at))
    }

    // A local date can be a day away from the UTC date, so each walk starts at the outer one.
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

    fn runs(
        self,
        from: DateTime<Utc>,
        local: &impl TimeZone,
    ) -> impl Iterator<Item = DateTime<Utc>> {
        iter::successors(self.after(from, local), move |at| self.after(*at, local))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Dailies {
    pub(crate) refresh: NaiveTime,
    pub(crate) start: NaiveTime,
    pub(crate) moves: Option<Move>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct Move {
    pub(crate) on: NaiveDate,
    pub(crate) to: NaiveTime,
}

const AFTER_REFRESH: TimeDelta = TimeDelta::minutes(5);
const NIGHTS_TO_THE_SAME_CLOCK_CHANGE: usize = 53 * 7;
const RESET_DELAY: TimeDelta = TimeDelta::minutes(2);

impl Dailies {
    pub(super) fn after(now: DateTime<Utc>, local: &impl TimeZone) -> Option<Self> {
        let mut refreshes = server_midnight()
            .runs(now, &New_York)
            .take(NIGHTS_TO_THE_SAME_CLOCK_CHANGE)
            .map(|at| (at, ahead_of_the_server(at, local)));
        let (_, next) = refreshes.next()?;
        let mut latest = next;
        let mut moves = None;
        for (at, ahead) in refreshes {
            latest = latest.max(ahead);
            if moves.is_none() && ahead != next {
                moves = Some(Move {
                    on: at.with_timezone(local).date_naive(),
                    to: time_past_midnight(ahead),
                });
            }
        }
        Some(Self {
            refresh: time_past_midnight(next),
            start: time_past_midnight(latest + AFTER_REFRESH),
            moves,
        })
    }
}

fn server_midnight() -> ScheduleTrigger {
    ScheduleTrigger::every_day(NaiveTime::MIN)
}

fn ahead_of_the_server(at: DateTime<Utc>, local: &impl TimeZone) -> TimeDelta {
    let seconds = |offset: FixedOffset| i64::from(offset.local_minus_utc());
    let here = at.with_timezone(local).offset().fix();
    let server = at.with_timezone(&New_York).offset().fix();
    TimeDelta::seconds(seconds(here) - seconds(server))
}

fn time_past_midnight(ahead: TimeDelta) -> NaiveTime {
    NaiveTime::MIN.overflowing_add_signed(ahead).0
}

fn after_each_refresh(
    days: Days,
    through: DateTime<Utc>,
    taken: &[NaiveTime],
    local: &impl TimeZone,
) -> Option<(ScheduleTrigger, DateTime<Utc>)> {
    let start = Dailies::after(through, local)?.start;
    let before = start - AFTER_REFRESH + RESET_DELAY;
    let at = taken
        .iter()
        .filter(|other| (before..=start).contains(*other))
        .min()
        .map_or(start, |other| before.min(*other - TimeDelta::minutes(1)));
    let start_after = |refresh| ScheduleTrigger::every_day(at).after(refresh, local);
    let weekday = |at: DateTime<Utc>| at.with_timezone(local).weekday();
    let covered = through.checked_sub_signed(RESET_DELAY)?;
    let handled = start_after(server_midnight().latest(covered, &New_York)?)?;
    let next = server_midnight()
        .runs(covered, &New_York)
        .find(|refresh| days.0.contains(weekday(*refresh)))?;
    let days = if weekday(start_after(next)?) == weekday(next) {
        days
    } else {
        Days(days.0.iter(Weekday::Mon).map(|day| day.succ()).collect())
    };
    Some((ScheduleTrigger { at, days }, through.max(handled)))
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
        trigger
            .runs(from, local)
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
        Asia::{Kolkata, Manila},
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
        trigger
            .runs(at(local, from), local)
            .take(count)
            .map(|at| shown(local, at))
            .collect()
    }

    fn clock(time: &str) -> NaiveTime {
        NaiveTime::parse_from_str(time, "%H:%M").unwrap()
    }

    fn daily_at(time: &str, on: &[Weekday]) -> ScheduleTrigger {
        ScheduleTrigger {
            at: clock(time),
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
    fn occurrence_search_stops_at_the_limits_of_utc() {
        let first = DateTime::<Utc>::MIN_UTC;
        let last = DateTime::<Utc>::MAX_UTC;
        let nightly = ScheduleTrigger::every_day(clock("21:05"));
        assert_eq!(nightly.latest(first, &Bogota), None);
        assert_eq!(nightly.after(last, &Bogota), None);
        let last_run = nightly.latest(last, &Bogota).unwrap();
        assert_eq!(
            first_shared(
                nightly,
                nightly,
                last - TimeDelta::days(1),
                TimeDelta::days(7),
                &Bogota
            ),
            Some(last_run)
        );
        assert_eq!(Dailies::after(last, &Bogota), None);

        let midnight = daily_at("00:00", &[first.weekday()]);
        assert_eq!(midnight.latest(first, &chrono_tz::Asia::Tokyo), None);
        let late = daily_at("23:00", &[last.weekday()]);
        assert_eq!(late.after(last, &Los_Angeles), None);
    }

    #[test]
    fn a_schedule_needs_a_time_and_a_day() {
        for incomplete in [
            r#"{"kind":"daily","at":"03:00:00","days":[]}"#,
            r#"{"kind":"daily","days":["Mon"]}"#,
        ] {
            assert!(serde_json::from_str::<ScheduleTrigger>(incomplete).is_err());
        }
        let parsed = serde_json::from_str::<ScheduleTrigger>(
            r#"{"kind":"daily","at":"03:00:00","days":["Mon","Fri"]}"#,
        );
        assert_eq!(parsed.unwrap(), daily_at("03:00", &[Mon, Fri]));
    }

    const WEEK: [Weekday; 7] = [Mon, Tue, Wed, Thu, Fri, Sat, Sun];

    #[test]
    fn dailies_start_five_minutes_after_their_latest_refresh_of_the_year() {
        let moves = |on: &str, to| {
            Some(Move {
                on: on.parse().unwrap(),
                to: clock(to),
            })
        };
        for (zone, now, refresh, start, moved) in [
            (Los_Angeles, "2026-07-01 12:00", "21:00", "21:05", None),
            (New_York, "2026-12-10 12:00", "00:00", "00:05", None),
            (
                Manila,
                "2026-07-01 12:30",
                "12:00",
                "13:05",
                moves("2026-11-02", "13:00"),
            ),
            (
                Manila,
                "2026-12-10 12:30",
                "13:00",
                "13:05",
                moves("2027-03-15", "12:00"),
            ),
            (
                London,
                "2026-03-10 12:00",
                "04:00",
                "05:05",
                moves("2026-03-29", "05:00"),
            ),
            (
                London,
                "2026-12-10 12:00",
                "05:00",
                "05:05",
                moves("2027-03-15", "04:00"),
            ),
            (
                Bogota,
                "2026-07-01 12:00",
                "23:00",
                "00:05",
                moves("2026-11-02", "00:00"),
            ),
            (
                Kolkata,
                "2026-12-10 12:00",
                "10:30",
                "10:35",
                moves("2027-03-15", "09:30"),
            ),
        ] {
            assert_eq!(
                Dailies::after(at(&zone, now), &zone),
                Some(Dailies {
                    refresh: clock(refresh),
                    start: clock(start),
                    moves: moved,
                }),
                "{zone} {now}"
            );
        }
    }

    #[test]
    fn dailies_never_start_twice_between_two_refreshes_in_any_zone() {
        let from = at(&New_York, "2026-03-09 12:00");
        for zone in chrono_tz::TZ_VARIANTS {
            let start = Dailies::after(from, &zone).unwrap().start;
            let refreshes: Vec<_> = server_midnight().runs(from, &New_York).take(400).collect();
            let starts: Vec<_> = ScheduleTrigger::every_day(start)
                .runs(refreshes[0], &zone)
                .take(399)
                .collect();
            for (between, start) in refreshes.windows(2).zip(starts) {
                assert!(between[0] < start && start < between[1], "{zone} {start}");
            }
        }
    }

    fn converted(zone: &Tz, days: &[Weekday], through: DateTime<Utc>) -> Schedule {
        let saved = serde_json::json!({
            "trigger": { "kind": "reset", "days": days },
            "through": through,
        });
        let saved = SavedSchedule::deserialize(saved).unwrap();
        assert!(saved.follows_the_reset());
        saved.at_a_fixed_time(&[], zone).unwrap()
    }

    #[test]
    fn a_saved_reset_that_already_ran_waits_for_the_next_refresh() {
        let ran = at(&Los_Angeles, "2026-12-10 21:02");
        let schedule = converted(&Los_Angeles, &WEEK, ran);
        assert_eq!(schedule.trigger, daily_at("21:05", &WEEK));
        let mut schedules = BTreeMap::from([(DAILY, schedule)]);
        let tomorrow = at(&Los_Angeles, "2026-12-11 21:05");
        for now in ["2026-12-10 21:03", "2026-12-10 21:05", "2026-12-11 09:00"] {
            let waiting = step(&mut schedules, at(&Los_Angeles, now), &Los_Angeles);
            assert!(waiting.due.is_empty(), "{now}");
            assert_eq!(waiting.wake, Some(tomorrow), "{now}");
        }
        assert_eq!(
            fired(&step(&mut schedules, tomorrow, &Los_Angeles)),
            [(DAILY, tomorrow)]
        );
    }

    #[test]
    fn a_saved_reset_missed_before_the_update_still_runs_once() {
        for (through, now, missed) in [
            ("2026-12-08 21:02", "2026-12-10 09:00", "2026-12-09 21:05"),
            ("2026-12-10 21:01", "2026-12-11 09:00", "2026-12-10 21:05"),
        ] {
            let schedule = converted(&Los_Angeles, &WEEK, at(&Los_Angeles, through));
            let mut schedules = BTreeMap::from([(DAILY, schedule)]);
            let now = at(&Los_Angeles, now);
            assert_eq!(
                fired(&step(&mut schedules, now, &Los_Angeles)),
                [(DAILY, at(&Los_Angeles, missed))]
            );
            assert!(step(&mut schedules, now, &Los_Angeles).due.is_empty());
        }
    }

    #[test]
    fn a_saved_reset_keeps_its_days_unless_its_new_time_falls_after_midnight() {
        for (zone, through, time, days) in [
            (Los_Angeles, "2026-07-02 21:02", "21:05", &[Thu, Sun][..]),
            (London, "2026-03-12 04:02", "05:05", &[Thu, Sun]),
            (Bogota, "2026-12-10 00:02", "00:05", &[Thu, Sun]),
            (Bogota, "2026-07-02 23:02", "00:05", &[Mon, Fri]),
            (Bogota, "2026-10-29 23:02", "00:05", &[Thu, Sun]),
        ] {
            let schedule = converted(&zone, &[Thu, Sun], at(&zone, through));
            assert_eq!(schedule.trigger, daily_at(time, days), "{zone} {through}");
        }
    }

    #[test]
    fn a_saved_reset_without_days_runs_every_day() {
        let saved = serde_json::json!({
            "trigger": { "kind": "reset" },
            "through": "2026-12-10T06:00:00Z",
        });
        let saved = SavedSchedule::deserialize(saved).unwrap();
        let schedule = saved.at_a_fixed_time(&[], &London).unwrap();
        assert_eq!(schedule.trigger, daily_at("05:05", &WEEK));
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
