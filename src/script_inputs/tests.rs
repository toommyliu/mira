use serde_json::json;

use super::*;

fn open(path: &Path) -> ScriptInputStore {
    ScriptInputStore::open(path.to_owned(), path.with_extension("d"))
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
    let broken = open(&legacy);
    assert_eq!(broken.saved(&farm), Supplied::StoreUnreadable);
    assert_eq!(broken.saved(&missing), reopened.saved(&missing));
    cx.update(|cx| {
        cx.set_global(broken);
        Recovery::shown(&farm, cx).run(&farm, cx);
    });
    cx.run_until_parked();
    assert!(data_file::backed_up(&legacy.with_extension("d"), "{"));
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

#[test]
fn retry_preserves_an_unpublished_alias_edit_separately_from_its_target() {
    for two_links in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical(dir.path());
        let legacy = root.join("inputs.json");
        let original = root.join("farm.ts");
        let alias = root.join("active.ts");
        fs::write(&original, "").unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let first = if two_links {
            let first = root.join("a.ts");
            std::os::unix::fs::symlink(&original, &first).unwrap();
            first
        } else {
            original.clone()
        };
        let write = |count| {
            data_file::write_json(
                &legacy,
                &BTreeMap::from([
                    (&alias, json!({"count":count})),
                    (&first, json!({"count":2})),
                ]),
            )
            .unwrap();
        };
        write(1);
        let store = open(&legacy);
        let key = Identity::Loose {
            path: alias.clone(),
        }
        .filename()
        .unwrap();
        write(3);
        let blocked = data_file::block_replacement(store.folder.join(key));
        assert!(matches!(
            open(&legacy).open_error(),
            Some(RecoveryProblem::Io(_))
        ));
        drop(blocked);
        let retry = open(&legacy);
        fs::remove_file(&alias).unwrap();
        assert_eq!(retry.inputs(&alias).unwrap().current["count"], 3);
        assert_eq!(retry.inputs(&original).unwrap().current["count"], 2);
        assert!(retry.conflicts.is_empty());
    }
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
        assert_eq!(for_launch(&link, cx).unwrap().current["count"], 2);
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

fn package(root: &Path, repository: u64) -> packages::Installed {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("hunt.ts"), "").unwrap();
    let receipt: packages::Receipt = serde_json::from_value(json!({
        "repository":repository,"owner":"owner","repo":"scripts","path":"dailies","branch":"main",
        "commit":"1".repeat(40),"tree":"2".repeat(40),"files":{}
    }))
    .unwrap();
    data_file::write_json(&root.join(packages::RECEIPT), &receipt).unwrap();
    packages::Installed {
        root: canonical(root),
        name: "Dailies".into(),
        repository,
        path: receipt.path,
    }
}

#[gpui::test]
async fn install_completes_with_the_saved_inputs_attached_to_the_package(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = packages::SkuaFixture::new();
    fixture.scripts();
    fixture.init(PACKAGE_HOOKS, cx);
    let packages = cx.read(packages::packages);
    let root = &fixture.root;
    let legacy = root.join("inputs.json");
    let entry = root.join("skua/Scripts/Example.cs");
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&entry, cx, |i| i.create("Daily", Default::default()));
    });
    let install = packages.update(cx, |state, cx| {
        state
            .install(packages::Locator::parse("auqw/Scripts").unwrap(), cx)
            .1
    });
    let installed = install.await.unwrap();
    cx.read(|cx| {
        let saved = inputs(&entry, cx).unwrap();
        assert_eq!(saved.selected().unwrap().name, "Daily");
    });
    let renamed = root.join("skua/new-name");
    fs::rename(installed.root, &renamed).unwrap();
    cx.update(|cx| {
        init(legacy, cx);
        let saved = inputs(&renamed.join("Example.cs"), cx).unwrap();
        assert_eq!(saved.selected().unwrap().name, "Daily");
    });
}

#[gpui::test]
async fn uninstall_detaches_saved_inputs_from_a_loose_copy(cx: &mut gpui::TestAppContext) {
    let fixture = packages::SkuaFixture::new();
    fixture.init(PACKAGE_HOOKS, cx);
    let library = fixture.root.join("library");
    fs::create_dir(&library).unwrap();
    std::os::unix::fs::symlink(&library, fixture.root.join("packages")).unwrap();
    let root = fixture.root.join("packages/dailies");
    package(&root, 7);
    let script = root.join("hunt.ts");
    cx.update(|cx| {
        init(fixture.root.join("inputs.json"), cx);
        edit(&script, cx, |i| i.create("Daily", Default::default()));
    });
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            inputs(&script, cx).unwrap().selected().unwrap().name,
            "Daily"
        )
    });
    let state = cx.read(packages::packages);
    state
        .update(cx, |p, cx| p.uninstall(root.clone(), cx))
        .await
        .unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(&script, "loose copy").unwrap();
    cx.read(|cx| assert!(inputs(&script, cx).unwrap().presets.is_empty()));
}

fn legacy_count(legacy: &Path, script: &Path, count: u32) {
    data_file::write_json(
        legacy,
        &json!({(script.display().to_string()): {"count":count}}),
    )
    .unwrap();
}

#[test]
fn legacy_changes_at_a_reused_path_leave_the_previous_package_alone() {
    for replacement in [None, Some(8)] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = package(&dir.path().join("packages/dailies"), 7).root;
        let script = root.join("hunt.ts");
        legacy_count(&legacy, &script, 7);
        assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 7);
        fs::remove_file(root.join(packages::RECEIPT)).unwrap();
        if let Some(repository) = replacement {
            package(&root, repository);
        }
        legacy_count(&legacy, &script, 8);
        assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 8);
        fs::remove_dir_all(&root).unwrap();
        let original = package(&dir.path().join("packages/original"), 7);
        assert_eq!(
            open(&legacy)
                .inputs(&original.root.join("hunt.ts"))
                .unwrap()
                .current["count"],
            7
        );
    }
}

#[test]
fn a_replacement_package_only_inherits_fields_edited_after_install() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = package(&dir.path().join("packages/dailies"), 7).root;
    let script = root.join("hunt.ts");
    let write = |count, mode: &str| {
        let fields = json!({"count":count,"mode":mode});
        data_file::write_json(&legacy, &BTreeMap::from([(&script, fields)])).unwrap();
        open(&legacy)
    };
    assert_eq!(write(7, "x").inputs(&script).unwrap().current["mode"], "x");
    package(&root, 8);
    for count in [8, 9] {
        let store = write(count, "x");
        assert_eq!(
            store.inputs(&script).unwrap().current,
            values(json!({"count":count}))
        );
    }
    let store = write(9, "y");
    assert_eq!(
        store.inputs(&script).unwrap().current,
        values(json!({"count":9,"mode":"y"}))
    );
    assert!(store.conflicts.is_empty());
}

#[test]
fn legacy_changes_follow_successive_package_renames_with_old_paths_still_listed() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let mut root = package(&dir.path().join("packages/z"), 7).root;
    let mut scripts = BTreeMap::new();
    for (name, count) in [("z", 7), ("a", 8), ("b", 7), ("b", 9)] {
        let next = root.with_file_name(name);
        if next != root {
            fs::rename(&root, &next).unwrap();
            root = next;
        }
        let script = root.join("hunt.ts");
        scripts.insert(script.clone(), json!({"count":count}));
        data_file::write_json(&legacy, &scripts).unwrap();
        let store = open(&legacy);
        assert_eq!(store.inputs(&script).unwrap().current["count"], count);
        assert!(store.conflicts.is_empty());
    }
}

#[test]
fn retry_reconciles_a_reverted_edit_at_the_new_package_path() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = package(&dir.path().join("packages/dailies"), 7).root;
    let script = root.join("hunt.ts");
    legacy_count(&legacy, &script, 7);
    let store = open(&legacy);
    let target = store.folder.join(&store.key(&script).unwrap().filename);
    let renamed = root.with_file_name("renamed");
    fs::rename(root, &renamed).unwrap();
    let new = renamed.join("hunt.ts");
    legacy_count(&legacy, &new, 8);
    let failed =
        ScriptInputStore::open_with_progress(legacy.clone(), store.folder, |done, total| {
            if done == total {
                assert_eq!(File::read(&target).unwrap().inputs.current["count"], 8);
                legacy_count(&legacy, &new, 7);
            }
        });
    assert!(matches!(failed.open_error(), Some(RecoveryProblem::Io(_))));
    let retry = open(&legacy);
    assert_eq!(retry.inputs(&new).unwrap().current["count"], 7);
    assert!(retry.conflicts.is_empty());
}

#[test]
fn legacy_edits_to_a_replaced_link_leave_its_former_target_alone() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let farm = canonical(dir.path()).join("farm.ts");
    let active = farm.with_file_name("active.ts");
    fs::write(&farm, "").unwrap();
    std::os::unix::fs::symlink(&farm, &active).unwrap();
    legacy_count(&legacy, &active, 7);
    assert_eq!(open(&legacy).inputs(&farm).unwrap().current["count"], 7);
    fs::remove_file(&active).unwrap();
    fs::write(&active, "").unwrap();
    legacy_count(&legacy, &active, 8);
    let store = open(&legacy);
    assert_eq!(store.inputs(&farm).unwrap().current["count"], 7);
    assert_eq!(store.inputs(&active).unwrap().current["count"], 8);
}

#[test]
fn adopted_inputs_do_not_block_loose_inputs_after_uninstall() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    legacy_count(&legacy, &script, 7);
    assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 7);
    package(&root, 7);
    assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 7);
    fs::remove_file(root.join(packages::RECEIPT)).unwrap();
    legacy_count(&legacy, &script, 8);
    let store = open(&legacy);
    assert_eq!(store.inputs(&script).unwrap().current["count"], 8);
    assert!(store.conflicts.is_empty());
}

#[gpui::test]
fn live_install_recognizes_another_instances_completed_adoption(cx: &mut gpui::TestAppContext) {
    for count in [7, 9] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = canonical(dir.path()).join("packages/dailies");
        let script = root.join("hunt.ts");
        legacy_count(&legacy, &script, 7);
        cx.update(|cx| init(legacy.clone(), cx));
        let package = package(&root, 7);
        let other = open(&legacy);
        let target = other.folder.join(&other.key(&script).unwrap().filename);
        let mut file = File::read(&target).unwrap();
        file.inputs.current.insert("count".into(), json!(count));
        data_file::write_json(&target, &file).unwrap();
        cx.update(|cx| installed(&package, root, cx).detach());
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(inputs(&script, cx), Some(&file.inputs)));
        assert_eq!(File::read(&target).unwrap(), file);
    }
}

#[gpui::test]
fn concurrent_adoption_preserves_a_local_preset_that_could_not_save(cx: &mut gpui::TestAppContext) {
    for pending in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = canonical(dir.path()).join("packages/dailies");
        let script = root.join("hunt.ts");
        legacy_count(&legacy, &script, 7);
        cx.update(|cx| init(legacy.clone(), cx));
        let package = package(&root, 7);
        let other = open(&legacy);
        let key = other.key(&script).unwrap();
        let target = other.folder.join(&key.filename);
        let original = fs::read(&target).unwrap();

        cx.update(|cx| edit(&script, cx, |i| i.create("Daily", i.current.clone())));
        if !pending {
            cx.run_until_parked();
            assert!(cx.read(|cx| unsaved(&script, cx)));
        }
        cx.update(|cx| installed(&package, root, cx).detach());
        cx.run_until_parked();

        let path = cx.read(|cx| conflict(&script, cx).unwrap().to_owned());
        let backup: File = data_file::read_json(&path).unwrap().unwrap();
        assert_eq!(backup.inputs.selected().unwrap().name, "Daily");
        assert_eq!(fs::read(target).unwrap(), original);
        assert_eq!(open(&legacy).conflicts[&key.filename], path);
    }
}

#[test]
fn adopted_paths_cannot_silently_overwrite_each_others_legacy_edits() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let packages = canonical(dir.path()).join("packages");
    let first = packages.join("a/hunt.ts");
    let second = packages.join("b/hunt.ts");
    let write = |count, other, mode: &str| {
        let entries = BTreeMap::from([
            (&first, json!({"count":count, "mode":"x"})),
            (&second, json!({"count":other, "mode":mode})),
        ]);
        data_file::write_json(&legacy, &entries).unwrap();
        open(&legacy)
    };
    write(7, 7, "x");
    package(first.parent().unwrap(), 7);
    package(second.parent().unwrap(), 7);
    let adopted = open(&legacy);
    assert_eq!(
        adopted.key(&first).unwrap().filename,
        adopted.key(&second).unwrap().filename
    );
    let same = write(8, 8, "x");
    assert_eq!(same.inputs(&first).unwrap().current["count"], 8);
    assert!(same.conflicts.is_empty());
    let store = write(9, 8, "y");
    let current = &store.inputs(&first).unwrap().current;
    assert_eq!(current, &values(json!({"count":9, "mode":"x"})));
    let key = &store.key(&first).unwrap().filename;
    let backup = &store.conflicts[key];
    assert_eq!(fs::read(backup).unwrap(), fs::read(&legacy).unwrap());
    let reopened = open(&legacy);
    assert_eq!(reopened.conflicts.get(key), Some(backup));
    assert_eq!(&reopened.inputs(&second).unwrap().current, current);
}

#[test]
fn retiring_one_adopted_path_keeps_the_remaining_package_owner() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let packages = canonical(dir.path()).join("packages");
    let a = packages.join("a/hunt.ts");
    let b = packages.join("b/hunt.ts");
    let c = packages.join("c/hunt.ts");
    let mut old = BTreeMap::from([(&a, json!({"count":7})), (&b, json!({"count":7}))]);
    data_file::write_json(&legacy, &old).unwrap();
    open(&legacy);
    package(a.parent().unwrap(), 7);
    package(b.parent().unwrap(), 7);
    let adopted = open(&legacy);
    let key = &adopted.key(&a).unwrap().filename;
    old.insert(&b, json!({"count":8}));
    data_file::write_json(&legacy, &old).unwrap();
    let blocked = data_file::block_replacement(adopted.folder.join(key));
    assert!(matches!(
        open(&legacy).open_error(),
        Some(RecoveryProblem::Io(_))
    ));
    drop(blocked);
    fs::rename(b.parent().unwrap(), c.parent().unwrap()).unwrap();
    old.insert(&c, json!({"count":9}));
    data_file::write_json(&legacy, &old).unwrap();
    for _ in 0..2 {
        let retry = open(&legacy);
        assert_eq!(retry.inputs(&a).unwrap().current["count"], 7);
        assert_eq!(
            fs::read(&retry.conflicts[key]).unwrap(),
            fs::read(&legacy).unwrap()
        );
    }
}

#[test]
fn package_baseline_preserves_deletions_from_each_adopted_path() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let packages = canonical(dir.path()).join("packages");
    let a = packages.join("a/hunt.ts");
    let b = packages.join("b/hunt.ts");
    let mut old = BTreeMap::from([
        (&a, json!({"count":7})),
        (&b, json!({"count":7,"mode":"x"})),
    ]);
    data_file::write_json(&legacy, &old).unwrap();
    let loose = open(&legacy);
    let file = loose.folder.join(&loose.key(&b).unwrap().filename);
    let mut saved = File::read(&file).unwrap();
    assert_eq!(saved.inputs.current.remove("mode"), Some(json!("x")));
    data_file::write_json(&file, &saved).unwrap();
    package(a.parent().unwrap(), 7);
    package(b.parent().unwrap(), 7);
    assert!(open(&legacy).conflicts.is_empty());

    old.insert(&b, json!({"count":7,"mode":"y"}));
    data_file::write_json(&legacy, &old).unwrap();
    let reopened = open(&legacy);
    assert_eq!(reopened.inputs(&b).unwrap(), &saved.inputs);
    assert!(reopened.conflicts[&reopened.key(&b).unwrap().filename].is_file());
}

#[test]
fn matching_package_fields_survive_separate_edits_after_adoption() {
    for interrupt in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let script = canonical(dir.path()).join("packages/daily/hunt.ts");
        let write = |count, mode: &str| {
            data_file::write_json(
                &legacy,
                &BTreeMap::from([(&script, json!({"count":count,"mode":mode}))]),
            )
            .unwrap();
        };
        write(7, "x");
        let loose = open(&legacy);
        package(script.parent().unwrap(), 7);
        let id = Packages::read(dir.path()).identify(&script);
        let file = loose.folder.join(id.filename().unwrap());
        data_file::write_json(
            &file,
            &json!({"version":1,"script":id,"current":{"count":7,"mode":"x","local":true}}),
        )
        .unwrap();
        let adopted = open(&legacy);
        assert_eq!(adopted.conflicts.len(), 1);

        write(8, "x");
        let first =
            ScriptInputStore::open_with_progress(legacy.clone(), loose.folder, |done, total| {
                if interrupt && done == total {
                    assert_eq!(File::read(&file).unwrap().inputs.current["count"], 8);
                    write(8, "y");
                }
            });
        assert_eq!(first.open_error().is_some(), interrupt);
        if !interrupt {
            write(8, "y");
        }
        let reopened = open(&legacy);
        assert_eq!(
            reopened.inputs(&script).unwrap().current,
            values(json!({"count":8,"mode":"y","local":true}))
        );
        assert_eq!(reopened.conflicts, adopted.conflicts);
    }
}

#[test]
fn package_baseline_prefers_the_alias_matching_the_saved_package() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let packages = canonical(dir.path()).join("packages");
    let a = packages.join("a/hunt.ts");
    let b = packages.join("b/hunt.ts");
    let mut old = BTreeMap::from([(&a, json!({"count":7})), (&b, json!({"count":8}))]);
    data_file::write_json(&legacy, &old).unwrap();
    let loose = open(&legacy);
    package(a.parent().unwrap(), 7);
    package(b.parent().unwrap(), 7);
    let id = Packages::read(dir.path()).identify(&b);
    let file = loose.folder.join(id.filename().unwrap());
    data_file::write_json(
        &file,
        &json!({"version":1,"script":id,"current":{"count":8}}),
    )
    .unwrap();
    let adopted = open(&legacy);
    assert_eq!(adopted.inputs(&b).unwrap().current["count"], 8);
    assert_eq!(adopted.conflicts.len(), 1);

    old.insert(&b, json!({"count":9}));
    data_file::write_json(&legacy, &old).unwrap();
    let reopened = open(&legacy);
    assert_eq!(reopened.inputs(&b).unwrap().current["count"], 9);
    assert_eq!(reopened.conflicts, adopted.conflicts);
}

#[test]
fn rejected_legacy_values_never_authorize_overwriting_a_later_local_edit() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = package(&dir.path().join("packages/foo"), 7)
        .root
        .join("hunt.ts");
    let id = Packages::read(dir.path()).identify(&script);
    let file = open(&legacy).folder.join(id.filename().unwrap());
    data_file::write_json(
        &file,
        &json!({"version":1,"script":id,"current":{"count":20}}),
    )
    .unwrap();
    for count in [10, 11] {
        legacy_count(&legacy, &script, count);
        assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 20);
    }
    let mut saved = File::read(&file).unwrap();
    saved.inputs.current.insert("count".into(), json!(10));
    data_file::write_json(&file, &saved).unwrap();
    legacy_count(&legacy, &script, 12);
    let reopened = open(&legacy);
    assert_eq!(reopened.inputs(&script).unwrap(), &saved.inputs);
    assert_eq!(
        fs::read(&reopened.conflicts[&id.filename().unwrap()]).unwrap(),
        fs::read(&legacy).unwrap()
    );
}

#[test]
fn package_baseline_protects_deletions_after_an_initial_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = package(&dir.path().join("packages/foo"), 7)
        .root
        .join("hunt.ts");
    let id = Packages::read(dir.path()).identify(&script);
    let file = open(&legacy).folder.join(id.filename().unwrap());
    data_file::write_json(
        &file,
        &json!({"version":1,"script":id,"current":{"count":20}}),
    )
    .unwrap();
    legacy_count(&legacy, &script, 10);
    let first = open(&legacy);
    assert_eq!(first.conflicts.len(), 1);
    let mut saved = File::read(&file).unwrap();
    assert_eq!(saved.inputs.current.remove("count"), Some(json!(20)));
    data_file::write_json(&file, &saved).unwrap();

    legacy_count(&legacy, &script, 11);
    let reopened = open(&legacy);
    assert_eq!(reopened.inputs(&script).unwrap(), &saved.inputs);
    assert_eq!(
        fs::read(&reopened.conflicts[&id.filename().unwrap()]).unwrap(),
        fs::read(&legacy).unwrap()
    );
}

#[test]
fn package_baseline_survives_retiring_multiple_adopted_paths() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let packages = canonical(dir.path()).join("packages");
    let a = packages.join("a/hunt.ts");
    let b = packages.join("b/hunt.ts");
    let c = packages.join("c/hunt.ts");
    let mut old = BTreeMap::from([(&a, json!({"count":7})), (&b, json!({"count":7}))]);
    data_file::write_json(&legacy, &old).unwrap();
    open(&legacy);
    package(a.parent().unwrap(), 7);
    package(b.parent().unwrap(), 7);
    let store = open(&legacy);
    let file = store.folder.join(&store.key(&a).unwrap().filename);
    old.insert(&b, json!({"count":8}));
    data_file::write_json(&legacy, &old).unwrap();
    let failed =
        ScriptInputStore::open_with_progress(legacy.clone(), store.folder, |done, total| {
            if done == total {
                assert_eq!(File::read(&file).unwrap().inputs.current["count"], 8);
                fs::remove_dir_all(a.parent().unwrap()).unwrap();
                fs::rename(b.parent().unwrap(), c.parent().unwrap()).unwrap();
                legacy_count(&legacy, &c, 7);
            }
        });
    assert!(matches!(failed.open_error(), Some(RecoveryProblem::Io(_))));
    let retry = open(&legacy);
    assert_eq!(retry.inputs(&c).unwrap().current["count"], 7);
    assert!(retry.conflicts.is_empty());
}

#[test]
fn package_baseline_respects_a_local_deletion_after_one_alias_disappears() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let packages = canonical(dir.path()).join("packages");
    let a = packages.join("a/hunt.ts");
    let b = packages.join("b/hunt.ts");
    let mut old = BTreeMap::from([(&a, json!({"count":7})), (&b, json!({"count":7}))]);
    data_file::write_json(&legacy, &old).unwrap();
    open(&legacy);
    package(a.parent().unwrap(), 7);
    package(b.parent().unwrap(), 7);
    open(&legacy);
    old.insert(&b, json!({"count":7,"mode":"x"}));
    data_file::write_json(&legacy, &old).unwrap();
    let store = open(&legacy);
    let file = store.folder.join(&store.key(&a).unwrap().filename);
    let mut saved = File::read(&file).unwrap();
    assert_eq!(saved.inputs.current.remove("mode"), Some(json!("x")));
    data_file::write_json(&file, &saved).unwrap();
    fs::remove_dir_all(b.parent().unwrap()).unwrap();
    old.insert(&a, json!({"count":7,"mode":"x"}));
    data_file::write_json(&legacy, &old).unwrap();
    assert_eq!(open(&legacy).inputs(&a).unwrap(), &saved.inputs);
}

#[test]
fn interrupted_package_adoption_finishes_or_exposes_the_other_copy() {
    for count in [7, 9] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = canonical(dir.path()).join("packages/dailies");
        let script = root.join("hunt.ts");
        legacy_count(&legacy, &script, 7);
        let loose = open(&legacy);
        let source = loose.folder.join(&loose.key(&script).unwrap().filename);
        package(&root, 7);
        let script_id = Packages::read(dir.path()).identify(&script);
        let target = loose.folder.join(script_id.filename().unwrap());
        data_file::write_json(
            &target,
            &json!({"version":1,"script":script_id,"current":{"count":count}}),
        )
        .unwrap();
        let installed = open(&legacy);
        let key = installed.key(&script).unwrap();
        assert_eq!(installed.inputs(&script).unwrap().current["count"], count);
        if count == 7 {
            assert!(!source.exists());
            assert!(installed.conflicts.is_empty());
        } else {
            let backup: serde_json::Value =
                data_file::read_json(&installed.conflicts[&key.filename])
                    .unwrap()
                    .unwrap();
            assert_eq!(backup["current"]["count"], 7);
        }
        legacy_count(&legacy, &script, 8);
        let reopened = open(&legacy);
        assert_eq!(
            reopened.inputs(&script).unwrap().current["count"],
            if count == 7 { 8 } else { 9 }
        );
        if count != 7 {
            assert_eq!(
                fs::read(&reopened.conflicts[&key.filename]).unwrap(),
                fs::read(&legacy).unwrap()
            );
        }
    }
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
            canonical(&root),
            cx,
        )
        .detach();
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

#[gpui::test]
fn an_unreadable_file_is_kept_until_the_user_starts_fresh(cx: &mut gpui::TestAppContext) {
    let folder = scratch();
    let path = folder.join("script-inputs.json");
    let hunt = folder.join("hunt.ts");
    fs::write(&path, "{ \"oops\": ").unwrap();
    let store = open(&path);
    assert_eq!(store.saved(&hunt), Supplied::StoreUnreadable);

    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"oops\": ");

    cx.update(|cx| {
        cx.set_global(store);
        Recovery::shown(&hunt, cx).run(&hunt, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| saved(&hunt, cx)),
        Supplied::Values(Values::new())
    );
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

#[gpui::test]
fn a_failed_backup_leaves_the_unreadable_file_alone(cx: &mut gpui::TestAppContext) {
    let folder = scratch();
    let path = folder.join("script-inputs.json");
    fs::write(&path, "[]").unwrap();
    let store = open(&path);
    let writable = fs::metadata(&folder).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    fs::set_permissions(&folder, locked).unwrap();

    let hunt = folder.join("hunt.ts");
    cx.update(|cx| {
        cx.set_global(store);
        Recovery::shown(&hunt, cx).run(&hunt, cx);
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| matches!(Recovery::shown(&hunt, cx).problem(), RecoveryProblem::Io(_))));
    assert_eq!(cx.read(|cx| saved(&hunt, cx)), Supplied::StoreUnreadable);
    assert_eq!(fs::read_to_string(&path).unwrap(), "[]");

    fs::set_permissions(&folder, writable).unwrap();
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn retry_reads_repaired_inputs_without_resetting_other_edits(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let a = dir.path().join("hunt.ts");
    let b = dir.path().join("daily.ts");
    let store = open(&legacy);
    let key = store.key(&a).unwrap();
    let file = store.folder.join(&key.filename);
    fs::create_dir(&file).unwrap();
    cx.update(|cx| {
        init(legacy.clone(), cx);
        assert_eq!(saved(&a, cx), Supplied::StoreUnreadable);
        let recovery = Recovery::shown(&a, cx);
        assert!(matches!(recovery.problem(), RecoveryProblem::Io(_)));
        fs::remove_dir(&file).unwrap();
        data_file::write_json(
            &file,
            &json!({"version":1, "script":key.script, "current":{"count":3}}),
        )
        .unwrap();
        recovery.run(&a, cx);
        save(&b, values(json!({"count":4})), cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(inputs(&a, cx).unwrap().current["count"], 3);
        assert_eq!(inputs(&b, cx).unwrap().current["count"], 4);
    });
}

#[gpui::test]
fn recovery_rechecks_a_damaged_file_and_preserves_newer_schemas(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    let store = open(&legacy);
    let key = store.key(&script).unwrap();
    let path = store.folder.join(&key.filename);
    for replacement in [
        json!({"version": 1, "script": key.script, "current":{"count":12}}),
        json!({"version": 2, "new": []}),
    ] {
        fs::write(&path, "{").unwrap();
        cx.update(|cx| {
            init(legacy.clone(), cx);
            let stale = Recovery::shown(&script, cx);
            assert!(matches!(stale.problem(), RecoveryProblem::Corrupt(_)));
            data_file::write_json(&path, &replacement).unwrap();
            stale.run(&script, cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            if replacement["version"] == 1 {
                assert_eq!(inputs(&script, cx).unwrap().current["count"], 12);
            } else {
                assert!(matches!(
                    Recovery::shown(&script, cx).problem(),
                    RecoveryProblem::Unsupported
                ));
            }
        });
        assert_eq!(data_file::read_json(&path).unwrap(), Some(replacement));
    }
}

#[gpui::test]
fn a_stale_writer_keeps_local_edits_until_reload_then_saves_again(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    let stale = open(&legacy);
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&script, cx, |i| {
            i.create("Daily", values(json!({"count":9})))
        });
        save(&script, values(json!({"count":10})), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        cx.set_global(stale);
        save(&script, values(json!({"count":11})), cx);
        save(&script, values(json!({"count":12})), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(unsaved(&script, cx));
        assert_eq!(inputs(&script, cx).unwrap().current["count"], 12);
        edit(&script, cx, |i| {
            i.create("Local", values(json!({"count":13})))
        });
    });
    cx.run_until_parked();
    let winner = open(&legacy).inputs(&script).unwrap().clone();
    assert_eq!(winner.current["count"], 10);
    assert_eq!(winner.selected().unwrap().name, "Daily");
    cx.update(|cx| {
        assert!(unsaved(&script, cx));
        assert_eq!(
            inputs(&script, cx).unwrap().selected().unwrap().name,
            "Local"
        );
        reload(&script, cx);
        save(&script, values(json!({"count":14})), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(unsaved(&script, cx));
        assert_eq!(inputs(&script, cx).unwrap().current["count"], 14);
        reload(&script, cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(!unsaved(&script, cx));
        assert_eq!(inputs(&script, cx), Some(&winner));
        save(&script, values(json!({"count":15})), cx);
    });
    cx.run_until_parked();
    let reopened = open(&legacy);
    let saved = reopened.inputs(&script).unwrap();
    assert_eq!(saved.current["count"], 15);
    assert_eq!(saved.selected(), winner.selected());
}

#[gpui::test]
fn reload_keeps_local_inputs_on_read_errors_and_accepts_deletion(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&script, cx, |i| {
            i.create("Daily", values(json!({"count":1})))
        });
    });
    cx.run_until_parked();
    let store = open(&legacy);
    let path = store.folder.join(&store.key(&script).unwrap().filename);
    fs::remove_file(&path).unwrap();
    cx.update(|cx| save(&script, values(json!({"count":2})), cx));
    cx.run_until_parked();
    assert!(!path.exists());
    for bytes in ["{", r#"{"version":2}"#] {
        fs::write(&path, bytes).unwrap();
        cx.update(|cx| reload(&script, cx));
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(unsaved(&script, cx));
            let local = inputs(&script, cx).unwrap();
            assert_eq!(local.current["count"], 2);
            assert_eq!(local.selected().unwrap().name, "Daily");
        });
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
    }
    fs::remove_file(&path).unwrap();
    cx.update(|cx| reload(&script, cx));
    cx.run_until_parked();
    assert!(!path.exists());
    cx.update(|cx| {
        assert!(!unsaved(&script, cx));
        assert_eq!(inputs(&script, cx), Some(&ScriptInputs::default()));
        save(&script, values(json!({"count":3})), cx);
    });
    cx.run_until_parked();
    assert_eq!(File::read(&path).unwrap().inputs.current["count"], 3);
}

#[gpui::test]
fn switching_versions_merges_changes_without_reviving_deleted_values(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("script-inputs.json");
    let hunt = dir.path().join("hunt.ts");
    let missing = dir.path().join("missing.ts");
    let new = dir.path().join("new.ts");
    let write = |input| data_file::write_json(&legacy, &input).unwrap();
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&hunt, cx, |i| {
            i.create("Daily", values(json!({"count":20})))
        });
    });
    cx.run_until_parked();
    write(
        json!({(hunt.display().to_string()): {"count":10,"mob":"A","keep":true}, (missing.display().to_string()):{"count":2}}),
    );
    let first = open(&legacy);
    let saved = first.inputs(&hunt).unwrap();
    assert_eq!(
        saved.current,
        values(json!({"count":20,"mob":"A","keep":true}))
    );
    let preset = saved.selected().unwrap().clone();
    assert_eq!(first.inputs(&missing).unwrap().current["count"], 2);
    fs::remove_file(
        first
            .folder
            .join(first.key(&missing).unwrap().filename.clone()),
    )
    .unwrap();
    cx.update(|cx| {
        cx.set_global(first);
        save(&hunt, values(json!({"count":30,"mob":"A"})), cx);
    });
    cx.run_until_parked();
    write(
        json!({(hunt.display().to_string()):{"count":11,"mob":"B","keep":false,"zone":1},(missing.display().to_string()):{"count":3},(new.display().to_string()):{"count":8}}),
    );
    let bytes = fs::read(&legacy).unwrap();
    let second = open(&legacy);
    let saved = second.inputs(&hunt).unwrap();
    assert_eq!(
        saved.current,
        values(json!({"count":30,"mob":"B","zone":1}))
    );
    assert_eq!(saved.selected(), Some(&preset));
    assert!(second.inputs(&missing).unwrap().current.is_empty());
    assert_eq!(second.inputs(&new).unwrap().current["count"], 8);
    assert_eq!(fs::read(&legacy).unwrap(), bytes);
    let backup = second.conflicts[&second.key(&hunt).unwrap().filename].clone();
    cx.update(|cx| {
        cx.set_global(second);
        dismiss_conflict(&hunt, &backup, cx);
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| conflict(&hunt, cx).is_none()));
    let reopened = open(&legacy);
    assert!(
        !reopened
            .conflicts
            .contains_key(&reopened.key(&hunt).unwrap().filename)
    );
    assert_eq!(
        reopened.conflicts[&reopened.key(&missing).unwrap().filename],
        backup
    );
    assert_eq!(fs::read(&backup).unwrap(), bytes);
    fs::remove_dir_all(&reopened.folder).unwrap();
    assert!(open(&legacy).inputs(&hunt).unwrap().current.is_empty());
}

#[test]
fn interrupted_import_retries_and_two_copies_only_publish_once() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let folder = legacy.with_extension("d");
    let first = dir.path().join("a.ts");
    let last = dir.path().join("b.ts");
    let old = BTreeMap::from([
        (first.clone(), values(json!({"count":1}))),
        (last.clone(), values(json!({"count":2}))),
    ]);
    data_file::write_json(&legacy, &old).unwrap();
    let mut events = Vec::new();
    let failed =
        ScriptInputStore::open_with_progress(legacy.clone(), folder.clone(), |done, total| {
            events.push((done, total));
            if done == 1 {
                let mut permissions = fs::metadata(&folder).unwrap().permissions();
                permissions.set_readonly(true);
                fs::set_permissions(&folder, permissions).unwrap();
            }
        });
    assert!(matches!(failed.open_error(), Some(RecoveryProblem::Io(_))));
    assert_eq!(failed.saved(&first), Supplied::StoreUnreadable);
    assert_eq!(events, [(0, 2), (1, 2)]);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::set_permissions(&folder, fs::metadata(dir.path()).unwrap().permissions()).unwrap();
    let ready = std::sync::Barrier::new(2);
    let launch = || {
        let mut events = Vec::new();
        ready.wait();
        let store =
            ScriptInputStore::open_with_progress(legacy.clone(), folder.clone(), |done, total| {
                events.push((done, total))
            });
        assert_eq!(store.inputs(&first).unwrap().current, old[&first]);
        assert_eq!(store.inputs(&last).unwrap().current, old[&last]);
        events
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(launch);
        let mut events = launch();
        events.extend(other.join().unwrap());
        assert_eq!(events, [(0, 2), (1, 2), (2, 2)]);
    });
    assert_eq!(data_file::read_json(&legacy).unwrap(), Some(old));
}

#[gpui::test]
fn retry_rechecks_the_legacy_schema_after_a_read_error(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    fs::create_dir(&legacy).unwrap();
    cx.update(|cx| {
        init(legacy.clone(), cx);
        let retry = Recovery::shown(&script, cx);
        assert!(matches!(retry.problem(), RecoveryProblem::Io(_)));
        fs::remove_dir(&legacy).unwrap();
        fs::write(&legacy, r#"{"version":7,"entries":[]}"#).unwrap();
        retry.run(&script, cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(matches!(
            Recovery::shown(&script, cx).problem(),
            RecoveryProblem::Unsupported
        ));
        assert_eq!(saved(&script, cx), Supplied::StoreUnreadable);
    });
    assert_eq!(
        fs::read_to_string(&legacy).unwrap(),
        r#"{"version":7,"entries":[]}"#
    );
}

#[test]
fn a_legacy_edit_during_publication_is_seen_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    let write = |count| {
        data_file::write_json(
            &legacy,
            &json!({(script.display().to_string()):{"count":count}}),
        )
        .unwrap()
    };
    write(3);
    let store = ScriptInputStore::open_with_progress(
        legacy.clone(),
        legacy.with_extension("d"),
        |done, _| {
            if done == 1 {
                write(7);
            }
        },
    );
    assert!(matches!(store.open_error(), Some(RecoveryProblem::Io(_))));
    let retry = open(&legacy);
    let file = &retry.key(&script).unwrap().filename;
    assert_eq!(retry.inputs(&script).unwrap().current["count"], 3);
    assert_eq!(
        fs::read(&retry.conflicts[file]).unwrap(),
        fs::read(&legacy).unwrap()
    );
}

#[test]
fn a_damaged_or_newer_record_cannot_replay_an_old_import() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    data_file::write_json(
        &legacy,
        &json!({(script.display().to_string()):{"count":3}}),
    )
    .unwrap();
    let store = open(&legacy);
    fs::remove_dir_all(&store.folder).unwrap();
    let record = legacy.with_extension("migration.json");
    for bytes in ["{", r#"{"version":2}"#] {
        fs::write(&record, bytes).unwrap();
        let store = open(&legacy);
        assert!(matches!(
            store.open_error(),
            Some(RecoveryProblem::Record(_) | RecoveryProblem::Unsupported)
        ));
        assert_eq!(store.saved(&script), Supplied::StoreUnreadable);
        assert_eq!(fs::read_to_string(&record).unwrap(), bytes);
        assert_eq!(fs::read_dir(&store.folder).unwrap().count(), 0);
    }
}

#[gpui::test]
fn retry_after_a_package_write_race_preserves_both_copies(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    legacy_count(&legacy, &script, 7);
    cx.update(|cx| {
        init(legacy.clone(), cx);
        let package = package(&root, 7);
        let identity = Packages::read(dir.path()).identify(&script);
        let target = legacy
            .with_extension("d")
            .join(identity.filename().unwrap());
        data_file::write_json(
            &target,
            &json!({"version":1,"script":identity,"current":{"count":12}}),
        )
        .unwrap();
        installed(&package, root.clone(), cx).detach();
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(unreadable(&script, cx));
        Recovery::shown(&script, cx).run(&script, cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(inputs(&script, cx).unwrap().current["count"], 12);
        let backup: serde_json::Value = data_file::read_json(conflict(&script, cx).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(backup["current"]["count"], 7);
    });
}

#[gpui::test]
fn loose_aliases_of_one_installed_script_keep_both_values(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let library = canonical(dir.path()).join("library");
    let packages = canonical(dir.path()).join("packages");
    fs::create_dir(&library).unwrap();
    std::os::unix::fs::symlink(&library, &packages).unwrap();
    let root = packages.join("dailies");
    let entry = root.join("hunt.ts");
    let other = library.join("dailies/hunt.ts");
    cx.update(|cx| {
        init(legacy.clone(), cx);
        save(&entry, values(json!({"count":7})), cx);
        save(&other, values(json!({"count":8})), cx);
        let mut package = package(&root, 7);
        package.root = root.clone();
        installed(&package, canonical(&root), cx).detach();
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let backup: serde_json::Value = data_file::read_json(conflict(&entry, cx).unwrap())
            .unwrap()
            .unwrap();
        let saved = inputs(&entry, cx).unwrap();
        assert_eq!(Some(saved), inputs(&other, cx));
        let mut counts = [
            saved.current["count"].as_u64().unwrap(),
            backup["current"]["count"].as_u64().unwrap(),
        ];
        counts.sort();
        assert_eq!(counts, [7, 8]);
    });
}

#[gpui::test]
fn retry_waits_for_package_changes_before_resuming_launches(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    fs::write(&legacy, "{").unwrap();
    cx.update(|cx| {
        init(legacy.clone(), cx);
        ScriptInputStore::begin_retry(cx).unwrap();
        legacy_count(&legacy, &script, 7);
        let stale = open(&legacy);
        let package = package(&root, 7);
        installed(&package, root.clone(), cx).detach();
        ScriptInputStore::finish_retry(stale, cx);
        assert!(for_launch(&script, cx).is_none());
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let store = cx.global::<ScriptInputStore>();
        assert!(matches!(
            store.key(&script).unwrap().script,
            Identity::Package { .. }
        ));
        assert_eq!(store.inputs(&script).unwrap().current["count"], 7);
    });
}

#[gpui::test]
fn live_install_orders_pending_and_new_edits_around_adoption(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    legacy_count(&legacy, &script, 7);
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&script, cx, |i| i.create("Daily", i.current.clone()));
        let package = package(&root, 7);
        installed(&package, root.clone(), cx).detach();
        assert_eq!(inputs(&script, cx).unwrap().current["count"], 7);
        save(&script, values(json!({"count":8})), cx);
    });
    cx.run_until_parked();
    assert!(!cx.read(|cx| unsaved(&script, cx)));
    let store = open(&legacy);
    let saved = store.inputs(&script).unwrap();
    assert_eq!(saved.selected().unwrap().values["count"], 7);
    assert_eq!(saved.current["count"], 8);
    assert!(store.conflicts.is_empty());
}

#[gpui::test]
fn loose_conflicts_follow_adoption_and_a_later_rename(cx: &mut gpui::TestAppContext) {
    for live in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = canonical(dir.path()).join("packages/dailies");
        let script = root.join("hunt.ts");
        cx.update(|cx| {
            init(legacy.clone(), cx);
            save(&script, values(json!({"count":7})), cx);
        });
        cx.run_until_parked();
        legacy_count(&legacy, &script, 8);
        let store = open(&legacy);
        let backup = store.conflicts[&store.key(&script).unwrap().filename].clone();
        let package = package(&root, 7);
        if live {
            cx.update(|cx| {
                cx.set_global(store);
                installed(&package, root.clone(), cx).detach();
            });
            cx.run_until_parked();
            cx.read(|cx| assert_eq!(conflict(&script, cx), Some(backup.as_path())));
        } else {
            assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 7);
        }
        let renamed = root.with_file_name("renamed");
        fs::rename(root, &renamed).unwrap();
        let reopened = open(&legacy);
        let key = reopened.key(&renamed.join("hunt.ts")).unwrap();
        assert_eq!(reopened.conflicts[&key.filename], backup);
        assert_eq!(fs::read(backup).unwrap(), fs::read(legacy).unwrap());
    }
}

#[test]
fn returning_to_an_old_package_path_ignores_its_unchanged_fields() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let mut root = package(&dir.path().join("packages/a"), 7).root;
    let mut scripts = BTreeMap::new();
    for (name, count, mode, expected) in [
        ("a", 7, "x", "x"),
        ("b", 8, "y", "y"),
        ("a", 9, "x", "y"),
        ("a", 10, "x", "y"),
        ("a", 10, "z", "z"),
    ] {
        let next = root.with_file_name(name);
        if next != root {
            fs::rename(&root, &next).unwrap();
            root = next;
        }
        let script = root.join("hunt.ts");
        scripts.insert(script.clone(), json!({"count": count, "mode": mode}));
        data_file::write_json(&legacy, &scripts).unwrap();
        let store = open(&legacy);
        assert_eq!(
            store.inputs(&script).unwrap().current,
            values(json!({"count": count, "mode": expected}))
        );
        assert!(store.conflicts.is_empty());
    }
}

#[test]
fn retry_distinguishes_unpublished_fields_from_local_deletions() {
    for packaged in [false, true] {
        for published in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let legacy = dir.path().join("inputs.json");
            let script = if packaged {
                package(&dir.path().join("packages/foo"), 7)
                    .root
                    .join("hunt.ts")
            } else {
                canonical(dir.path()).join("hunt.ts")
            };
            legacy_count(&legacy, &script, 7);
            let store = open(&legacy);
            let key = store.key(&script).unwrap().filename.clone();
            let target = store.folder.join(&key);
            let original = fs::read(&target).unwrap();
            let write = |mode: &str| {
                data_file::write_json(
                    &legacy,
                    &BTreeMap::from([(&script, json!({"count":7,"mode":mode}))]),
                )
                .unwrap();
            };
            write("x");
            let block = (!published).then(|| data_file::block_replacement(&target));
            let failed = ScriptInputStore::open_with_progress(
                legacy.clone(),
                store.folder,
                |done, total| {
                    if published && done == total {
                        assert_eq!(File::read(&target).unwrap().inputs.current["mode"], "x");
                        fs::write(&legacy, "{}").unwrap();
                    }
                },
            );
            assert!(matches!(failed.open_error(), Some(RecoveryProblem::Io(_))));
            drop(block);
            if published {
                data_file::write(&target, &original).unwrap();
            }
            for mode in ["x", "y"] {
                write(mode);
                let retry = open(&legacy);
                let current = &retry.inputs(&script).unwrap().current;
                if published {
                    assert!(!current.contains_key("mode"));
                    assert_eq!(
                        fs::read(&retry.conflicts[&key]).unwrap(),
                        fs::read(&legacy).unwrap()
                    );
                } else {
                    assert_eq!(current["mode"], mode);
                    assert!(retry.conflicts.is_empty());
                }
            }
        }
    }
}

#[test]
fn pending_import_follows_a_package_renamed_before_retry() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = package(&dir.path().join("packages/z"), 7).root;
    let script = root.join("hunt.ts");
    let write = |path: &Path, count| {
        let fields = json!({"count":count, "edited":count});
        data_file::write_json(&legacy, &BTreeMap::from([(path, fields)])).unwrap();
    };
    write(&script, 7);
    let store = open(&legacy);
    let key = store.key(&script).unwrap().filename.clone();
    let target = store.folder.join(&key);
    write(&script, 8);
    let renamed = root.with_file_name("a");
    let new = renamed.join("hunt.ts");
    let failed =
        ScriptInputStore::open_with_progress(legacy.clone(), store.folder, |done, total| {
            if done == total {
                let mut published = File::read(&target).unwrap();
                assert_eq!(published.inputs.current["count"], 8);
                published.inputs.current.insert("edited".into(), json!(9));
                data_file::write_json(&target, &published).unwrap();
                fs::rename(&root, &renamed).unwrap();
                package(&root, 8);
                data_file::write_json(
                    &legacy,
                    &BTreeMap::from([
                        (&script, json!({"count":8, "edited":8})),
                        (&new, json!({"count":7, "edited":7})),
                    ]),
                )
                .unwrap();
            }
        });
    assert!(matches!(failed.open_error(), Some(RecoveryProblem::Io(_))));
    for _ in 0..2 {
        let retry = open(&legacy);
        assert!(retry.inputs(&script).unwrap().current.is_empty());
        assert_eq!(
            retry.inputs(&new).unwrap().current,
            values(json!({"count":7,"edited":9}))
        );
        assert_eq!(
            fs::read(&retry.conflicts[&key]).unwrap(),
            fs::read(&legacy).unwrap()
        );
    }
}

#[test]
fn a_moved_package_and_its_replacement_merge_independently_in_either_order() {
    for (from, to, separate) in [("a", "z", false), ("z", "a", false), ("a", "z", true)] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = package(&dir.path().join("packages").join(from), 7).root;
        let original = root.join("hunt.ts");
        let mut scripts = BTreeMap::from([(original.clone(), json!({"count":7,"mode":"x"}))]);
        data_file::write_json(&legacy, &scripts).unwrap();
        assert_eq!(open(&legacy).inputs(&original).unwrap().current["count"], 7);
        let moved = root.with_file_name(to);
        fs::rename(&root, &moved).unwrap();
        package(&root, 8);
        let renamed = moved.join("hunt.ts");
        if separate {
            scripts.insert(original.clone(), json!({"count":17,"mode":"x"}));
            data_file::write_json(&legacy, &scripts).unwrap();
            assert_eq!(
                open(&legacy).inputs(&original).unwrap().current,
                values(json!({"count":17}))
            );
        }
        for count in [8, 9] {
            scripts.insert(original.clone(), json!({"count":count + 10,"mode":"x"}));
            scripts.insert(renamed.clone(), json!({"count":count}));
            data_file::write_json(&legacy, &scripts).unwrap();
            let store = open(&legacy);
            assert_eq!(
                store.inputs(&original).unwrap().current,
                values(json!({"count":count + 10}))
            );
            assert_eq!(
                store.inputs(&renamed).unwrap().current,
                values(json!({"count":count,"mode":"x"}))
            );
            assert!(store.conflicts.is_empty());
        }
    }
}

#[test]
fn rejected_loose_input_cannot_authorize_a_future_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    let store = open(&legacy);
    let key = store.key(&script).unwrap();
    let target = store.folder.join(&key.filename);
    let local = |count| {
        data_file::write_json(
            &target,
            &json!({"version":1,"script":key.script,"current":{"count":count}}),
        )
        .unwrap()
    };
    local(20);
    legacy_count(&legacy, &script, 10);
    assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 20);
    local(10);
    legacy_count(&legacy, &script, 11);
    let retry = open(&legacy);
    assert_eq!(retry.inputs(&script).unwrap().current["count"], 10);
    assert_eq!(
        fs::read(&retry.conflicts[&key.filename]).unwrap(),
        fs::read(legacy).unwrap()
    );
}

#[gpui::test]
fn package_retry_persists_a_failed_loose_preset(cx: &mut gpui::TestAppContext) {
    for existing in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = canonical(dir.path()).join("packages/dailies");
        let script = root.join("hunt.ts");
        if existing {
            legacy_count(&legacy, &script, 7);
        }
        cx.update(|cx| init(legacy.clone(), cx));
        let folder = legacy.with_extension("d");
        let writable = fs::metadata(&folder).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&folder, locked).unwrap();
        cx.update(|cx| {
            edit(&script, cx, |i| {
                i.create("Daily", values(json!({"count":9})))
            })
        });
        cx.run_until_parked();
        assert!(cx.read(|cx| unsaved(&script, cx)));
        let package = package(&root, 7);
        cx.update(|cx| installed(&package, root, cx).detach());
        cx.run_until_parked();
        fs::set_permissions(&folder, writable).unwrap();
        cx.update(|cx| {
            assert!(unreadable(&script, cx));
            Recovery::shown(&script, cx).run(&script, cx);
        });
        cx.run_until_parked();
        let saved = cx.read(|cx| inputs(&script, cx).unwrap().clone());
        assert_eq!(saved.selected().unwrap().name, "Daily");
        assert_eq!(saved.current["count"], 9);
        assert_eq!(open(&legacy).inputs(&script), Some(&saved));
    }
}

#[test]
fn retry_keeps_a_restored_pre_import_value() {
    for packaged in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let script = if packaged {
            package(&dir.path().join("packages/foo"), 7)
                .root
                .join("hunt.ts")
        } else {
            dir.path().join("hunt.ts")
        };
        legacy_count(&legacy, &script, 7);
        let store = open(&legacy);
        let key = store.key(&script).unwrap();
        let target = store.folder.join(&key.filename);
        let original = fs::read(&target).unwrap();
        legacy_count(&legacy, &script, 8);
        let mut blocked = None;
        let failed =
            ScriptInputStore::open_with_progress(legacy.clone(), store.folder, |done, total| {
                if done == total {
                    assert_eq!(File::read(&target).unwrap().inputs.current["count"], 8);
                    blocked = Some(data_file::block_replacement(
                        legacy.with_extension("migration.json"),
                    ));
                }
            });
        assert!(failed.open_error().is_some());
        drop(blocked);
        data_file::write(&target, &original).unwrap();
        for _ in 0..2 {
            let retry = open(&legacy);
            assert_eq!(retry.inputs(&script).unwrap().current["count"], 7);
            assert!(retry.conflicts.contains_key(&key.filename));
        }
    }
}

#[test]
fn retry_imports_an_unpublished_field_when_a_loose_script_becomes_packaged() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    legacy_count(&legacy, &script, 7);
    let loose = open(&legacy);
    let target = loose.folder.join(&loose.key(&script).unwrap().filename);
    let block = data_file::block_replacement(&target);
    data_file::write_json(
        &legacy,
        &BTreeMap::from([(&script, json!({"count":7,"mode":"x"}))]),
    )
    .unwrap();
    assert!(open(&legacy).open_error().is_some());
    drop(block);
    package(&root, 7);
    for _ in 0..2 {
        let retry = open(&legacy);
        assert_eq!(retry.inputs(&script).unwrap().current["mode"], "x");
        assert!(retry.conflicts.is_empty());
    }
}

#[gpui::test]
fn package_retry_reloads_changed_loose_inputs_and_preserves_local_edits(
    cx: &mut gpui::TestAppContext,
) {
    for (dirty, existing) in [(false, false), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("inputs.json");
        let root = canonical(dir.path()).join("packages/dailies");
        let script = root.join("hunt.ts");
        legacy_count(&legacy, &script, 7);
        cx.update(|cx| init(legacy.clone(), cx));
        legacy_count(&legacy, &script, 9);
        assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 9);
        if dirty {
            cx.update(|cx| edit(&script, cx, |i| i.create("Local", i.current.clone())));
            cx.run_until_parked();
            assert!(cx.read(|cx| unsaved(&script, cx)));
        }
        let package = package(&root, 7);
        if existing {
            let id = Packages::read(dir.path()).identify(&script);
            let path = legacy.with_extension("d").join(id.filename().unwrap());
            data_file::write_json(
                &path,
                &json!({"script":id,"version":1,"current":{"count":12}}),
            )
            .unwrap();
        }
        cx.update(|cx| installed(&package, root, cx).detach());
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(unreadable(&script, cx));
            Recovery::shown(&script, cx).run(&script, cx);
        });
        cx.run_until_parked();
        let reopened = open(&legacy);
        let saved = reopened.inputs(&script).unwrap();
        assert_eq!(saved.current["count"], if existing { 12 } else { 9 });
        cx.read(|cx| assert_eq!(inputs(&script, cx), Some(saved)));
        if dirty {
            let key = reopened.key(&script).unwrap();
            let backup: File = data_file::read_json(&reopened.conflicts[&key.filename])
                .unwrap()
                .unwrap();
            assert_eq!(backup.inputs.selected().unwrap().name, "Local");
            assert_eq!(backup.inputs.current["count"], 7);
        } else {
            assert!(reopened.conflicts.is_empty());
        }
    }
}

#[test]
fn retry_does_not_apply_an_unpublished_edit_to_a_new_link_target() {
    for packaged in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical(dir.path());
        let legacy = root.join("inputs.json");
        let entry = root.join("a.ts");
        let target = if packaged {
            package(&root.join("packages/foo"), 7).root.join("hunt.ts")
        } else {
            root.join("b.ts")
        };
        fs::write(&entry, "").unwrap();
        fs::write(&target, "").unwrap();
        legacy_count(&legacy, &entry, 7);
        let initial = open(&legacy);
        let file = initial.folder.join(&initial.key(&entry).unwrap().filename);
        let blocked = data_file::block_replacement(&file);
        legacy_count(&legacy, &entry, 8);
        assert!(open(&legacy).open_error().is_some());
        drop(blocked);
        fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink(&target, &entry).unwrap();
        let retry = open(&legacy);
        assert!(retry.inputs(&target).unwrap().current.is_empty());
        assert_eq!(File::read(&file).unwrap().inputs.current["count"], 7);
    }
}

#[test]
fn removing_a_loose_alias_releases_its_target_for_legacy_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = canonical(dir.path());
    let legacy = root.join("inputs.json");
    let alias = root.join("a.ts");
    let target = root.join("b.ts");
    fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    legacy_count(&legacy, &alias, 7);
    assert_eq!(open(&legacy).inputs(&target).unwrap().current["count"], 7);
    fs::remove_file(&alias).unwrap();
    data_file::write_json(
        &legacy,
        &BTreeMap::from([(&alias, json!({"count":7})), (&target, json!({"count":8}))]),
    )
    .unwrap();
    let store = open(&legacy);
    assert_eq!(store.inputs(&target).unwrap().current["count"], 8);
    assert!(store.conflicts.is_empty());
}

#[test]
fn identical_pending_edits_survive_removing_the_first_package_alias() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages");
    let a = root.join("a/hunt.ts");
    let b = root.join("b/hunt.ts");
    let write = |count| {
        data_file::write_json(
            &legacy,
            &BTreeMap::from([(&a, json!({"count":count})), (&b, json!({"count":count}))]),
        )
        .unwrap()
    };
    write(7);
    open(&legacy);
    package(a.parent().unwrap(), 7);
    package(b.parent().unwrap(), 7);
    let adopted = open(&legacy);
    let key = adopted.key(&a).unwrap();
    let blocked = data_file::block_replacement(adopted.folder.join(&key.filename));
    write(8);
    assert!(open(&legacy).open_error().is_some());
    drop(blocked);
    fs::remove_dir_all(a.parent().unwrap()).unwrap();
    let retry = open(&legacy);
    assert_eq!(retry.inputs(&b).unwrap().current["count"], 8);
    assert!(retry.conflicts.is_empty());
}

#[gpui::test]
fn resetting_a_damaged_package_finishes_the_interrupted_move(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    legacy_count(&legacy, &script, 7);
    cx.update(|cx| init(legacy.clone(), cx));
    let installed_package = package(&root, 7);
    let key = Packages::read(dir.path())
        .identify(&script)
        .filename()
        .unwrap();
    let file = legacy.with_extension("d").join(key);
    fs::write(&file, "{").unwrap();
    cx.update(|cx| installed(&installed_package, root, cx).detach());
    cx.run_until_parked();
    for _ in 0..2 {
        cx.update(|cx| {
            assert!(unreadable(&script, cx));
            Recovery::shown(&script, cx).run(&script, cx);
        });
        cx.run_until_parked();
    }
    assert_eq!(File::read(&file).unwrap().inputs.current["count"], 7);
    cx.update(|cx| save(&script, values(json!({"count":8})), cx));
    cx.run_until_parked();
    assert!(!cx.read(|cx| unsaved(&script, cx)));
    assert_eq!(open(&legacy).inputs(&script).unwrap().current["count"], 8);
}

#[gpui::test]
fn the_presets_generation_moves_only_when_listed_presets_can_change(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    let boss = root.join("boss.ts");
    let loose = dir.path().join("farm.ts");
    let package = package(&root, 7);
    let moved = |cx: &mut gpui::TestAppContext, change: &dyn Fn(&mut App)| {
        let before = cx.read(ScriptInputStore::presets_generation);
        cx.update(|cx| change(cx));
        cx.run_until_parked();
        cx.read(ScriptInputStore::presets_generation) > before
    };
    let install = |cx: &mut App| installed(&package, root.clone(), cx).detach();
    let uninstall = |cx: &mut App| uninstalled(&root, cx);

    cx.update(|cx| init(legacy.clone(), cx));
    assert!(!moved(cx, &uninstall));
    assert!(!moved(cx, &|cx| save(
        &script,
        values(json!({"count":1})),
        cx
    )));
    assert!(!moved(cx, &install));
    assert!(!moved(cx, &uninstall));

    assert!(moved(cx, &|cx| edit(&boss, cx, |i| i
        .create("Daily", Default::default()))));
    assert!(moved(cx, &install));
    assert!(moved(cx, &uninstall));

    assert!(moved(cx, &|cx| edit(&loose, cx, |i| i
        .create("Gold", Default::default()))));
    let path = cx.read(|cx| {
        let store = cx.global::<ScriptInputStore>();
        store.folder.join(&store.key(&loose).unwrap().filename)
    });
    let mut other = File::read(&path).unwrap();
    other.inputs.current = values(json!({"count":2}));
    data_file::write_json(&path, &other).unwrap();
    cx.update(|cx| save(&loose, values(json!({"count":3})), cx));
    cx.run_until_parked();
    assert!(!moved(cx, &|cx| reload(&loose, cx)));
    fs::remove_file(&path).unwrap();
    cx.update(|cx| save(&loose, values(json!({"count":4})), cx));
    cx.run_until_parked();
    assert!(moved(cx, &|cx| reload(&loose, cx)));
}

#[gpui::test]
fn recovered_presets_move_the_presets_generation(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    cx.update(|cx| {
        init(legacy.clone(), cx);
        edit(&script, cx, |i| i.create("Daily", Default::default()));
    });
    cx.run_until_parked();
    let path = cx.read(|cx| {
        let store = cx.global::<ScriptInputStore>();
        store.folder.join(&store.key(&script).unwrap().filename)
    });
    let saved = fs::read(&path).unwrap();
    fs::write(&path, "{").unwrap();
    cx.update(|cx| init(legacy.clone(), cx));
    let before = cx.read(ScriptInputStore::presets_generation);
    fs::write(&path, &saved).unwrap();
    cx.update(|cx| Recovery::shown(&script, cx).run(&script, cx));
    cx.run_until_parked();
    let recovered = cx.read(ScriptInputStore::presets_generation);
    assert!(recovered > before);

    fs::write(&legacy, "{").unwrap();
    let mut unreadable = open(&legacy);
    assert!(unreadable.open_error().is_some());
    unreadable.presets_generation = recovered;
    fs::remove_file(&legacy).unwrap();
    cx.update(|cx| {
        cx.set_global(unreadable);
        Recovery::shown(&script, cx).run(&script, cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(inputs(&script, cx).unwrap().presets.len(), 1);
        assert!(ScriptInputStore::presets_generation(cx) > recovered);
    });
}

fn lookup(script: &Path, cx: &gpui::TestAppContext) -> (u64, Vec<String>) {
    let (revision, presets) = cx.read(preset_lookup)(script);
    (
        revision,
        presets.into_iter().map(|(_, name)| name).collect(),
    )
}

#[gpui::test]
fn changing_a_presets_values_moves_only_its_own_scripts_presets_revision(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let hunt = dir.path().join("hunt.ts");
    let farm = dir.path().join("farm.ts");
    cx.update(|cx| {
        init(dir.path().join("inputs.json"), cx);
        for script in [&hunt, &farm] {
            edit(script, cx, |i| i.create("Daily", Default::default()));
        }
    });
    let before = (lookup(&hunt, cx), lookup(&farm, cx));
    cx.update(|cx| {
        edit(&hunt, cx, |i| {
            i.presets[0].values = values(json!({"count":9}));
        });
    });
    let after = lookup(&hunt, cx);
    assert!(after.0 > before.0.0);
    assert_eq!(after.1, before.0.1);
    assert_eq!(lookup(&farm, cx), before.1);
    cx.update(|cx| save(&hunt, values(json!({"count":3})), cx));
    assert_eq!(lookup(&hunt, cx), after);
}

#[gpui::test]
fn reinstalling_a_package_moves_the_revision_of_its_saved_presets(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = canonical(dir.path()).join("packages/dailies");
    let (hunt, boss) = (root.join("hunt.ts"), root.join("boss.ts"));
    let loose = dir.path().join("farm.ts");
    let package = package(&root, 7);
    let install = |cx: &mut gpui::TestAppContext| {
        cx.update(|cx| installed(&package, root.clone(), cx).detach());
        cx.run_until_parked();
    };
    cx.update(|cx| {
        init(dir.path().join("inputs.json"), cx);
        edit(&loose, cx, |i| i.create("Gold", Default::default()));
    });
    install(cx);
    cx.update(|cx| edit(&hunt, cx, |i| i.create("Daily", Default::default())));
    let farm = lookup(&loose, cx);

    for adopts in [false, true] {
        cx.update(|cx| uninstalled(&root, cx));
        let removed = cx.read(ScriptInputStore::presets_generation);
        assert_eq!(lookup(&hunt, cx), (0, vec![]));
        if adopts {
            cx.update(|cx| save(&boss, values(json!({"count":1})), cx));
        }
        install(cx);
        let (revision, names) = lookup(&hunt, cx);
        assert_eq!(names, ["Daily"]);
        assert_eq!(revision, removed + 1);
        assert_eq!(cx.read(ScriptInputStore::presets_generation), revision);
        assert_eq!(lookup(&loose, cx), farm);
    }
}

#[gpui::test]
fn adopted_presets_move_the_presets_generation_once_the_adoption_finishes(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    cx.update(|cx| {
        init(dir.path().join("inputs.json"), cx);
        edit(&script, cx, |i| i.create("Daily", Default::default()));
    });
    cx.run_until_parked();
    let package = package(&root, 7);
    let before = cx.read(ScriptInputStore::presets_generation);
    cx.update(|cx| installed(&package, root, cx).detach());
    assert_eq!(cx.read(ScriptInputStore::presets_generation), before);
    assert_eq!(lookup(&script, cx), (before, vec!["Daily".into()]));
    cx.run_until_parked();
    assert_eq!(cx.read(ScriptInputStore::presets_generation), before + 1);
    assert_eq!(lookup(&script, cx), (before + 1, vec!["Daily".into()]));
}

#[gpui::test]
fn recovering_a_store_without_presets_keeps_the_presets_generation(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("inputs.json");
    let script = dir.path().join("hunt.ts");
    for preset in [false, true] {
        cx.update(|cx| {
            init(legacy.clone(), cx);
            save(&script, values(json!({"count":7})), cx);
            if preset {
                edit(&script, cx, |i| i.create("Daily", Default::default()));
            }
        });
        cx.run_until_parked();
        fs::write(&legacy, "{").unwrap();
        cx.update(|cx| {
            init(legacy.clone(), cx);
            cx.global_mut::<ScriptInputStore>().presets_generation = 5;
        });
        fs::remove_file(&legacy).unwrap();
        cx.update(|cx| Recovery::shown(&script, cx).run(&script, cx));
        cx.run_until_parked();
        assert!(!cx.read(|cx| unreadable(&script, cx)));
        let generation = cx.read(ScriptInputStore::presets_generation);
        if preset {
            assert_eq!(generation, 6);
            assert_eq!(lookup(&script, cx), (6, vec!["Daily".into()]));
        } else {
            assert_eq!(generation, 5);
        }
    }
}
