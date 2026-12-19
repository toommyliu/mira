use std::path::PathBuf;

pub(crate) fn scratch(name: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("mira-{name}-"))
        .tempdir()
        .expect("create a test directory")
        .keep()
}
