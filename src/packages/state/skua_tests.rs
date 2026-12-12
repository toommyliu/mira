use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    time::Duration,
};

use gpui::TestAppContext;
use serde_json::json;

use super::*;
use crate::packages::{
    RECEIPT,
    archive::{
        hash,
        tests::{Item, scratch, write_zip},
    },
    fake::{Fake, Reply},
    store::{Receipt, tests::Bin},
};

const TAG: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const RELEASE: &str = concat!(
    "/repos/toommyliu/mira/releases/tags/v",
    env!("CARGO_PKG_VERSION")
);
const ASSET: &str = "/repos/toommyliu/mira/releases/assets/17";
const IDENTITY: &str = r#"{"name":"Mira.Skua","build":"0.6.0+test","protocol":1,"rid":"osx-arm64","runtime":"10.0.16"}"#;

struct Fixture {
    root: PathBuf,
    api: Fake,
}

impl Fixture {
    fn new() -> Self {
        let root = scratch("runner");
        fs::create_dir_all(root.join("Resources/skua")).unwrap();
        Self {
            root,
            api: Fake::start(),
        }
    }

    fn packages(&self, cx: &mut TestAppContext) -> Entity<Packages> {
        let (_, trash) = Bin::new(&self.root);
        cx.new(|_| {
            let mut state = Packages::new(
                self.api.url(),
                Store::new(self.root.join("packages"), trash.clone(), Kind::Mira),
                Store::new(self.root.join("skua"), trash, Kind::Skua),
                self.root.join("data/github-token"),
                None,
            );
            state.resources = Some(self.root.join("Resources"));
            state
        })
    }

    fn scripts(&self) {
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
                Item::File("repo/manifest.json", b"not the app manifest"),
                Item::File("repo/Mira.Skua", b"not the app runner"),
            ],
        );
        self.api.route(
            &format!("/repos/auqw/Scripts/zipball/{commit}"),
            Reply::bytes(fs::read(path).unwrap()),
        );
    }

    fn newer_scripts(&self) {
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

    fn source(&self) -> runner::Source {
        runner::Source {
            resources: Some(self.root.join("Resources")),
            data: self.root.join("data"),
        }
    }

    fn release(&self, command: &str, extra: Item<'_>) -> runner::Runner {
        let zip = self.root.join("runner.zip");
        let host = format!("#!/bin/sh\n[ \"$1\" = identity ] || exit 1\n{command}\n");
        write_zip(
            &zip,
            &[
                Item::File("Mira.Skua", host.as_bytes()),
                Item::File("createdump", b"helper"),
                Item::File("Mira.Skua.dll", b"runner"),
                Item::File("Mira.Skua.deps.json", b"{}"),
                Item::File("Mira.Skua.runtimeconfig.json", br#"{"runtimeOptions":{"includedFrameworks":[{"name":"Microsoft.NETCore.App","version":"10.0.16"}]}}"#),
                Item::File("libcoreclr.dylib", b"runtime"),
                Item::File("libhostfxr.dylib", b"host"),
                Item::File("libhostpolicy.dylib", b"policy"),
                Item::File("System.Private.CoreLib.dll", b"core"),
                extra,
            ],
        );
        let bytes = fs::read(&zip).unwrap();
        let digest = hash(&zip).unwrap();
        let mut manifest: serde_json::Value = serde_json::from_str(IDENTITY).unwrap();
        manifest["sdk"] = json!("10.0.200");
        manifest["asset"] = json!("Mira.Skua-osx-arm64.zip");
        manifest["sha256"] = json!(digest);
        manifest["bytes"] = json!(bytes.len());
        fs::write(
            self.root.join("Resources/skua/manifest.json"),
            manifest.to_string(),
        )
        .unwrap();
        self.api.route(RELEASE, Reply::json(json!({
            "draft":false, "prerelease":TAG.contains("-nightly."), "tag_name":TAG, "html_url":"https://example.invalid",
            "assets":[{"id":17,"name":manifest["asset"],"size":bytes.len(),"digest":format!("sha256:{digest}")}]
        }).to_string()));
        self.api.route(ASSET, Reply::bytes(bytes));
        self.source().load().unwrap().unwrap()
    }

    fn runner(&self) -> runner::Runner {
        self.release(
            &format!("echo '{IDENTITY}'"),
            Item::File("notices/Mira.txt", b"Mira"),
        )
    }

    fn requests(&self) -> Vec<String> {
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
async fn recommended_and_root_links_join_one_install_and_repair_offline_scripts(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    fixture.scripts();
    let runner = fixture.runner();
    let packages = fixture.packages(cx);
    let (link, recommended) = packages.update(cx, |state, cx| {
        let locator = state.recommended().pop().unwrap().locator;
        (
            state.install_link("github.com/AUQW/scripts", "", cx),
            state.install(locator, cx),
        )
    });
    let installed = link.await.unwrap();
    assert_eq!(recommended.await.unwrap(), installed);
    let root = installed.root;
    let record = fs::read(root.join(RECEIPT)).unwrap();
    assert_eq!(Receipt::read(&root).unwrap().unwrap().branch, "Skua");
    let host = runner.ready().unwrap().unwrap();
    assert_eq!(
        host,
        fixture
            .root
            .join("data/runners/skua")
            .join(hash(&fixture.root.join("runner.zip")).unwrap())
            .join("Mira.Skua")
    );
    assert!(fs::read_to_string(&host).unwrap().starts_with("#!/bin/sh"));
    for (name, execute) in [
        ("Mira.Skua", true),
        ("createdump", true),
        ("Mira.Skua.dll", false),
        ("notices/Mira.txt", false),
    ] {
        let mode = fs::metadata(host.with_file_name(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111 != 0, execute);
    }
    let requests = fixture.requests();
    assert_eq!(&requests[..2], [RELEASE, ASSET]);
    assert_eq!(requests.len(), 5);
    fs::write(root.join("Example.cs"), "local edits").unwrap();
    fs::write(root.join("QuestData.json"), "local cache").unwrap();
    fs::remove_file(host.with_file_name("libcoreclr.dylib")).unwrap();
    assert!(runner.ready().unwrap().is_none());
    let repair = packages.update(cx, |state, cx| {
        state.install_link("auqw/Scripts/tree/Skua", "", cx)
    });
    assert_eq!(repair.await.unwrap().root, root);
    assert_eq!(&fixture.requests()[5..], [RELEASE, ASSET]);
    assert_eq!(runner.ready().unwrap(), Some(host));
    assert_eq!(fs::read(root.join("Example.cs")).unwrap(), b"local edits");
    assert_eq!(
        fs::read(root.join("QuestData.json")).unwrap(),
        b"local cache"
    );
    assert_eq!(fs::read(root.join(RECEIPT)).unwrap(), record);
    let repeat = packages.update(cx, |state, cx| state.install_link("auqw/Scripts", "", cx));
    assert_eq!(repeat.await, Err(Failure::AlreadyInstalled(root.clone())));
    let mut invalid: serde_json::Value = serde_json::from_slice(&record).unwrap();
    invalid["runner"] = json!("Mira.Skua");
    fs::write(root.join(RECEIPT), invalid.to_string()).unwrap();
    let retry = packages.update(cx, |state, cx| state.install_link("auqw/Scripts", "", cx));
    assert!(matches!(retry.await, Err(Failure::Other(_))));
    assert_eq!(
        fs::read_to_string(root.join(RECEIPT)).unwrap(),
        invalid.to_string()
    );
    assert_eq!(fixture.requests().len(), 7);
}

#[gpui::test]
async fn support_only_skips_script_metadata_and_preserves_unmanaged_sources(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    let runner = fixture.runner();
    let packages = fixture.packages(cx);
    let root = fixture.root.join("skua/Scripts");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("local.cs"), "original").unwrap();
    let install = packages.update(cx, |state, cx| state.install_link("auqw/Scripts", "", cx));
    assert!(matches!(install.await, Err(Failure::Other(_))));
    assert!(fixture.requests().is_empty());
    let (first, second) = packages.update(cx, |state, cx| {
        (
            state.install_skua(SkuaInstall::Support, cx),
            state.install_skua(SkuaInstall::Support, cx),
        )
    });
    drop(first);
    assert_eq!(second.await.unwrap().root, runner.directory());
    assert!(runner.ready().unwrap().is_some());
    assert_eq!(fixture.requests(), [RELEASE, ASSET]);
    assert_eq!(fs::read(root.join("local.cs")).unwrap(), b"original");
    assert!(!root.join(RECEIPT).exists());
}

#[gpui::test]
async fn existing_builds_install_only_scripts_and_current_updates_check_support(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    let packages = fixture.packages(cx);
    fixture.scripts();
    let installed = packages
        .update(cx, |state, cx| state.install_link("auqw/Scripts", "", cx))
        .await
        .unwrap();
    assert_eq!(fixture.requests().len(), 3);
    assert!(!fixture.root.join("data/runners").exists());
    let runner = fixture.runner();
    let repair = packages.update(cx, |state, cx| state.install_skua(SkuaInstall::Support, cx));
    assert_eq!(repair.await.unwrap().root, runner.directory());
    assert_eq!(&fixture.requests()[3..], [RELEASE, ASSET]);
    fs::write(runner.directory().join("Mira.Skua.dll"), "corrupt").unwrap();
    let update = packages.update(cx, |state, cx| state.update(installed.root, false, cx));
    assert_eq!(update.await, Ok(Updated::Current));
    assert!(runner.ready().unwrap().is_some());
    assert_eq!(&fixture.requests()[5..7], [RELEASE, ASSET]);
}

#[gpui::test]
async fn setup_retries_only_unfinished_work(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let packages = fixture.packages(cx);
    let runner = fixture.runner();
    fixture.api.route(ASSET, Reply::bytes(vec![0; 8]));
    let install = |cx: &mut TestAppContext| {
        packages.update(cx, |state, cx| state.install_link("auqw/Scripts", "", cx))
    };
    assert!(install(cx).await.is_err());
    assert!(!runner.directory().exists());
    assert!(!fixture.root.join("skua/Scripts").exists());
    fixture.runner();
    assert!(install(cx).await.is_err());
    assert!(runner.ready().unwrap().is_some());
    assert!(!fixture.root.join("skua/Scripts").exists());
    fixture.scripts();
    assert!(install(cx).await.is_ok());
    assert_eq!(fixture.requests().iter().filter(|r| *r == ASSET).count(), 2);
    assert_eq!(
        packages.read_with(cx, |state, _| state.activity().cloned()),
        None
    );
}

#[tokio::test]
async fn only_the_exact_app_asset_is_trusted() {
    let fixture = Fixture::new();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let runner = fixture.runner();
    let manifest = fixture.root.join("Resources/skua/manifest.json");
    let original: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    for (key, invalid) in [
        ("rid", json!("osx-x64")),
        ("protocol", json!(2)),
        ("sha256", json!("../outside")),
        ("bytes", json!(0)),
        ("bytes", json!(1 << 30)),
        ("asset", json!("Mira.zip")),
        ("runtime", json!("9.0.0")),
    ] {
        let mut changed = original.clone();
        changed[key] = invalid;
        fs::write(&manifest, changed.to_string()).unwrap();
        assert!(fixture.source().load().is_err(), "{key}");
    }
    for (key, value) in [
        ("sha256", json!("f".repeat(64))),
        ("bytes", json!(original["bytes"].as_u64().unwrap() + 1)),
    ] {
        let mut changed = original.clone();
        changed[key] = value;
        fs::write(&manifest, changed.to_string()).unwrap();
        assert!(
            fixture
                .source()
                .load()
                .unwrap()
                .unwrap()
                .ensure(&github)
                .await
                .is_err()
        );
    }
    assert_eq!(fixture.requests(), [RELEASE, RELEASE]);
    let mut bytes = fs::read(fixture.root.join("runner.zip")).unwrap();
    // Changing the ZIP timestamp leaves a readable archive with the same byte count.
    bytes[10] ^= 1;
    fixture.api.route(ASSET, Reply::bytes(bytes));
    assert!(runner.ensure(&github).await.is_err());
    assert!(!runner.directory().exists());
}

#[tokio::test]
async fn unsafe_paths_and_incompatible_hosts_never_replace_a_working_build() {
    let fixture = Fixture::new();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let working = fixture.runner();
    working.ensure(&github).await.unwrap();
    let valid = format!("echo '{IDENTITY}'");
    for extra in [
        Item::File("../escape", b"bad"),
        Item::File("a/../../escape", b"bad"),
        Item::File("a\\escape", b"bad"),
        Item::Link("notices/link", "Mira.Skua"),
        Item::File(".mira-runner.json", b"{}"),
    ] {
        let runner = fixture.release(&valid, extra);
        assert!(runner.ensure(&github).await.is_err());
        assert!(!runner.directory().exists());
    }
    for command in [
        valid.replace("0.6.0+test", "another"),
        valid.replace("osx-arm64", "osx-x64"),
        valid.replace("10.0.16", "10.0.15"),
        format!("echo changed > Mira.Skua.dll\n{valid}"),
        valid.replace("\"protocol\":1", "\"protocol\":2"),
        format!("{valid}\nexit 1"),
        format!("echo '{IDENTITY}{}'", " ".repeat(4097)),
    ] {
        let runner = fixture.release(&command, Item::File("notice", b"text"));
        assert!(runner.ensure(&github).await.is_err());
        assert!(!runner.directory().exists());
    }
    let next = fixture.release(&valid, Item::File("notice", b"new"));
    next.ensure(&github).await.unwrap();
    assert!(next.ready().unwrap().is_some());
    assert!(working.ready().unwrap().is_some());
}

#[tokio::test]
async fn concurrent_repairs_share_a_download_and_recover_from_disk() {
    let fixture = Fixture::new();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let runner = fixture.runner();
    let staging = fixture.root.join("data/runners/skua/.staging");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("partial"), "interrupted").unwrap();
    let (a, b) = tokio::join!(runner.ensure(&github), runner.ensure(&github));
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(fixture.requests(), [RELEASE, ASSET]);
    assert!(!staging.exists());
    let host = runner.ready().unwrap().unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(runner.ready().unwrap().is_none());
    fs::set_permissions(&host, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(host.with_file_name(".DS_Store"), "Finder").unwrap();
    assert!(!runner.ensure(&github).await.unwrap());
    assert_eq!(fixture.requests(), [RELEASE, ASSET]);
    let extra = host.with_file_name("extra.dll");
    fs::write(&extra, "extra").unwrap();
    assert!(runner.ready().unwrap().is_none());
    fs::remove_file(extra).unwrap();
    let notice = host.with_file_name("notices/Mira.txt");
    fs::remove_file(&notice).unwrap();
    let outside = fixture.root.join("outside");
    fs::write(&outside, "Mira").unwrap();
    symlink(&outside, &notice).unwrap();
    assert!(runner.ready().unwrap().is_none());
    fixture.api.route(ASSET, Reply::status(503));
    assert!(runner.ensure(&github).await.is_err());
    assert!(notice.is_symlink());
    fixture.runner();
    runner.ensure(&github).await.unwrap();
    assert!(!notice.is_symlink());
    assert_eq!(runner.ready().unwrap(), Some(host));
    assert_eq!(fs::read(outside).unwrap(), b"Mira");
}

#[test]
fn cancelling_identity_verification_reaps_the_probe_before_runtime_shutdown() {
    let fixture = Fixture::new();
    let pid = fixture.root.join("pid");
    let command = format!("echo $$ > '{}'\nexec /bin/sleep 30", pid.display());
    let runner = fixture.release(&command, Item::File("notice", b"text"));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let github = GitHub::at(&fixture.api.url(), None).unwrap();
        tokio::select! {
            result = runner.ensure(&github) => panic!("probe ended early: {result:?}"),
            _ = async {
                while !fs::read_to_string(&pid).is_ok_and(|p| !p.trim().is_empty()) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => {}
        }
    });
    runtime.shutdown_background();
    let pid = fs::read_to_string(pid).unwrap().trim().parse().unwrap();
    // SAFETY: a null status pointer discards the exit status of our own child.
    let waited = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
    assert_eq!(waited, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert!(!runner.directory().exists());
    assert!(!fixture.root.join("data/runners/skua/.staging").exists());
}

#[tokio::test]
async fn a_timed_out_identity_check_leaves_the_runner_installable() {
    let fixture = Fixture::new();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let runner = fixture.release("exec /bin/sleep 30", Item::File("notice", b"text"));
    let result = tokio::time::timeout(Duration::from_secs(10), runner.ensure(&github))
        .await
        .unwrap();
    assert!(
        result
            .unwrap_err()
            .downcast_ref::<tokio::time::error::Elapsed>()
            .is_some()
    );
    assert!(!runner.directory().exists());
    fixture.runner().ensure(&github).await.unwrap();
}

#[gpui::test]
async fn a_cancelled_request_releases_package_state_and_a_retry_can_join_support_setup(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    let packages = fixture.packages(cx);
    let cancelled = packages.update(cx, |state, cx| state.install_link("auqw/Scripts", "", cx));
    drop(cancelled);
    cx.run_until_parked();
    packages.read_with(cx, |state, _| assert_eq!(state.activity(), None));

    let runner = fixture.runner();
    fixture.scripts();
    let (support, collection) = packages.update(cx, |state, cx| {
        (
            state.install_skua(SkuaInstall::Support, cx),
            state.install_link("auqw/Scripts", "", cx),
        )
    });
    assert_eq!(support.await.unwrap().root, runner.directory());
    assert_eq!(
        collection.await.unwrap().root,
        fixture.root.join("skua/Scripts")
    );
    assert_eq!(fixture.requests().iter().filter(|r| *r == ASSET).count(), 1);
}

#[tokio::test]
async fn redirected_roots_and_unmanaged_folders_are_left_alone() {
    let fixture = Fixture::new();
    let runner = fixture.runner();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let scripts = fixture.root.join("skua/Scripts");
    fs::create_dir_all(scripts.join(".staging")).unwrap();
    fs::create_dir_all(fixture.root.join("data/runners")).unwrap();
    let root = fixture.root.join("data/runners/skua");
    symlink(&scripts, &root).unwrap();
    assert!(runner.ensure(&github).await.is_err());
    assert!(scripts.join(".staging").is_dir());
    fs::remove_file(root).unwrap();
    fs::create_dir_all(runner.directory()).unwrap();
    let mine = runner.directory().join("mine");
    fs::write(&mine, "user files").unwrap();
    assert!(runner.ensure(&github).await.is_err());
    fs::write(runner.directory().join(".mira-runner.json"), "{}").unwrap();
    assert!(runner.ensure(&github).await.is_err());
    assert_eq!(fs::read(mine).unwrap(), b"user files");
    assert!(fixture.requests().is_empty());
}

#[tokio::test]
async fn a_repair_cannot_claim_a_replacement_directory_even_with_the_same_record() {
    let fixture = Fixture::new();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let target = fixture.root.join("replace");
    let command = format!(
        r#"if [ -f '{0}' ]; then
    dir=$(cat '{0}')
    mv "$dir" "$dir.old"
    mkdir "$dir"
    cp "$dir.old/.mira-runner.json" "$dir/"
    echo mine > "$dir/Mira.Skua.dll"
fi
echo '{IDENTITY}'"#,
        target.display()
    );
    let runner = fixture.release(&command, Item::File("notice", b"text"));
    runner.ensure(&github).await.unwrap();
    let dir = runner.directory();
    fs::remove_file(dir.join("libcoreclr.dylib")).unwrap();
    fs::write(&target, dir.to_str().unwrap()).unwrap();
    assert!(runner.ensure(&github).await.is_err());
    fs::remove_file(target).unwrap();
    assert!(runner.ensure(&github).await.is_err());
    assert_eq!(fs::read(dir.join("Mira.Skua.dll")).unwrap(), b"mine\n");
}

#[tokio::test]
async fn retry_preserves_unidentified_files_displaced_by_an_interrupted_repair() {
    let fixture = Fixture::new();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let runner = fixture.runner();
    let root = fixture.root.join("data/runners/skua");
    let old = root.join(".staging/unpacked");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("personal"), "mine").unwrap();
    runner.ensure(&github).await.unwrap();
    assert!(!runner.ensure(&github).await.unwrap());
    assert!(fs::read_dir(root).unwrap().flatten().any(|entry| {
        fs::read(entry.path().join("unpacked/personal")).is_ok_and(|bytes| bytes == b"mine")
    }));
}

#[tokio::test]
async fn an_edit_after_extraction_stays_in_the_installed_folder() {
    let fixture = Fixture::new();
    fixture.scripts();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let (bin, trash) = Bin::new(&fixture.root);
    let store = Store::new(fixture.root.join("skua"), trash, Kind::Skua);
    let installed = service::install(&github, &store, &skua::locator())
        .await
        .unwrap();
    let entry = installed.root.join("Example.cs");
    let receipt = fs::read(installed.root.join(RECEIPT)).unwrap();
    fixture.newer_scripts();
    let mut update = std::pin::pin!(service::update(&github, &store, "Scripts", false, None));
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
    let Updated::Edited(edits) = outcome else {
        panic!("expected an edit confirmation")
    };
    assert_eq!(edits.changed[0].as_str(), "Example.cs");
    assert_eq!(fs::read(entry).unwrap(), b"my latest edit");
    assert_eq!(fs::read(installed.root.join(RECEIPT)).unwrap(), receipt);
    assert!(bin.contents().is_empty());
}

#[gpui::test]
async fn damaged_scripts_do_not_hide_a_runner_repair_or_count_as_current(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let runner = fixture.runner();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let install = |cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.install_link("auqw/Scripts", "", cx))
    };
    let root = install(cx).await.unwrap().root;
    let receipt = fs::read(root.join(RECEIPT)).unwrap();
    fs::remove_file(root.join("CoreBots.cs")).unwrap();
    fs::write(root.join("Example.cs"), "my changes").unwrap();
    fs::remove_file(runner.directory().join("libcoreclr.dylib")).unwrap();
    let error = install(cx).await.unwrap_err().to_string();
    assert!(error.contains("CoreBots.cs") && error.contains(root.to_str().unwrap()));
    assert!(runner.ready().unwrap().is_some());
    assert_eq!(&fixture.requests()[5..], [RELEASE, ASSET]);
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
        assert!(matches!(p.status(&root), Some(Status::Failed(_))))
    });
}

#[gpui::test]
async fn only_a_recognized_receipt_at_scripts_counts_as_installed(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.runner();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let install = |cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| p.install_link("auqw/Scripts", "", cx))
    };
    let root = install(cx).await.unwrap().root;
    let backup = root.with_file_name("Backup");
    fs::rename(&root, &backup).unwrap();
    fs::write(backup.join("Example.cs"), "keep me").unwrap();
    packages.read_with(cx, |p, _| {
        assert!(p.recommended().iter().any(|r| skua::is(&r.locator)))
    });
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

#[tokio::test]
async fn collection_moved_during_runner_verification_is_not_reported_as_installed() {
    let fixture = Fixture::new();
    fixture.scripts();
    let github = GitHub::at(&fixture.api.url(), None).unwrap();
    let (_, trash) = Bin::new(&fixture.root);
    let store = Store::new(fixture.root.join("skua"), trash, Kind::Skua);
    let installed = service::install(&github, &store, &skua::locator())
        .await
        .unwrap();
    let backup = installed.root.with_file_name("Backup");
    let command = format!(
        "mv '{}' '{}'\necho '{IDENTITY}'",
        installed.root.display(),
        backup.display()
    );
    let runner = fixture.release(&command, Item::File("notice", b"text"));
    let result =
        service::install_skua(&github, &store, fixture.source(), SkuaInstall::Collection).await;
    assert!(matches!(result, Err(Failure::Other(_))));
    assert!(backup.join("CoreBots.cs").exists());
    assert!(runner.ready().unwrap().is_some());
}

#[gpui::test]
async fn keeping_support_does_not_keep_a_cancelled_collection_alive(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let runner = fixture.runner();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let (collection, support) = packages.update(cx, |p, cx| {
        (
            p.install_link("auqw/Scripts", "", cx),
            p.install_skua(SkuaInstall::Support, cx),
        )
    });
    drop(collection);
    assert_eq!(support.await.unwrap().root, runner.directory());
    cx.run_until_parked();
    assert_eq!(fixture.requests(), [RELEASE, ASSET]);
    assert!(!fixture.root.join("skua/Scripts").exists());
}

#[gpui::test]
async fn mixed_requests_share_errors_and_drain_checks_after_the_last_stage(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    fixture.runner();
    fixture.scripts();
    let packages = fixture.packages(cx);
    let both = |cx: &mut TestAppContext| {
        packages.update(cx, |p, cx| {
            let support = p.install_skua(SkuaInstall::Support, cx);
            p.check_when_idle(false, cx);
            (support, p.install_link("auqw/Scripts", "", cx))
        })
    };
    fixture.api.route(ASSET, Reply::status(503));
    let (support, collection) = both(cx);
    assert_eq!(support.await.unwrap_err(), collection.await.unwrap_err());
    cx.run_until_parked();
    assert_eq!(fixture.requests(), [RELEASE, ASSET]);
    assert!(!fixture.root.join("skua/Scripts").exists());
    fixture.runner();
    let (support, collection) = both(cx);
    support.await.unwrap();
    let root = collection.await.unwrap().root;
    cx.run_until_parked();
    packages.read_with(cx, |p, _| {
        assert_eq!(p.activity(), None);
        assert_eq!(p.status(&root), Some(&Status::Current));
    });
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|p| *p == "/repositories/42")
            .count(),
        1
    );
}

#[gpui::test]
async fn script_updates_survive_support_failure_and_repair_keeps_upstream_status(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    fixture.scripts();
    let runner = fixture.runner();
    let packages = fixture.packages(cx);
    let root = packages
        .update(cx, |p, cx| p.install_link("auqw/Scripts", "", cx))
        .await
        .unwrap()
        .root;
    fixture.newer_scripts();
    fs::remove_file(runner.directory().join("libcoreclr.dylib")).unwrap();
    fixture.api.route(ASSET, Reply::status(503));
    let error = packages
        .update(cx, |p, cx| p.update(root.clone(), false, cx))
        .await
        .unwrap_err();
    assert!(error.contains("Updated") && error.contains("503"));
    assert_eq!(
        Receipt::read(&root).unwrap().unwrap().commit.as_str(),
        "b".repeat(40)
    );
    assert!(runner.ready().unwrap().is_none());
    fixture.api.route("/repositories/42", Reply::status(404));
    assert_eq!(
        packages
            .update(cx, |p, cx| p.check(false, cx))
            .await
            .unwrap()
            .failed,
        1
    );
    packages.read_with(cx, |p, _| {
        assert!(
            matches!(p.status(&root), Some(Status::Failed(message)) if message.contains("503"))
        );
    });
    fixture.runner();
    packages
        .update(cx, |p, cx| p.install_skua(SkuaInstall::Support, cx))
        .await
        .unwrap();
    packages.read_with(cx, |p, _| {
        assert!(matches!(p.status(&root), Some(Status::Failed(message)) if message.contains("auqw/Scripts")));
    });
}

#[gpui::test]
async fn repairing_support_reports_a_change_even_when_scripts_are_current(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.scripts();
    let runner = fixture.runner();
    let packages = fixture.packages(cx);
    let root = packages
        .update(cx, |p, cx| p.install_link("auqw/Scripts", "", cx))
        .await
        .unwrap()
        .root;
    let mut changes = cx.events(&packages);
    fs::remove_file(runner.directory().join("libcoreclr.dylib")).unwrap();
    fixture.api.route(ASSET, Reply::status(503));
    let update =
        |cx: &mut TestAppContext| packages.update(cx, |p, cx| p.update(root.clone(), false, cx));
    let error = update(cx).await.unwrap_err();
    packages.read_with(cx, |p, _| {
        assert_eq!(p.status(&root), Some(&Status::Failed(error)))
    });
    fixture.runner();
    assert_eq!(update(cx).await, Ok(Updated::Current));
    assert!(changes.try_recv().is_ok());
    assert_eq!(update(cx).await, Ok(Updated::Current));
    assert!(changes.try_recv().is_err());
    packages.read_with(cx, |p, _| {
        assert_eq!(p.status(&root), Some(&Status::Current))
    });
}
