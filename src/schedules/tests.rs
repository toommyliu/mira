use std::fs;

use super::{
    Store,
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
