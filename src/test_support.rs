use std::path::{Path, PathBuf};

use crate::domain::world::Location;

pub(crate) fn scratch(name: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("mira-{name}-"))
        .tempdir()
        .expect("create a test directory")
        .keep()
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

pub(crate) fn located(map: &str) -> Location {
    Location {
        map: map.into(),
        room: None,
        house: None,
        cell: "Enter".into(),
        pad: "Spawn".into(),
    }
}
