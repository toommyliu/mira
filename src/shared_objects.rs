use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use futures::future::{Shared, join_all};
use gpui::{App, Global, Task};
use tokio::sync::watch;

use crate::worker::final_saves;

const FOLDER: &str = "shared-objects";
const SEEDING: &str = ".shared-objects";

pub(crate) fn seed(data: &Path) -> PathBuf {
    data.join(FOLDER)
}

#[derive(Default)]
struct Folders(HashMap<PathBuf, Weak<Changes>>);

impl Global for Folders {}

#[derive(Default)]
struct Changes {
    closed: AtomicU64,
    latest: Mutex<HashMap<PathBuf, u64>>,
}

#[derive(Clone, Default)]
pub(crate) struct SaveOrder {
    folder: Arc<Changes>,
    closing: Arc<AtomicU64>,
}

impl SaveOrder {
    fn new(path: &Path, cx: &mut App) -> Self {
        let folders = &mut cx.default_global::<Folders>().0;
        folders.retain(|_, changes| changes.strong_count() > 0);
        let entry = folders.entry(path.to_owned()).or_default();
        let folder = entry.upgrade().unwrap_or_else(|| {
            let folder = Arc::new(Changes::default());
            *entry = Arc::downgrade(&folder);
            folder
        });
        Self {
            folder,
            closing: Arc::default(),
        }
    }

    pub(crate) fn close(&self) {
        self.publish_close(|| {});
    }

    fn publish_close(&self, between: impl FnOnce()) {
        // GPUI serializes closes. Pin this player's order before live writes
        // can see the next one, including writes racing this transition.
        let order = self.folder.closed.load(Ordering::SeqCst) + 1;
        self.closing.store(order, Ordering::SeqCst);
        between();
        self.folder.closed.store(order, Ordering::SeqCst);
    }

    pub(crate) fn commit(
        &self,
        path: &Path,
        write: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<bool> {
        let mut latest = self.folder.latest.lock().unwrap();
        // A live player may supersede any earlier close. A closing player keeps
        // its place even if Ruffle flushes its shared objects much later.
        let live = self.folder.closed.load(Ordering::SeqCst) + 1;
        let order = match self.closing.load(Ordering::SeqCst) {
            0 => live,
            closed => closed,
        };
        if latest.get(path).is_some_and(|saved| *saved > order) {
            return Ok(false);
        }
        write()?;
        if order > 1 {
            latest.insert(path.to_owned(), order);
        }
        Ok(true)
    }
}

pub(crate) struct PlayerStorage {
    pub(crate) writes: SaveOrder,
    pub(crate) folder: PathBuf,
    saves: Vec<Shared<Task<()>>>,
    seed: Option<Seed>,
}

struct Seed {
    source: PathBuf,
    character: PathBuf,
    saves: Vec<Shared<Task<()>>>,
}

impl PlayerStorage {
    pub(crate) fn new(source: PathBuf, character: Option<PathBuf>, cx: &mut App) -> Self {
        let folder = character.as_deref().map_or_else(|| source.clone(), seed);
        Self {
            writes: SaveOrder::new(&folder, cx),
            saves: final_saves(&folder, cx),
            folder,
            seed: character.map(|character| Seed {
                saves: final_saves(&source, cx),
                source,
                character,
            }),
        }
    }

    pub(crate) async fn open(
        self,
        mut running: watch::Receiver<()>,
    ) -> io::Result<Option<PathBuf>> {
        let ready = async {
            join_all(self.saves).await;
            if let Some(seed) = self.seed
                && !self.folder.try_exists()?
            {
                join_all(seed.saves).await;
                of_character(&seed.source, &seed.character)?;
            }
            Ok(Some(self.folder))
        };
        tokio::select! {
            biased;
            _ = running.changed() => Ok(None),
            result = ready => result,
        }
    }
}

fn of_character(seed: &Path, character: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(character)?;
    // Two players can start their first copy for the same character concurrently.
    let directory = fs::File::open(character)?;
    directory.lock()?;
    let folder = character.join(FOLDER);
    if folder.try_exists()? {
        return Ok(folder);
    }
    let seeding = character.join(SEEDING);
    remove(&seeding)?;
    copy(seed, &seeding)?;
    fs::rename(&seeding, &folder)?;
    Ok(folder)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    let entries = match fs::read_dir(from) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy(&entry.path(), &to.join(name))?;
        } else if kind.is_file() {
            fs::copy(entry.path(), to.join(name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::scratch;

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_write_during_close_cannot_supersede_the_players_own_final_save() {
        let folder = scratch("shared-objects-closing");
        let file = folder.join("options.sol");
        let player = SaveOrder::default();
        player.publish_close(|| {
            player.commit(&file, || fs::write(&file, "early")).unwrap();
        });
        assert_eq!(read(&file), "early");
        player.commit(&file, || fs::write(&file, "final")).unwrap();
        assert_eq!(read(&file), "final");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_character_starts_from_the_shared_settings_once() {
        let data = scratch("shared-objects-seed");
        let seed = seed(&data);
        let options = seed.join("localhost/AQLite_Data.sol");
        write(&options, "keybinds");
        write(&seed.join(".DS_Store"), "finder");
        let alice = data.join("characters/alice");
        write(
            &alice.join(".shared-objects/localhost/stale.sol"),
            "interrupted",
        );

        let folder = of_character(&seed, &alice).unwrap();
        assert_eq!(read(&folder.join("localhost/AQLite_Data.sol")), "keybinds");
        assert_eq!(names(&folder), ["localhost"]);
        assert_eq!(names(&folder.join("localhost")), ["AQLite_Data.sol"]);
        assert_eq!(names(&alice), ["shared-objects"]);

        write(&options, "changed later");
        write(&folder.join("localhost/AQLite_Data.sol"), "alice's own");
        let again = of_character(&seed, &alice).unwrap();
        assert_eq!(again, folder);
        assert_eq!(
            read(&again.join("localhost/AQLite_Data.sol")),
            "alice's own"
        );

        fs::remove_dir_all(&seed).unwrap();
        let bob = of_character(&seed, &data.join("characters/bob")).unwrap();
        assert!(names(&bob).is_empty());
        fs::remove_dir_all(data).unwrap();
    }

    #[gpui::test]
    async fn a_first_copy_waits_for_the_shared_players_final_save(cx: &mut gpui::TestAppContext) {
        use crate::worker::Worker;
        use futures::FutureExt as _;
        use std::{sync::mpsc, time::Duration};

        cx.executor().allow_parking();
        let data = scratch("closing-seed");
        let source = seed(&data);
        let options = source.join("options.sol");
        write(&options, "old");
        let existing = data.join("characters/alice");
        write(&seed(&existing).join("options.sol"), "own");
        let first = data.join("characters/bob");
        let (finish, pending) = mpsc::channel();
        let (active, closing) = watch::channel(());
        let (running, next) = watch::channel(());
        let (new, established) = cx.update(|cx| {
            Worker::spawn("player", move || {
                pending.recv_timeout(Duration::from_secs(5)).unwrap();
                write(&options, "saved");
            })
            .unwrap()
            .track((), Some((source.clone(), closing)), cx);
            drop(active);
            (
                PlayerStorage::new(source.clone(), Some(first.clone()), cx),
                PlayerStorage::new(source, Some(existing.clone()), cx),
            )
        });
        let opening = new.open(next);
        futures::pin_mut!(opening);
        assert!(futures::poll!(&mut opening).is_pending());
        assert!(!seed(&first).exists());
        let opened = established
            .open(running.subscribe())
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(opened, Some(seed(&existing)));
        finish.send(()).unwrap();
        let ready = opening.await.unwrap().unwrap();
        assert_eq!(read(&ready.join("options.sol")), "saved");
        fs::remove_dir_all(data).unwrap();
    }
}
