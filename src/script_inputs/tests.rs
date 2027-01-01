use serde_json::json;

use super::*;

fn open(path: &Path) -> ScriptInputStore {
    ScriptInputStore::open(path.to_owned())
}

fn values(value: serde_json::Value) -> Values {
    value.as_object().unwrap().clone()
}

#[gpui::test]
fn edits_preserve_unopened_scripts_and_selection(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let folder = dir.join("inputs");
    let farm = dir.join("farm.ts");
    let missing = dir.join("missing.ts");
    fs::write(&farm, "").unwrap();
    write_inputs(&folder, &farm, json!({"quantity":500}));
    write_inputs(&folder, &missing, json!({"keys":["a","b"]}));
    let id = cx.update(|cx| {
        init(folder.clone(), cx);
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
    let reopened = open(&folder);
    let farm_inputs = reopened.inputs(&dir.join("./farm.ts")).unwrap();
    assert_eq!(farm_inputs.current["quantity"], 750);
    assert_eq!(farm_inputs.selected().unwrap().id, id);
    assert_eq!(farm_inputs.selected().unwrap().values["quantity"], 500);
    assert_eq!(
        reopened.inputs(&missing).unwrap().current["keys"],
        json!(["a", "b"])
    );
    let file = reopened.folder.join(&reopened.key(&farm).unwrap().filename);
    fs::write(&file, "{").unwrap();
    let broken = open(&folder);
    assert_eq!(broken.saved(&farm), Supplied::StoreUnreadable);
    assert_eq!(broken.saved(&missing), reopened.saved(&missing));
    cx.update(|cx| {
        cx.set_global(broken);
        Recovery::shown(&farm, cx).run(&farm, cx);
    });
    cx.run_until_parked();
    assert!(data_file::backed_up(&folder, "{"));
    assert!(open(&folder).inputs(&farm).unwrap().current.is_empty());
}

#[gpui::test]
fn a_retargeted_link_loads_and_edits_only_its_new_target(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let folder = dir.join("inputs");
    let (a, b, link) = (dir.join("a.ts"), dir.join("b.ts"), dir.join("active.ts"));
    fs::write(&a, "").unwrap();
    fs::write(&b, "").unwrap();
    symlink(&a, &link).unwrap();
    cx.update(|cx| {
        init(folder.clone(), cx);
        edit(&a, cx, |i| i.create("Daily", values(json!({"count": 1}))));
        assert_eq!(for_launch(&link, cx).unwrap().current["count"], 1);
        fs::remove_file(&link).unwrap();
        symlink(&b, &link).unwrap();
        assert!(for_launch(&link, cx).unwrap().presets.is_empty());
        save(&link, values(json!({"count": 2})), cx);
        assert_eq!(for_launch(&link, cx).unwrap().current["count"], 2);
    });
    cx.run_until_parked();
    let reopened = open(&folder);
    assert_eq!(reopened.inputs(&a).unwrap().current["count"], 1);
    assert_eq!(reopened.inputs(&a).unwrap().presets.len(), 1);
    assert_eq!(reopened.inputs(&b).unwrap().current["count"], 2);
}

#[gpui::test]
fn a_failed_write_is_local_and_a_retry_persists_the_last_edit(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let folder = dir.join("inputs");
    let farm = dir.join("farm.ts");
    cx.update(|cx| init(folder.clone(), cx));
    let blocked = data_file::block_replacement(&folder);
    let change = |cx: &mut App| save(&farm, values(json!({"quantity":750})), cx);
    cx.update(change);
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(unsaved(&farm, cx));
        assert!(!unsaved(&dir.join("other.ts"), cx));
        assert_eq!(inputs(&farm, cx).unwrap().current["quantity"], 750);
    });
    drop(blocked);
    cx.update(change);
    cx.run_until_parked();
    assert!(!cx.update(|cx| unsaved(&farm, cx)));
    assert_eq!(
        open(&folder).inputs(&farm).unwrap().current["quantity"],
        750
    );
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
    let folder = root.join("inputs");
    let entry = root.join("skua/Scripts/Example.cs");
    cx.update(|cx| {
        init(folder.clone(), cx);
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
        init(folder, cx);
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
        init(fixture.root.join("inputs"), cx);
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

fn recover(script: &Path, cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        assert!(unreadable(script, cx));
        Recovery::shown(script, cx).run(script, cx);
    });
    cx.run_until_parked();
}

fn dailies() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let root = canonical(dir.path()).join("packages/dailies");
    let script = root.join("hunt.ts");
    (dir, folder, root, script)
}

#[test]
fn adopted_inputs_do_not_block_loose_inputs_after_uninstall() {
    let (_dir, folder, root, script) = dailies();
    write_inputs(&folder, &script, json!({"count":7}));
    assert_eq!(open(&folder).inputs(&script).unwrap().current["count"], 7);
    package(&root, 7);
    assert_eq!(open(&folder).inputs(&script).unwrap().current["count"], 7);
    fs::remove_file(root.join(packages::RECEIPT)).unwrap();
    write_inputs(&folder, &script, json!({"count":8}));
    let store = open(&folder);
    assert_eq!(store.inputs(&script).unwrap().current["count"], 8);
    assert!(store.conflicts.is_empty());
}

#[gpui::test]
fn live_install_recognizes_another_instances_completed_adoption(cx: &mut gpui::TestAppContext) {
    for count in [7, 9] {
        let (_dir, folder, root, script) = dailies();
        write_inputs(&folder, &script, json!({"count":7}));
        cx.update(|cx| init(folder.clone(), cx));
        let package = package(&root, 7);
        let other = open(&folder);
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
        let (_dir, folder, root, script) = dailies();
        write_inputs(&folder, &script, json!({"count":7}));
        cx.update(|cx| init(folder.clone(), cx));
        let package = package(&root, 7);
        let other = open(&folder);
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
        assert!(open(&folder).conflicts[&key.filename].contains(&path));
    }
}

#[test]
fn interrupted_package_adoption_finishes_or_exposes_the_other_copy() {
    for count in [7, 9] {
        let (_dir, folder, root, script) = dailies();
        write_inputs(&folder, &script, json!({"count":7}));
        let loose = open(&folder);
        let source = loose.folder.join(&loose.key(&script).unwrap().filename);
        package(&root, 7);
        write_inputs(&folder, &script, json!({"count":count}));
        let installed = open(&folder);
        let key = installed.key(&script).unwrap();
        assert_eq!(installed.inputs(&script).unwrap().current["count"], count);
        if count == 7 {
            assert!(!source.exists());
            assert!(installed.conflicts.is_empty());
        } else {
            let backup: serde_json::Value =
                data_file::read_json(installed.conflicts[&key.filename].first().unwrap())
                    .unwrap()
                    .unwrap();
            assert_eq!(backup["current"]["count"], 7);
        }
        let reopened = open(&folder);
        assert_eq!(reopened.inputs(&script).unwrap().current["count"], count);
        assert_eq!(reopened.conflicts, installed.conflicts);
    }
}

#[gpui::test]
fn dismissing_one_package_conflict_keeps_its_backup_and_the_other_warning(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, folder, root, script) = dailies();
    write_inputs(&folder, &script, json!({"count":7}));
    package(&root, 7);
    write_inputs(&folder, &script, json!({"count":9}));
    let first = open(&folder);
    fs::remove_file(root.join(packages::RECEIPT)).unwrap();
    write_inputs(&folder, &script, json!({"count":8}));
    package(&root, 7);
    cx.update(|cx| init(folder.clone(), cx));
    let mut counts = Vec::new();
    for _ in 0..2 {
        let shown = cx.read(|cx| conflict(&script, cx).unwrap().to_owned());
        let original = fs::read(&shown).unwrap();
        let backup: File = serde_json::from_slice(&original).unwrap();
        counts.push(backup.inputs.current["count"].as_u64().unwrap());
        cx.update(|cx| dismiss_conflict(&script, &shown, cx));
        cx.run_until_parked();
        assert!(!shown.exists());
        let stem = shown.file_stem().unwrap().to_str().unwrap();
        assert!(fs::read_dir(&folder).unwrap().flatten().any(|entry| {
            entry.file_name().to_string_lossy().starts_with(stem)
                && fs::read(entry.path()).unwrap() == original
        }));
    }
    counts.sort_unstable();
    assert_eq!(counts, [7, 8]);
    assert!(cx.read(|cx| conflict(&script, cx).is_none()));
    let reopened = open(&folder);
    assert!(reopened.conflicts.is_empty());
    assert_eq!(reopened.inputs(&script), first.inputs(&script));
}

#[gpui::test]
fn a_damaged_install_record_blocks_only_its_package_and_retry_restores_presets(
    cx: &mut gpui::TestAppContext,
) {
    let (dir, folder, root, script) = dailies();
    package(&root, 7);
    let other = dir.path().join("farm.ts");
    let record = root.join(packages::RECEIPT);
    let intact = fs::read(&record).unwrap();
    cx.update(|cx| {
        init(folder.clone(), cx);
        edit(&script, cx, |i| {
            i.create("Daily", values(json!({"count": 7})))
        });
        edit(&other, cx, |i| i.create("Farm", Default::default()));
    });
    cx.run_until_parked();

    fs::write(&record, "{").unwrap();
    cx.update(|cx| {
        init(folder.clone(), cx);
        assert_eq!(saved(&script, cx), Supplied::StoreUnreadable);
        assert!(super::values(&script, cx).is_err());
        edit(&script, cx, |_| panic!("would write loose inputs"));
        assert_eq!(inputs(&other, cx).unwrap().selected().unwrap().name, "Farm");
    });
    assert_eq!(lookup(&script, cx), (0, vec![]));
    assert_eq!(lookup(&other, cx).1, ["Farm"]);
    recover(&script, cx);
    assert_eq!(fs::read(&record).unwrap(), b"{");
    fs::write(&record, intact).unwrap();
    recover(&script, cx);
    assert_eq!(
        cx.read(|cx| super::values(&script, cx)).unwrap()["count"],
        7
    );
    assert_eq!(lookup(&script, cx).1, ["Daily"]);
}

#[gpui::test]
async fn an_unreadable_skua_receipt_hides_loose_inputs_even_through_an_alias(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let root = dir.path().join("skua/Scripts");
    fs::create_dir_all(&root).unwrap();
    let script = root.join("Gold.cs");
    fs::write(&script, "").unwrap();
    let alias = dir.path().join("Gold.cs");
    std::os::unix::fs::symlink(&script, &alias).unwrap();
    cx.update(|cx| {
        init(folder.clone(), cx);
        edit(&script, cx, |i| {
            i.create("Loose", values(json!({"count": 4})))
        });
    });
    cx.run_until_parked();
    fs::create_dir(root.join(packages::RECEIPT)).unwrap();
    cx.update(|cx| init(folder, cx));
    for entry in [&script, &alias] {
        assert_eq!(lookup(entry, cx), (0, vec![]));
        assert_eq!(cx.read(|cx| saved(entry, cx)), Supplied::StoreUnreadable);
    }
    fs::remove_file(&alias).unwrap();
    fs::write(&alias, "").unwrap();
    let changed = cx.read(changed_paths).await;
    assert_eq!(changed, std::slice::from_ref(&alias));
    cx.update(|cx| {
        refresh_paths(changed, cx);
        assert!(inputs(&alias, cx).unwrap().presets.is_empty());
        assert!(unreadable(&script, cx));
    });
}

#[gpui::test]
fn package_inputs_follow_the_repository_but_never_a_copy(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let folder = dir.join("inputs");
    let root = dir.join("packages/old-owner-dailies");
    let script = root.join("scripts/farm.ts");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "").unwrap();
    write_inputs(&folder, &script, json!({"quantity":500}));
    cx.update(|cx| {
        init(folder.clone(), cx);
        let package = package(&root, 7);
        installed(&package, canonical(&root), cx).detach();
        assert_eq!(inputs(&script, cx).unwrap().current["quantity"], 500);
        edit(&script, cx, |i| i.create("Daily", i.current.clone()));
    });
    cx.run_until_parked();
    let renamed = dir.join("packages/new-owner-dailies");
    fs::rename(root, &renamed).unwrap();
    let reopened = open(&folder);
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
}

#[gpui::test]
fn a_failed_backup_leaves_the_unreadable_file_alone(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("inputs");
    let hunt = tmp.path().join("hunt.ts");
    let path = write_inputs(&folder, &hunt, json!({}));
    fs::write(&path, "[]").unwrap();
    let store = open(&folder);
    let blocked = data_file::block_replacement(&folder);
    cx.update(|cx| {
        cx.set_global(store);
        Recovery::shown(&hunt, cx).run(&hunt, cx);
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| matches!(Recovery::shown(&hunt, cx).problem(), RecoveryProblem::Io(_))));
    assert_eq!(cx.read(|cx| saved(&hunt, cx)), Supplied::StoreUnreadable);
    assert_eq!(fs::read_to_string(&path).unwrap(), "[]");

    drop(blocked);
}

#[gpui::test]
fn retry_reads_repaired_inputs_without_resetting_other_edits(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let a = dir.path().join("hunt.ts");
    let b = dir.path().join("daily.ts");
    let store = open(&folder);
    let key = store.key(&a).unwrap();
    let file = store.folder.join(&key.filename);
    fs::create_dir(&file).unwrap();
    cx.update(|cx| {
        init(folder.clone(), cx);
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
    let folder = dir.path().join("inputs");
    let script = dir.path().join("hunt.ts");
    let store = open(&folder);
    let key = store.key(&script).unwrap();
    let path = store.folder.join(&key.filename);
    for replacement in [
        json!({"version": 1, "script": key.script, "current":{"count":12}}),
        json!({"version": 2, "new": []}),
    ] {
        fs::write(&path, "{").unwrap();
        cx.update(|cx| {
            init(folder.clone(), cx);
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
fn the_next_edit_preserves_a_precise_decimal(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let script = dir.path().join("hunt.ts");
    cx.update(|cx| {
        init(folder.clone(), cx);
        save(&script, values(json!({"rate": 0.9999999999999999})), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        edit(&script, cx, |i| {
            i.current.insert("day".into(), json!("Friday"));
        })
    });
    cx.run_until_parked();
    assert_eq!(
        open(&folder).inputs(&script).unwrap().current,
        values(json!({"rate": 0.9999999999999999, "day": "Friday"}))
    );
}

#[gpui::test]
fn a_stale_writer_keeps_local_edits_until_reload_then_saves_again(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let script = dir.path().join("hunt.ts");
    let stale = open(&folder);
    cx.update(|cx| {
        init(folder.clone(), cx);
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
    let winner = open(&folder).inputs(&script).unwrap().clone();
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
    let reopened = open(&folder);
    let saved = reopened.inputs(&script).unwrap();
    assert_eq!(saved.current["count"], 15);
    assert_eq!(saved.selected(), winner.selected());
}

#[gpui::test]
fn reload_keeps_local_inputs_on_read_errors_and_accepts_deletion(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let script = dir.path().join("hunt.ts");
    cx.update(|cx| {
        init(folder.clone(), cx);
        edit(&script, cx, |i| {
            i.create("Daily", values(json!({"count":1})))
        });
    });
    cx.run_until_parked();
    let store = open(&folder);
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
fn repeated_recovery_keeps_the_source_of_an_interrupted_package_move(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, folder, root, script) = dailies();
    write_inputs(&folder, &script, json!({"count":7}));
    cx.update(|cx| init(folder.clone(), cx));
    let blocked = data_file::block_replacement(&folder);
    let package = package(&root, 7);
    cx.update(|cx| installed(&package, root, cx).detach());
    cx.run_until_parked();

    recover(&script, cx);
    drop(blocked);
    recover(&script, cx);
    cx.read(|cx| assert_eq!(inputs(&script, cx).unwrap().current["count"], 7));
    assert_eq!(open(&folder).inputs(&script).unwrap().current["count"], 7);
}

#[gpui::test]
fn retry_after_a_package_write_race_preserves_both_copies(cx: &mut gpui::TestAppContext) {
    let (_dir, folder, root, script) = dailies();
    write_inputs(&folder, &script, json!({"count":7}));
    cx.update(|cx| {
        init(folder.clone(), cx);
        let package = package(&root, 7);
        write_inputs(&folder, &script, json!({"count":12}));
        installed(&package, root.clone(), cx).detach();
    });
    cx.run_until_parked();
    recover(&script, cx);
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
    let folder = dir.path().join("inputs");
    let library = canonical(dir.path()).join("library");
    let packages = canonical(dir.path()).join("packages");
    fs::create_dir(&library).unwrap();
    std::os::unix::fs::symlink(&library, &packages).unwrap();
    let root = packages.join("dailies");
    let entry = root.join("hunt.ts");
    let other = library.join("dailies/hunt.ts");
    cx.update(|cx| {
        init(folder.clone(), cx);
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
    let (_dir, folder, root, script) = dailies();
    fs::write(&folder, "{").unwrap();
    cx.update(|cx| {
        init(folder.clone(), cx);
        fs::remove_file(&folder).unwrap();
        write_inputs(&folder, &script, json!({"count":7}));
        ScriptInputStore::retry(cx);
        let package = package(&root, 7);
        installed(&package, root.clone(), cx).detach();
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
    let (_dir, folder, root, script) = dailies();
    write_inputs(&folder, &script, json!({"count":7}));
    cx.update(|cx| {
        init(folder.clone(), cx);
        edit(&script, cx, |i| i.create("Daily", i.current.clone()));
        let package = package(&root, 7);
        installed(&package, root.clone(), cx).detach();
        assert_eq!(inputs(&script, cx).unwrap().current["count"], 7);
        save(&script, values(json!({"count":8})), cx);
    });
    cx.run_until_parked();
    assert!(!cx.read(|cx| unsaved(&script, cx)));
    let store = open(&folder);
    let saved = store.inputs(&script).unwrap();
    assert_eq!(saved.selected().unwrap().values["count"], 7);
    assert_eq!(saved.current["count"], 8);
    assert!(store.conflicts.is_empty());
}

#[gpui::test]
fn package_retry_persists_a_failed_loose_preset(cx: &mut gpui::TestAppContext) {
    for existing in [true, false] {
        let (_dir, folder, root, script) = dailies();
        if existing {
            write_inputs(&folder, &script, json!({"count":7}));
        }
        cx.update(|cx| init(folder.clone(), cx));
        let blocked = data_file::block_replacement(&folder);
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
        drop(blocked);
        recover(&script, cx);
        let saved = cx.read(|cx| inputs(&script, cx).unwrap().clone());
        assert_eq!(saved.selected().unwrap().name, "Daily");
        assert_eq!(saved.current["count"], 9);
        assert_eq!(open(&folder).inputs(&script), Some(&saved));
    }
}

#[gpui::test]
fn package_retry_reloads_changed_loose_inputs_and_preserves_local_edits(
    cx: &mut gpui::TestAppContext,
) {
    for (dirty, existing) in [(false, false), (true, false), (true, true)] {
        let (_dir, folder, root, script) = dailies();
        write_inputs(&folder, &script, json!({"count":7}));
        cx.update(|cx| init(folder.clone(), cx));
        write_inputs(&folder, &script, json!({"count":9}));
        assert_eq!(open(&folder).inputs(&script).unwrap().current["count"], 9);
        if dirty {
            cx.update(|cx| edit(&script, cx, |i| i.create("Local", i.current.clone())));
            cx.run_until_parked();
            assert!(cx.read(|cx| unsaved(&script, cx)));
        }
        let package = package(&root, 7);
        if existing {
            write_inputs(&folder, &script, json!({"count":12}));
        }
        cx.update(|cx| installed(&package, root, cx).detach());
        cx.run_until_parked();
        recover(&script, cx);
        let reopened = open(&folder);
        let saved = reopened.inputs(&script).unwrap();
        assert_eq!(saved.current["count"], if existing { 12 } else { 9 });
        cx.read(|cx| assert_eq!(inputs(&script, cx), Some(saved)));
        if dirty {
            let key = reopened.key(&script).unwrap();
            let backup: File =
                data_file::read_json(reopened.conflicts[&key.filename].first().unwrap())
                    .unwrap()
                    .unwrap();
            assert_eq!(backup.inputs.selected().unwrap().name, "Local");
            assert_eq!(backup.inputs.current["count"], 7);
        } else {
            assert!(reopened.conflicts.is_empty());
        }
    }
}

#[gpui::test]
fn resetting_a_damaged_package_finishes_the_interrupted_move(cx: &mut gpui::TestAppContext) {
    let (dir, folder, root, script) = dailies();
    write_inputs(&folder, &script, json!({"count":7}));
    cx.update(|cx| init(folder.clone(), cx));
    let installed_package = package(&root, 7);
    let key = Packages::read(dir.path())
        .identify(&script)
        .unwrap()
        .filename()
        .unwrap();
    let file = folder.join(key);
    fs::write(&file, "{").unwrap();
    cx.update(|cx| installed(&installed_package, root, cx).detach());
    cx.run_until_parked();
    for _ in 0..2 {
        recover(&script, cx);
    }
    assert_eq!(File::read(&file).unwrap().inputs.current["count"], 7);
    cx.update(|cx| save(&script, values(json!({"count":8})), cx));
    cx.run_until_parked();
    assert!(!cx.read(|cx| unsaved(&script, cx)));
    assert_eq!(open(&folder).inputs(&script).unwrap().current["count"], 8);
}

#[gpui::test]
fn the_listing_tracks_saved_values_and_preset_changes(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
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

    cx.update(|cx| init(folder.clone(), cx));
    assert!(!moved(cx, &uninstall));
    assert!(moved(cx, &|cx| save(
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
    assert!(moved(cx, &|cx| reload(&loose, cx)));
    fs::remove_file(&path).unwrap();
    cx.update(|cx| save(&loose, values(json!({"count":4})), cx));
    cx.run_until_parked();
    assert!(moved(cx, &|cx| reload(&loose, cx)));
}

#[gpui::test]
fn recovered_presets_move_the_presets_generation(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inputs");
    let script = dir.path().join("hunt.ts");
    cx.update(|cx| {
        init(folder.clone(), cx);
        edit(&script, cx, |i| i.create("Daily", Default::default()));
    });
    cx.run_until_parked();
    let path = cx.read(|cx| {
        let store = cx.global::<ScriptInputStore>();
        store.folder.join(&store.key(&script).unwrap().filename)
    });
    let saved = fs::read(&path).unwrap();
    fs::write(&path, "{").unwrap();
    cx.update(|cx| init(folder.clone(), cx));
    let before = cx.read(ScriptInputStore::presets_generation);
    fs::write(&path, &saved).unwrap();
    cx.update(|cx| Recovery::shown(&script, cx).run(&script, cx));
    cx.run_until_parked();
    let recovered = cx.read(ScriptInputStore::presets_generation);
    assert!(recovered > before);

    let parked = folder.with_file_name("parked");
    fs::rename(&folder, &parked).unwrap();
    fs::write(&folder, "blocked").unwrap();
    let mut unreadable = open(&folder);
    assert!(unreadable.open_error().is_some());
    unreadable.presets_generation = recovered;
    fs::remove_file(&folder).unwrap();
    fs::rename(parked, &folder).unwrap();
    cx.update(|cx| {
        cx.set_global(unreadable);
        ScriptInputStore::retry(cx);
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
fn saved_values_and_presets_change_only_their_own_scripts_revision(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hunt = dir.path().join("hunt.ts");
    let farm = dir.path().join("farm.ts");
    cx.update(|cx| {
        init(dir.path().join("inputs"), cx);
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
    assert!(lookup(&hunt, cx).0 > after.0);
    assert_eq!(lookup(&farm, cx), before.1);
    let plain = dir.path().join("plain.ts");
    cx.update(|cx| save(&plain, values(json!({"count":3})), cx));
    let (revision, presets) = lookup(&plain, cx);
    assert!(revision > 0 && presets.is_empty());
    assert_eq!(revision, cx.read(|cx| super::revision(&plain, cx)));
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
        init(dir.path().join("inputs"), cx);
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
        assert_eq!(revision, removed + 1 + u64::from(adopts));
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
        init(dir.path().join("inputs"), cx);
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
    let folder = dir.path().join("inputs");
    let script = dir.path().join("hunt.ts");
    for preset in [false, true] {
        cx.update(|cx| {
            init(folder.clone(), cx);
            save(&script, values(json!({"count":7})), cx);
            if preset {
                edit(&script, cx, |i| i.create("Daily", Default::default()));
            }
        });
        cx.run_until_parked();
        let parked = folder.with_file_name("parked");
        fs::rename(&folder, &parked).unwrap();
        fs::write(&folder, "blocked").unwrap();
        cx.update(|cx| {
            init(folder.clone(), cx);
            cx.global_mut::<ScriptInputStore>().presets_generation = 5;
        });
        fs::remove_file(&folder).unwrap();
        fs::rename(parked, &folder).unwrap();
        cx.update(ScriptInputStore::retry);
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
