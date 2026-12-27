use std::path::{Path, PathBuf};

use super::{Failure, Reason};

pub(super) const MAX_PATH_BYTES: usize = 1_024;
pub(super) const MAX_NAME_BYTES: usize = 255;

pub(super) fn locate(root: &Path, verb: &str, path: &str) -> Result<PathBuf, Failure> {
    let problem = if path.is_empty() {
        "the path is empty"
    } else if path.len() > MAX_PATH_BYTES {
        "the path is longer than 1,024 bytes"
    } else if path.starts_with('/') {
        "paths start inside the data folder, not at /"
    } else if path.contains('\\') {
        "folders are separated with /, not \\"
    } else if path.contains('\0') {
        "the path has a NUL character"
    } else if path.split('/').any(str::is_empty) {
        "the path has an empty name"
    } else if path.split('/').any(|name| name == "..") {
        "paths can't leave the data folder"
    } else if path.split('/').any(|name| name.starts_with('.')) {
        "names can't start with a dot"
    } else if path.split('/').any(|name| name.len() > MAX_NAME_BYTES) {
        "a name in the path is longer than 255 bytes"
    } else {
        return Ok(root.join(path));
    };
    Err(Failure::new(Reason::InvalidPath, verb, path, problem))
}
