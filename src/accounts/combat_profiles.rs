use std::{fs, io, path::PathBuf, sync::Arc};

use gpui::{App, BorrowAppContext as _, Global};
use tokio::sync::watch;

use super::account_settings;
use crate::{
    data_file,
    domain::{
        profiles::{Issue, Profile, ProfileLibrary},
        same_name,
    },
};

pub(crate) struct CombatProfileStore {
    path: PathBuf,
    library: watch::Sender<Arc<ProfileLibrary>>,
    issues: Vec<Issue>,
    needs_backup: bool,
    moved: Vec<(String, Option<String>)>,
}

impl Global for CombatProfileStore {}

impl CombatProfileStore {
    pub(crate) fn open(path: PathBuf) -> Self {
        let mut needs_backup = false;
        let (library, issues) = fs::read(&path)
            .and_then(|bytes| ProfileLibrary::parse(&bytes).map_err(io::Error::other))
            .unwrap_or_else(|problem| {
                needs_backup = problem.kind() != io::ErrorKind::NotFound
                    && !data_file::set_aside(&path, &problem);
                (ProfileLibrary::default(), Vec::new())
            });
        for issue in &issues {
            tracing::warn!(profile = %issue.name, problem = %issue.problem, "skipped a combat profile");
        }
        if !issues.is_empty() {
            match data_file::copy_aside(&path).or_else(|_| data_file::move_aside(&path)) {
                Ok(backup) => {
                    tracing::warn!(backup = %backup.display(), "kept a copy of the combat profiles that couldn't all be read");
                    if let Err(error) = data_file::write(&path, &library.to_json()) {
                        tracing::warn!(%error, path = %path.display(), "couldn't save combat profiles");
                    }
                }
                Err(error) => {
                    needs_backup = true;
                    tracing::error!(%error, path = %path.display(), "couldn't keep a copy of the combat profiles");
                }
            }
        }
        Self {
            path,
            library: watch::Sender::new(Arc::new(library)),
            issues,
            needs_backup,
            moved: Vec::new(),
        }
    }

    fn write(&mut self, library: ProfileLibrary) -> io::Result<()> {
        if self.needs_backup {
            if self.path.try_exists()? {
                data_file::move_aside(&self.path)?;
            }
            self.needs_backup = false;
        }
        data_file::write(&self.path, &library.to_json())?;
        self.library.send_replace(Arc::new(library));
        Ok(())
    }

    pub(crate) fn moved_to(&self, name: &str) -> Option<Option<String>> {
        let mut current = Some(name.to_owned());
        let mut moved = false;
        for (from, to) in &self.moved {
            if current
                .as_deref()
                .is_some_and(|current| same_name(current, from))
            {
                current.clone_from(to);
                moved = true;
            }
        }
        moved.then_some(current)
    }
}

#[cfg(test)]
pub(crate) fn init(path: PathBuf, cx: &mut App) {
    cx.set_global(CombatProfileStore::open(path));
}

pub(crate) fn watch(cx: &App) -> watch::Receiver<Arc<ProfileLibrary>> {
    cx.global::<CombatProfileStore>().library.subscribe()
}

pub(crate) fn library(cx: &App) -> Arc<ProfileLibrary> {
    cx.global::<CombatProfileStore>().library.borrow().clone()
}

pub(crate) fn issues(cx: &App) -> &[Issue] {
    &cx.global::<CombatProfileStore>().issues
}

pub(crate) fn save(
    previous: Option<&str>,
    name: String,
    profile: Profile,
    cx: &mut App,
) -> io::Result<()> {
    let mut library = ProfileLibrary::clone(&cx.global::<CombatProfileStore>().library.borrow());
    library.put(previous, name.clone(), profile);
    let renamed = previous
        .filter(|previous| !same_name(previous, &name))
        .map(|previous| (previous.to_owned(), Some(name)));
    commit(library, renamed, cx)
}

pub(crate) fn delete(name: &str, cx: &mut App) -> io::Result<()> {
    let mut library = ProfileLibrary::clone(&cx.global::<CombatProfileStore>().library.borrow());
    library.remove(name);
    commit(library, Some((name.to_owned(), None)), cx)
}

fn commit(
    library: ProfileLibrary,
    moved: Option<(String, Option<String>)>,
    cx: &mut App,
) -> io::Result<()> {
    cx.update_global::<CombatProfileStore, _>(|store, _| store.write(library))?;
    if let Some((from, to)) = moved {
        account_settings::move_auto_attack_profile(&from, to.as_deref(), cx);
        cx.global_mut::<CombatProfileStore>().moved.push((from, to));
        cx.defer(|cx| cx.global_mut::<CombatProfileStore>().moved.clear());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data_file, test_support::scratch};

    #[test]
    fn saving_keeps_a_file_that_couldnt_be_read_in_full() {
        use std::os::unix::fs::PermissionsExt as _;
        let generic = serde_json::to_value(Profile::generic()).unwrap();
        let partly = serde_json::json!({
            "version": 1,
            "profiles": { "Kept": generic, "Broken": 5 },
        })
        .to_string();
        for (damaged, readable) in [("{ not json", &["New"][..]), (&partly, &["Kept", "New"])] {
            for locked in [false, true] {
                let folder = scratch("combat-profiles");
                let path = folder.join("combat-profiles.json");
                fs::write(&path, damaged).unwrap();
                if locked {
                    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
                }
                let mut store = CombatProfileStore::open(path.clone());
                fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
                assert_eq!(data_file::backed_up(&folder, damaged), !locked);
                if !locked && let Ok(bytes) = fs::read(&path) {
                    assert!(ProfileLibrary::parse(&bytes).unwrap().1.is_empty());
                }
                let mut library = ProfileLibrary::clone(&store.library.borrow());
                library.put(None, "New".into(), Profile::generic());
                store.write(library).unwrap();
                assert!(data_file::backed_up(&folder, damaged));
                let reopened = CombatProfileStore::open(path.clone());
                assert!(
                    reopened
                        .library
                        .borrow()
                        .names()
                        .eq(readable.iter().copied())
                );
                fs::remove_dir_all(folder).unwrap();
            }
        }
    }
}
