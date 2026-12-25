use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
};

use gpui::TestAppContext;
use serde_json::json;

use super::*;
use crate::packages::{
    RECEIPT,
    archive::tests::{Item, scratch, write_zip},
    fake::{Fake, Reply},
    store::{Receipt, tests::Bin},
};

pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    api: Fake,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        Self {
            root: scratch("collection"),
            api: Fake::start(),
        }
    }

    fn packages(&self, cx: &mut TestAppContext) -> Entity<Packages> {
        self.with_hooks(PackageHooks::NONE, cx)
    }

    fn with_hooks(&self, hooks: PackageHooks, cx: &mut TestAppContext) -> Entity<Packages> {
        let (_, trash) = Bin::new(&self.root);
        cx.new(|_| {
            Packages::new(
                Account::against(self.api.url(), self.root.join("data/github-token")),
                PackageStore::new(self.root.join("packages"), trash.clone(), Kind::Mira),
                PackageStore::new(self.root.join("skua"), trash, Kind::Skua),
                hooks,
                Arc::default(),
            )
        })
    }

    pub(crate) fn init(&self, hooks: PackageHooks, cx: &mut TestAppContext) {
        let state = self.with_hooks(hooks, cx);
        cx.update(|cx| cx.set_global(PackageManager(state)));
    }

    pub(crate) fn scripts(&self) {
        let repo = r#"{"id":42,"name":"Scripts","owner":{"login":"auqw"},"default_branch":"main"}"#;
        self.api.route("/repos/auqw/Scripts", Reply::json(repo));
        self.api.route("/repositories/42", Reply::json(repo));
        let commit = "a".repeat(40);
        self.api.route(
            "/repos/auqw/Scripts/branches/Skua",
            Reply::json(
                json!({"commit":{"sha":commit,"commit":{"tree":{"sha":commit}}}}).to_string(),
            ),
        );
        let path = self.root.join("scripts.zip");
        write_zip(
            &path,
            &[
                Item::File("repo/CoreBots.cs", b"class CoreBots {}"),
                Item::File(
                    "repo/scripts.json",
                    br#"[{"name":"Example","path":"Example.cs"}]"#,
                ),
                Item::File("repo/Example.cs", b"class Example {}"),
                Item::File("repo/Army/Example.cs", b"class ArmyExample {}"),
            ],
        );
        self.api.route(
            &format!("/repos/auqw/Scripts/zipball/{commit}"),
            Reply::bytes(fs::read(path).unwrap()),
        );
    }

    pub(crate) fn ultras(&self, version: char) {
        let repo =
            r#"{"id":43,"name":"UltrasLW","owner":{"login":"l0newolf12"},"default_branch":"main"}"#;
        self.api
            .route("/repos/l0newolf12/UltrasLW", Reply::json(repo));
        self.api.route("/repositories/43", Reply::json(repo));
        let commit = version.to_string().repeat(40);
        self.api.route(
            "/repos/l0newolf12/UltrasLW/branches/main",
            Reply::json(
                json!({"commit":{"sha":commit,"commit":{"tree":{"sha":commit}}}}).to_string(),
            ),
        );
        let path = self.root.join("ultras.zip");
        let dage = format!("// {version}\nclass Dage {{ void ScriptMain(object bot) {{}} }}");
        write_zip(
            &path,
            &[
                Item::File("repo/README.md", b"UltrasLW"),
                Item::File("repo/CoreLoneWolf.cs", b"class CoreLoneWolf {}"),
                Item::File("repo/UltraDage_LW.cs", dage.as_bytes()),
            ],
        );
        self.api.route(
            &format!("/repos/l0newolf12/UltrasLW/zipball/{commit}"),
            Reply::bytes(fs::read(path).unwrap()),
        );
    }

    pub(crate) fn newer_scripts(&self) {
        let commit = "b".repeat(40);
        self.api.route(
            "/repos/auqw/Scripts/branches/Skua",
            Reply::json(
                json!({"commit":{"sha":commit,"commit":{"tree":{"sha":commit}}}}).to_string(),
            ),
        );
        self.api.route(
            &format!("/repos/auqw/Scripts/zipball/{commit}"),
            Reply::bytes(fs::read(self.root.join("scripts.zip")).unwrap()),
        );
    }

    fn trashed(&self, path: &str) -> PathBuf {
        let mut items = fs::read_dir(self.root.join("trash")).unwrap();
        let saved = items.next().unwrap().unwrap().path().join(path);
        assert!(items.next().is_none());
        saved
    }

    pub(crate) fn requests(&self) -> Vec<String> {
        self.api
            .requests()
            .iter()
            .map(|r| r.split_whitespace().nth(1).unwrap().to_string())
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[gpui::test]
async fn existing_scripts_and_their_receipt_survive_repeated_installs(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    packages.update(cx, |state, cx| {
        state.set_token("fixture-token", cx).unwrap()
    });
    let choices = packages
        .read_with(cx, |state, cx| state.recommended(cx))
        .await;
    let [choice] = choices.as_slice() else {
        panic!("expected Skua")
    };
    let (cancel, install) =
        packages.update(cx, |state, cx| state.install(choice.locator.clone(), cx));
    drop(cancel);
    let installed = install.await.unwrap();
    assert!(
        fixture
            .api
            .requests()
            .iter()
            .all(|r| r.contains("authorization: Bearer fixture-token\r\n"))
    );
    let root = fixture.root.join("skua/Scripts");
    assert_eq!(installed.root, root);
    assert_eq!(
        fs::read(root.join("Example.cs")).unwrap(),
        b"class Example {}"
    );
    let receipt = Receipt::read(&root).unwrap().unwrap();
    assert_eq!(receipt.branch, "Skua");
    assert_eq!(receipt.repository, 42);
    let before = fixture.requests();
    fs::write(root.join("Example.cs"), "local edits").unwrap();
    fs::write(root.join("QuestData.json"), "local cache").unwrap();
    for link in ["github.com/AUQW/scripts", "auqw/Scripts/tree/Skua"] {
        let duplicate = packages.update(cx, |state, cx| {
            state.install(Locator::parse(link).unwrap(), cx).1
        });
        assert_eq!(
            duplicate.await,
            Err(Failure::AlreadyInstalled(root.clone()))
        );
    }
    assert_eq!(fs::read(root.join("Example.cs")).unwrap(), b"local edits");
    assert_eq!(
        fs::read(root.join("QuestData.json")).unwrap(),
        b"local cache"
    );
    assert_eq!(Receipt::read(&root).unwrap().unwrap(), receipt);
    assert_eq!(fixture.requests(), before);
}

#[gpui::test]
async fn installation_preserves_unmanaged_scripts(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let packages = fixture.packages(cx);
    let root = fixture.root.join("skua/Scripts");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("local.cs"), "original").unwrap();
    let install = packages.update(cx, |state, cx| state.install(SKUA.locator(), cx).1);
    assert!(matches!(install.await, Err(Failure::Other(_))));
    assert!(fixture.requests().is_empty());
    assert_eq!(fs::read(root.join("local.cs")).unwrap(), b"original");
    assert!(!root.join(RECEIPT).exists());
}

#[tokio::test]
async fn an_edit_after_extraction_stays_in_the_installed_folder() {
    let fixture = Fixture::new();
    fixture.scripts();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let (bin, trash) = Bin::new(&fixture.root);
    let store = PackageStore::new(fixture.root.join("skua"), trash, Kind::Skua);
    let installed = service::install(&github, &store, &SKUA.locator())
        .await
        .unwrap();
    let entry = installed.root.join("Example.cs");
    let receipt = fs::read(installed.root.join(RECEIPT)).unwrap();
    fixture.newer_scripts();
    let mut update = std::pin::pin!(service::update(&github, &store, "Scripts", false));
    let outcome = std::future::poll_fn(|cx| {
        let poll = update.as_mut().poll(cx);
        if poll.is_pending()
            && fs::read_dir(store.root().join(".staging"))
                .unwrap()
                .flatten()
                .any(|entry| entry.path().join("unpacked/Example.cs").exists())
        {
            fs::write(&entry, "my latest edit").unwrap();
        }
        poll
    })
    .await
    .unwrap();
    let PackageUpdated::Edited(edits) = outcome else {
        panic!("expected an edit confirmation")
    };
    assert_eq!(edits.changed[0].as_str(), "Example.cs");
    assert_eq!(fs::read(entry).unwrap(), b"my latest edit");
    assert_eq!(fs::read(installed.root.join(RECEIPT)).unwrap(), receipt);
    assert!(bin.contents().is_empty());
}

#[gpui::test]
async fn damaged_scripts_do_not_count_as_current(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let install =
        |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.install(SKUA.locator(), cx).1);
    let root = install(cx).await.unwrap().root;
    let receipt = fs::read(root.join(RECEIPT)).unwrap();
    fs::remove_file(root.join("CoreBots.cs")).unwrap();
    fs::write(root.join("Example.cs"), "my changes").unwrap();
    let error = install(cx).await.unwrap_err().to_string();
    assert!(error.contains("CoreBots.cs") && error.contains(root.to_str().unwrap()));
    assert_eq!(fixture.requests().len(), 3);
    assert_eq!(fs::read(root.join(RECEIPT)).unwrap(), receipt);
    assert_eq!(fs::read(root.join("Example.cs")).unwrap(), b"my changes");
    assert!(
        packages
            .update(cx, |p, cx| p.update(root.clone(), false, cx))
            .await
            .is_err()
    );
    fs::write(root.join("CoreBots.cs"), "class CoreBots {}").unwrap();
    fs::write(root.join("Example.cs"), "").unwrap();
    assert!(matches!(install(cx).await, Err(Failure::Other(_))));
    assert_eq!(
        packages
            .update(cx, |p, cx| p.check(false, cx))
            .await
            .unwrap()
            .failed,
        1
    );
    packages.read_with(cx, |p, _| {
        assert!(matches!(p.status(&root), Some(PackageStatus::Failed(_))))
    });
    fs::remove_file(root.join("CoreBots.cs")).unwrap();
    fixture.newer_scripts();
    assert_eq!(
        packages
            .update(cx, |p, cx| p.check(true, cx))
            .await
            .unwrap()
            .available,
        1
    );
    packages.read_with(cx, |p, _| {
        assert!(matches!(p.status(&root), Some(PackageStatus::Available(_))))
    });
    let update = |overwrite, cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.update(root.clone(), overwrite, cx))
    };
    assert!(matches!(
        update(false, cx).await,
        Ok(PackageUpdated::Edited(_))
    ));
    assert_eq!(update(true, cx).await, Ok(PackageUpdated::Replaced));
    assert_eq!(
        fs::read(root.join("Example.cs")).unwrap(),
        b"class Example {}"
    );
}

#[gpui::test]
async fn a_new_collection_does_not_inherit_the_previous_folders_status(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let install =
        |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.install(SKUA.locator(), cx).1);
    let root = install(cx).await.unwrap().root;
    fs::remove_file(root.join(RECEIPT)).unwrap();
    let check = |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.check(false, cx));
    assert_eq!(check(cx).await.unwrap().failed, 1);
    fs::rename(&root, root.with_file_name("Backup")).unwrap();
    assert_eq!(install(cx).await.unwrap().root, root);
    packages.read_with(cx, |p, _| assert_eq!(p.status(&root), None));

    fixture.newer_scripts();
    assert_eq!(check(cx).await.unwrap().available, 1);
    assert_eq!(
        install(cx).await,
        Err(Failure::AlreadyInstalled(root.clone()))
    );
    packages.read_with(cx, |p, _| {
        assert!(matches!(p.status(&root), Some(PackageStatus::Available(_))))
    });
}

#[gpui::test]
async fn only_a_recognized_receipt_at_scripts_counts_as_installed(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let install =
        |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.install(SKUA.locator(), cx).1);
    let root = install(cx).await.unwrap().root;
    let backup = root.with_file_name("Backup");
    fs::rename(&root, &backup).unwrap();
    fs::write(backup.join("Example.cs"), "keep me").unwrap();
    assert!(
        !packages
            .read_with(cx, |p, cx| p.recommended(cx))
            .await
            .is_empty()
    );
    assert_eq!(install(cx).await.unwrap().root, root);
    assert!(
        packages
            .update(cx, |p, cx| p.update(backup.clone(), true, cx))
            .await
            .is_err()
    );
    assert_eq!(fs::read(backup.join("Example.cs")).unwrap(), b"keep me");
    let receipt = fs::read(root.join(RECEIPT)).unwrap();
    for (field, value) in [
        ("owner", "another"),
        ("repo", "Other"),
        ("branch", "main"),
        ("path", "nested"),
    ] {
        let mut invalid: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
        invalid[field] = json!(value);
        fs::write(root.join(RECEIPT), invalid.to_string()).unwrap();
        assert!(matches!(install(cx).await, Err(Failure::Other(_))));
        assert!(
            packages
                .update(cx, |p, cx| p.update(root.clone(), true, cx))
                .await
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(root.join(RECEIPT)).unwrap(),
            invalid.to_string()
        );
    }
}

#[gpui::test]
async fn a_redirected_store_reports_how_to_restore_the_scripts(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let install =
        |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.install(SKUA.locator(), cx).1);
    let root = install(cx).await.unwrap().root;
    fixture.newer_scripts();
    assert_eq!(
        packages
            .update(cx, |p, cx| p.check(false, cx))
            .await
            .unwrap()
            .available,
        1
    );
    let store = root.parent().unwrap();
    let moved = fixture.root.join("moved");
    fs::rename(store, &moved).unwrap();
    symlink(&moved, store).unwrap();
    let interrupted = moved.join(".staging/interrupted");
    fs::write(&interrupted, b"keep").unwrap();
    assert!(packages.read_with(cx, |p, _| p.skua.sweep()).is_err());
    assert_eq!(fs::read(interrupted).unwrap(), b"keep");
    for message in [
        install(cx).await.unwrap_err().to_string(),
        packages
            .update(cx, |p, cx| p.update(root.clone(), true, cx))
            .await
            .unwrap_err(),
    ] {
        assert!(message.contains("symbolic link") && message.contains(store.to_str().unwrap()));
    }
    packages.read_with(cx, |p, _| {
        assert!(matches!(p.status(&root), Some(PackageStatus::Failed(_))))
    });
    let check = |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.check(false, cx));
    let failed = Checked {
        failed: 1,
        available: 0,
    };
    assert_eq!(check(cx).await, Ok(failed));
    assert!(moved.join("Scripts/CoreBots.cs").exists());
    fs::rename(moved.join("Scripts"), moved.join("Elsewhere")).unwrap();
    assert_eq!(check(cx).await, Ok(failed));
    assert_eq!(fixture.requests().len(), 5);
}

#[test]
fn script_staging_leaves_unowned_files_and_redirected_folders_in_place() {
    let fixture = Fixture::new();
    let (bin, trash) = Bin::new(&fixture.root);
    let store = PackageStore::new(fixture.root.join("skua"), trash, Kind::Skua);
    let staging = store.root().join(".staging");
    let unrelated = fixture.root.join("unrelated");
    fs::create_dir_all(store.root()).unwrap();
    fs::create_dir(&unrelated).unwrap();
    let file = unrelated.join("notes");
    fs::write(&file, "keep").unwrap();
    symlink(&unrelated, &staging).unwrap();
    assert!(store.sweep().is_err());
    assert!(store.stage().is_err());
    assert_eq!(fs::read(file).unwrap(), b"keep");
    fs::remove_file(&staging).unwrap();

    let foreign = staging.join("0123456789abcdef");
    fs::create_dir_all(foreign.join("unpacked")).unwrap();
    fs::write(foreign.join("unpacked/notes"), "keep").unwrap();
    fs::write(foreign.join(".mira-stage"), "0").unwrap();
    symlink(&unrelated, staging.join("link")).unwrap();
    fs::write(staging.join("mine"), "personal").unwrap();
    let abandoned = store.stage().unwrap();
    fs::write(abandoned.unpacked().join("partial"), "download").unwrap();
    std::mem::forget(abandoned);
    store.sweep().unwrap();
    assert_eq!(fs::read(foreign.join("unpacked/notes")).unwrap(), b"keep");
    assert_eq!(fs::read(staging.join("mine")).unwrap(), b"personal");
    assert!(staging.join("link").is_symlink());
    assert_eq!(bin.contents(), [b"download".to_vec()]);
}

#[gpui::test]
async fn unreadable_tracked_files_require_confirmation_and_are_kept_in_trash(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let root = packages
        .update(cx, |p, cx| p.install(SKUA.locator(), cx).1)
        .await
        .unwrap()
        .root;
    let helper = root.join("CoreBots.cs");
    fs::write(&helper, "my edits").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o000)).unwrap();
    fixture.newer_scripts();
    let update = |overwrite, cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.update(root.clone(), overwrite, cx))
    };
    let PackageUpdated::Edited(edits) = update(false, cx).await.unwrap() else {
        panic!("expected an edit confirmation");
    };
    assert_eq!(edits.changed[0].as_str(), "CoreBots.cs");
    let (bin, _) = Bin::new(&fixture.root);
    assert!(bin.contents().is_empty());
    assert_eq!(
        fs::metadata(&helper).unwrap().permissions().mode() & 0o777,
        0
    );
    assert_eq!(update(true, cx).await, Ok(PackageUpdated::Replaced));
    assert_eq!(fs::read(helper).unwrap(), b"class CoreBots {}");
    let saved = fixture.trashed("CoreBots.cs");
    fs::set_permissions(&saved, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(saved).unwrap(), b"my edits");
}

#[gpui::test]
async fn unreadable_script_folders_are_preserved_until_replacement_is_confirmed(
    cx: &mut TestAppContext,
) {
    for mode in [0o000, 0o300] {
        let fixture = Fixture::new();
        fixture.scripts();
        let packages = fixture.packages(cx);
        let root = packages
            .update(cx, |p, cx| p.install(SKUA.locator(), cx).1)
            .await
            .unwrap()
            .root;
        let folder = root.join("Army");
        fs::write(folder.join("Example.cs"), "my edits").unwrap();
        fs::create_dir(root.join("Personal")).unwrap();
        fs::write(root.join("Personal/Mine.cs"), "my script").unwrap();
        for dir in [&folder, &root.join("Personal")] {
            fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
        }
        fixture.newer_scripts();
        let update = |overwrite, cx: &mut TestAppContext| {
            packages.update(cx, |p, cx| p.update(root.clone(), overwrite, cx))
        };
        let result = update(false, cx).await;
        let restore = |dir| fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        if !matches!(result, Ok(PackageUpdated::Edited(_))) {
            restore(folder.clone());
            restore(root.join("Personal"));
        }
        let PackageUpdated::Edited(edits) = result.unwrap() else {
            panic!("expected an edit confirmation");
        };
        assert_eq!(edits.changed[0].as_str(), "Army/Example.cs");
        assert_eq!(edits.added[0].as_str(), "Personal");
        assert!(edits.removed.is_empty());
        assert!(Bin::new(&fixture.root).0.contents().is_empty());
        assert_eq!(update(true, cx).await, Ok(PackageUpdated::Replaced));
        assert_eq!(
            fs::read(folder.join("Example.cs")).unwrap(),
            b"class ArmyExample {}"
        );
        let saved = fixture.trashed("Army");
        let personal = fixture.trashed("Personal");
        restore(saved.clone());
        restore(personal.clone());
        assert_eq!(fs::read(saved.join("Example.cs")).unwrap(), b"my edits");
        assert_eq!(fs::read(personal.join("Mine.cs")).unwrap(), b"my script");
    }
}

#[gpui::test]
async fn skua_updates_and_removal_wait_for_the_last_run(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let root = packages
        .update(cx, |p, cx| p.install(SKUA.locator(), cx).1)
        .await
        .unwrap()
        .root;
    let alias = fixture.root.join("alias");
    symlink(root.parent().unwrap(), &alias).unwrap();
    let run = |home: &std::path::Path| {
        crate::packages::SkuaScripts::acquire(
            home,
            &fixture.root.join("packages"),
            &root.join("Example.cs"),
        )
        .unwrap()
    };
    let first = run(root.parent().unwrap());
    let last = run(&alias);
    let update = |overwrite, cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.update(root.clone(), overwrite, cx))
    };
    let remove =
        |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.uninstall(root.clone(), cx));
    assert_eq!(update(false, cx).await, Ok(PackageUpdated::Current));

    fixture.newer_scripts();
    let before = fs::read(root.join(RECEIPT)).unwrap();
    let busy = update(false, cx).await.unwrap_err();
    assert!(busy.contains("Stop"), "{busy}");
    packages.read_with(cx, |p, _| {
        assert_eq!(p.status(&root), Some(&PackageStatus::Failed(busy)));
    });
    drop(first);
    let helper = root.join("CoreBots.cs");
    fs::write(&helper, "my edits").unwrap();
    assert!(update(true, cx).await.is_err());
    assert!(remove(cx).await.unwrap_err().contains("Stop"));
    assert_eq!(fs::read(root.join(RECEIPT)).unwrap(), before);
    assert_eq!(fs::read(&helper).unwrap(), b"my edits");
    assert!(Bin::new(&fixture.root).0.contents().is_empty());

    drop(last);
    assert!(matches!(
        update(false, cx).await,
        Ok(PackageUpdated::Edited(_))
    ));
    assert_eq!(update(true, cx).await, Ok(PackageUpdated::Replaced));
    assert_eq!(
        fs::read(fixture.trashed("CoreBots.cs")).unwrap(),
        b"my edits"
    );
    remove(cx).await.unwrap();
    assert!(!root.exists());
}

fn ultras() -> Locator {
    Locator::parse("https://github.com/l0newolf12/UltrasLW").unwrap()
}

#[gpui::test]
async fn ultras_are_recommended_and_installable_only_beside_skua(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    fixture.ultras('c');
    let packages = fixture.packages(cx);
    let install = |locator: Locator, cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.install(locator, cx).1)
    };
    let recommended = async |cx: &mut TestAppContext| -> Vec<String> {
        let listed = packages.read_with(cx, |p, cx| p.recommended(cx)).await;
        listed.into_iter().map(|choice| choice.name).collect()
    };
    assert_eq!(recommended(cx).await, ["Skua"]);
    let refused = install(ultras(), cx).await.unwrap_err().to_string();
    assert!(refused.contains("Install Skua first"), "{refused}");
    assert!(fixture.requests().is_empty());
    assert!(!fixture.root.join("skua/UltrasLW").exists());

    install(SKUA.locator(), cx).await.unwrap();
    assert_eq!(recommended(cx).await, ["UltrasLW"]);
    let installed = install(ultras(), cx).await.unwrap();
    assert_eq!(installed.name, "UltrasLW");
    assert!(recommended(cx).await.is_empty());
    assert_eq!(
        install(ultras(), cx).await,
        Err(Failure::AlreadyInstalled(installed.root))
    );
}

#[gpui::test]
async fn ultras_and_skua_update_and_uninstall_independently(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    fixture.ultras('c');
    let packages = fixture.packages(cx);
    let install = |locator: Locator, cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.install(locator, cx).1)
    };
    let update = |root: &Path, cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.update(root.to_owned(), false, cx))
    };
    let check = |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.check(false, cx));
    let scripts = install(SKUA.locator(), cx).await.unwrap().root;
    let receipt = fs::read(scripts.join(RECEIPT)).unwrap();
    let ultras = install(ultras(), cx).await.unwrap().root;
    assert_eq!(ultras, fixture.root.join("skua/UltrasLW"));
    assert!(ultras.join("CoreLoneWolf.cs").is_file());
    assert_eq!(Receipt::read(&ultras).unwrap().unwrap().repository, 43);
    assert_eq!(fs::read(scripts.join(RECEIPT)).unwrap(), receipt);
    assert!(!scripts.join("UltrasLW").exists());
    let none = Checked::default();
    assert_eq!(check(cx).await, Ok(none));

    fixture.newer_scripts();
    assert_eq!(update(&scripts, cx).await, Ok(PackageUpdated::Replaced));
    let dage = ultras.join("UltraDage_LW.cs");
    assert!(fs::read_to_string(&dage).unwrap().starts_with("// c"));

    fixture.ultras('d');
    assert_eq!(
        check(cx).await,
        Ok(Checked {
            available: 1,
            ..none
        })
    );
    packages.read_with(cx, |p, _| {
        assert_eq!(p.status(&scripts), Some(&PackageStatus::Current));
        assert!(matches!(
            p.status(&ultras),
            Some(PackageStatus::Available(_))
        ));
    });
    fs::write(&dage, "my edits").unwrap();
    let Ok(PackageUpdated::Edited(edits)) = update(&ultras, cx).await else {
        panic!("expected an edit confirmation");
    };
    assert_eq!(edits.changed[0].as_str(), "UltraDage_LW.cs");
    packages
        .update(cx, |p, cx| p.update(ultras.clone(), true, cx))
        .await
        .unwrap();
    assert!(fs::read_to_string(&dage).unwrap().starts_with("// d"));

    packages
        .update(cx, |p, cx| p.uninstall(ultras.clone(), cx))
        .await
        .unwrap();
    assert!(!ultras.exists());
    assert!(scripts.join("CoreBots.cs").is_file());
    fs::create_dir(&ultras).unwrap();
    fs::write(ultras.join("mine.cs"), "").unwrap();
    assert_eq!(check(cx).await, Ok(none));
}
