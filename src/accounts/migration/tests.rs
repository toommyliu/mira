use std::{collections::BTreeSet, fs, os::unix::fs::PermissionsExt as _, path::Path};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::{
    accounts::{AccountsStore, install_from},
    data_file,
};

const HUNT: &str = "/scripts/hunt.ts";
const BOSS: &str = "/scripts/boss.ts";

fn folder(files: &[(&str, Value)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, contents) in files {
        fs::write(dir.path().join(name), contents.to_string()).unwrap();
    }
    dir
}

fn old_accounts(setups: Value) -> Value {
    json!({
        "accounts": [{ "name": "Main", "username": "Main", "password": "secret" }],
        "setups": setups,
        "nextSetupId": 9,
    })
}

fn read(folder: &Path, name: &str) -> Value {
    serde_json::from_slice(&fs::read(folder.join(name)).unwrap()).unwrap()
}

fn migrated(folder: &Path) -> Vec<Setup> {
    migrate_if_needed(folder).unwrap();
    let saved = Accounts::open(folder.join("accounts.json")).unwrap();
    saved.setups().list().to_vec()
}

fn shape(setup: &Setup) -> (&str, Vec<&str>, Vec<&str>) {
    (
        &setup.name,
        setup.members.iter().map(AccountId::as_str).collect(),
        setup
            .queue
            .iter()
            .map(|step| step.script.to_str().unwrap())
            .collect(),
    )
}

fn key(setup: &Setup) -> String {
    serde_json::to_value(setup.id())
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

fn schedule(day: &str) -> Value {
    json!({
        "trigger": { "kind": "reset", "days": [day] },
        "through": "2026-12-01T09:00:00Z",
    })
}

fn keys(schedules: &Value) -> BTreeSet<String> {
    schedules["setups"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn a_setup_keeps_its_name_members_preset_and_launch_and_takes_its_schedule_along() {
    let preset = Uuid::from_u128(5);
    let dir = folder(&[
        (
            "accounts.json",
            old_accounts(json!([{
                "id": 3,
                "name": "Farm",
                "script": HUNT,
                "preset": preset,
                "members": [{ "username": "Main" }, { "username": "alt" }, { "username": "main" }],
                "launch": { "newWindow": true, "grid": true },
            }])),
        ),
        (
            "schedules.json",
            json!({ "setups": { "3": schedule("Mon"), "8": schedule("Tue") } }),
        ),
    ]);
    let setups = migrated(dir.path());
    let [farm] = setups.as_slice() else {
        panic!("one setup stays one setup: {setups:?}");
    };
    assert_eq!(shape(farm), ("Farm", vec!["main", "alt"], vec![HUNT]));
    assert_eq!(farm.queue[0].preset, Some(preset));
    assert!(farm.launch.new_window && farm.launch.grid);
    assert_eq!(
        read(dir.path(), "schedules.json"),
        json!({ "setups": { key(farm): schedule("Mon"), "8": schedule("Tue") } })
    );
    assert_eq!(
        read(dir.path(), "accounts.json"),
        json!({
            "version": 2,
            "accounts": [{ "name": "Main", "username": "Main", "password": "secret" }],
            "setups": [{
                "id": key(farm),
                "name": "Farm",
                "members": ["main", "alt"],
                "queue": [{ "script": HUNT, "preset": preset }],
                "launch": { "newWindow": true, "grid": true },
            }],
        })
    );
}

#[test]
fn a_setup_with_no_members_or_no_script_stays_one_setup() {
    let dir = folder(&[(
        "accounts.json",
        old_accounts(json!([
            { "id": 1, "name": "No members", "script": HUNT, "members": [] },
            { "id": 2, "name": "No script", "members": [{ "username": "main" }] },
            { "id": 3, "name": "Nothing", "members": [] },
        ])),
    )]);
    let setups = migrated(dir.path());
    assert_eq!(
        setups.iter().map(shape).collect::<Vec<_>>(),
        [
            ("No members", vec![], vec![HUNT]),
            ("No script", vec!["main"], vec![]),
            ("Nothing", vec![], vec![]),
        ]
    );
}

#[test]
fn a_file_with_a_setup_counter_and_no_setups_is_migrated_too() {
    let counted = json!({ "accounts": [], "nextSetupId": 4 });
    for old in [old_accounts(json!([])), counted] {
        let dir = folder(&[("accounts.json", old.clone())]);
        assert_eq!(migrate_if_needed(dir.path()), Ok(false));
        assert_eq!(
            read(dir.path(), "accounts.json"),
            json!({ "version": 2, "accounts": old["accounts"], "setups": [] })
        );
    }
}

#[test]
fn setups_saved_without_ids_take_the_schedules_of_the_numbers_older_versions_gave_them() {
    let dir = folder(&[
        (
            "accounts.json",
            json!({
                "accounts": [],
                "setups": [
                    { "id": 7, "name": "A", "members": [] },
                    { "name": "B", "members": [] },
                    { "id": 7, "name": "C", "members": [] },
                    { "id": 3, "name": "D", "members": [] },
                ],
            }),
        ),
        (
            "schedules.json",
            json!({ "setups": {
                "3": schedule("Wed"),
                "7": schedule("Mon"),
                "8": schedule("Tue"),
                "9": schedule("Thu"),
            } }),
        ),
    ]);
    let setups = migrated(dir.path());
    let schedules = read(dir.path(), "schedules.json");
    let day = |setup: &Setup| schedules["setups"][key(setup)]["trigger"]["days"][0].clone();
    let days: Vec<_> = setups
        .iter()
        .map(|setup| (setup.name.as_str(), day(setup)))
        .collect();
    assert_eq!(
        days,
        [
            ("A", json!("Mon")),
            ("B", json!("Tue")),
            ("C", json!("Thu")),
            ("D", json!("Wed")),
        ]
    );
    assert_eq!(keys(&schedules), setups.iter().map(key).collect());
}

#[test]
fn old_numbers_past_the_counter_or_the_last_id_match_what_older_versions_assigned() {
    let last = LAST_ID;
    let old = |ids: &[Option<u64>]| -> Vec<OldSetup> {
        ids.iter()
            .map(|id| serde_json::from_value(json!({ "id": id, "name": "", "members": [] })))
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let past = [Some(u64::MAX), Some(0), Some(last + 1), Some(5)];
    assert_eq!(numbered(&old(&past), None), [6, 7, 8, 5]);
    assert_eq!(numbered(&old(&past), Some(4)), [6, 7, 8, 5]);
    assert_eq!(numbered(&old(&past), Some(u64::MAX)), [1, 2, 3, 5]);
    assert_eq!(numbered(&old(&past), Some(20)), [20, 21, 22, 5]);
    assert_eq!(
        numbered(&old(&[None, None, Some(1)]), Some(last)),
        [last, 2, 1]
    );
    assert_eq!(numbered(&old(&[None, None]), None), [1, 2]);
}

#[test]
fn members_that_all_override_the_script_the_same_way_make_one_setup_with_that_script() {
    let assignment = json!({ "script": BOSS, "preset": Uuid::from_u128(2) });
    let members = json!([
        { "username": "main", "assignment": assignment },
        { "username": "alt", "assignment": assignment },
    ]);
    let dir = folder(&[(
        "accounts.json",
        old_accounts(json!([
            { "id": 1, "name": "No default", "members": members },
            { "id": 2, "name": "Unused default", "script": HUNT, "members": members },
        ])),
    )]);
    let setups = migrated(dir.path());
    assert_eq!(
        setups.iter().map(shape).collect::<Vec<_>>(),
        [
            ("No default", vec!["main", "alt"], vec![BOSS]),
            ("Unused default", vec!["main", "alt"], vec![BOSS]),
        ]
    );
    assert!(setups.iter().all(|setup| setup.uses(Uuid::from_u128(2))));
}

#[test]
fn members_with_different_scripts_or_presets_split_into_setups_that_share_the_schedule() {
    let boss = json!({ "script": BOSS });
    let dir = folder(&[
        (
            "accounts.json",
            old_accounts(json!([
                {
                    "id": 1,
                    "name": "Farm",
                    "script": HUNT,
                    "members": [
                        { "username": "a", "assignment": boss },
                        { "username": "b", "assignment": boss },
                        { "username": "c" },
                        { "username": "d", "assignment": { "script": HUNT, "preset": Uuid::from_u128(4) } },
                    ],
                    "launch": { "grid": true },
                },
                { "id": 2, "name": "Farm - boss.ts", "members": [] },
            ])),
        ),
        (
            "schedules.json",
            json!({ "setups": { "1": schedule("Mon"), "2": schedule("Tue") } }),
        ),
    ]);
    let setups = migrated(dir.path());
    assert_eq!(
        setups.iter().map(shape).collect::<Vec<_>>(),
        [
            ("Farm", vec!["c"], vec![HUNT]),
            ("Farm - boss.ts 2", vec!["a", "b"], vec![BOSS]),
            ("Farm - hunt.ts", vec!["d"], vec![HUNT]),
            ("Farm - boss.ts", vec![], vec![]),
        ]
    );
    assert!(setups[2].uses(Uuid::from_u128(4)));
    assert!(setups[..3].iter().all(|setup| setup.launch.grid));
    let schedules = read(dir.path(), "schedules.json");
    assert_eq!(keys(&schedules), setups.iter().map(key).collect());
    for setup in &setups[..3] {
        assert_eq!(schedules["setups"][key(setup)], schedule("Mon"));
    }
}

#[test]
fn with_no_member_on_the_default_script_the_largest_group_keeps_the_name() {
    let dir = folder(&[(
        "accounts.json",
        old_accounts(json!([{
            "id": 1,
            "name": "Farm",
            "members": [
                { "username": "a" },
                { "username": "b", "assignment": { "script": BOSS } },
                { "username": "c", "assignment": { "script": BOSS } },
            ],
        }])),
    )]);
    let setups = migrated(dir.path());
    assert_eq!(
        setups.iter().map(shape).collect::<Vec<_>>(),
        [
            ("Farm", vec!["b", "c"], vec![BOSS]),
            ("Farm - No script", vec!["a"], vec![]),
        ]
    );
}

#[test]
fn a_file_with_nothing_to_migrate_or_no_file_at_all_is_left_alone() {
    let old_setup = json!({ "id": 1, "name": "Farm", "members": [] });
    for contents in [
        json!({ "accounts": [] }),
        json!({ "accounts": [], "setups": [] }),
        json!({ "version": 2, "accounts": [], "setups": [] }),
        json!({ "version": 3, "accounts": [], "setups": [old_setup], "nextSetupId": 2 }),
    ] {
        let schedules = json!({ "setups": { "1": schedule("Mon") } });
        let files = [("accounts.json", contents), ("schedules.json", schedules)];
        let dir = folder(&files);
        assert_eq!(migrate_if_needed(dir.path()), Ok(false));
        for (name, contents) in files {
            assert_eq!(read(dir.path(), name), contents);
        }
    }
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(migrate_if_needed(empty.path()), Ok(false));
    assert!(fs::read_dir(empty.path()).unwrap().next().is_none());
}

#[test]
fn a_migrated_folder_is_not_migrated_again() {
    let dir = split_farm();
    assert_eq!(migrate_if_needed(dir.path()), Ok(true));
    let files = ["accounts.json", "schedules.json"].map(|name| dir.path().join(name));
    let written = files.each_ref().map(|path| fs::read(path).unwrap());
    assert_eq!(migrate_if_needed(dir.path()), Ok(false));
    assert_eq!(
        files.each_ref().map(|path| fs::read(path).unwrap()),
        written
    );
}

#[test]
fn restoring_the_same_old_files_gives_the_setups_the_same_ids() {
    let ids = [split_farm(), split_farm()].map(|dir| {
        let setups = migrated(dir.path());
        setups.iter().map(Setup::id).collect::<Vec<_>>()
    });
    assert_eq!(ids[0].len(), 2);
    assert_eq!(ids[0], ids[1]);
}

#[test]
fn schedules_that_cannot_be_read_do_not_stop_the_move() {
    for schedules in ["{ not json", r#"{"schedules":{}}"#] {
        let dir = folder(&[(
            "accounts.json",
            old_accounts(json!([{ "id": 1, "name": "Farm", "members": [] }])),
        )]);
        let path = dir.path().join("schedules.json");
        fs::write(&path, schedules).unwrap();
        assert_eq!(migrated(dir.path()).len(), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), schedules);
    }
}

#[test]
fn a_move_that_fails_part_way_loses_nothing_and_finishes_next_time() {
    let dir = folder(&[
        (
            "accounts.json",
            old_accounts(json!([{ "id": 1, "name": "Farm", "members": [] }])),
        ),
        (
            "schedules.json",
            json!({ "setups": { "1": schedule("Mon") } }),
        ),
    ]);
    let before = read(dir.path(), "accounts.json");
    let schedules = dir.path().join("schedules.json");
    let blocked = data_file::block_replacement(&schedules);
    let store = AccountsStore::open(dir.path().join("accounts.json"));
    assert!(store.unmigrated() && store.open_error().is_some());
    assert_eq!(read(dir.path(), "accounts.json"), before);
    drop(blocked);
    let setups = migrated(dir.path());
    assert_eq!(
        read(dir.path(), "schedules.json")["setups"][key(&setups[0])],
        schedule("Mon")
    );
}

fn split_farm() -> TempDir {
    folder(&[
        (
            "accounts.json",
            old_accounts(json!([{
                "id": 1,
                "name": "Farm",
                "script": HUNT,
                "members": [
                    { "username": "main" },
                    { "username": "alt", "assignment": { "script": BOSS } },
                ],
            }])),
        ),
        (
            "schedules.json",
            json!({ "setups": { "1": schedule("Mon") } }),
        ),
    ])
}

#[test]
fn schedules_that_cannot_be_opened_stop_the_move_until_they_can() {
    let dir = split_farm();
    let files = ["accounts.json", "schedules.json"].map(|name| dir.path().join(name));
    let before = files.each_ref().map(|path| fs::read(path).unwrap());
    let schedules = &files[1];
    fs::set_permissions(schedules, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(migrate_if_needed(dir.path()).is_err());
    fs::set_permissions(schedules, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(files.each_ref().map(|path| fs::read(path).unwrap()), before);

    let setups = migrated(dir.path());
    let schedules = read(dir.path(), "schedules.json");
    assert_eq!(keys(&schedules), setups.iter().map(key).collect());
}

#[test]
fn a_move_interrupted_after_copying_the_schedules_leaves_no_extra_ones_when_it_is_retried() {
    let dir = split_farm();
    let old: OldAccounts = serde_json::from_value(read(dir.path(), "accounts.json")).unwrap();
    let (_, ids) = converted(old.setups, old.next_setup_id);
    rekey(&dir.path().join("schedules.json"), &ids, Keep::OldKeys).unwrap();
    assert_eq!(keys(&read(dir.path(), "schedules.json")).len(), 3);

    let setups = migrated(dir.path());
    assert_eq!(setups.len(), 2);
    let schedules = read(dir.path(), "schedules.json");
    assert_eq!(keys(&schedules), setups.iter().map(key).collect());
}

#[test]
fn a_move_waits_for_a_schedule_write_to_finish_and_then_takes_what_it_wrote() {
    let dir = split_farm();
    let folder = dir.path().to_owned();
    let before = read(dir.path(), "accounts.json");
    let (started, starts) = std::sync::mpsc::channel();
    let moving = with_schedule_lock(|| {
        let moving = std::thread::spawn(move || {
            started.send(()).unwrap();
            migrate_if_needed(&folder)
        });
        starts.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(read(dir.path(), "accounts.json"), before);
        let written = json!({ "setups": { "1": schedule("Fri") } });
        data_file::write_json(&dir.path().join("schedules.json"), &written).unwrap();
        moving
    });
    assert_eq!(moving.join().unwrap(), Ok(true));
    let setups = migrated(dir.path());
    let schedules = read(dir.path(), "schedules.json");
    assert_eq!(keys(&schedules), setups.iter().map(key).collect());
    assert_eq!(schedules["setups"][key(&setups[0])], schedule("Fri"));
}

#[test]
fn accounts_that_cannot_be_saved_keep_the_old_schedules_until_the_move_is_retried() {
    let dir = split_farm();
    let before = read(dir.path(), "accounts.json");
    let blocked = data_file::block_replacement(dir.path().join("accounts.json"));
    assert!(migrate_if_needed(dir.path()).is_err());
    drop(blocked);
    assert_eq!(read(dir.path(), "accounts.json"), before);
    let schedules = read(dir.path(), "schedules.json");
    assert_eq!(schedules["setups"]["1"], schedule("Mon"));

    let setups = migrated(dir.path());
    let schedules = read(dir.path(), "schedules.json");
    assert_eq!(keys(&schedules), setups.iter().map(key).collect());
}

#[test]
fn a_move_reports_that_no_schedule_belonged_to_its_setups() {
    let unrelated = json!({ "setups": { "8": schedule("Mon") } });
    let old = old_accounts(json!([{ "id": 1, "name": "Farm", "members": [] }]));
    let dir = folder(&[
        ("accounts.json", old),
        ("schedules.json", unrelated.clone()),
    ]);
    assert_eq!(migrate_if_needed(dir.path()), Ok(false));
    assert_eq!(migrated(dir.path()).len(), 1);
    assert_eq!(read(dir.path(), "schedules.json"), unrelated);
}

#[gpui::test]
fn unreadable_accounts_stay_untouched_and_their_setups_move_once_the_file_is_repaired(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    for damaged in [
        "{ not json",
        r#"{"accounts":[],"setups":[{"name":"Farm"}]}"#,
    ] {
        fs::write(&path, damaged).unwrap();
        cx.update(|cx| {
            install_from(dir.path(), cx);
            assert!(AccountsStore::read(cx).open_error().is_some(), "{damaged}");
            assert!(AccountsStore::save_setup(None, "Farm", |_| {}, cx).is_err());
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    let repaired = old_accounts(json!([{ "id": 1, "name": "Farm", "members": [] }]));
    fs::write(&path, repaired.to_string()).unwrap();
    cx.update(|cx| {
        AccountsStore::reload(cx);
        assert_eq!(AccountsStore::read(cx).accounts().len(), 1);
        assert_eq!(AccountsStore::read(cx).setups()[0].name, "Farm");
    });
}

#[test]
fn cleanup_leaves_a_restored_schedule_whose_replacements_are_missing() {
    let dir = split_farm();
    let schedules = dir.path().join("schedules.json");
    let old: OldAccounts = serde_json::from_value(read(dir.path(), "accounts.json")).unwrap();
    let (_, ids) = converted(old.setups, old.next_setup_id);
    let copied = rekey(&schedules, &ids, Keep::OldKeys).unwrap().unwrap();

    let restored = json!({ "setups": { "1": schedule("Fri") } });
    data_file::write_json(&schedules, &restored).unwrap();
    assert!(
        rekey(&schedules, &ids, Keep::NewKeys(copied))
            .unwrap()
            .is_none()
    );
    assert_eq!(read(dir.path(), "schedules.json"), restored);

    let fresh = FileRevision::of(&schedules).unwrap();
    assert!(
        rekey(&schedules, &ids, Keep::NewKeys(fresh))
            .unwrap()
            .is_none()
    );
    assert_eq!(read(dir.path(), "schedules.json"), restored);
}

#[test]
fn migration_refuses_to_overwrite_accounts_edited_after_reading() {
    let dir = split_farm();
    let accounts_path = dir.path().join("accounts.json");
    let before = FileRevision::of(&accounts_path).unwrap();
    let old: OldAccounts = serde_json::from_value(read(dir.path(), "accounts.json")).unwrap();
    let (setups, _) = converted(old.setups, old.next_setup_id);
    let migrated = Accounts::new(old.accounts, Setups::parse(setups).unwrap());

    let edited = old_accounts(json!([{ "id": 1, "name": "Edited externally", "members": [] }]));
    data_file::write_json(&accounts_path, &edited).unwrap();

    assert!(matches!(
        write(&accounts_path, before, &migrated),
        Err(WriteError::ChangedOutside)
    ));
    assert_eq!(read(dir.path(), "accounts.json"), edited);

    let setups = super::tests::migrated(dir.path());
    assert_eq!(setups[0].name, "Edited externally");
}
