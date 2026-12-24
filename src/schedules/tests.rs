use std::{cell::Cell, fs, os::unix::fs::PermissionsExt as _, rc::Rc, time::Duration};

use chrono::{DateTime, TimeDelta, TimeZone as _, Timelike as _, Utc};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotificationCenter, NSSystemClockDidChangeNotification, NSSystemTimeZoneDidChangeNotification,
};

use super::{
    Days, ScheduleDriver, ScheduleStore,
    schedule::{RunResult, ScheduleOutcome, ScheduleTrigger},
};
use crate::{
    accounts::{self, AccountsStore, setups::SetupId},
    data_file,
    test_support::scratch,
};

async fn missing(due: &super::Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
    cx.update(|cx| {
        assert!(AccountsStore::read(cx).setup(due.setup).is_none());
        Some(RunResult::NoSetup)
    })
}

fn init(path: std::path::PathBuf, now: impl Fn() -> DateTime<Utc> + 'static, cx: &mut gpui::App) {
    ScheduleDriver::open(path, now).start(missing, cx);
}

fn id(number: u128) -> SetupId {
    SetupId::numbered(number)
}

fn key(number: u128) -> String {
    format!("00000000-0000-4000-8000-{number:012}")
}

fn open(folder: &std::path::Path) -> ScheduleStore {
    ScheduleStore::open(folder.join("schedules.json"))
}

const WRITTEN: &str = r#"{
  "setups": {
    "00000000-0000-4000-8000-000000000001": {
      "trigger": {
        "kind": "daily",
        "at": "21:05:00",
        "days": [
          "Mon",
          "Tue",
          "Wed",
          "Thu",
          "Fri",
          "Sat",
          "Sun"
        ]
      },
      "through": "2026-12-01T09:00:00Z"
    },
    "00000000-0000-4000-8000-000000000002": {
      "trigger": {
        "kind": "daily",
        "at": "03:00:00",
        "days": [
          "Mon",
          "Wed",
          "Fri"
        ]
      },
      "through": "2026-12-09T03:00:00Z",
      "last": {
        "at": "2026-12-09T03:00:00Z",
        "result": "started"
      }
    },
    "00000000-0000-4000-8000-000000000003": {
      "trigger": {
        "kind": "daily",
        "at": "21:05:00",
        "days": [
          "Sat",
          "Sun"
        ]
      },
      "through": "2026-12-06T05:02:00Z",
      "last": {
        "at": "2026-12-06T05:02:00Z",
        "result": "noScript"
      }
    }
  }
}
"#;

#[test]
fn a_written_file_loads_and_saves_back_unchanged() {
    let folder = scratch("schedules-round-trip");
    let path = folder.join("schedules.json");
    fs::write(&path, WRITTEN).unwrap();
    let mut store = open(&folder);
    assert_eq!(
        store.schedules[&id(2)].last,
        Some(ScheduleOutcome {
            at: "2026-12-09T03:00:00Z".parse().unwrap(),
            result: RunResult::Started,
        })
    );
    assert_eq!(
        store.schedules[&id(3)].trigger,
        ScheduleTrigger {
            at: chrono::NaiveTime::from_hms_opt(21, 5, 0).unwrap(),
            days: Days::of(
                [chrono::Weekday::Sat, chrono::Weekday::Sun]
                    .into_iter()
                    .collect()
            )
            .unwrap()
        }
    );
    store.save().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), WRITTEN);
    assert_eq!(open(&folder).schedules, store.schedules);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_file_that_is_not_json_or_has_no_setups_is_set_aside_and_mira_starts_with_no_schedules() {
    for (case, damaged) in [
        ("not json", WRITTEN.replacen('{', "", 1)),
        ("no setups", r#"{ "schedules": {} }"#.to_owned()),
    ] {
        let folder = scratch("schedules-unreadable");
        let path = folder.join("schedules.json");
        fs::write(&path, &damaged).unwrap();
        assert!(open(&folder).schedules.is_empty(), "{case}");
        assert!(data_file::backed_up(&folder, &damaged), "{case}");
        assert!(!path.exists(), "{case}");
        fs::remove_dir_all(folder).unwrap();
    }
}

fn left_out_until_the_next_save(case: &str, damaged: serde_json::Value, kept: &[u128]) {
    let folder = scratch(&format!("schedules-left-out-{case}"));
    let path = folder.join("schedules.json");
    let text = damaged.to_string();
    fs::write(&path, &text).unwrap();

    let mut store = open(&folder);
    let loaded: Vec<_> = store.schedules.keys().copied().collect();
    let expected: Vec<_> = kept.iter().map(|number| id(*number)).collect();
    assert_eq!(loaded, expected, "{case}");
    assert_eq!(fs::read_to_string(&path).unwrap(), text, "{case}");
    assert!(!data_file::backed_up(&folder, &text), "{case}");

    store.save().unwrap();
    assert!(data_file::backed_up(&folder, &text), "{case}");
    let rewritten: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let expected: serde_json::Map<_, _> = kept
        .iter()
        .map(|number| (key(*number), damaged["setups"][key(*number)].clone()))
        .collect();
    assert_eq!(
        rewritten["setups"],
        serde_json::Value::Object(expected),
        "{case}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_entry_that_cannot_be_read_is_left_out_and_copied_aside_before_the_file_is_rewritten() {
    let mut written: serde_json::Value = serde_json::from_str(WRITTEN).unwrap();
    written["setups"][key(1)]["trigger"] =
        serde_json::json!({ "kind": "once", "at": "2026-12-24T18:00:00Z" });
    written["setups"][key(3)]["trigger"]["days"] = serde_json::json!(["Someday"]);
    left_out_until_the_next_save("unreadable triggers", written, &[2]);
}

#[test]
fn an_entry_under_a_key_that_is_not_a_setup_id_is_left_out_and_the_others_load() {
    let mut written: serde_json::Value = serde_json::from_str(WRITTEN).unwrap();
    written["setups"]["first"] = written["setups"][key(1)].clone();
    written["setups"]["2"] = written["setups"][key(2)].clone();
    written["setups"]["0000000000004000800000000000000A"] = written["setups"][key(2)].clone();
    left_out_until_the_next_save("keys that are not ids", written, &[1, 2, 3]);
}

#[test]
fn an_entry_saved_as_switched_off_is_left_out_like_an_unreadable_one() {
    let mut written: serde_json::Value = serde_json::from_str(WRITTEN).unwrap();
    written["setups"][key(3)]["enabled"] = serde_json::json!(false);
    left_out_until_the_next_save("switched off", written, &[1, 2]);
}

#[test]
fn an_entry_whose_last_run_cannot_be_read_loads_with_none() {
    let folder = scratch("schedules-last-unreadable");
    let mut written: serde_json::Value = serde_json::from_str(WRITTEN).unwrap();
    written["setups"][key(2)]["last"]["result"] = serde_json::json!("vanished");
    fs::write(folder.join("schedules.json"), written.to_string()).unwrap();
    let store = open(&folder);
    assert_eq!(store.schedules[&id(2)].last, None);
    assert_eq!(
        store.schedules[&id(2)].through,
        "2026-12-09T03:00:00Z".parse::<DateTime<Utc>>().unwrap()
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_file_with_on_switches_and_late_limits_keeps_its_schedules() {
    let folder = scratch("schedules-earlier-shape");
    let path = folder.join("schedules.json");
    fs::write(
        &path,
        r#"{"setups":{"00000000-0000-4000-8000-000000000001":{"enabled":true,"trigger":{"kind":"daily","at":"03:00:00","days":["Mon","Tue","Wed","Thu","Fri","Sat","Sun"]},"graceMinutes":60,"through":"2026-12-10T11:00:00Z","last":{"at":"2026-12-10T11:00:00Z","result":"missed"}}}}"#,
    )
    .unwrap();
    let store = open(&folder);
    let daily = &store.schedules[&id(1)];
    assert_eq!(
        daily.trigger,
        ScheduleTrigger::every_day(chrono::NaiveTime::from_hms_opt(3, 0, 0).unwrap())
    );
    assert_eq!(daily.last, None);

    fs::write(
        &path,
        r#"{"setups":{"00000000-0000-4000-8000-000000000002":{"enabled":true,"trigger":{"kind":"reset","afterMinutes":30},"graceMinutes":15,"through":"2026-12-10T11:00:00Z"}}}"#,
    )
    .unwrap();
    assert_eq!(
        open(&folder).schedules[&id(2)].trigger.days,
        Days::default()
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_schedule_goes_when_its_setup_is_deleted(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-forget");
    fs::write(folder.join("schedules.json"), WRITTEN).unwrap();
    open_scheduler(&folder, "2026-12-01T09:00:00Z".parse().unwrap(), cx);
    cx.update(|cx| super::forget(id(1), cx)).unwrap();
    cx.update(|cx| super::forget(id(9), cx)).unwrap();
    let reopened = open(&folder);
    assert_eq!(
        reopened.schedules.keys().copied().collect::<Vec<_>>(),
        [id(2), id(3)]
    );
    fs::remove_dir_all(folder).unwrap();
}

fn saved_nightly(key: &str) -> String {
    serde_json::json!({ "setups": { key: {
        "trigger": super::nightly(),
        "through": "2026-12-09T06:00:00Z",
    }}})
    .to_string()
}

#[gpui::test]
fn removing_the_last_schedule_retries_even_with_nothing_left_to_run(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-remove-last");
    fs::write(folder.join("schedules.json"), saved_nightly(&key(7))).unwrap();
    open_scheduler(&folder, "2026-12-10T05:01:59Z".parse().unwrap(), cx);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let removed = cx.update(|cx| super::forget(id(7), cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(removed, Err(super::ScheduleError::Write(_))));
    assert_eq!(cx.read(|cx| super::planned(id(7), cx)), None);
    assert!(open(&folder).schedules.contains_key(&id(7)));
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(open(&folder).schedules.contains_key(&id(7)));
    cx.executor().advance_clock(Duration::from_secs(1));
    open_scheduler(&folder, "2026-12-10T06:00:00Z".parse().unwrap(), cx);
    assert_eq!(cx.read(|cx| super::planned(id(7), cx)), None);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn restarting_before_a_failed_removal_is_saved_loads_the_previous_schedule(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-restart-unsaved");
    let mut saved: serde_json::Value = serde_json::from_str(&saved_nightly(&key(7))).unwrap();
    saved["setups"][key(8)] = serde_json::json!({ "trigger": "unknown" });
    fs::write(folder.join("schedules.json"), saved.to_string()).unwrap();
    let now = "2026-12-09T09:00:00Z".parse().unwrap();
    open_scheduler(&folder, now, cx);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let removed = cx.update(|cx| super::forget(id(7), cx));
    cx.run_until_parked();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(removed, Err(super::ScheduleError::Backup(_))));
    assert_eq!(cx.read(|cx| super::planned(id(7), cx)), None);

    let path = open_scheduler(&folder, now, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(cx.read(|cx| super::planned(id(7), cx)).is_some());
    assert_eq!(fs::read_to_string(&path).unwrap(), saved.to_string());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_new_schedule_retries_at_most_a_minute_apart_and_stops_after_recovery(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-retry");
    let path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    let trigger = super::nightly();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let saved = cx.update(|cx| super::save(id(7), trigger, cx));
    cx.run_until_parked();
    for seconds in [1, 2, 4, 8, 16, 32] {
        cx.executor().advance_clock(Duration::from_secs(seconds));
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(saved, Err(super::ScheduleError::Write(_))));
    assert_eq!(
        cx.read(|cx| super::planned(id(7), cx)).unwrap().trigger,
        trigger
    );
    cx.executor().advance_clock(Duration::from_secs(59));
    assert!(open(&folder).schedules.is_empty());
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(open(&folder).schedules[&id(7)].trigger, trigger);
    fs::remove_file(&path).unwrap();
    cx.executor().advance_clock(Duration::from_secs(3600));
    assert!(!path.exists());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_due_schedule_still_starts_when_the_file_cannot_be_saved(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-unwritable");
    let path = folder.join("schedules.json");
    fs::write(&path, saved_nightly(&key(7))).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let now: DateTime<Utc> = "2026-12-10T05:03:00Z".parse().unwrap();
    cx.update(|cx| {
        cx.set_global(AccountsStore::open(folder.join("accounts.json")));
        init(path.clone(), move || now, cx)
    });
    cx.run_until_parked();
    let ran = Some(ScheduleOutcome {
        at: "2026-12-10T05:02:00Z".parse().unwrap(),
        result: RunResult::NoSetup,
    });
    let last = cx.read(|cx| cx.global::<ScheduleDriver>().store.schedules[&id(7)].last);
    assert_eq!(last, ran);

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(open(&folder).schedules[&id(7)].last, ran);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_schedule_taken_through_centuries_ahead_asks_for_a_wait_the_system_timer_can_hold(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-far-future");
    let path = folder.join("schedules.json");
    let far = serde_json::json!({ "setups": { key(7): {
        "trigger": super::nightly(),
        "through": "2400-01-01T00:00:00Z",
    }}});
    fs::write(&path, far.to_string()).unwrap();
    let now: DateTime<Utc> = "2026-12-10T05:31:00Z".parse().unwrap();
    cx.update(|cx| {
        cx.set_global(AccountsStore::open(folder.join("accounts.json")));
        init(path, move || now, cx)
    });
    let wait = cx.update(|cx| super::evaluate(missing, cx)).unwrap();
    assert!(wait.as_nanos() <= i64::MAX as u128, "{wait:?}");
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn waking_or_a_clock_change_fires_what_came_due_while_the_timer_was_stopped(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-system-changes");
    let path = folder.join("schedules.json");
    fs::write(&path, saved_nightly(&key(7))).unwrap();
    let opened: DateTime<Utc> = "2026-12-10T04:32:00Z".parse().unwrap();
    let asleep = Rc::new(Cell::new(TimeDelta::zero()));
    cx.update(|cx| {
        let executor = cx.background_executor().clone();
        let since = executor.now();
        let asleep = asleep.clone();
        cx.set_global(AccountsStore::open(folder.join("accounts.json")));
        init(
            path.clone(),
            move || opened + (executor.now() - since) + asleep.get(),
            cx,
        );
        super::wake_on_system_changes(cx);
    });
    let last = || {
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        saved["setups"][key(7)]["last"].clone()
    };
    cx.run_until_parked();
    assert_eq!(last(), serde_json::Value::Null);

    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let system = NSNotificationCenter::defaultCenter();
    let signals = unsafe {
        [
            (&workspace, NSWorkspaceDidWakeNotification, "2026-12-10"),
            (&system, NSSystemClockDidChangeNotification, "2026-12-11"),
            (&system, NSSystemTimeZoneDidChangeNotification, "2026-12-12"),
        ]
    };
    for (days, (center, name, day)) in (0..).zip(signals) {
        let before = last();
        asleep.set(TimeDelta::minutes(31) + TimeDelta::days(days));
        cx.run_until_parked();
        assert_eq!(last(), before);
        unsafe { center.postNotificationName_object(name, None) };
        cx.run_until_parked();
        assert_eq!(
            last(),
            serde_json::json!({ "at": format!("{day}T05:02:00Z"), "result": "noSetup" })
        );
    }
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_start_still_pending_when_a_later_occurrence_comes_due_leaves_the_later_result_as_the_last(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-pending-overtaken");
    let path = folder.join("schedules.json");
    fs::write(&path, saved_nightly(&key(7))).unwrap();
    let now = Rc::new(Cell::new(
        "2026-12-10T05:03:00Z".parse::<DateTime<Utc>>().unwrap(),
    ));
    cx.update(|cx| {
        let now = now.clone();
        cx.set_global(AccountsStore::open(folder.join("accounts.json")));
        init(path.clone(), move || now.get(), cx);
        super::evaluate(missing, cx);
    });

    now.set("2026-12-11T06:00:00Z".parse().unwrap());
    cx.update(|cx| super::evaluate(missing, cx));
    cx.run_until_parked();

    assert_eq!(
        open(&folder).schedules[&id(7)].last,
        Some(ScheduleOutcome {
            at: "2026-12-11T05:02:00Z".parse().unwrap(),
            result: RunResult::NoSetup,
        })
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_run_that_came_due_while_mira_was_closed_starts_when_it_opens(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-due-while-closed");
    let path = folder.join("schedules.json");
    fs::write(
        &path,
        serde_json::json!({ "setups": { key(2): {
            "trigger": { "kind": "daily", "at": "03:00:00", "days": ["Mon", "Tue"] },
            "through": "2026-11-30T12:00:00Z",
        }}})
        .to_string(),
    )
    .unwrap();
    open_scheduler(&folder, "2026-12-10T12:00:00Z".parse().unwrap(), cx);
    let tuesday = local_instant(
        chrono::NaiveDate::from_ymd_opt(2026, 12, 8)
            .unwrap()
            .and_hms_opt(3, 0, 0)
            .unwrap(),
    );
    assert_eq!(
        last(&path),
        serde_json::json!({ "at": tuesday, "result": "noSetup" })
    );
    fs::remove_dir_all(folder).unwrap();
}

fn open_scheduler(
    folder: &std::path::Path,
    opened: DateTime<Utc>,
    cx: &mut gpui::TestAppContext,
) -> std::path::PathBuf {
    let path = folder.join("schedules.json");
    let saved = path.clone();
    cx.update(|cx| {
        let executor = cx.background_executor().clone();
        let since = executor.now();
        cx.set_global(AccountsStore::open(folder.join("accounts.json")));
        init(saved, move || opened + (executor.now() - since), cx);
    });
    cx.run_until_parked();
    path
}

fn saved(path: &std::path::Path) -> serde_json::Value {
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    saved["setups"][key(2)].clone()
}

fn last(path: &std::path::Path) -> serde_json::Value {
    saved(path)["last"].clone()
}

fn daily_at(local: chrono::NaiveTime) -> ScheduleTrigger {
    ScheduleTrigger::every_day(local)
}

fn minute_of(at: DateTime<Utc>) -> chrono::NaiveDateTime {
    let wall = at.with_timezone(&chrono::Local).naive_local();
    wall.date()
        .and_hms_opt(wall.hour(), wall.minute(), 0)
        .unwrap()
}

fn local_instant(wall: chrono::NaiveDateTime) -> DateTime<Utc> {
    chrono::Local
        .from_local_datetime(&wall)
        .earliest()
        .unwrap()
        .to_utc()
}

#[gpui::test]
fn a_daily_schedule_saved_after_todays_time_waits_for_tomorrow(cx: &mut gpui::TestAppContext) {
    let opened: DateTime<Utc> = "2026-12-10T12:00:00Z".parse().unwrap();
    let folder = scratch("schedules-saved-late");
    let path = open_scheduler(&folder, opened, cx);
    let passed = minute_of(opened - TimeDelta::hours(1));
    cx.update(|cx| super::save(id(2), daily_at(passed.time()), cx).unwrap());
    cx.run_until_parked();
    assert_eq!(last(&path), serde_json::Value::Null);

    let tomorrow = local_instant(passed + TimeDelta::days(1));
    let wait = (tomorrow - opened).to_std().unwrap();
    cx.executor()
        .advance_clock(wait - std::time::Duration::from_secs(1));
    assert_eq!(last(&path), serde_json::Value::Null);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    assert_eq!(
        last(&path),
        serde_json::json!({ "at": tomorrow, "result": "noSetup" })
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn dailies_refresh_at_new_york_midnight_on_this_macs_clock(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-dailies");
    open_scheduler(&folder, "2026-12-10T12:00:00Z".parse().unwrap(), cx);
    let midnight = "2026-12-11T05:00:00Z".parse().unwrap();
    assert_eq!(
        cx.update(|cx| super::dailies(cx)).refresh,
        super::local(midnight).time()
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_saved_reset_becomes_a_fixed_time_once(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-converted");
    let path = folder.join("schedules.json");
    let followed = serde_json::json!({ "setups": { key(2): {
        "trigger": { "kind": "reset", "days": ["Sat", "Sun"] },
        "through": "2026-12-06T05:02:00Z",
        "last": { "at": "2026-12-06T05:02:00Z", "result": "started" },
    }}});
    fs::write(&path, followed.to_string()).unwrap();
    open_scheduler(&folder, "2026-12-06T08:00:00Z".parse().unwrap(), cx);

    let start = cx.update(|cx| super::dailies(cx)).start;
    let converted = saved(&path);
    assert_eq!(converted["trigger"]["kind"], "daily");
    assert_eq!(converted["trigger"]["at"], start.to_string());
    assert_eq!(converted["last"], followed["setups"][key(2)]["last"]);

    let written = fs::read_to_string(&path).unwrap();
    open_scheduler(&folder, "2026-12-06T08:00:00Z".parse().unwrap(), cx);
    assert_eq!(fs::read_to_string(&path).unwrap(), written);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_saved_reset_still_starts_before_the_schedules_it_used_to_start_before() {
    let folder = scratch("schedules-converted-clash");
    let path = folder.join("schedules.json");
    let through = "2026-12-06T08:00:00Z";
    let start_beside = |others: &[chrono::NaiveTime]| {
        let mut file = serde_json::json!({ "setups": { key(1): {
            "trigger": { "kind": "reset" },
            "through": through,
        }}});
        for (setup, at) in (2..).zip(others) {
            file["setups"][key(setup)] =
                serde_json::json!({ "trigger": daily_at(*at), "through": through });
        }
        fs::write(&path, file.to_string()).unwrap();
        open(&folder).schedules[&id(1)].trigger.at
    };
    let alone = start_beside(&[]);
    let refresh = alone - TimeDelta::minutes(5);
    for (others, expected) in [
        (&[1][..], 5),
        (&[2], 1),
        (&[3], 2),
        (&[4], 2),
        (&[5], 2),
        (&[6], 5),
        (&[2, 5], 1),
    ] {
        let after_refresh = |minutes| refresh + TimeDelta::minutes(minutes);
        let others: Vec<_> = others.iter().copied().map(after_refresh).collect();
        assert_eq!(start_beside(&others), after_refresh(expected), "{others:?}");
    }
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn editing_a_schedule_keeps_its_last_run(cx: &mut gpui::TestAppContext) {
    let opened: DateTime<Utc> = "2026-12-09T03:05:00Z".parse().unwrap();
    let folder = scratch("schedules-edit-keeps-last");
    fs::write(folder.join("schedules.json"), WRITTEN).unwrap();
    let path = open_scheduler(&folder, opened, cx);
    let before = last(&path).clone();
    cx.update(|cx| {
        super::save(
            id(2),
            ScheduleTrigger {
                at: chrono::NaiveTime::from_hms_opt(18, 30, 0).unwrap(),
                days: Days::of(
                    [chrono::Weekday::Sat, chrono::Weekday::Sun]
                        .into_iter()
                        .collect(),
                )
                .unwrap(),
            },
            cx,
        )
        .unwrap()
    });
    cx.run_until_parked();
    let after = saved(&path);
    assert_eq!(after["last"], before);
    assert_eq!(after["last"]["result"], "started");
    assert_eq!(
        after["trigger"],
        serde_json::json!({ "kind": "daily", "at": "18:30:00", "days": ["Sat", "Sun"] })
    );
    fs::remove_dir_all(folder).unwrap();
}

async fn started(_: &super::Due, _: &mut gpui::AsyncApp) -> Option<RunResult> {
    Some(RunResult::Started)
}

const OLD_ACCOUNTS: &str = r#"{
    "accounts": [],
    "setups": [{ "id": 7, "name": "Farm", "members": [] }]
}"#;

fn old_schedules() -> String {
    saved_nightly("7")
}

#[gpui::test]
async fn schedules_wait_for_a_move_that_accounts_json_holds_up_and_then_run(
    cx: &mut gpui::TestAppContext,
) {
    let trigger = super::nightly();
    for synced in [false, true] {
        let folder = scratch("schedules-deferred-move");
        let (accounts, path) = (folder.join("accounts.json"), folder.join("schedules.json"));
        fs::write(&accounts, "{ not json").unwrap();
        fs::write(&path, old_schedules()).unwrap();
        cx.update(|cx| {
            accounts::install_from(&folder, cx);
            let now = "2026-12-10T09:00:00Z".parse().unwrap();
            ScheduleDriver::open(path.clone(), move || now).start(started, cx);
        });
        cx.run_until_parked();
        let refused = cx.update(|cx| super::save(id(1), trigger, cx));
        assert!(matches!(refused, Err(super::ScheduleError::Unread)));
        cx.executor().advance_clock(Duration::from_secs(120));
        assert_eq!(fs::read_to_string(&path).unwrap(), old_schedules());

        fs::write(&accounts, OLD_ACCOUNTS).unwrap();
        if synced {
            AccountsStore::sync(&mut cx.to_async()).await.unwrap();
        } else {
            cx.update(AccountsStore::reload);
        }
        cx.run_until_parked();
        let farm = cx.read(|cx| AccountsStore::read(cx).setups()[0].id());
        let planned = cx.read(|cx| super::planned(farm, cx)).unwrap();
        assert_eq!(planned.trigger, trigger);
        assert_eq!(planned.last.unwrap().result, RunResult::Started);
        let kept = open(&folder).schedules;
        assert_eq!(kept.keys().copied().collect::<Vec<_>>(), [farm]);
        cx.update(|cx| super::save(id(1), trigger, cx)).unwrap();
        assert_eq!(open(&folder).schedules.len(), 2);
        fs::remove_dir_all(folder).unwrap();
    }
}

#[gpui::test]
fn a_file_mira_may_not_read_yet_is_left_alone_and_loads_once_it_can_be_read(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-no-permission");
    let path = folder.join("schedules.json");
    fs::write(&path, WRITTEN).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    open_scheduler(&folder, "2026-12-01T09:00:00Z".parse().unwrap(), cx);
    let refused = cx.update(|cx| super::forget(id(1), cx));
    assert!(matches!(refused, Err(super::ScheduleError::Unread)));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), WRITTEN);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(cx.read(|cx| super::planned(id(1), cx)).is_some());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn schedules_restored_with_old_accounts_while_mira_runs_load_and_outlive_the_next_save(
    cx: &mut gpui::TestAppContext,
) {
    let trigger = super::nightly();
    for saved_before in [false, true] {
        let folder = scratch("schedules-restored-while-running");
        let (accounts, path) = (folder.join("accounts.json"), folder.join("schedules.json"));
        cx.update(|cx| {
            accounts::install_from(&folder, cx);
            let now = "2026-12-10T09:00:00Z".parse().unwrap();
            ScheduleDriver::open(path.clone(), move || now).start(started, cx);
        });
        cx.run_until_parked();
        if saved_before {
            cx.update(|cx| super::save(id(1), trigger, cx)).unwrap();
        }

        fs::write(&accounts, OLD_ACCOUNTS).unwrap();
        fs::write(&path, old_schedules()).unwrap();
        AccountsStore::sync(&mut cx.to_async()).await.unwrap();
        cx.run_until_parked();
        let farm = cx.read(|cx| AccountsStore::read(cx).setups()[0].id());
        let planned = cx.read(|cx| super::planned(farm, cx)).unwrap();
        assert_eq!(planned.trigger, trigger);
        assert_eq!(planned.last.unwrap().result, RunResult::Started);

        cx.update(|cx| super::save(id(2), trigger, cx)).unwrap();
        let kept = open(&folder).schedules;
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[&farm].trigger, trigger);
        assert_eq!(kept[&id(2)].trigger, trigger);
        fs::remove_dir_all(folder).unwrap();
    }
}

#[gpui::test]
async fn schedules_stay_as_they_are_while_restored_accounts_cannot_be_moved(
    cx: &mut gpui::TestAppContext,
) {
    let trigger = super::nightly();
    let folder = scratch("schedules-restored-unmovable");
    let (accounts, path) = (folder.join("accounts.json"), folder.join("schedules.json"));
    cx.update(|cx| {
        accounts::install_from(&folder, cx);
        let now = "2026-12-10T09:00:00Z".parse().unwrap();
        ScheduleDriver::open(path.clone(), move || now).start(started, cx);
    });
    cx.run_until_parked();
    fs::write(&accounts, "{ not json").unwrap();
    fs::write(&path, old_schedules()).unwrap();
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    let refused = cx.update(|cx| super::save(id(1), trigger, cx));
    assert!(matches!(refused, Err(super::ScheduleError::Unread)));
    assert_eq!(fs::read_to_string(&path).unwrap(), old_schedules());

    fs::write(&accounts, OLD_ACCOUNTS).unwrap();
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    let farm = cx.read(|cx| AccountsStore::read(cx).setups()[0].id());
    assert!(cx.read(|cx| super::planned(farm, cx)).is_some());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_save_retried_after_old_files_are_restored_does_not_replace_their_schedules(
    cx: &mut gpui::TestAppContext,
) {
    for moved_before_the_retry in [true, false] {
        let folder = scratch("schedules-retry-after-restore");
        let path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        let refused = cx.update(|cx| super::save(id(1), super::nightly(), cx));
        cx.run_until_parked();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(refused, Err(super::ScheduleError::Write(_))));
        assert!(cx.read(super::unsaved).is_some());

        restore_old_files(&folder, &old_schedules());
        if moved_before_the_retry {
            move_on_another_thread(&folder);
        }
        let restored = fs::read_to_string(&path).unwrap();
        cx.executor().advance_clock(Duration::from_secs(120));
        cx.run_until_parked();

        let farm = move_on_another_thread(&folder);
        assert_eq!(
            open(&folder).schedules.into_keys().collect::<Vec<_>>(),
            [farm]
        );
        assert!(!data_file::backed_up(&folder, &restored));
        assert!(cx.read(|cx| super::planned(farm, cx)).is_some());
        assert!(cx.read(|cx| super::planned(id(1), cx)).is_none());
        assert_eq!(cx.read(super::unsaved), None);

        AccountsStore::sync(&mut cx.to_async()).await.unwrap();
        cx.update(|cx| super::save(id(2), super::nightly(), cx))
            .unwrap();
        cx.read(|cx| assert_eq!(AccountsStore::read(cx).setups()[0].id(), farm));
        assert_eq!(open(&folder).schedules.len(), 2);
        fs::remove_dir_all(folder).unwrap();
    }
}

#[gpui::test]
fn a_run_that_starts_as_old_schedules_are_moved_does_not_replace_them(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-started-during-move");
    let path = folder.join("schedules.json");
    fs::write(&path, saved_nightly(&key(7))).unwrap();
    let now = "2026-12-10T05:03:00Z".parse().unwrap();
    cx.update(|cx| {
        accounts::install_from(&folder, cx);
        ScheduleDriver::open(path.clone(), move || now).start(started_late, cx);
    });
    cx.run_until_parked();
    restore_old_files(&folder, &old_schedules());
    let farm = move_on_another_thread(&folder);
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
    assert_eq!(kept, [farm]);
    fs::remove_dir_all(folder).unwrap();
}

async fn started_late(_: &super::Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
    cx.background_executor().timer(Duration::from_secs(5)).await;
    Some(RunResult::Started)
}

fn restore_old_files(folder: &std::path::Path, schedules: &str) {
    fs::write(folder.join("accounts.json"), OLD_ACCOUNTS).unwrap();
    fs::write(folder.join("schedules.json"), schedules).unwrap();
}

fn move_on_another_thread(folder: &std::path::Path) -> SetupId {
    let accounts = folder.join("accounts.json");
    let store = std::thread::spawn(move || AccountsStore::open(accounts).setups()[0].id());
    store.join().unwrap()
}

#[gpui::test]
fn a_schedule_saved_as_old_files_are_restored_joins_theirs(cx: &mut gpui::TestAppContext) {
    for moved_before_the_write in [true, false] {
        let folder = scratch("schedules-save-during-restore");
        open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
        cx.update(|cx| super::save(id(1), super::nightly(), cx))
            .unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        let nothing_overlaps = |cx: &gpui::App| {
            let shared = super::sharing_a_start(id(2), super::nightly(), cx);
            if seen.borrow().is_empty() {
                restore_old_files(&folder, &old_schedules());
                if moved_before_the_write {
                    move_on_another_thread(&folder);
                }
            }
            seen.borrow_mut().push(shared);
            None
        };
        cx.update(|cx| super::save_checked(id(2), super::nightly(), nothing_overlaps, cx))
            .unwrap();

        let farm = move_on_another_thread(&folder);
        assert_eq!(seen.take(), [vec![id(1)], vec![farm]]);
        let mut expected = [farm, id(2)];
        expected.sort();
        let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
        assert_eq!(kept, expected);
        assert!(cx.read(|cx| super::planned(farm, cx)).is_some());
        fs::remove_dir_all(folder).unwrap();
    }
}

#[gpui::test]
fn an_overlap_with_a_schedule_restored_during_the_save_is_refused(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-overlap-during-restore");
    open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    let restored = Cell::new(false);
    let overlap = |cx: &gpui::App| {
        let shared = super::sharing_a_start(id(2), super::nightly(), cx);
        if !restored.replace(true) {
            restore_old_files(&folder, &old_schedules());
        }
        (!shared.is_empty()).then(|| "it overlaps".to_owned())
    };
    let refused = cx.update(|cx| super::save_checked(id(2), super::nightly(), overlap, cx));
    assert!(matches!(refused, Err(super::ScheduleError::Overlap(_))));
    let farm = move_on_another_thread(&folder);
    let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
    assert_eq!(kept, [farm]);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_removal_survives_a_change_made_outside_mira(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-removed-after-outside-change");
    let path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    for setup in [1, 2] {
        cx.update(|cx| super::save(id(setup), super::nightly(), cx))
            .unwrap();
    }
    let edited = fs::read_to_string(&path).unwrap().replace(&key(2), &key(3));
    fs::write(&path, edited).unwrap();
    cx.update(|cx| super::forget(id(1), cx)).unwrap();
    let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
    assert_eq!(kept, [id(3)]);
    assert!(cx.read(|cx| super::planned(id(2), cx)).is_none());
    assert!(cx.read(|cx| super::planned(id(3), cx)).is_some());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn unsaved_changes_outlive_a_change_to_the_files_permissions(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-unsaved-permissions");
    let path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    cx.update(|cx| super::save(id(1), super::nightly(), cx))
        .unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let removed = cx.update(|cx| super::forget(id(1), cx));
    assert!(matches!(removed, Err(super::ScheduleError::Write(_))));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(open(&folder).schedules.is_empty());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_run_that_comes_due_as_old_schedules_are_moved_starts_from_the_moved_ones(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-due-during-move");
    let path = folder.join("schedules.json");
    fs::write(&path, saved_nightly(&key(7))).unwrap();
    let launched = Rc::new(std::cell::RefCell::new(Vec::new()));
    struct Launched(Rc<std::cell::RefCell<Vec<SetupId>>>);
    impl gpui::Global for Launched {}
    async fn note(due: &super::Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
        cx.update(|cx| cx.global::<Launched>().0.borrow_mut().push(due.setup));
        Some(RunResult::Started)
    }
    let farm = Rc::new(Cell::new(None));
    cx.update(|cx| {
        cx.set_global(Launched(launched.clone()));
        accounts::install_from(&folder, cx);
        let (farm, folder) = (farm.clone(), folder.clone());
        let now = move || {
            if farm.get().is_none() {
                restore_old_files(&folder, &old_schedules());
                farm.set(Some(move_on_another_thread(&folder)));
            }
            "2026-12-10T05:03:00Z".parse().unwrap()
        };
        ScheduleDriver::open(path.clone(), now).start(note, cx);
    });
    cx.run_until_parked();
    let farm = farm.get().unwrap();
    assert_eq!(launched.take(), [farm]);
    let kept = open(&folder).schedules;
    assert_eq!(kept.keys().copied().collect::<Vec<_>>(), [farm]);
    assert_eq!(kept[&farm].last.unwrap().result, RunResult::Started);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn retries_that_keep_failing_leave_one_copy_of_the_schedules_mira_left_out(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-one-backup");
    let path = folder.join("schedules.json");
    let mut saved: serde_json::Value = serde_json::from_str(&saved_nightly(&key(7))).unwrap();
    saved["setups"][key(8)] = serde_json::json!({ "trigger": "unknown" });
    let text = saved.to_string();
    fs::write(&path, &text).unwrap();
    open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    let blocked = data_file::block_replacement(&path);
    let removed = cx.update(|cx| super::forget(id(7), cx));
    assert!(matches!(removed, Err(super::ScheduleError::Write(_))));
    for seconds in [1, 2, 4] {
        cx.executor().advance_clock(Duration::from_secs(seconds));
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    drop(blocked);
    cx.executor().advance_clock(Duration::from_secs(8));
    assert!(open(&folder).schedules.is_empty());
    assert!(data_file::backed_up(&folder, &text));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    let unlocked = std::process::Command::new("/usr/bin/chflags")
        .args(["-R", "nouchg"])
        .arg(&folder)
        .status();
    assert!(unlocked.unwrap().success());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_damaged_schedule_file_that_cannot_be_moved_aside_stays_unread_until_writable(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-damaged-locked");
    let path = folder.join("schedules.json");
    fs::write(&path, "{").unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    let refused = cx.update(|cx| super::save(id(1), super::nightly(), cx));
    assert!(matches!(refused, Err(super::ScheduleError::Unread)));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cx.update(|cx| super::save(id(1), super::nightly(), cx))
        .unwrap();
    assert!(data_file::backed_up(&folder, "{"));
    assert_eq!(open(&folder).schedules.len(), 1);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn temporary_unreadable_accounts_keep_unsaved_schedule_changes_and_retry(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-temp-unread-accounts");
    let accounts_path = folder.join("accounts.json");
    fs::write(&accounts_path, r#"{"version":2,"accounts":[],"setups":[]}"#).unwrap();
    let schedules_path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    cx.update(|cx| super::save(id(7), super::nightly(), cx))
        .unwrap();

    let blocked = data_file::block_replacement(&schedules_path);
    let removed = cx.update(|cx| super::forget(id(7), cx));
    assert!(matches!(removed, Err(super::ScheduleError::Write(_))));
    assert!(cx.read(super::unsaved).is_some());

    fs::set_permissions(&accounts_path, fs::Permissions::from_mode(0o000)).unwrap();
    let mut app = cx.to_async();
    AccountsStore::sync(&mut app).await.unwrap();
    assert!(cx.read(|cx| AccountsStore::read(cx).unmigrated()));
    assert!(cx.read(super::unsaved).is_some());

    fs::set_permissions(&accounts_path, fs::Permissions::from_mode(0o600)).unwrap();
    AccountsStore::sync(&mut app).await.unwrap();
    assert!(!cx.read(|cx| AccountsStore::read(cx).unmigrated()));
    assert!(cx.read(super::unsaved).is_some());
    assert_eq!(cx.read(|cx| super::planned(id(7), cx)), None);

    drop(blocked);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(cx.read(super::unsaved), None);
    assert!(open(&folder).schedules.is_empty());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn recovering_accounts_before_schedules_arms_the_retry_timer(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-recover-after-accounts");
    let accounts_path = folder.join("accounts.json");
    let schedules_path = folder.join("schedules.json");
    fs::write(&accounts_path, r#"{"version":2,"accounts":[],"setups":[]}"#).unwrap();
    fs::write(&schedules_path, saved_nightly(&key(7))).unwrap();
    fs::set_permissions(&accounts_path, fs::Permissions::from_mode(0o000)).unwrap();
    fs::set_permissions(&schedules_path, fs::Permissions::from_mode(0o000)).unwrap();
    open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| super::planned(id(7), cx)), None);

    fs::set_permissions(&accounts_path, fs::Permissions::from_mode(0o600)).unwrap();
    cx.update(AccountsStore::reload);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| super::planned(id(7), cx)), None);

    fs::set_permissions(&schedules_path, fs::Permissions::from_mode(0o600)).unwrap();
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(cx.read(|cx| super::planned(id(7), cx)).is_some());
    fs::remove_dir_all(folder).unwrap();
}
