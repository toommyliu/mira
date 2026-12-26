use std::path::{Path, PathBuf};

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

pub(crate) fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}
