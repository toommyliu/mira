#[cfg(test)]
use std::time::Instant;
use std::{path::Path, sync::Arc};

use super::{
    jobs::{Queue, ScriptPhase, ScriptStatus, ScriptSummary},
    queue::QueuedJobId,
    script_catalog,
};
use crate::accounts::setups::SetupId;
use gpui::{App, SharedString};

#[derive(Clone)]
pub(crate) enum Home {
    Shared,
    Setup { id: SetupId, name: SharedString },
}

impl Home {
    pub(crate) fn setup(&self) -> Option<SetupId> {
        match self {
            Home::Shared => None,
            Home::Setup { id, .. } => Some(*id),
        }
    }

    pub(crate) fn name(&self) -> Option<&SharedString> {
        match self {
            Home::Shared => None,
            Home::Setup { name, .. } => Some(name),
        }
    }

    pub(crate) fn title(&self) -> SharedString {
        self.name().cloned().unwrap_or_else(|| "Mira".into())
    }
}

pub(crate) enum TabSummaryChanged {
    State,
    Activity,
}

pub(crate) struct PresenceChanged;

pub(crate) struct PlayerIdentified(pub(crate) String);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Login {
    Loading(Option<u8>),
    LoggingIn { attempt: u32, of: u32 },
    Retrying { attempt: u32, of: u32 },
    ChooseServer,
    Online,
    Reconnecting,
    Disconnected,
    Failed(SharedString),
    Broken(SharedString),
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct Place {
    pub(crate) server: Option<SharedString>,
    pub(crate) area: Option<SharedString>,
    pub(crate) cell: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct Character {
    pub(crate) level: Option<u32>,
    pub(crate) class: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptState {
    pub(crate) name: SharedString,
    pub(crate) shown: ScriptSummary,
}

impl ScriptState {
    pub(crate) fn queued(entry: &Path, cx: &App) -> Self {
        Self {
            name: script_catalog::name(entry, cx),
            shown: ScriptSummary {
                entry: entry.to_path_buf(),
                phase: ScriptPhase::Queued,
                since: None,
            },
        }
    }
}

#[cfg(test)]
impl ScriptState {
    pub(crate) fn test(entry: &str, phase: ScriptPhase, since: Option<Instant>) -> Self {
        Self {
            name: crate::scripting::catalog::file_name(Path::new(entry)).into(),
            shown: ScriptSummary {
                entry: entry.into(),
                phase,
                since,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Summary {
    pub(crate) login: Login,
    pub(crate) place: Option<Place>,
    pub(crate) character: Option<Character>,
    pub(crate) script: Arc<ScriptStatus>,
    pub(crate) name: Option<SharedString>,
    pub(crate) activity: Option<SharedString>,
}

#[cfg(test)]
impl Summary {
    pub(crate) fn test(login: Login, script: Option<ScriptState>) -> Self {
        let (name, status) = match script {
            Some(ScriptState { name, shown }) => (
                Some(name),
                ScriptStatus::showing(shown.entry, shown.phase, shown.since),
            ),
            None => (None, ScriptStatus::default()),
        };
        Self {
            login,
            place: None,
            character: None,
            script: Arc::new(status),
            activity: None,
            name,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Presence {
    Open(Summary),
    Waiting(Waits),
    Unopened(SharedString),
    Closed(Option<ScriptState>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Waits {
    ToOpen(Option<QueuedLaunch>),
    ToLogIn(Summary),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct QueuedLaunch {
    pub(crate) script: ScriptState,
    pub(crate) waiting: usize,
    ends: [QueuedJobId; 2],
}

impl QueuedLaunch {
    pub(super) fn read(queue: &Queue, cx: &App) -> Option<Self> {
        Some(Self {
            script: ScriptState::queued(queue.next()?, cx),
            waiting: queue.waiting_len(),
            ends: queue.ends()?,
        })
    }
}

#[cfg(test)]
impl Waits {
    pub(crate) fn to_open(script: ScriptState) -> Self {
        Self::ToOpen(Some(QueuedLaunch {
            script,
            waiting: 1,
            ends: [QueuedJobId::next(); 2],
        }))
    }
}

impl Waits {
    pub(crate) fn queued(&self) -> Option<(&SharedString, &Path)> {
        match self {
            Waits::ToOpen(launch) => {
                let script = &launch.as_ref()?.script;
                Some((&script.name, &script.shown.entry))
            }
            Waits::ToLogIn(summary) => {
                let script = summary.script.shown.as_ref()?;
                let name = summary.name.as_ref()?;
                (script.phase == ScriptPhase::Queued).then_some((name, script.entry.as_path()))
            }
        }
    }
}

impl Presence {
    pub(crate) fn live(&self) -> Option<&Summary> {
        match self {
            Presence::Open(summary) | Presence::Waiting(Waits::ToLogIn(summary)) => Some(summary),
            _ => None,
        }
    }

    pub(crate) fn running(&self) -> Option<&Path> {
        let script = &self.live()?.script;
        let shown = script.shown.as_ref().filter(|_| script.engaged)?;
        Some(&shown.entry)
    }

    pub(crate) fn busy_with(&self) -> Option<&Path> {
        let script = &self.live()?.script;
        let shown = script.shown.as_ref().filter(|_| script.keeps)?;
        Some(&shown.entry)
    }

    pub(crate) fn queued(&self) -> Option<&Path> {
        if let Presence::Waiting(Waits::ToOpen(Some(launch))) = self {
            return Some(&launch.script.shown.entry);
        }
        let script = &self.live()?.script;
        let stoppable = script.can_stop && !script.engaged;
        let shown = script.shown.as_ref().filter(|_| stoppable)?;
        Some(&shown.entry)
    }

    pub(crate) fn has_work(&self) -> bool {
        self.busy_with().is_some()
            || self.queued().is_some()
            || self
                .live()
                .is_some_and(|summary| summary.script.waiting > 0)
    }

    pub(crate) fn mid_run(&self) -> bool {
        self.live().is_some_and(|summary| summary.script.live)
    }

    pub(crate) fn broken(&self) -> bool {
        self.live()
            .is_some_and(|tab| matches!(tab.login, Login::Broken(_)))
    }

    pub(crate) fn signed_out(&self) -> bool {
        self.live()
            .is_some_and(|summary| matches!(summary.login, Login::Disconnected | Login::Failed(_)))
    }

    pub(crate) fn opened(&self) -> bool {
        matches!(self, Presence::Open(_) | Presence::Waiting(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MemberStatus {
    NotOpen,
    Starting,
    Running,
    Idle,
    NeedsYou,
    Failed,
    Done,
}

impl MemberStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            MemberStatus::NotOpen => "Not open",
            MemberStatus::Starting => "Starting",
            MemberStatus::Running => "Running",
            MemberStatus::Idle => "Idle",
            MemberStatus::NeedsYou => "Needs you",
            MemberStatus::Failed => "Failed",
            MemberStatus::Done => "Done",
        }
    }

    pub(crate) fn needs_you(self) -> bool {
        matches!(self, MemberStatus::NeedsYou | MemberStatus::Failed)
    }
}

pub(crate) fn status(presence: &Presence) -> MemberStatus {
    match presence {
        Presence::Waiting(_) => MemberStatus::Starting,
        Presence::Unopened(_) => MemberStatus::Failed,
        Presence::Closed(_) => MemberStatus::NotOpen,
        Presence::Open(summary) => open_status(summary),
    }
}

pub(crate) fn open_status(summary: &Summary) -> MemberStatus {
    match &summary.login {
        Login::Loading(_)
        | Login::LoggingIn { .. }
        | Login::Retrying { .. }
        | Login::Reconnecting => MemberStatus::Starting,
        Login::ChooseServer | Login::Disconnected => MemberStatus::NeedsYou,
        Login::Failed(_) | Login::Broken(_) => MemberStatus::Failed,
        Login::Online => match summary.script.shown.as_ref().map(|script| &script.phase) {
            Some(ScriptPhase::Starting | ScriptPhase::Running | ScriptPhase::Stopping) => {
                MemberStatus::Running
            }
            Some(ScriptPhase::Asking | ScriptPhase::NeedsInput) => MemberStatus::NeedsYou,
            Some(ScriptPhase::Failed(_) | ScriptPhase::Killed(_)) => MemberStatus::Failed,
            Some(ScriptPhase::Queued | ScriptPhase::Held) => MemberStatus::Starting,
            Some(ScriptPhase::Finished | ScriptPhase::Exited) => MemberStatus::Done,
            Some(ScriptPhase::Loaded | ScriptPhase::Stopped) | None => MemberStatus::Idle,
        },
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub(crate) fn online(entry: &str, phase: ScriptPhase) -> Presence {
        let script = ScriptState::test(entry, phase, None);
        Presence::Open(Summary::test(Login::Online, Some(script)))
    }

    pub(crate) fn queued(entry: &str) -> ScriptState {
        ScriptState::test(entry, ScriptPhase::Queued, None)
    }

    pub(crate) fn signing_in(login: Login) -> Presence {
        Presence::Open(Summary::test(login, None))
    }
}
