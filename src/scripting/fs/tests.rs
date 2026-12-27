use std::{
    ffi::CString,
    fs::{self, File, OpenOptions, Permissions},
    os::unix::{
        ffi::OsStrExt as _,
        fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
    },
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::json;

use super::path::{MAX_NAME_BYTES, MAX_PATH_BYTES};
use super::read::MAX_ENTRIES;
use super::*;

thread_local! {
    pub(super) static NO_EXCLUSIVE_RENAME: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    pub(super) static AFTER_LOCK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn data(&self) -> PathBuf {
        self.0.path().join("data")
    }

    fn pipe(&self) -> PathBuf {
        fs::create_dir_all(self.data()).unwrap();
        let pipe = self.data().join("pipe");
        let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        pipe
    }

    fn hold(pipe: &Path) -> File {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let writer = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(pipe);
            match writer {
                Ok(writer) => return writer,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Err(error) => panic!("nothing started reading the pipe: {error}"),
            }
        }
    }

    fn run(&self, request: Request) -> Value {
        serve_now(&self.data(), request)
    }

    fn value(&self, request: Request) -> Value {
        let reply = self.run(request);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["value"].clone()
    }

    fn reason(&self, request: Request) -> Value {
        let reply = self.run(request);
        assert_eq!(reply["ok"], false, "{reply}");
        reply["reason"].clone()
    }
}

fn read(path: &str) -> Request {
    Request::Read { path: path.into() }
}

fn write(path: &str, text: &str) -> Request {
    Request::Write {
        path: path.into(),
        text: text.into(),
    }
}

fn append(path: &str, text: &str) -> Request {
    Request::Append {
        path: path.into(),
        text: text.into(),
    }
}

fn list(path: &str) -> Request {
    Request::List {
        path: Some(path.into()),
    }
}

fn stat(path: &str) -> Request {
    Request::Stat { path: path.into() }
}

fn remove(path: &str) -> Request {
    Request::Remove { path: path.into() }
}

#[test]
fn a_file_reads_back_what_was_written_and_appended() {
    let folder = Folder::new();
    assert_eq!(folder.value(read("farm/save.json")), Value::Null);
    assert_eq!(folder.value(stat("farm/save.json")), Value::Null);
    assert_eq!(folder.value(list("farm")), json!([]));
    assert_eq!(folder.value(Request::List { path: None }), json!([]));

    folder.value(write("farm/save.json", "{\"runs\":1}"));
    let saved = folder.data().join("farm/save.json");
    for mode in [0o600, 0o660] {
        fs::set_permissions(&saved, Permissions::from_mode(mode)).unwrap();
        folder.value(write("farm/save.json", "{\"runs\":2}"));
        assert_eq!(folder.value(read("farm/save.json")), "{\"runs\":2}");
        assert_eq!(fs::metadata(&saved).unwrap().mode() & 0o777, mode);
    }

    folder.value(append("farm/logs/today.txt", "one\n"));
    folder.value(append("farm/logs/today.txt", "två\n"));
    assert_eq!(folder.value(read("farm/logs/today.txt")), "one\ntvå\n");

    fs::write(folder.data().join("farm/.DS_Store"), "").unwrap();
    let listed = folder.value(list("farm"));
    let shown: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (&entry["name"], &entry["kind"], &entry["size"]))
        .collect();
    assert_eq!(
        shown,
        [
            (&json!("logs"), &json!("folder"), &json!(0)),
            (&json!("save.json"), &json!("file"), &json!(10)),
        ]
    );
    assert_eq!(folder.value(stat("farm/save.json")), listed[1]);
    let written = fs::metadata(folder.data().join("farm/save.json"))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap();
    assert_eq!(listed[1]["modified"], written.as_millis() as u64);
    assert_eq!(
        folder.value(Request::List { path: None })[0]["name"],
        "farm"
    );
}

#[test]
fn removing_takes_a_file_or_an_empty_folder_and_ignores_what_is_missing() {
    let folder = Folder::new();
    folder.value(write("farm/save.json", "{}"));
    assert_eq!(folder.reason(remove("farm")), "folderNotEmpty");
    folder.value(remove("farm/save.json"));
    folder.value(remove("farm/save.json"));
    assert_eq!(folder.value(read("farm/save.json")), Value::Null);
    folder.value(remove("farm"));
    assert!(!folder.data().join("farm").exists());
    folder.value(remove("never/there"));

    let private = folder.data().join("private");
    fs::write(&private, "data").unwrap();
    fs::set_permissions(&private, Permissions::from_mode(0o000)).unwrap();
    std::os::unix::fs::symlink(&private, folder.data().join("alias")).unwrap();
    folder.value(remove("alias"));
    assert!(private.exists());
    folder.value(remove("private"));
    assert!(!private.exists());

    folder.value(write("seen/save.json", "{}"));
    folder.value(remove("seen/save.json"));
    fs::write(folder.data().join("seen/.DS_Store"), "").unwrap();
    assert_eq!(folder.value(list("seen")), json!([]));
    folder.value(remove("seen"));
    assert!(!folder.data().join("seen").exists());

    folder.value(write("kept/save.json", "{}"));
    folder.value(remove("kept/save.json"));
    fs::write(folder.data().join("kept/.DS_Store"), "").unwrap();
    fs::write(folder.data().join("kept/.gitignore"), "").unwrap();
    assert_eq!(folder.reason(remove("kept")), "folderNotEmpty");
    assert!(folder.data().join("kept/.DS_Store").exists());
}

#[test]
fn what_an_interrupted_write_left_is_swept_once_it_is_stale() {
    let folder = Folder::new();
    folder.value(write("farm/logs/save.json", "{}"));
    let stale = folder.data().join("farm/logs/.mira-1-1.tmp");
    let in_flight = folder.data().join("farm/.mira-2-2.tmp");
    let hidden = folder.data().join("farm/.DS_Store");
    let named_alike = folder.data().join(".git/.mira-3-3.tmp");
    fs::create_dir_all(named_alike.parent().unwrap()).unwrap();
    let long_ago = SystemTime::now() - Duration::from_secs(120);
    for (path, modified) in [
        (&stale, long_ago),
        (&in_flight, SystemTime::now()),
        (&hidden, long_ago),
        (&named_alike, long_ago),
    ] {
        fs::write(path, "half").unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    data_file::sweep(&folder.data());

    assert!(!stale.exists());
    assert!(in_flight.exists() && hidden.exists() && named_alike.exists());
    assert_eq!(folder.value(read("farm/logs/save.json")), "{}");
}

#[test]
fn paths_that_leave_the_data_folder_are_refused() {
    let folder = Folder::new();
    fs::write(folder.0.path().join("secret.txt"), "token").unwrap();
    let long = "a/".repeat(MAX_PATH_BYTES / 2) + "a";
    let long_name = format!("{}/save.json", "a".repeat(MAX_NAME_BYTES + 1));
    for path in [
        "",
        "../secret.txt",
        "farm/../../secret.txt",
        "/etc/hosts",
        "farm//save.json",
        "farm/",
        "./save.json",
        ".hidden",
        "farm/.mira-1-1.tmp",
        "farm\\save.json",
        "farm/sa\0ve.json",
        long.as_str(),
        long_name.as_str(),
    ] {
        for request in [
            read(path),
            write(path, "x"),
            append(path, "x"),
            list(path),
            stat(path),
            remove(path),
        ] {
            assert_eq!(folder.reason(request), "invalidPath", "{path:?}");
        }
    }
    assert_eq!(
        fs::read_to_string(folder.0.path().join("secret.txt")).unwrap(),
        "token"
    );
    assert!(!folder.data().exists());
}

#[test]
fn failures_name_their_reason() {
    let folder = Folder::new();
    folder.value(write("farm/save.json", "{}"));
    assert_eq!(folder.reason(read("farm")), "notFile");
    assert_eq!(folder.reason(write("farm", "x")), "notFile");
    assert_eq!(folder.reason(append("farm", "x")), "notFile");
    assert_eq!(folder.reason(list("farm/save.json")), "notFolder");
    assert_eq!(folder.reason(read("farm/save.json/inner")), "notFolder");
    assert_eq!(
        folder.reason(write("farm/save.json/inner", "x")),
        "notFolder"
    );
    assert_eq!(
        folder.reason(append("farm/save.json/inner", "x")),
        "notFolder"
    );

    let locked = folder.data().join("farm/locked.txt");
    fs::write(&locked, "keep").unwrap();
    fs::set_permissions(&locked, Permissions::from_mode(0o400)).unwrap();
    assert_eq!(folder.reason(write("farm/locked.txt", "x")), "denied");
    assert_eq!(folder.reason(append("farm/locked.txt", "x")), "denied");
    assert_eq!(folder.value(read("farm/locked.txt")), "keep");

    fs::write(
        folder.data().join("farm/latin1.txt"),
        [0x63, 0x61, 0x66, 0xe9],
    )
    .unwrap();
    assert_eq!(folder.reason(read("farm/latin1.txt")), "invalidUtf8");

    let most = "a".repeat(MAX_BYTES);
    folder.value(write("farm/big.txt", &most));
    assert_eq!(
        folder.value(read("farm/big.txt")).as_str().map(str::len),
        Some(MAX_BYTES)
    );
    folder.value(append("farm/big.txt", "b"));
    assert_eq!(folder.reason(read("farm/big.txt")), "tooLarge");
    let over = format!("{most}b");
    assert_eq!(folder.reason(write("farm/over.txt", &over)), "tooLarge");
    assert_eq!(folder.reason(append("farm/over.txt", &over)), "tooLarge");
    assert_eq!(folder.value(stat("farm/over.txt")), Value::Null);

    fs::create_dir_all(folder.data().join("many")).unwrap();
    for index in 0..MAX_ENTRIES {
        fs::write(folder.data().join(format!("many/{index}")), "").unwrap();
    }
    assert_eq!(
        folder.value(list("many")).as_array().map(Vec::len),
        Some(MAX_ENTRIES)
    );
    fs::write(folder.data().join("many/one-more"), "").unwrap();
    assert_eq!(folder.reason(list("many")), "tooManyEntries");
}

#[test]
fn a_write_replaces_the_file_whole_and_leaves_nothing_behind() {
    let folder = Folder::new();
    folder.value(write("farm/save.json", "old"));
    std::thread::scope(|scope| {
        for writer in 0..4 {
            let folder = &folder;
            scope.spawn(move || {
                for _ in 0..50 {
                    folder.value(write("farm/save.json", &writer.to_string().repeat(4096)));
                }
            });
        }
        for _ in 0..200 {
            let text = folder.value(read("farm/save.json"));
            let text = text.as_str().unwrap();
            assert!(
                text == "old"
                    || (text.len() == 4096 && text.bytes().all(|byte| byte == text.as_bytes()[0])),
                "read a torn file of {} bytes",
                text.len()
            );
        }
    });
    let left: Vec<_> = fs::read_dir(folder.data().join("farm"))
        .unwrap()
        .map(|item| item.unwrap().file_name())
        .collect();
    assert_eq!(left, ["save.json"]);
}

#[test]
fn lines_appended_from_several_tabs_stay_whole() {
    let folder = Folder::new();
    std::thread::scope(|scope| {
        for tab in 0..4 {
            let folder = &folder;
            scope.spawn(move || {
                for _ in 0..100 {
                    folder.value(append(
                        "log.txt",
                        &format!("{}\n", tab.to_string().repeat(200)),
                    ));
                }
            });
        }
    });
    let text = folder.value(read("log.txt"));
    let lines: Vec<&str> = text.as_str().unwrap().lines().collect();
    assert_eq!(lines.len(), 400);
    assert!(
        lines
            .iter()
            .all(|line| line.len() == 200 && line.bytes().all(|byte| byte == line.as_bytes()[0]))
    );
}

#[test]
fn a_link_placed_in_the_data_folder_is_followed() {
    let folder = Folder::new();
    let outside = folder.0.path().join("synced");
    fs::create_dir_all(outside.join("logs")).unwrap();
    fs::write(outside.join("save.json"), "old").unwrap();
    fs::create_dir_all(folder.data()).unwrap();
    std::os::unix::fs::symlink(outside.join("save.json"), folder.data().join("save.json")).unwrap();
    std::os::unix::fs::symlink(outside.join("logs"), folder.data().join("logs")).unwrap();

    assert_eq!(folder.value(read("save.json")), "old");
    folder.value(write("save.json", "new"));
    folder.value(append("logs/today.txt", "line\n"));
    assert_eq!(
        fs::read_to_string(outside.join("save.json")).unwrap(),
        "new"
    );
    assert_eq!(
        fs::read_to_string(outside.join("logs/today.txt")).unwrap(),
        "line\n"
    );
    assert_eq!(folder.value(stat("logs"))["kind"], "folder");

    std::os::unix::fs::symlink(outside.join("gone.json"), folder.data().join("gone.json")).unwrap();
    assert_eq!(folder.reason(write("gone.json", "x")), "io");
    assert!(folder.data().join("gone.json").is_symlink());
    assert!(!outside.join("gone.json").exists());
    folder.value(append("gone.json", "first"));
    assert!(folder.data().join("gone.json").is_symlink());
    assert_eq!(
        fs::read_to_string(outside.join("gone.json")).unwrap(),
        "first"
    );

    folder.value(remove("save.json"));
    assert_eq!(folder.value(read("save.json")), Value::Null);
    assert_eq!(
        fs::read_to_string(outside.join("save.json")).unwrap(),
        "new"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runs_calls_wait_for_each_other_but_not_for_another_runs() {
    let folder = Folder::new();
    let pipe = folder.pipe();

    let run = Arc::new(Queue::default());
    let serve = |queue: &Arc<Queue>, request: Request| {
        let (root, queue) = (folder.data(), queue.clone());
        tokio::spawn(async move { serve_in(&Handle::current(), root, &queue, request).await })
    };
    let blocked = serve(&run, read("pipe"));
    let reading = Folder::hold(&pipe);
    let waiting = serve(&run, write("mine.txt", "x"));
    let other = serve(&Arc::new(Queue::default()), write("theirs.txt", "x"));
    let theirs = other.await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let jumped_ahead = folder.data().join("mine.txt").exists();
    blocked.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let jumped_a_cancelled_call = folder.data().join("mine.txt").exists();
    drop(reading);

    assert_eq!(theirs["ok"], true);
    assert!(!jumped_ahead);
    assert!(!jumped_a_cancelled_call);
    assert_eq!(waiting.await.unwrap()["ok"], true);
    assert!(folder.data().join("mine.txt").exists());
}

#[test]
fn a_tab_closes_while_one_of_its_file_calls_is_stuck() {
    let folder = Folder::new();
    let pipe = folder.pipe();
    let workers = Builder::new_current_thread().build().unwrap();
    let tab = Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    let (handle, root) = (workers.handle().clone(), folder.data());
    let written = tab.block_on(serve_in(
        &handle,
        root.clone(),
        &Queue::default(),
        write("save.json", "{}"),
    ));
    assert_eq!(written["ok"], true);
    tab.spawn(async move { serve_in(&handle, root, &Queue::default(), read("pipe")).await });
    let reading = Folder::hold(&pipe);

    let (closed, closing) = mpsc::channel();
    thread::spawn(move || {
        drop(tab);
        let _ = closed.send(());
    });
    let closed = closing.recv_timeout(Duration::from_secs(2));
    drop(reading);

    assert!(closed.is_ok());
}

#[test]
fn an_append_through_a_link_reopens_a_replaced_file() {
    let folder = Folder::new();
    folder.value(write("save", "old"));
    let save = folder.data().join("save");
    fs::hard_link(&save, folder.data().join("original")).unwrap();
    std::os::unix::fs::symlink(&save, folder.data().join("alias")).unwrap();
    AFTER_LOCK.set(Some(Box::new(move || {
        data_file::write(&save, b"new").unwrap();
    })));

    folder.value(append("alias", "!"));

    assert_eq!(folder.value(read("save")), "new!");
    assert_eq!(folder.value(read("original")), "old");
}

#[test]
fn a_stalled_append_does_not_hold_up_a_neighbor() {
    let folder = Folder::new();
    folder.value(write("log", "a"));
    folder.value(write("save", "old"));
    let root = folder.data();
    AFTER_LOCK.set(Some(Box::new(move || {
        assert!(matches!(
            File::open(root.join("log")).unwrap().try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        let (done, committed) = mpsc::channel();
        let writer = thread::spawn(move || {
            let _ = done.send(serve_now(&root, write("save", "new")));
        });
        assert_eq!(
            committed.recv_timeout(Duration::from_secs(2)).unwrap()["ok"],
            true
        );
        writer.join().unwrap();
    })));
    folder.value(append("log", "b"));
    assert_eq!(folder.value(read("save")), "new");
}

#[test]
fn replacement_and_removal_wait_for_an_append_to_the_same_file() {
    for other in [write("save", "new"), remove("save")] {
        let folder = Folder::new();
        folder.value(write("save", "old"));
        let root = folder.data();
        let (locked, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let append = thread::spawn(move || {
            AFTER_LOCK.set(Some(Box::new(move || {
                locked.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(5)).unwrap();
            })));
            serve_now(&root, append("save", "!"))
        });
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let (entered, started) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let root = folder.data();
        let competing = thread::spawn(move || {
            entered.send(()).unwrap();
            finished.send(serve_now(&root, other)).unwrap();
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            done.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        release.send(()).unwrap();
        assert_eq!(append.join().unwrap()["ok"], true);
        assert_eq!(
            done.recv_timeout(Duration::from_secs(2)).unwrap()["ok"],
            true
        );
        competing.join().unwrap();
    }
}

#[test]
fn a_losing_creator_retries_under_the_append_lock_without_exclusive_rename() {
    for (request, expected) in [(append("save", "b"), "a!b"), (write("save", "new"), "new")] {
        let folder = Folder::new();
        let root = folder.data();
        let (staged, ready) = mpsc::channel();
        let (resume, resume_rx) = mpsc::channel();
        let (checking, checked) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let loser = thread::spawn(move || {
            NO_EXCLUSIVE_RENAME.set(Some(Box::new(move || {
                staged.send(()).unwrap();
                resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            })));
            AFTER_LOCK.set(Some(Box::new(move || checking.send(()).unwrap())));
            let reply = serve_now(&root, request);
            let _ = finished.send(());
            assert_eq!(reply["ok"], true, "{reply}");
        });

        // Both creators saw a missing file. Let the first append publish,
        // then resume the loser while another append owns that file.
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        NO_EXCLUSIVE_RENAME.set(Some(Box::new(|| {})));
        folder.value(append("save", "a"));
        AFTER_LOCK.set(Some(Box::new(move || {
            resume.send(()).unwrap();
            checked.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(matches!(
                done.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
        })));
        folder.value(append("save", "!"));
        loser.join().unwrap();
        assert_eq!(folder.value(read("save")), expected);
    }
}

#[test]
fn processes_with_different_temp_folders_share_the_creation_lock() {
    use std::{env, process::Command};

    const PARENT: &str = "MIRA_CREATION_TEST_FOLDER";
    if let Some(parent) = env::var_os(PARENT) {
        let file = mutation::creation_lock(Path::new(&parent)).unwrap();
        assert!(matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)));
        return;
    }

    let folder = tempfile::tempdir().unwrap();
    let parent = folder.path();
    let lock = mutation::creation_lock(parent).unwrap();
    assert_eq!(lock.metadata().unwrap().mode() & 0o077, 0);
    lock.lock().unwrap();
    let child = Command::new(env::current_exe().unwrap())
        .args(["--exact", thread::current().name().unwrap()])
        .env(PARENT, parent)
        .env("TMPDIR", parent)
        .env("HOME", parent)
        .status()
        .unwrap();
    assert!(child.success());
}

#[test]
fn concurrent_processes_keep_every_committed_increment() {
    use std::{env, process::Command};

    const CHILD_ROOT: &str = "MIRA_INCREMENT_TEST_ROOT";
    const INCREMENTS: usize = 100;
    if let Some(root) = env::var_os(CHILD_ROOT) {
        let root = Path::new(&root);
        for _ in 0..INCREMENTS {
            let committed = (0..=INCREMENTS).any(|_| {
                let snapshot = super::read::snapshot(root, "count").unwrap().unwrap();
                let count: usize = snapshot.text.parse().unwrap();
                let version = snapshot.version;
                let next = (count + 1).to_string();
                mutation::commit(root, "count", &next, Some(&version)).unwrap()
            });
            assert!(committed);
        }
        return;
    }

    let folder = Folder::new();
    folder.value(write("count", "0"));
    let start = || {
        Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(CHILD_ROOT, folder.data())
            .spawn()
            .unwrap()
    };
    let mut first = start();
    let mut second = start();
    let statuses = [first.wait().unwrap(), second.wait().unwrap()];
    assert!(statuses.iter().all(std::process::ExitStatus::success));
    assert_eq!(folder.value(read("count")), (2 * INCREMENTS).to_string());
}

#[test]
fn only_one_writer_can_commit_the_same_snapshot() {
    let folder = Folder::new();
    let path = "farm/save.json";
    fs::create_dir_all(folder.data().join("farm")).unwrap();
    std::os::unix::fs::symlink(folder.data().join("farm"), folder.data().join("alias")).unwrap();
    for _ in 0..3 {
        let snapshot = folder.value(Request::Snapshot { path: path.into() });
        let version = snapshot["version"].as_str();
        let ready = std::sync::Barrier::new(4);
        let winners = thread::scope(|scope| {
            let writers: Vec<_> = (0..4)
                .map(|i| {
                    let path = if i % 2 == 0 { path } else { "alias/save.json" }.to_owned();
                    let text = i.to_string();
                    let request = match version {
                        None => Request::Create { path, text },
                        Some(version) => Request::Commit {
                            path,
                            text,
                            version: Some(version.into()),
                        },
                    };
                    let ready = &ready;
                    let folder = &folder;
                    scope.spawn(move || {
                        ready.wait();
                        (folder.value(request) == true).then(|| i.to_string())
                    })
                })
                .collect();
            writers
                .into_iter()
                .filter_map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(winners.len(), 1);
        assert_eq!(folder.value(read(path)), winners[0]);
    }
}

#[test]
fn a_stale_update_cannot_undo_an_append_or_recreate_a_removed_file() {
    let folder = Folder::new();
    let path = "save.json";
    let update = || {
        let snapshot = folder.value(Request::Snapshot { path: path.into() });
        Request::Commit {
            path: path.into(),
            text: "2".into(),
            version: Some(snapshot["version"].as_str().unwrap().into()),
        }
    };
    folder.value(write(path, "1"));
    let stale = update();
    fs::hard_link(folder.data().join(path), folder.data().join("linked")).unwrap();
    folder.value(append("linked", "0"));
    assert_eq!(folder.value(stale), false);
    assert_eq!(folder.value(read(path)), "10");
    let stale = update();
    folder.value(remove(path));
    assert_eq!(folder.value(stale), false);
    assert_eq!(folder.value(read(path)), Value::Null);
}

#[test]
fn chunks_reach_past_the_whole_file_limit_and_reject_partial_characters() {
    let folder = Folder::new();
    folder.value(write("log", &"a".repeat(MAX_BYTES)));
    folder.value(append("log", "🌍"));
    assert_eq!(folder.reason(read("log")), "tooLarge");
    let chunk = |offset| Request::ReadChunk {
        path: "log".into(),
        offset,
        max_bytes: 4,
    };
    let end = MAX_BYTES as u64;
    assert_eq!(
        folder.value(chunk(end - 1)),
        json!({"text":"a","nextOffset":end,"eof":false})
    );
    assert_eq!(
        folder.value(chunk(end)),
        json!({"text":"🌍","nextOffset":end+4,"eof":true})
    );
    assert_eq!(folder.reason(chunk(end + 1)), "invalidUtf8");
}

#[test]
fn exclusive_creation_never_falls_back_to_a_replacing_rename() {
    let folder = Folder::new();
    for request in [
        Request::Create {
            path: "save".into(),
            text: "new".into(),
        },
        Request::Commit {
            path: "save".into(),
            text: "new".into(),
            version: None,
        },
    ] {
        NO_EXCLUSIVE_RENAME.set(Some(Box::new(|| {})));
        assert_eq!(folder.reason(request), "io");
        assert_eq!(folder.value(read("save")), Value::Null);
    }
}
