use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use serde::{Deserialize, Serialize};

use super::queue::QueuedJobId;
use crate::{
    accounts::AccountId,
    data_file,
    script_inputs::Values,
    scripting::{Outcome, RunTerminal},
};

pub(crate) const RESUME_FILE: &str = "resume.json";
const RESUME_VERSION: u32 = 1;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResumeFile {
    version: u32,
    pub(crate) accounts: Vec<SavedPlan>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SavedPlan {
    pub(crate) account: AccountId,
    pub(crate) current: Option<SavedCurrentJob>,
    pub(crate) playing: bool,
    pub(crate) waiting: Vec<SavedQueuedJob>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SavedCurrentJob {
    pub(crate) script: PathBuf,
    pub(crate) values: Values,
    pub(crate) queued: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SavedQueuedJob {
    pub(crate) script: PathBuf,
    pub(crate) values: Option<Values>,
}

#[derive(Debug)]
pub(crate) enum ResumeReadError {
    File(io::Error),
    Malformed { line: usize, column: usize },
    Unsupported(u32),
    Invalid(&'static str),
}

impl fmt::Display for ResumeReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(error) => write!(f, "couldn't read the file: {error}"),
            Self::Malformed { line, column } => {
                write!(f, "malformed data at line {line} column {column}")
            }
            Self::Unsupported(version) => write!(f, "unsupported version {version}"),
            Self::Invalid(problem) => f.write_str(problem),
        }
    }
}

impl From<serde_json::Error> for ResumeReadError {
    // serde_json quotes the offending value in its message, which can be an input.
    fn from(error: serde_json::Error) -> Self {
        Self::Malformed {
            line: error.line(),
            column: error.column(),
        }
    }
}

impl ResumeFile {
    pub(crate) fn new(accounts: Vec<SavedPlan>) -> Self {
        Self {
            version: RESUME_VERSION,
            accounts,
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self, ResumeReadError> {
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }

        let Versioned { version } = serde_json::from_slice(bytes)?;
        if version != RESUME_VERSION {
            return Err(ResumeReadError::Unsupported(version));
        }
        let file: Self = serde_json::from_slice(bytes)?;
        let mut seen = std::collections::HashSet::new();
        for plan in &file.accounts {
            if plan.account.as_str().is_empty() {
                return Err(ResumeReadError::Invalid("an account has no name"));
            }
            if !seen.insert(&plan.account) {
                return Err(ResumeReadError::Invalid("an account is listed twice"));
            }
            let current = plan.current.iter().map(|job| &job.script);
            let mut scripts = current.chain(plan.waiting.iter().map(|job| &job.script));
            if scripts.any(|script| script.as_os_str().is_empty()) {
                return Err(ResumeReadError::Invalid("a job has no script"));
            }
            if !plan.restarts() {
                return Err(ResumeReadError::Invalid(
                    "an account has nothing to restart",
                ));
            }
        }
        Ok(file)
    }

    pub(crate) fn claim(data: &Path) -> Result<Option<Self>, ResumeReadError> {
        let claimed = data_file::claim(&data.join(RESUME_FILE)).map_err(ResumeReadError::File)?;
        let Some(claimed) = claimed else {
            return Ok(None);
        };
        let bytes = fs::read(claimed.path()).map_err(ResumeReadError::File)?;
        drop(claimed);
        Self::parse(&bytes).map(Some)
    }

    pub(crate) fn write(&self, data: &Path) -> io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        bytes.push(b'\n');
        data_file::write_secret(&data.join(RESUME_FILE), &bytes)
    }
}

impl SavedPlan {
    fn restarts(&self) -> bool {
        self.current.is_some() || (self.playing && !self.waiting.is_empty())
    }
}

#[derive(Clone)]
pub(crate) struct RestoredJob {
    pub(crate) id: QueuedJobId,
    pub(crate) script: PathBuf,
    pub(crate) values: Arc<Values>,
    pub(crate) queued: bool,
}

#[derive(Clone)]
pub(crate) struct RestoredRow {
    pub(crate) id: QueuedJobId,
    pub(crate) script: PathBuf,
    pub(crate) values: Option<Arc<Values>>,
}

#[derive(Clone)]
pub(crate) struct RestoredWork {
    pub(crate) current: Option<RestoredJob>,
    pub(crate) playing: bool,
    pub(crate) waiting: Vec<RestoredRow>,
}

impl From<SavedPlan> for RestoredWork {
    fn from(plan: SavedPlan) -> Self {
        Self {
            current: plan.current.map(|job| RestoredJob {
                id: QueuedJobId::next(),
                script: job.script,
                values: Arc::new(job.values),
                queued: job.queued,
            }),
            playing: plan.playing,
            waiting: plan
                .waiting
                .into_iter()
                .map(|job| RestoredRow {
                    id: QueuedJobId::next(),
                    script: job.script,
                    values: job.values.map(Arc::new),
                })
                .collect(),
        }
    }
}

impl RestoredWork {
    pub(crate) fn jobs(&self) -> impl Iterator<Item = (QueuedJobId, &Path)> {
        let current = self.current.iter().map(|job| (job.id, &*job.script));
        current.chain(self.waiting.iter().map(|job| (job.id, &*job.script)))
    }

    pub(super) fn capture(&self) -> CapturedWork {
        CapturedWork {
            schedule: None,
            current_is_step: false,
            current: self.current.as_ref().map_or(CapturedJob::None, |job| {
                CapturedJob::Restarts(SavedCurrentJob {
                    script: job.script.clone(),
                    values: (*job.values).clone(),
                    queued: job.queued,
                })
            }),
            playing: self.playing,
            waiting: self
                .waiting
                .iter()
                .map(|job| SavedQueuedJob {
                    script: job.script.clone(),
                    values: job.values.as_deref().cloned(),
                })
                .collect(),
        }
    }
}

pub(crate) type Terminal = Arc<OnceLock<RunTerminal>>;

#[cfg_attr(test, derive(Debug))]
pub(crate) enum CapturedJob {
    None,
    Restarts(SavedCurrentJob),
    Live { terminal: Terminal, then: AfterRun },
}

#[cfg_attr(test, derive(Debug))]
pub(crate) enum AfterRun {
    RestartIfShutDown(SavedCurrentJob),
    RestartIfStopped(SavedCurrentJob),
    Leave,
    Start(SavedCurrentJob),
}

#[cfg_attr(test, derive(Debug))]
pub(super) struct CapturedSchedule {
    pub playing: bool,
    pub steps: Vec<SavedQueuedJob>,
}

#[cfg_attr(test, derive(Debug))]
pub(crate) struct CapturedWork {
    pub(crate) current: CapturedJob,
    pub(super) current_is_step: bool,
    pub(super) schedule: Option<CapturedSchedule>,
    pub(crate) playing: bool,
    pub(crate) waiting: Vec<SavedQueuedJob>,
}

impl CapturedWork {
    pub(super) fn followed_by(mut self, later: Self) -> Self {
        if matches!(self.current, CapturedJob::None) {
            self.current = later.current;
            self.current_is_step = later.current_is_step;
        }
        if let Some(schedule) = later.schedule {
            match &mut self.schedule {
                Some(first) => first.steps.extend(schedule.steps),
                None => self.schedule = Some(schedule),
            }
        }
        self.playing |= later.playing;
        self.waiting.extend(later.waiting);
        self
    }

    pub(super) fn settle(self, account: AccountId) -> Option<SavedPlan> {
        let current = match self.current {
            CapturedJob::None => None,
            CapturedJob::Restarts(job) => Some(job),
            CapturedJob::Live { terminal, then } => {
                let RunTerminal { outcome, shutdown } = terminal.get()?;
                let stopped = match outcome {
                    Outcome::Exited { logout, close_tab } if *logout || *close_tab => return None,
                    outcome => *outcome == Outcome::Stopped,
                };
                match then {
                    AfterRun::RestartIfShutDown(job) => (stopped && *shutdown).then_some(job),
                    AfterRun::RestartIfStopped(job) => stopped.then_some(job),
                    AfterRun::Leave => None,
                    AfterRun::Start(job) => Some(job),
                }
            }
        };
        // A schedule can reach an account before its tab opens. Keep its steps
        // separate until all work for the account has been collected.
        let mut plan = SavedPlan {
            account,
            current,
            playing: self.playing,
            waiting: self.waiting,
        };
        if let Some(mut schedule) = self.schedule {
            if !self.current_is_step {
                plan.current = None;
            }
            if plan.playing {
                schedule.steps.extend(plan.waiting);
            }
            plan.playing = schedule.playing;
            plan.waiting = schedule.steps;
        }
        plan.restarts().then_some(plan)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use serde_json::json;

    use super::*;

    fn parse(value: serde_json::Value) -> Result<ResumeFile, ResumeReadError> {
        ResumeFile::parse(&serde_json::to_vec(&value).unwrap())
    }

    fn plan(account: &str) -> serde_json::Value {
        json!({
            "account": account,
            "current": { "script": "/farm.ts", "values": { "quantity": 20 }, "queued": true },
            "playing": true,
            "waiting": [
                { "script": "/farm.ts", "values": { "quantity": 50 } },
                { "script": "/boss.cs", "values": null },
            ],
        })
    }

    #[test]
    fn a_plan_survives_the_file_and_can_be_claimed_only_once() {
        let folder = tempfile::tempdir().unwrap();
        assert!(ResumeFile::claim(folder.path()).unwrap().is_none());
        let file = parse(json!({ "version": 1, "accounts": [plan("Main"), plan("alt")] })).unwrap();
        assert_eq!(file.accounts[0].account, AccountId::of("main"));
        file.write(folder.path()).unwrap();
        let mode = fs::metadata(folder.path().join(RESUME_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        assert_eq!(ResumeFile::claim(folder.path()).unwrap(), Some(file));
        assert!(ResumeFile::claim(folder.path()).unwrap().is_none());
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn damaged_and_unsupported_files_are_deleted_without_quoting_an_input() {
        let folder = tempfile::tempdir().unwrap();
        let mut secret = plan("main");
        secret["current"]["queued"] = json!("hunter2");
        for contents in [
            "{ not json".to_owned(),
            json!({ "version": 2, "accounts": [], "added": true }).to_string(),
            json!({ "version": 1, "accounts": [secret] }).to_string(),
        ] {
            fs::write(folder.path().join(RESUME_FILE), contents).unwrap();
            let error = ResumeFile::claim(folder.path()).unwrap_err();
            assert!(!format!("{error} {error:?}").contains("hunter2"));
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_plan_with_anything_unexpected_is_rejected() {
        let with = |edit: fn(&mut serde_json::Value)| {
            let mut plan = plan("main");
            edit(&mut plan);
            json!({ "version": 1, "accounts": [plan] })
        };
        for rejected in [
            json!({ "accounts": [] }),
            json!({ "version": 1 }),
            json!({ "version": 1, "accounts": [], "extra": 1 }),
            json!({ "version": 1, "accounts": [plan("main"), plan("MAIN")] }),
            with(|plan| plan["account"] = json!("")),
            with(|plan| plan["password"] = json!("x")),
            with(|plan| plan["current"]["script"] = json!("")),
            with(|plan| plan["current"]["extra"] = json!(1)),
            with(|plan| plan["waiting"][1]["script"] = json!("")),
            with(|plan| {
                plan["current"] = json!(null);
                plan["playing"] = json!(false);
            }),
            with(|plan| {
                plan["current"] = json!(null);
                plan["waiting"] = json!([]);
            }),
        ] {
            assert!(parse(rejected.clone()).is_err(), "{rejected}");
        }
        assert!(parse(with(|plan| plan["playing"] = json!(false))).is_ok());
        assert!(parse(with(|plan| plan["current"] = json!(null))).is_ok());
    }
}
