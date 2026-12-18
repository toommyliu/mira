use serde_json::json;

use super::*;

fn open(path: &Path) -> Store {
    Store::open(path.to_owned(), path.with_extension("d"))
}

fn scratch() -> PathBuf {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let folder = std::env::temp_dir().join(format!(
        "mira-script-inputs-{:x}",
        u64::from_ne_bytes(random)
    ));
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn values(value: serde_json::Value) -> Values {
    value.as_object().unwrap().clone()
}

#[test]
fn long_preset_names_stay_distinct_when_reopened() {
    let dir = scratch();
    let script = Identity::Loose {
        path: dir.join("farm.ts"),
    };
    let path = dir.join(script.filename().unwrap());
    let prefix = "a".repeat(32);
    let selected = Uuid::new_v4();
    data_file::write_json(
        &path,
        &json!({
            "version": 1, "script": script, "current": {}, "selectedPresetId": selected,
            "presets": [
                {"id": Uuid::new_v4(), "name": format!("{prefix} one"), "values": {}},
                {"id": selected, "name": format!("{prefix} two"), "values": {"quantity": 500}},
                {"id": Uuid::new_v4(), "name": prefix.to_uppercase(), "values": {}}
            ]
        }),
    )
    .unwrap();

    let saved = File::read(&path).unwrap().inputs;
    assert_eq!(saved.presets[0].name, format!("{} 2", "a".repeat(30)));
    assert_eq!(
        saved.selected().unwrap().name,
        format!("{} 3", "a".repeat(30))
    );
    assert_eq!(saved.selected().unwrap().values["quantity"], 500);
    assert_eq!(saved.presets[2].name, prefix.to_uppercase());
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn migration_and_edits_preserve_unopened_scripts_and_selection(cx: &mut gpui::TestAppContext) {
    let dir = scratch();
    let legacy = dir.join("script-inputs.json");
    let farm = dir.join("farm.ts");
    let missing = dir.join("missing.ts");
    fs::write(&farm, "").unwrap();
    let old = json!({ (farm.display().to_string()): { "quantity": 500 }, (missing.display().to_string()): { "keys": ["a","b"] } });
    data_file::write_json(&legacy, &old).unwrap();
    fs::create_dir(dir.join(".inputs-interrupted")).unwrap();
    let id = cx.update(|cx| {
        init(legacy.clone(), cx);
        assert_eq!(inputs(&farm, cx).unwrap().current["quantity"], 500);
        edit(&farm, cx, |i| i.create("Daily", i.current.clone()));
        let id = inputs(&farm, cx).unwrap().selected_preset_id.unwrap();
        assert_eq!(id.get_version_num(), 4);
        for quantity in [600, 700, 750] {
            save(&farm, values(json!({"quantity":quantity})), cx);
        }
        id
    });
    cx.run_until_parked();
    let reopened = open(&legacy);
    let farm_inputs = reopened.inputs(&dir.join("./farm.ts")).unwrap();
    assert_eq!(farm_inputs.current["quantity"], 750);
    assert_eq!(farm_inputs.selected().unwrap().id, id);
    assert_eq!(farm_inputs.selected().unwrap().values["quantity"], 500);
    assert_eq!(
        reopened.inputs(&missing).unwrap().current["keys"],
        json!(["a", "b"])
    );
    assert_eq!(data_file::read_json(&legacy).unwrap(), Some(old));
    let file = reopened.folder.join(&reopened.key(&farm).unwrap().filename);
    fs::write(&file, "{").unwrap();
    let mut broken = open(&legacy);
    assert_eq!(broken.saved(&farm), Supplied::StoreUnreadable);
    assert_eq!(broken.saved(&missing), reopened.saved(&missing));
    broken
        .start_fresh(&farm, broken.key(&farm).as_deref())
        .unwrap();
    assert!(data_file::backed_up(&broken.folder, "{"));
    assert!(open(&legacy).inputs(&farm).unwrap().current.is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migrating_an_alias_preserves_both_the_original_and_unrelated_scripts() {
    let dir = canonical(&scratch());
    let legacy = dir.join("script-inputs.json");
    let original = dir.join("farm.ts");
    let alias = dir.join("active.ts");
    let other = dir.join("hunt.ts");
    fs::write(&original, "").unwrap();
    std::os::unix::fs::symlink(&original, &alias).unwrap();
    let old = BTreeMap::from([
        (alias.clone(), values(json!({"count": 1}))),
        (original.clone(), values(json!({"count": 2}))),
        (other.clone(), values(json!({"count": 3}))),
    ]);
    data_file::write_json(&legacy, &old).unwrap();
    let store = open(&legacy);
    assert_eq!(store.inputs(&original).unwrap().current, old[&original]);
    assert_eq!(store.inputs(&other).unwrap().current, old[&other]);
    fs::remove_file(&alias).unwrap();
    assert_eq!(store.inputs(&alias).unwrap().current, old[&alias]);
    assert_eq!(data_file::read_json(&legacy).unwrap(), Some(old));
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_retargeted_link_loads_and_edits_only_its_new_target(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::symlink;

    let dir = scratch();
    let legacy = dir.join("script-inputs.json");
    let (a, b, link) = (dir.join("a.ts"), dir.join("b.ts"), dir.join("active.ts"));
    fs::write(&a, "").unwrap();
    fs::write(&b, "").unwrap();
    symlink(&a, &link).unwrap();
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&a, cx, |i| i.create("Daily", values(json!({"count": 1}))));
        assert_eq!(for_launch(&link, cx).unwrap().current["count"], 1);
        fs::remove_file(&link).unwrap();
        symlink(&b, &link).unwrap();
        assert!(for_launch(&link, cx).unwrap().presets.is_empty());
        save(&link, values(json!({"count": 2})), cx);
        assert_eq!(cached_inputs(&link, cx).unwrap().current["count"], 2);
    });
    cx.run_until_parked();
    let reopened = open(&legacy);
    assert_eq!(reopened.inputs(&a).unwrap().current["count"], 1);
    assert_eq!(reopened.inputs(&a).unwrap().presets.len(), 1);
    assert_eq!(reopened.inputs(&b).unwrap().current["count"], 2);
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_write_is_local_and_a_retry_persists_the_last_edit(cx: &mut gpui::TestAppContext) {
    let dir = scratch();
    let legacy = dir.join("inputs.json");
    let farm = dir.join("farm.ts");
    let folder = legacy.with_extension("d");
    cx.update(|cx| init(legacy.clone(), cx));
    let writable = fs::metadata(&folder).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    fs::set_permissions(&folder, locked).unwrap();
    let change = |cx: &mut App| save(&farm, values(json!({"quantity":750})), cx);
    cx.update(change);
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(unsaved(&farm, cx));
        assert!(!unsaved(&dir.join("other.ts"), cx));
        assert_eq!(inputs(&farm, cx).unwrap().current["quantity"], 750);
    });
    fs::set_permissions(&folder, writable).unwrap();
    cx.update(change);
    cx.run_until_parked();
    assert!(!cx.update(|cx| unsaved(&farm, cx)));
    assert_eq!(
        open(&legacy).inputs(&farm).unwrap().current["quantity"],
        750
    );
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn package_inputs_follow_the_repository_but_never_a_copy(cx: &mut gpui::TestAppContext) {
    let dir = scratch();
    let legacy = dir.join("inputs.json");
    let root = dir.join("packages/old-owner-dailies");
    let script = root.join("scripts/farm.ts");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "").unwrap();
    let receipt: packages::Receipt = serde_json::from_value(json!({
        "repository":7,"owner":"old-owner","repo":"scripts","path":"dailies","branch":"main",
        "commit":"1".repeat(40),"tree":"2".repeat(40),"files":{}
    }))
    .unwrap();
    data_file::write_json(
        &legacy,
        &json!({(canonical(&script).display().to_string()):{"quantity":500}}),
    )
    .unwrap();
    cx.update(|cx| {
        init(legacy.clone(), cx);
        installed(
            &packages::Installed {
                root: root.clone(),
                name: "Dailies".into(),
                repository: receipt.repository,
                path: receipt.path.clone(),
            },
            cx,
        );
        assert_eq!(inputs(&script, cx).unwrap().current["quantity"], 500);
        edit(&script, cx, |i| i.create("Daily", i.current.clone()));
    });
    cx.run_until_parked();
    let renamed = dir.join("packages/new-owner-dailies");
    fs::rename(root, &renamed).unwrap();
    data_file::write_json(&renamed.join(packages::RECEIPT), &receipt).unwrap();
    let reopened = open(&legacy);
    assert_eq!(
        reopened
            .inputs(&renamed.join("scripts/farm.ts"))
            .unwrap()
            .selected()
            .unwrap()
            .name,
        "Daily"
    );
    assert!(
        reopened
            .inputs(&renamed.join("scripts/copy.ts"))
            .unwrap()
            .presets
            .is_empty()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unreadable_file_is_kept_until_the_user_starts_fresh() {
    let folder = scratch();
    let path = folder.join("script-inputs.json");
    let hunt = folder.join("hunt.ts");
    fs::write(&path, "{ \"oops\": ").unwrap();
    let mut store = open(&path);
    assert_eq!(store.saved(&hunt), Supplied::StoreUnreadable);

    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"oops\": ");

    store.start_fresh(&folder.join("hunt.ts"), None).unwrap();
    assert_eq!(store.saved(&hunt), Supplied::Values(Values::new()));
    assert!(!path.exists());
    let backups: Vec<String> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".json.bad"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        fs::read_to_string(folder.join(&backups[0])).unwrap(),
        "{ \"oops\": "
    );

    assert_eq!(open(&path).saved(&hunt), Supplied::Values(Values::new()));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_failed_backup_leaves_the_unreadable_file_alone() {
    let folder = scratch();
    let path = folder.join("script-inputs.json");
    fs::write(&path, "[]").unwrap();
    let mut store = open(&path);
    let writable = fs::metadata(&folder).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    fs::set_permissions(&folder, locked).unwrap();

    assert!(store.start_fresh(&folder.join("hunt.ts"), None).is_err());
    assert_eq!(
        store.saved(&folder.join("hunt.ts")),
        Supplied::StoreUnreadable
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "[]");

    fs::set_permissions(&folder, writable).unwrap();
    fs::remove_dir_all(folder).unwrap();
}
