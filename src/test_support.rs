use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};

pub(crate) fn scratch(name: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("mira-{name}-"))
        .tempdir()
        .expect("create a test directory")
        .keep()
}

pub(crate) fn located(map: &str) -> crate::domain::world::Location {
    crate::domain::world::Location {
        map: map.into(),
        room: None,
        house: None,
        cell: "Enter".into(),
        pad: "Spawn".into(),
    }
}

// Skua's runtime and home are process-wide, so a test that sets them runs alone in a child process.
pub(crate) fn in_own_process() -> bool {
    const CHILD: &str = "MIRA_TEST_OWN_PROCESS";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--include-ignored",
            "--exact",
            std::thread::current().name().unwrap(),
        ])
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(status.success());
    false
}

pub(crate) fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

pub(crate) fn press(cx: &mut VisualTestContext, keys: &'static str) {
    for key in keys.split(' ') {
        cx.simulate_keystrokes(key);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
    }
}

pub(crate) fn accessibility_tree(cx: &mut VisualTestContext) -> serde_json::Value {
    let tree = cx.update(|window, _| window.debug_a11y_tree_json());
    serde_json::from_str(&tree.unwrap()).unwrap()
}

pub(crate) fn screen(cx: &mut VisualTestContext) -> String {
    cx.run_until_parked();
    cx.update(|window, _| window.debug_a11y_tree_json())
        .unwrap()
}

pub(crate) fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

pub(crate) fn held(cx: &mut VisualTestContext, key: &'static str) {
    let keystroke = Keystroke::parse(key).unwrap();
    for _ in 0..3 {
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: true,
            prefer_character_input: false,
        });
    }
    cx.simulate_event(KeyUpEvent { keystroke });
}

#[track_caller]
pub(crate) fn until(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    for _ in 0..1000 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the wait timed out");
}
