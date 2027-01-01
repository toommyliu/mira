use std::{collections::BTreeMap, fmt, iter};

use chrono::{
    DateTime, Datelike as _, NaiveDate, NaiveDateTime, NaiveTime, SubsecRound as _, TimeDelta,
    TimeZone, Timelike as _, Utc, Weekday, WeekdaySet,
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};

use crate::accounts::setups::SetupId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScheduleTrigger {
    pub(crate) at: NaiveTime,
    pub(crate) days: Days,
    #[serde(skip_serializing_if = "is_false")]
    pub(crate) restart_interrupted: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn parse_clock_seconds(text: &str) -> Option<NaiveTime> {
    let [h1, h2, b':', m1, m2, b':', s1, s2] = text.as_bytes() else {
        return None;
    };
    if ![h1, h2, m1, m2, s1, s2].into_iter().all(u8::is_ascii_digit) {
        return None;
    }
    let at = NaiveTime::parse_from_str(text, "%H:%M:%S").ok()?;
    (at.nanosecond() == 0).then_some(at)
}

impl<'de> Deserialize<'de> for ScheduleTrigger {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TriggerVisitor;

        impl<'de> Visitor<'de> for TriggerVisitor {
            type Value = ScheduleTrigger;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a schedule object with at and days")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields, rename_all = "camelCase")]
                struct Fields {
                    at: String,
                    days: Days,
                    #[serde(default)]
                    restart_interrupted: bool,
                }

                let Fields {
                    at,
                    days,
                    restart_interrupted,
                } = Fields::deserialize(de::value::MapAccessDeserializer::new(map))?;
                let at = parse_clock_seconds(&at)
                    .ok_or_else(|| de::Error::custom("a schedule time must be HH:MM:SS"))?;
                Ok(ScheduleTrigger {
                    at,
                    days,
                    restart_interrupted,
                })
            }
        }

        deserializer.deserialize_map(TriggerVisitor)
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

impl RunResult {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Started => "Started",
            Self::NoSetup => "Setup not found",
            Self::AccountsUnreadable => "Accounts unreadable",
            Self::NoScript => "No script",
            Self::NoMembers => "No accounts",
            Self::DotnetUnavailable => ".NET unavailable",
            Self::ScriptBroken => "Script broken",
            Self::NeedsInputs => "Needs inputs",
            Self::InputsUnreadable => "Inputs unreadable",
            Self::Unavailable => "Unavailable",
        }
    }
}

impl ScheduleTrigger {
    pub(crate) fn every_day(at: NaiveTime) -> Self {
        Self {
            at,
            days: Days::default(),
            restart_interrupted: false,
        }
    }

    fn on(self, day: NaiveDate, local: &impl TimeZone) -> Option<DateTime<Utc>> {
        if !self.days.0.contains(day.weekday()) {
            return None;
        }
        instant(local, day.and_time(self.at))
    }

    // A local date can differ from UTC by one day.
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
    local: &impl TimeZone,
) -> Option<DateTime<Utc>> {
    // A shared weekday always recurs, even if today's time already ran in
    // the first copy of a repeated hour.
    if one.at == other.at
        && let Some(days) = Days::of(one.days.0.intersection(other.days.0))
    {
        return ScheduleTrigger { days, ..one }.after(from, local);
    }

    // Different wall times can still coincide when the clock skips ahead.
    let runs = |trigger: ScheduleTrigger| {
        iter::successors(trigger.after(from, local), move |at| {
            trigger.after(*at, local)
        })
        .take_while(move |at| *at - from <= TimeDelta::days(7))
    };
    let others: Vec<_> = runs(other).collect();
    runs(one).find(|at| others.contains(at))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub(crate) setup: SetupId,
    pub(crate) restart_interrupted: bool,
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
            step.due.push(Due {
                setup: *setup,
                at,
                restart_interrupted: trigger.restart_interrupted,
            });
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
        Australia::Lord_Howe,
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
        ScheduleTrigger {
            at: NaiveTime::parse_from_str(time, "%H:%M").unwrap(),
            days: days(on),
            restart_interrupted: false,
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
    fn weekly_conflicts_include_the_next_start_after_a_clock_change() {
        let monday = daily_at("09:00", &[Mon]);
        let weekdays = daily_at("09:00", &[Mon, Tue, Wed, Thu, Fri]);
        for (zone, from, next) in [
            (Los_Angeles, "2026-10-26 09:30", "2026-11-02 09:00"),
            (Lord_Howe, "2026-03-30 09:15", "2026-04-06 09:00"),
            (Bogota, "2026-10-26 09:00", "2026-11-02 09:00"),
        ] {
            let (from, next) = (at(&zone, from), at(&zone, next));
            assert_eq!(
                first_shared(monday, weekdays, from, &zone),
                Some(next),
                "{zone}"
            );
        }
    }

    #[test]
    fn a_weekly_conflict_in_the_repeated_hour_is_next_week() {
        let sunday = daily_at("01:30", &[Sun]);
        let second = Los_Angeles
            .from_local_datetime(&wall("2026-11-01 01:15"))
            .latest()
            .unwrap()
            .to_utc();
        assert_eq!(
            first_shared(sunday, sunday, second, &Los_Angeles),
            Some(at(&Los_Angeles, "2026-11-08 01:30"))
        );
    }

    #[test]
    fn different_sunday_times_coincide_only_when_the_clock_skips_them() {
        let early = daily_at("02:10", &[Sun]);
        let late = daily_at("02:50", &[Sun]);
        let shared = |from| first_shared(early, late, from, &Los_Angeles);
        let resumed = at(&Los_Angeles, "2026-03-08 03:00");
        assert_eq!(shared(at(&Los_Angeles, "2026-03-01 02:30")), Some(resumed));
        assert_eq!(shared(resumed), None);
    }

    #[test]
    fn occurrence_search_stops_at_the_limits_of_utc() {
        let first = DateTime::<Utc>::MIN_UTC;
        let last = DateTime::<Utc>::MAX_UTC;
        let daily = ScheduleTrigger::every_day(NaiveTime::MIN);
        assert_eq!(daily.latest(first, &Bogota), None);
        assert_eq!(daily.after(last, &Bogota), None);
        assert_eq!(
            first_shared(daily, daily, last - TimeDelta::days(1), &Bogota),
            daily.latest(last, &Bogota)
        );

        let midnight = daily_at("00:00", &[first.weekday()]);
        assert_eq!(midnight.latest(first, &chrono_tz::Asia::Tokyo), None);
        let late = daily_at("23:00", &[last.weekday()]);
        assert_eq!(late.after(last, &Los_Angeles), None);
    }

    #[test]
    fn triggers_require_a_time_and_nonempty_days() {
        let trigger = daily_at("03:00", &[Mon, Fri]);
        let json = serde_json::json!({"at":"03:00:00","days":["Mon","Fri"]});
        assert_eq!(serde_json::to_value(trigger).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<ScheduleTrigger>(json).unwrap(),
            trigger
        );
        for invalid in [
            r#"{"at":"03:00:00","days":[]}"#,
            r#"{"at":"03:00:00"}"#,
            r#"["03:00:00",["Mon"]]"#,
            r#"{"at":"03:00","days":["Mon"]}"#,
            r#"{"at":" 3:00:00","days":["Mon"]}"#,
            r#"{"at":"03: 0:00","days":["Mon"]}"#,
            r#"{"at":"03:00:00.5","days":["Mon"]}"#,
            r#"{"at":"23:59:60","days":["Mon"]}"#,
            r#"{"kind":"daily","at":"03:00:00","days":["Mon"]}"#,
            r#"{"kind":"reset","days":["Mon"]}"#,
            r#"{"at":"03:00:00","days":["Mon"],"zone":"UTC"}"#,
        ] {
            assert!(
                serde_json::from_str::<ScheduleTrigger>(invalid).is_err(),
                "{invalid}"
            );
        }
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
