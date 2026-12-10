use std::{cell::Cell, fs, os::unix::fs::PermissionsExt as _, rc::Rc};

use chrono::{DateTime, TimeDelta, Utc};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotificationCenter, NSSystemClockDidChangeNotification, NSSystemTimeZoneDidChangeNotification,
};

use super::{
    Scheduler, Store,
    schedule::{Outcome, RunResult, Trigger},
};
use crate::{data_file, storyboard::scratch};

const WRITTEN: &str = r#"{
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
    let mut store = Store::open(path.clone());
    assert_eq!(
        store.schedules["Daily"].last,
        Some(Outcome {
            at: "2026-12-09T03:00:00Z".parse().unwrap(),
            result: RunResult::Started,
        })
    );
    assert_eq!(
        store.schedules["Warlord farm"].trigger,
        Trigger::Reset { after_minutes: 15 }
    );
    store.save();
    assert_eq!(fs::read_to_string(&path).unwrap(), WRITTEN);
    assert_eq!(Store::open(path).schedules, store.schedules);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_unreadable_file_is_set_aside_and_mira_starts_with_no_schedules() {
    let folder = scratch("schedules-unreadable");
    let path = folder.join("schedules.json");
    let damaged = WRITTEN.replace(r#""Fri""#, r#""Someday""#);
    fs::write(&path, &damaged).unwrap();
    assert!(Store::open(path.clone()).schedules.is_empty());
    assert!(data_file::backed_up(&folder, &damaged));
    assert!(!path.exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_schedule_follows_its_setup_when_renamed_and_goes_when_deleted() {
    let folder = scratch("schedules-rename");
    let path = folder.join("schedules.json");
    fs::write(&path, WRITTEN).unwrap();
    let mut store = Store::open(path.clone());
    let daily = store.schedules["Daily"].clone();
    store.rename("Daily", "Dailies");
    store.rename("Hunt", "Hunting");
    assert!(store.forget("Bosses"));
    assert!(!store.forget("Hunt"));
    let reopened = Store::open(path);
    assert_eq!(
        reopened.schedules.keys().collect::<Vec<_>>(),
        ["Dailies", "Warlord farm"]
    );
    assert_eq!(reopened.schedules["Dailies"], daily);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_due_schedule_still_starts_when_the_file_cannot_be_saved(cx: &mut gpui::TestAppContext) {
    let folder = scratch("schedules-unwritable");
    let path = folder.join("schedules.json");
    let after_reset = serde_json::json!({ "Gone": {
        "enabled": true,
        "trigger": { "kind": "reset", "afterMinutes": 30 },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    }});
    fs::write(&path, after_reset.to_string()).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let now: DateTime<Utc> = "2026-12-10T05:31:00Z".parse().unwrap();
    cx.update(|cx| super::init(path.clone(), folder.join("accounts.json"), move || now, cx));
    cx.run_until_parked();
    let ran = Some(Outcome {
        at: "2026-12-10T05:30:00Z".parse().unwrap(),
        result: RunResult::NoSetup,
    });
    let last = cx.read(|cx| cx.global::<Scheduler>().store.schedules["Gone"].last);
    assert_eq!(last, ran);

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cx.update(|cx| cx.global::<Scheduler>().wake.try_send(()).unwrap());
    cx.run_until_parked();
    assert_eq!(Store::open(path).schedules["Gone"].last, ran);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_schedule_centuries_away_asks_for_a_wait_the_system_timer_can_hold(
    cx: &mut gpui::TestAppContext,
) {
    let folder = scratch("schedules-far-future");
    let path = folder.join("schedules.json");
    let far = serde_json::json!({ "Someday": {
        "enabled": true,
        "trigger": { "kind": "once", "at": "2400-01-01T00:00:00Z" },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    }});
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
    let after_reset = serde_json::json!({ "Gone": {
        "enabled": true,
        "trigger": { "kind": "reset", "afterMinutes": 30 },
        "graceMinutes": 15,
        "through": "2026-12-09T06:00:00Z",
    }});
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
        saved["Gone"]["last"].clone()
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
        serde_json::json!({ "Gone": after_reset }).to_string(),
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
        Store::open(path).schedules["Gone"].last,
        Some(Outcome {
            at: "2026-12-11T05:30:00Z".parse().unwrap(),
            result: RunResult::Missed,
        })
    );
    fs::remove_dir_all(folder).unwrap();
}
