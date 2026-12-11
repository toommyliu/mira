use std::{cell::Cell, fs, os::unix::fs::PermissionsExt as _, rc::Rc};

use chrono::{DateTime, TimeDelta, TimeZone as _, Timelike as _, Utc};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotificationCenter, NSSystemClockDidChangeNotification, NSSystemTimeZoneDidChangeNotification,
};

use super::{
    Days, Plan, Scheduler, Store,
    schedule::{Outcome, RunResult, Trigger},
};
use crate::{data_file, setups::SetupId, storyboard::scratch};

fn id(number: u64) -> SetupId {
    SetupId::numbered(number)
}

fn open(folder: &std::path::Path) -> Store {
    Store::open(folder.join("schedules.json"), &folder.join("accounts.json"))
}

fn save_setups(folder: &std::path::Path, names: &[&str]) {
    let setups: Vec<_> = names
        .iter()
        .map(|name| serde_json::json!({ "name": name, "members": [] }))
        .collect();
    let saved = serde_json::json!({ "accounts": [], "setups": setups });
    fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
}

const WRITTEN: &str = r#"{
  "setups": {
    "1": {
      "enabled": false,
      "trigger": {
        "kind": "once",
        "at": "2026-12-24T18:00:00Z"
      },
      "graceMinutes": 0,
      "through": "2026-12-01T09:00:00Z"
    },
    "2": {
      "enabled": true,
      "trigger": {
        "kind": "daily",
        "at": "03:00:00",
        "days": [
          "Mon",
          "Wed",
          "Fri"
        ]
      },
      "graceMinutes": 30,
      "through": "2026-12-09T03:00:00Z",
      "last": {
        "at": "2026-12-09T03:00:00Z",
        "result": "started"
      }
    },
    "3": {
      "enabled": true,
      "trigger": {
        "kind": "reset",
        "afterMinutes": 15
      },
      "graceMinutes": 60,
      "through": "2026-12-09T05:15:00Z",
      "last": {
        "at": "2026-12-09T05:15:00Z",
        "result": "missed"
      }
    }
  }
}
"#;

const NAMED: &str = r#"{
  "Bosses": {
    "enabled": false,
    "trigger": {
      "kind": "once",
      "at": "2026-12-24T18:00:00Z"
    },
    "graceMinutes": 0,
    "through": "2026-12-01T09:00:00Z"
  },
  "Daily": {
    "enabled": true,
    "trigger": {
      "kind": "daily",
      "at": "03:00:00",
      "days": [
        "Mon",
        "Wed",
        "Fri"
      ]
    },
    "graceMinutes": 30,
    "through": "2026-12-09T03:00:00Z",
    "last": {
      "at": "2026-12-09T03:00:00Z",
      "result": "started"
    }
  },
  "Warlord farm": {
    "enabled": true,
    "trigger": {
      "kind": "reset",
      "afterMinutes": 15
    },
    "graceMinutes": 60,
    "through": "2026-12-09T05:15:00Z",
    "last": {
      "at": "2026-12-09T05:15:00Z",
      "result": "missed"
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
        Some(Outcome {
            at: "2026-12-09T03:00:00Z".parse().unwrap(),
            result: RunResult::Started,
        })
    );
    assert_eq!(
        store.schedules[&id(3)].trigger,
        Trigger::Reset { after_minutes: 15 }
    );
    store.save();
    assert_eq!(fs::read_to_string(&path).unwrap(), WRITTEN);
    assert_eq!(open(&folder).schedules, store.schedules);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_unreadable_file_is_set_aside_and_mira_starts_with_no_schedules() {
    let folder = scratch("schedules-unreadable");
    let path = folder.join("schedules.json");
    let damaged = WRITTEN.replace(r#""Fri""#, r#""Someday""#);
    fs::write(&path, &damaged).unwrap();
    assert!(open(&folder).schedules.is_empty());
    assert!(data_file::backed_up(&folder, &damaged));
    assert!(!path.exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_schedule_goes_when_its_setup_is_deleted() {
    let folder = scratch("schedules-forget");
    fs::write(folder.join("schedules.json"), WRITTEN).unwrap();
    let mut store = open(&folder);
    assert!(store.forget(id(1)));
    assert!(!store.forget(id(9)));
    let reopened = open(&folder);
    assert_eq!(
        reopened.schedules.keys().copied().collect::<Vec<_>>(),
        [id(2), id(3)]
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn schedules_saved_by_setup_name_move_to_the_ids_of_those_setups() {
    let folder = scratch("schedules-named");
    let path = folder.join("schedules.json");
    fs::write(&path, NAMED).unwrap();
    save_setups(&folder, &["Warlord farm", "Bosses", "Daily"]);
    let store = open(&folder);
    let triggers = |store: &Store| -> Vec<_> {
        store
            .schedules
            .iter()
            .map(|(setup, schedule)| (*setup, schedule.trigger))
            .collect()
    };
    let moved = triggers(&store);
    assert_eq!(moved.len(), 3);
    assert_eq!(moved[0], (id(1), Trigger::Reset { after_minutes: 15 }));
    assert!(matches!(moved[1], (setup, Trigger::Once { .. }) if setup == id(2)));
    assert!(matches!(moved[2], (setup, Trigger::Daily { .. }) if setup == id(3)));
    assert_eq!(triggers(&open(&folder)), moved);
    assert!(!data_file::backed_up(&folder, NAMED));

    let setups: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join("accounts.json")).unwrap()).unwrap();
    let ids: Vec<_> = setups["setups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|setup| {
            (
                setup["name"].as_str().unwrap(),
                setup["id"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(ids, [("Warlord farm", 1), ("Bosses", 2), ("Daily", 3)]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_schedule_saved_under_a_name_no_setup_has_stays_in_a_copy_of_the_file() {
    let keys =
        |folder: &std::path::Path| -> Vec<_> { open(folder).schedules.keys().copied().collect() };

    let folder = scratch("schedules-named-unmatched");
    fs::write(folder.join("schedules.json"), NAMED).unwrap();
    save_setups(&folder, &["Daily"]);
    assert_eq!(keys(&folder), [id(1)]);
    assert!(data_file::backed_up(&folder, NAMED));
    assert_eq!(keys(&folder), [id(1)]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn schedules_saved_by_setup_name_wait_until_the_setups_can_be_read() {
    let folder = scratch("schedules-named-unreadable");
    let path = folder.join("schedules.json");
    fs::write(&path, NAMED).unwrap();
    fs::write(folder.join("accounts.json"), "not json").unwrap();
    assert!(open(&folder).schedules.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), NAMED);
    assert!(!data_file::backed_up(&folder, NAMED));

    save_setups(&folder, &["Warlord farm", "Bosses", "Daily"]);
    let moved: Vec<_> = open(&folder).schedules.keys().copied().collect();
    assert_eq!(moved, [id(1), id(2), id(3)]);
    assert!(!data_file::backed_up(&folder, NAMED));
    fs::remove_dir_all(folder).unwrap();
}

fn set_acl(path: &std::path::Path, arguments: &[&str]) {
    let changed = std::process::Command::new("chmod")
        .args(arguments)
        .arg(path)
        .status()
        .unwrap();
    assert!(changed.success());
}

#[gpui::test]
fn schedules_that_cannot_be_copied_aside_stay_in_the_file_until_they_can(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-named-uncopied");
    let path = folder.join("schedules.json");
    fs::write(&path, NAMED).unwrap();
    save_setups(&folder, &["Daily"]);
    set_acl(&path, &["+a", "everyone deny readattr,readextattr"]);
    let now: DateTime<Utc> = "2026-12-10T05:31:00Z".parse().unwrap();
    cx.update(|cx| super::init(path.clone(), folder.join("accounts.json"), move || now, cx));
    cx.run_until_parked();
    let refused = cx.update(|cx| super::save(id(1), daily_at(chrono::NaiveTime::MIN), cx));
    assert!(refused.is_err());
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), NAMED);
    assert_eq!(cx.read(|cx| super::planned(id(1), cx)), None);

    set_acl(&path, &["-N"]);
    let converted = open(&folder);
    assert_eq!(
        converted.schedules.keys().copied().collect::<Vec<_>>(),
        [id(1)]
    );
    assert!(data_file::backed_up(&folder, NAMED));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn schedules_stay_in_the_file_while_the_ids_of_their_setups_cannot_be_saved() {
    let folder = scratch("schedules-named-unpinned");
    let path = folder.join("schedules.json");
    fs::write(&path, NAMED).unwrap();
    let locked = folder.join("locked");
    fs::create_dir(&locked).unwrap();
    save_setups(&locked, &["Warlord farm", "Bosses", "Daily"]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let mut held = Store::open(path.clone(), &locked.join("accounts.json"));
    held.save();
    assert_eq!(fs::read_to_string(&path).unwrap(), NAMED);
    assert!(held.schedules.is_empty());

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let converted = Store::open(path, &locked.join("accounts.json"));
    assert_eq!(converted.schedules.len(), 3);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_due_schedule_still_starts_when_the_file_cannot_be_saved(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-unwritable");
    let path = folder.join("schedules.json");
    let after_reset = serde_json::json!({ "setups": { "7": {
        "enabled": true,
        "trigger": { "kind": "reset", "afterMinutes": 30 },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    }}});
    fs::write(&path, after_reset.to_string()).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let now: DateTime<Utc> = "2026-12-10T05:31:00Z".parse().unwrap();
    cx.update(|cx| super::init(path.clone(), folder.join("accounts.json"), move || now, cx));
    cx.run_until_parked();
    let ran = Some(Outcome {
        at: "2026-12-10T05:30:00Z".parse().unwrap(),
        result: RunResult::NoSetup,
    });
    let last = cx.read(|cx| cx.global::<Scheduler>().store.schedules[&id(7)].last);
    assert_eq!(last, ran);

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cx.update(|cx| cx.global::<Scheduler>().wake.try_send(()).unwrap());
    cx.run_until_parked();
    assert_eq!(open(&folder).schedules[&id(7)].last, ran);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_schedule_centuries_away_asks_for_a_wait_the_system_timer_can_hold(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-far-future");
    let path = folder.join("schedules.json");
    let far = serde_json::json!({ "setups": { "7": {
        "enabled": true,
        "trigger": { "kind": "once", "at": "2400-01-01T00:00:00Z" },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    }}});
    fs::write(&path, far.to_string()).unwrap();
    let now: DateTime<Utc> = "2026-12-10T05:31:00Z".parse().unwrap();
    cx.update(|cx| super::init(path, folder.join("accounts.json"), move || now, cx));
    let wait = cx.update(super::evaluate).unwrap();
    assert!(wait.as_nanos() <= i64::MAX as u128, "{wait:?}");
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn waking_or_a_clock_change_fires_what_came_due_while_the_timer_was_stopped(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-system-changes");
    let path = folder.join("schedules.json");
    let after_reset = serde_json::json!({ "setups": { "7": {
        "enabled": true,
        "trigger": { "kind": "reset", "afterMinutes": 30 },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    }}});
    fs::write(&path, after_reset.to_string()).unwrap();
    let opened: DateTime<Utc> = "2026-12-10T05:00:00Z".parse().unwrap();
    let asleep = Rc::new(Cell::new(TimeDelta::zero()));
    cx.update(|cx| {
        let executor = cx.background_executor().clone();
        let since = executor.now();
        let asleep = asleep.clone();
        super::init(
            path.clone(),
            folder.join("accounts.json"),
            move || opened + (executor.now() - since) + asleep.get(),
            cx,
        );
        super::wake_on_system_changes(cx);
    });
    let last = || {
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        saved["setups"]["7"]["last"].clone()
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
            serde_json::json!({ "at": format!("{day}T05:30:00Z"), "result": "noSetup" })
        );
    }
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_start_still_pending_when_a_later_occurrence_is_missed_leaves_the_miss_as_the_last_result(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-pending-missed");
    let path = folder.join("schedules.json");
    let after_reset = serde_json::json!({
        "enabled": true,
        "trigger": { "kind": "reset", "afterMinutes": 30 },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    });
    fs::write(
        &path,
        serde_json::json!({ "setups": { "7": after_reset } }).to_string(),
    )
    .unwrap();
    let now = Rc::new(Cell::new(
        "2026-12-10T05:31:00Z".parse::<DateTime<Utc>>().unwrap(),
    ));
    cx.update(|cx| {
        let now = now.clone();
        super::init(
            path.clone(),
            folder.join("accounts.json"),
            move || now.get(),
            cx,
        );
        super::evaluate(cx);
    });

    now.set("2026-12-11T06:00:00Z".parse().unwrap());
    cx.update(super::evaluate);
    cx.run_until_parked();

    assert_eq!(
        open(&folder).schedules[&id(7)].last,
        Some(Outcome {
            at: "2026-12-11T05:30:00Z".parse().unwrap(),
            result: RunResult::Missed,
        })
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
        super::init(
            saved,
            folder.join("accounts.json"),
            move || opened + (executor.now() - since),
            cx,
        );
    });
    cx.run_until_parked();
    path
}

fn saved(path: &std::path::Path) -> serde_json::Value {
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    saved["setups"]["2"].clone()
}

fn last(path: &std::path::Path) -> serde_json::Value {
    saved(path)["last"].clone()
}

fn daily_at(local: chrono::NaiveTime) -> Plan {
    Plan {
        enabled: true,
        trigger: Trigger::Daily {
            at: local,
            days: Days::of(chrono::WeekdaySet::ALL).unwrap(),
        },
        grace_minutes: 60,
    }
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
fn editing_a_schedule_keeps_its_last_run(cx: &mut gpui::TestAppContext) {
    let opened: DateTime<Utc> = "2026-12-09T03:05:00Z".parse().unwrap();
    let folder = scratch("schedules-edit-keeps-last");
    fs::write(folder.join("schedules.json"), WRITTEN).unwrap();
    let path = open_scheduler(&folder, opened, cx);
    let before = last(&path).clone();
    cx.update(|cx| {
        super::save(
            id(2),
            Plan {
                enabled: true,
                trigger: Trigger::Reset { after_minutes: 45 },
                grace_minutes: 10,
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
        serde_json::json!({ "kind": "reset", "afterMinutes": 45 })
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn turning_a_schedule_back_on_skips_what_passed_while_it_was_off(cx: &mut gpui::TestAppContext) {
    let opened: DateTime<Utc> = "2026-12-10T12:00:00Z".parse().unwrap();
    let folder = scratch("schedules-off-then-on");
    let path = open_scheduler(&folder, opened, cx);
    let soon = minute_of(opened + TimeDelta::minutes(30));
    let plan = daily_at(soon.time());
    cx.update(|cx| {
        super::save(id(2), plan, cx).unwrap();
        super::save(
            id(2),
            Plan {
                enabled: false,
                ..plan
            },
            cx,
        )
        .unwrap();
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(60 * 60));
    assert_eq!(last(&path), serde_json::Value::Null);

    cx.update(|cx| super::save(id(2), plan, cx).unwrap());
    cx.run_until_parked();
    assert_eq!(last(&path), serde_json::Value::Null);
    let tomorrow = local_instant(soon + TimeDelta::days(1));
    assert_eq!(
        cx.read(|cx| super::planned(id(2), cx)).unwrap().next,
        Some(tomorrow)
    );
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn saving_a_schedule_first_saves_the_ids_of_a_file_that_has_none(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-save-pins");
    save_setups(&folder, &["Dailies", "Bosses", "Farm"]);
    let accounts = folder.join("accounts.json");
    let opened: DateTime<Utc> = "2026-12-10T05:00:00Z".parse().unwrap();
    open_scheduler(&folder, opened, cx);
    let bosses = crate::accounts::Accounts::open(accounts.clone())
        .unwrap()
        .setup_named("Bosses")
        .unwrap()
        .id();
    cx.update(|cx| super::save(bosses, daily_at(chrono::NaiveTime::MIN), cx))
        .unwrap();

    let mut saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&accounts).unwrap()).unwrap();
    saved["setups"].as_array_mut().unwrap().remove(0);
    fs::write(&accounts, saved.to_string()).unwrap();
    let reopened = crate::accounts::Accounts::open(accounts.clone()).unwrap();
    assert_eq!(reopened.setup(bosses).unwrap().name, "Bosses");

    save_setups(&folder, &["Dailies", "Bosses"]);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let refused = cx.update(|cx| super::save(id(1), daily_at(chrono::NaiveTime::MIN), cx));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(refused.is_err());
    assert_eq!(cx.read(|cx| super::planned(id(1), cx)), None);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_schedule_is_keyed_by_an_id_a_file_with_no_ids_left_still_holds(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-no-ids-left");
    let accounts = folder.join("accounts.json");
    fs::write(
        &accounts,
        serde_json::json!({
            "accounts": [],
            "setups": [
                { "id": 3, "name": "Bosses", "members": [] },
                { "name": "Farm", "members": [] },
            ],
            "nextSetupId": 1_u64 << 53,
        })
        .to_string(),
    )
    .unwrap();
    let farm = crate::accounts::Accounts::open(accounts.clone())
        .unwrap()
        .setup_named("Farm")
        .unwrap()
        .id();
    open_scheduler(&folder, "2026-12-10T05:00:00Z".parse().unwrap(), cx);
    cx.update(|cx| super::save(farm, daily_at(chrono::NaiveTime::MIN), cx))
        .unwrap();

    let reopened = crate::accounts::Accounts::open(accounts).unwrap();
    assert_eq!(reopened.setup(farm).unwrap().name, "Farm");
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join("schedules.json")).unwrap()).unwrap();
    let keys: Vec<_> = saved["setups"].as_object().unwrap().keys().collect();
    assert_eq!(keys, [&serde_json::to_string(&farm).unwrap()]);
    fs::remove_dir_all(folder).unwrap();
}
