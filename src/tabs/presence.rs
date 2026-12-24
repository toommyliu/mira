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
    ChooseServer,
    Online,
    Reconnecting,
    Disconnected { gave_up: bool },
    LoggedOut,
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
        self.live().is_some_and(|summary| {
            matches!(
                summary.login,
                Login::Disconnected { .. } | Login::LoggedOut | Login::Failed(_)
            )
        })
    }

    pub(crate) fn opened(&self) -> bool {
        matches!(self, Presence::Open(_) | Presence::Waiting(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MemberStatus {
    NeedsYou,
    Working,
    Idle,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Standing {
    pub(crate) status: Option<MemberStatus>,
    pub(crate) label: &'static str,
    pub(crate) done: bool,
}

impl Standing {
    const NEEDS_YOU: Self = Self::of(MemberStatus::NeedsYou, "Needs you");
    pub(crate) const QUEUED: Self = Self::of(MemberStatus::Working, "Queued");

    const fn of(status: MemberStatus, label: &'static str) -> Self {
        Self {
            status: Some(status),
            label,
            done: false,
        }
    }

    const fn done(self) -> Self {
        Self { done: true, ..self }
    }

    pub(crate) fn needs_you(self) -> bool {
        self.status == Some(MemberStatus::NeedsYou)
    }
}

impl Presence {
    pub(crate) fn standing(&self) -> Standing {
        match self {
            Presence::Open(summary) => summary.standing(),
            Presence::Waiting(_) => Standing::QUEUED,
            Presence::Unopened(_) => Standing::NEEDS_YOU,
            Presence::Closed(_) => Standing {
                status: None,
                label: "Not open",
                done: false,
            },
        }
    }
}

impl Summary {
    pub(crate) fn asking(&self) -> bool {
        self.script
            .shown
            .as_ref()
            .is_some_and(|script| script.phase == ScriptPhase::NeedsInput)
    }

    pub(crate) fn leading_script(&self) -> Option<&ScriptSummary> {
        let script = self.script.shown.as_ref()?;
        let leads = match self.login {
            _ if self.asking() => true,
            Login::Online => true,
            Login::LoggedOut => matches!(
                script.phase,
                ScriptPhase::Running | ScriptPhase::Stopping | ScriptPhase::Failed(_)
            ),
            _ => false,
        };
        leads.then_some(script)
    }

    pub(crate) fn standing(&self) -> Standing {
        use MemberStatus::{Idle, Working};
        if let Some(script) = self.leading_script() {
            return match script.phase {
                ScriptPhase::NeedsInput | ScriptPhase::Failed(_) => Standing::NEEDS_YOU,
                ScriptPhase::Queued => Standing::QUEUED,
                ScriptPhase::Held => Standing::of(Working, "Restarting"),
                ScriptPhase::Running => Standing::of(Working, "Running"),
                ScriptPhase::Stopping => Standing::of(Working, "Stopping"),
                ScriptPhase::Finished => Standing::of(Idle, "Done").done(),
                ScriptPhase::Stopped => Standing::of(Idle, "Stopped"),
                ScriptPhase::Loaded => Standing::of(Idle, "Online"),
            };
        }
        match self.login {
            Login::Loading(_) => Standing::of(Working, "Loading"),
            Login::LoggingIn { .. } | Login::Reconnecting => Standing::of(Working, "Logging in"),
            Login::ChooseServer
            | Login::Disconnected { .. }
            | Login::Failed(_)
            | Login::Broken(_) => Standing::NEEDS_YOU,
            Login::Online => Standing::of(Idle, "Online"),
            Login::LoggedOut => {
                let standing = Standing::of(Idle, "Not logged in");
                match &self.script.shown {
                    Some(script) if script.phase == ScriptPhase::Finished => standing.done(),
                    _ => standing,
                }
            }
        }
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
