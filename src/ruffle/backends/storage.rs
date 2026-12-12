use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use ruffle_core::backend::storage::StorageBackend;

use crate::shared_objects::SaveOrder;

static WRITES: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Storage {
    folder: PathBuf,
    writes: SaveOrder,
}

impl Storage {
    pub(crate) fn new(folder: PathBuf, writes: SaveOrder) -> Self {
        Self { folder, writes }
    }

    fn path_of(&self, name: &str) -> Option<PathBuf> {
        Path::new(name)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
            .then(|| self.folder.join(format!("{name}.sol")))
    }
}

impl StorageBackend for Storage {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        let path = self.path_of(name)?;
        match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, path = %path.display(), "couldn't read a shared object");
                }
                None
            }
        }
    }

    fn put(&mut self, name: &str, value: &[u8]) -> bool {
        let Some(path) = self.path_of(name) else {
            return false;
        };
        match replace(&path, value, &self.writes) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "couldn't save a shared object");
                false
            }
        }
    }

    fn remove_key(&mut self, name: &str) {
        if let Some(path) = self.path_of(name) {
            let _ = self.writes.commit(&path, || match fs::remove_file(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            });
        }
    }
}

fn replace(path: &Path, value: &[u8], writes: &SaveOrder) -> io::Result<()> {
    let (Some(folder), Some(file)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    fs::create_dir_all(folder)?;
    let temporary = folder.join(format!(
        ".{}.{}.{}.tmp",
        file.to_string_lossy(),
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let renamed = fs::write(&temporary, value)
        .and_then(|()| writes.commit(path, || fs::rename(&temporary, path)));
    if !matches!(renamed, Ok(true)) {
        let _ = fs::remove_file(&temporary);
    }
    renamed.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_folder() -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        std::env::temp_dir().join(format!("mira-storage-{:x}", u64::from_ne_bytes(random)))
    }

    #[gpui::test]
    fn a_delayed_final_save_cannot_overwrite_a_later_close(cx: &mut gpui::TestAppContext) {
        use crate::{ruffle::Runtime, shared_objects::PlayerStorage};

        let folder = temporary_folder();
        let player = || {
            let storage = cx.update(|cx| PlayerStorage::new(folder.clone(), None, cx));
            let (mut session, _) = Runtime::observed();
            session.writes = storage.writes.clone();
            (session, Storage::new(storage.folder, storage.writes))
        };
        let (mut first, mut delayed) = player();
        let (mut second, mut newer) = player();
        assert!(delayed.put("options", b"old"));
        assert!(delayed.put("removed", b"old"));
        first.stop();
        assert!(newer.put("live", b"live"));
        second.stop();
        assert!(newer.put("options", b"saved"));
        newer.remove_key("removed");
        drop(newer);

        assert!(delayed.put("options", b"stale"));
        assert!(delayed.put("removed", b"stale"));
        delayed.remove_key("live");
        assert!(delayed.put("unique", b"first"));
        assert_eq!(delayed.get("options").unwrap(), b"saved");
        assert_eq!(delayed.get("live").unwrap(), b"live");
        assert!(delayed.get("removed").is_none());
        assert_eq!(delayed.get("unique").unwrap(), b"first");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn players_sharing_a_folder_never_read_a_partial_save() {
        let folder = temporary_folder();
        let old = vec![1; 256 * 1024];
        let new = vec![2; 128 * 1024];
        let mut writer = Storage::new(folder.clone(), SaveOrder::default());
        assert!(writer.put("localhost/AQLite_Data", &old));
        let reader = Storage::new(folder.clone(), SaveOrder::default());
        std::thread::scope(|scope| {
            let (old, new) = (&old, &new);
            scope.spawn(move || {
                for round in 0..200 {
                    let value = if round % 2 == 0 { new } else { old };
                    assert!(writer.put("localhost/AQLite_Data", value));
                }
            });
            for _ in 0..2000 {
                let read = reader.get("localhost/AQLite_Data").unwrap();
                assert!(read == *old || read == *new, "read {} bytes", read.len());
            }
        });
        let names: Vec<_> = fs::read_dir(folder.join("localhost"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["AQLite_Data.sol"]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn names_that_leave_the_folder_are_refused() {
        let folder = temporary_folder();
        let mut storage = Storage::new(folder.join("default"), SaveOrder::default());
        for name in ["../escaped", "/escaped", "localhost/../../escaped"] {
            assert!(!storage.put(name, b"data"), "{name}");
            assert_eq!(storage.get(name), None, "{name}");
        }
        assert!(!folder.join("escaped.sol").exists());
        assert!(!folder.exists());
    }
}
