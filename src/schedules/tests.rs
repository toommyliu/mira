use std::{cell::Cell, fs, os::unix::fs::PermissionsExt as _, rc::Rc, time::Duration};

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotificationCenter, NSSystemClockDidChangeNotification, NSSystemTimeZoneDidChangeNotification,
};

use super::{
    Days, Due, NextRun, ScheduleDriver, ScheduleStore,
    schedule::{RunResult, Schedule, ScheduleOutcome, ScheduleTrigger},
};
use crate::{
    accounts::{self, AccountsStore, setups::SetupId},
    data_file,
    test_support::scratch,
};

async fn missing(due: &Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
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
            restart_interrupted: false,
            at: "21:05:00".parse().unwrap(),
            days: Days::try_from(vec![chrono::Weekday::Sat, chrono::Weekday::Sun]).unwrap()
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
fn invalid_saved_triggers_are_left_out_even_when_the_other_fields_are_valid() {
    for trigger in [
        serde_json::json!({"at":"03:00:00.500","days":["Mon"]}),
        serde_json::json!({"kind":"daily","at":"03:00:00","days":["Mon"]}),
        serde_json::json!({"kind":"reset"}),
        serde_json::json!({"kind":"reset","at":"03:00:00","days":["Mon"]}),
        serde_json::json!({"kind":"other","at":"03:00:00","days":["Mon"]}),
        serde_json::json!({"kind":0,"at":"03:00:00","days":["Mon"]}),
        serde_json::json!({"kind":null,"at":"03:00:00","days":["Mon"]}),
    ] {
        let entry = serde_json::json!({"trigger":trigger, "through":"2026-12-09T06:00:00Z"});
        assert!(
            serde_json::from_value::<Schedule>(entry).is_err(),
            "{trigger}"
        );
    }
    let error = serde_json::from_value::<Schedule>(serde_json::json!({
        "trigger": {"at":"03:00:00","days":[]},
        "through": "2026-12-09T06:00:00Z",
    }))
    .err()
    .unwrap()
    .to_string();
    assert!(error.contains("at least one day"), "{error}");
}

#[gpui::test]
fn paused_schedules_show_overdue_and_waiting_states_without_writing(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.json");
    let inputs = dir.path().join("inputs");
    fs::write(&inputs, "{").unwrap();
    let original = serde_json::json!({"setups":{
        key(1): {"trigger":december_trigger(), "through":"2026-12-10T05:01:30Z"},
        key(2): {"trigger":december_trigger(), "through":"2026-12-10T05:02:00Z"}
    }});
    fs::write(&path, original.to_string()).unwrap();
    cx.update(|cx| crate::script_inputs::init(inputs, cx));
    open_scheduler(dir.path(), "2026-12-10T05:03:00Z".parse().unwrap(), cx);
    let next = |number| cx.read(|cx| super::planned(id(number), cx).unwrap().next);
    assert_eq!(next(1), Some(NextRun::Overdue));
    assert_eq!(next(2), Some(NextRun::Paused));
    let on_disk: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk, original);
}

#[gpui::test]
fn forgetting_a_schedule_keeps_the_others_and_ignores_unknown_ids(cx: &mut gpui::TestAppContext) {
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

fn daily_schedule() -> serde_json::Value {
    serde_json::json!({ "setups": { key(7): {
        "trigger": december_trigger(),
        "through": "2026-12-09T06:00:00Z"
    }}})
}

#[gpui::test]
fn removing_the_last_schedule_retries_even_with_nothing_left_to_run(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-remove-last");
    fs::write(folder.join("schedules.json"), daily_schedule().to_string()).unwrap();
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
    let mut saved = daily_schedule();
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
    let trigger = december_trigger();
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
    fs::write(&path, daily_schedule().to_string()).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    open_scheduler(&folder, "2026-12-10T05:03:00Z".parse().unwrap(), cx);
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
        "trigger": december_trigger(),
        "through": "2400-01-01T00:00:00Z",
    }}});
    fs::write(&path, far.to_string()).unwrap();
    open_scheduler(&folder, "2026-12-10T05:31:00Z".parse().unwrap(), cx);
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
    fs::write(&path, daily_schedule().to_string()).unwrap();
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
    fs::write(&path, daily_schedule().to_string()).unwrap();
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
            "trigger": { "at": "03:00:00", "days": ["Mon", "Tue"] },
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

#[gpui::test]
fn the_first_due_runs_are_reported_before_any_starts_and_the_timer_goes_on(
    cx: &mut gpui::TestAppContext,
) {
    #[derive(Default)]
    struct Log(Vec<(&'static str, DateTime<Utc>)>);
    impl gpui::Global for Log {}

    async fn started(due: &Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
        cx.update(|cx| cx.default_global::<Log>().0.push(("started", due.at)));
        Some(RunResult::Started)
    }

    let folder = scratch("schedules-reported");
    let path = folder.join("schedules.json");
    let trigger = serde_json::json!({ "at": "03:00:00", "days": Days::default() });
    let schedule = serde_json::json!({ "trigger": trigger, "through": "2026-12-08T00:00:00Z" });
    let setups = serde_json::json!({ "setups": { key(2): schedule } });
    fs::write(&path, setups.to_string()).unwrap();
    let day = |day| {
        local_instant(
            chrono::NaiveDate::from_ymd_opt(2026, 12, day)
                .unwrap()
                .and_hms_opt(3, 0, 0)
                .unwrap(),
        )
    };
    let opened = day(10) + TimeDelta::hours(1);
    cx.update(|cx| {
        let executor = cx.background_executor().clone();
        let since = executor.now();
        cx.set_global(AccountsStore::open(folder.join("accounts.json")));
        ScheduleDriver::open(path, move || opened + (executor.now() - since)).start_reporting(
            started,
            |due, cx| {
                let reported = due.unwrap().iter().map(|due| ("reported", due.at));
                cx.default_global::<Log>().0.extend(reported);
            },
            cx,
        );
    });
    cx.run_until_parked();
    let log = |cx: &gpui::TestAppContext| cx.read(|cx| cx.global::<Log>().0.clone());
    assert_eq!(log(cx), [("reported", day(10)), ("started", day(10))]);
    cx.executor()
        .advance_clock(Duration::from_secs(24 * 60 * 60));
    assert_eq!(log(cx)[2..], [("started", day(11))]);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn due_runs_are_not_reported_when_the_saved_data_is_unreliable(cx: &mut gpui::TestAppContext) {
    let left_out = serde_json::json!({ "setups": { "first": {} } }).to_string();
    for (damaged, reliable) in [
        (None, true),
        (Some(("schedules.json", "{")), false),
        (Some(("schedules.json", &*left_out)), false),
        (Some(("accounts.json", "{")), false),
        (Some(("inputs", "blocked")), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        if let Some((name, contents)) = damaged {
            fs::write(dir.path().join(name), contents).unwrap();
        }
        let [schedules, accounts, inputs] =
            ["schedules.json", "accounts.json", "inputs"].map(|name| dir.path().join(name));
        let reported = Rc::new(Cell::new(None));
        cx.update(|cx| {
            crate::script_inputs::init(inputs, cx);
            cx.set_global(AccountsStore::open(accounts));
            let reported = reported.clone();
            ScheduleDriver::open(schedules, Utc::now).start_reporting(
                missing,
                move |due, _| reported.set(Some(due.is_some())),
                cx,
            );
        });
        assert_eq!(reported.get(), Some(reliable), "{damaged:?}");
    }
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
    let passed = super::local(opened - TimeDelta::hours(1));
    cx.update(|cx| super::save(id(2), ScheduleTrigger::every_day(passed.time()), cx).unwrap());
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
fn new_schedules_start_five_minutes_after_new_york_midnight_on_this_macs_clock(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-refresh-time");
    open_scheduler(&folder, "2026-12-10T12:00:00Z".parse().unwrap(), cx);
    let midnight = "2026-12-11T05:00:00Z".parse().unwrap();
    assert_eq!(cx.read(super::refresh_time), super::local(midnight).time());
    assert_eq!(
        cx.read(super::default_start),
        super::local(midnight + TimeDelta::minutes(5)).time()
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_default_start_can_wrap_past_midnight() {
    let refresh = "23:58:00".parse().unwrap();
    assert_eq!(super::start_after_refresh(refresh).to_string(), "00:03:00");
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
                restart_interrupted: false,
                at: "21:05:00".parse().unwrap(),
                days: Days::try_from(vec![chrono::Weekday::Sat, chrono::Weekday::Sun]).unwrap(),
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
        serde_json::json!({ "at": "21:05:00", "days": ["Sat", "Sun"] })
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_versioned_schedule_file_is_left_untouched(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.json");
    let future = r#"{"version":1,"setups":{}}"#;
    fs::write(&path, future).unwrap();
    open_scheduler(dir.path(), Utc::now(), cx);
    let save = cx.update(|cx| super::save(id(1), december_trigger(), cx));
    assert!(matches!(save, Err(super::ScheduleError::Unsupported)));
    assert_eq!(fs::read_to_string(path).unwrap(), future);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[gpui::test]
fn startup_waits_to_retry_unread_schedules(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.json");
    fs::write(&path, WRITTEN).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let schedules = ScheduleStore::open(path.clone());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    cx.update(|cx| {
        accounts::install_from(dir.path(), cx);
        ScheduleDriver::new(schedules, Utc::now).start(missing, cx);
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| super::planned(id(1), cx)).is_none());
    cx.executor().advance_clock(Duration::from_secs(60));
    assert!(cx.read(|cx| super::planned(id(1), cx)).is_some());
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
fn a_save_retry_does_not_replace_restored_schedules(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-retry-after-restore");
    let path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let refused = cx.update(|cx| super::save(id(1), december_trigger(), cx));
    cx.run_until_parked();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(refused, Err(super::ScheduleError::Write(_))));
    assert!(cx.read(super::unsaved).is_some());

    let restored = daily_schedule().to_string();
    fs::write(&path, &restored).unwrap();
    cx.executor().advance_clock(Duration::from_secs(120));
    cx.run_until_parked();

    assert_eq!(fs::read_to_string(&path).unwrap(), restored);
    assert!(!data_file::backed_up(&folder, &restored));
    assert!(cx.read(|cx| super::planned(id(7), cx)).is_some());
    assert!(cx.read(|cx| super::planned(id(1), cx)).is_none());
    assert_eq!(cx.read(super::unsaved), None);

    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_late_run_result_does_not_replace_restored_schedules(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-started-before-restore");
    let path = folder.join("schedules.json");
    fs::write(&path, daily_schedule().to_string()).unwrap();
    let now = "2026-12-10T05:03:00Z".parse().unwrap();
    cx.update(|cx| {
        accounts::install_from(&folder, cx);
        ScheduleDriver::open(path.clone(), move || now).start(started_late, cx);
    });
    cx.run_until_parked();
    let restored = daily_schedule().to_string().replace(&key(7), &key(9));
    fs::write(&path, restored).unwrap();
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
    assert_eq!(kept, [id(9)]);
    fs::remove_dir_all(folder).unwrap();
}

async fn started_late(_: &Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
    cx.background_executor().timer(Duration::from_secs(5)).await;
    Some(RunResult::Started)
}

fn december_trigger() -> ScheduleTrigger {
    let due = "2026-12-10T05:02:00Z".parse().unwrap();
    ScheduleTrigger::every_day(super::local(due).time())
}

#[gpui::test]
fn a_save_rechecks_overlaps_after_an_external_edit(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-save-during-restore");
    open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    cx.update(|cx| super::save(id(1), december_trigger(), cx))
        .unwrap();
    let seen = std::cell::RefCell::new(Vec::new());
    let nothing_overlaps = |cx: &gpui::App| {
        let shared = super::sharing_a_start(id(2), december_trigger(), cx);
        if seen.borrow().is_empty() {
            data_file::write_json(&folder.join("schedules.json"), &daily_schedule()).unwrap();
        }
        seen.borrow_mut().push(shared);
        None
    };
    cx.update(|cx| super::save_checked(id(2), december_trigger(), nothing_overlaps, cx))
        .unwrap();

    assert_eq!(seen.take(), [vec![id(1)], vec![id(7)]]);
    let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
    assert_eq!(kept, [id(2), id(7)]);
    fs::remove_dir_all(folder).unwrap();
}

impl super::ScheduleOverlap {
    pub(crate) fn sample() -> Self {
        Self {
            account: accounts::AccountId::of("main"),
            account_name: "Main".into(),
            setup: id(7),
            setup_name: "Farm".into(),
        }
    }
}

#[gpui::test]
fn an_overlap_with_a_schedule_restored_during_the_save_is_refused(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-overlap-during-restore");
    open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    let restored = Cell::new(false);
    let overlap = |cx: &gpui::App| {
        let shared = super::sharing_a_start(id(2), december_trigger(), cx);
        if !restored.replace(true) {
            data_file::write_json(&folder.join("schedules.json"), &daily_schedule()).unwrap();
        }
        (!shared.is_empty()).then(super::ScheduleOverlap::sample)
    };
    let refused = cx.update(|cx| super::save_checked(id(2), december_trigger(), overlap, cx));
    assert!(matches!(refused, Err(super::ScheduleError::Overlap(_))));
    let kept: Vec<_> = open(&folder).schedules.into_keys().collect();
    assert_eq!(kept, [id(7)]);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_removal_survives_a_change_made_outside_mira(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-removed-after-outside-change");
    let path = open_scheduler(&folder, "2026-12-09T09:00:00Z".parse().unwrap(), cx);
    for setup in [1, 2] {
        cx.update(|cx| super::save(id(setup), december_trigger(), cx))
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
    cx.update(|cx| super::save(id(1), december_trigger(), cx))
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
fn a_run_that_comes_due_during_an_external_edit_uses_the_new_schedules(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-due-during-move");
    let path = folder.join("schedules.json");
    fs::write(&path, daily_schedule().to_string()).unwrap();
    let launched = Rc::new(std::cell::RefCell::new(Vec::new()));
    struct Launched(Rc<std::cell::RefCell<Vec<SetupId>>>);
    impl gpui::Global for Launched {}
    async fn note(due: &Due, cx: &mut gpui::AsyncApp) -> Option<RunResult> {
        cx.update(|cx| cx.global::<Launched>().0.borrow_mut().push(due.setup));
        Some(RunResult::Started)
    }
    cx.update(|cx| {
        cx.set_global(Launched(launched.clone()));
        accounts::install_from(&folder, cx);
        let store = ScheduleStore::open(path.clone());
        let replaced = Cell::new(false);
        let now = move || {
            if !replaced.replace(true) {
                fs::write(
                    &path,
                    daily_schedule().to_string().replace(&key(7), &key(9)),
                )
                .unwrap();
            }
            "2026-12-10T05:03:00Z".parse().unwrap()
        };
        ScheduleDriver::new(store, now).start(note, cx);
    });
    cx.run_until_parked();
    let farm = id(9);
    assert_eq!(launched.take(), [farm]);
    let kept = open(&folder).schedules;
    assert_eq!(kept.keys().copied().collect::<Vec<_>>(), [farm]);
    assert_eq!(kept[&farm].last.unwrap().result, RunResult::Started);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_due_run_waits_if_the_schedule_replacing_it_cannot_be_read(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.json");
    fs::write(&path, daily_schedule().to_string()).unwrap();
    let store = open(dir.path());
    let replaced = Cell::new(false);
    let now = move || {
        if !replaced.replace(true) {
            fs::write(&path, r#"{"version":1,"setups":{}}"#).unwrap();
        }
        "2026-12-10T05:03:00Z".parse().unwrap()
    };
    cx.update(|cx| {
        cx.set_global(ScheduleDriver::new(store, now));
        assert!(super::take_due(cx).is_none());
    });
}

#[gpui::test]
fn retries_that_keep_failing_leave_one_copy_of_the_schedules_mira_left_out(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-one-backup");
    let path = folder.join("schedules.json");
    let mut saved = daily_schedule();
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
    let refused = cx.update(|cx| super::save(id(1), december_trigger(), cx));
    assert!(matches!(refused, Err(super::ScheduleError::Unread)));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cx.update(|cx| super::save(id(1), december_trigger(), cx))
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
    cx.update(|cx| super::save(id(7), december_trigger(), cx))
        .unwrap();

    let blocked = data_file::block_replacement(&schedules_path);
    let removed = cx.update(|cx| super::forget(id(7), cx));
    assert!(matches!(removed, Err(super::ScheduleError::Write(_))));
    assert!(cx.read(super::unsaved).is_some());

    fs::set_permissions(&accounts_path, fs::Permissions::from_mode(0o000)).unwrap();
    let mut app = cx.to_async();
    AccountsStore::sync(&mut app).await.unwrap();
    assert!(cx.read(|cx| AccountsStore::read(cx).open_error().is_some()));
    assert!(cx.read(super::unsaved).is_some());

    fs::set_permissions(&accounts_path, fs::Permissions::from_mode(0o600)).unwrap();
    AccountsStore::sync(&mut app).await.unwrap();
    assert!(!cx.read(|cx| AccountsStore::read(cx).open_error().is_some()));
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
    fs::write(&schedules_path, daily_schedule().to_string()).unwrap();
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
