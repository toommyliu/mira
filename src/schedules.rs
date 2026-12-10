mod schedule;

use std::{collections::BTreeMap, path::PathBuf};

use self::schedule::Schedule;
use crate::data_file;

struct Store {
    path: PathBuf,
    schedules: BTreeMap<String, Schedule>,
}

impl Store {
    fn open(path: PathBuf) -> Self {
        let schedules = data_file::load_json(&path);
        Self { path, schedules }
    }

    fn save(&self) {
        if let Err(error) = data_file::write_json(&self.path, &self.schedules) {
            tracing::warn!(%error, path = %self.path.display(), "couldn't save the schedules");
        }
    }

    fn rename(&mut self, old: &str, name: &str) {
        if let Some(schedule) = self.schedules.remove(old) {
            self.schedules.insert(name.to_owned(), schedule);
            self.save();
        }
    }

    fn forget(&mut self, setup: &str) -> bool {
        let forgotten = self.schedules.remove(setup).is_some();
        if forgotten {
            self.save();
        }
        forgotten
    }
}

#[cfg(test)]
mod tests;
