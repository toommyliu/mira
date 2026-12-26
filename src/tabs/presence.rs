#[cfg(test)]
use std::time::Instant;
use std::{path::Path, sync::Arc};

use super::{
    jobs::{ScriptPhase, ScriptStatus, ScriptSummary, ScriptTime},
    launches::Launch,
    queue::QueuedJobId,
    script_catalog,
};
use crate::{accounts::setups::SetupId, automation::auto_relogin::Relogin};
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
    Joining,
    Online,
    Reconnecting,
    Disconnected(Relogin),
    LoggedOut,
    Failed(SharedString),
    Broken(SharedString),
}

impl Login {
    pub(crate) fn with_script(self, script: &ScriptStatus) -> Self {
        let unfinished = script
            .shown
            .as_ref()
            .is_some_and(|shown| shown.phase.unfinished());
        match self {
            Login::Disconnected(Relogin::Off | Relogin::On) if !unfinished => Login::LoggedOut,
            login => login,
        }
    }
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
            shown: ScriptSummary::new(entry, ScriptPhase::Queued, None),
        }
    }
}

#[cfg(test)]
impl ScriptState {
    pub(crate) fn test(entry: &str, phase: ScriptPhase, since: Option<Instant>) -> Self {
        Self {
            name: crate::scripting::catalog::file_name(Path::new(entry)).into(),
            shown: ScriptSummary::new(entry, phase, since.map(super::jobs::ScriptTimestamp::test)),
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
            Some(ScriptState { name, shown }) => (Some(name), ScriptStatus::of(shown)),
            None => (None, ScriptStatus::default()),
        };
        Self {
            login: login.with_script(&status),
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

#[derive(Clone, Copy)]
pub(crate) struct ScriptFact<'a> {
    pub(crate) name: &'a SharedString,
    pub(crate) shown: &'a ScriptSummary,
    pub(crate) time: Option<ScriptTime>,
    pub(crate) activity: Option<&'a SharedString>,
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
    pub(super) fn read(launch: &Launch, cx: &App) -> Option<Self> {
        let (first, script) = launch.jobs().next()?;
        let last = launch.jobs().last()?.0;
        Some(Self {
            script: ScriptState::queued(script, cx),
            waiting: launch.jobs().count(),
            ends: [first, last],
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
    pub(crate) fn script_fact(&self) -> Option<ScriptFact<'_>> {
        let (name, shown, time) = match self {
            Self::Open(summary) => return summary.script_fact(),
            Self::Waiting(Waits::ToLogIn(summary)) => {
                let shown = summary
                    .script
                    .shown
                    .as_ref()
                    .filter(|s| s.phase.unfinished())?;
                (summary.name.as_ref()?, shown, None)
            }
            Self::Waiting(Waits::ToOpen(launch)) => {
                let script = &launch.as_ref()?.script;
                (&script.name, &script.shown, None)
            }
            Self::Closed(last) => {
                let last = last.as_ref()?;
                (&last.name, &last.shown, last.shown.time())
            }
            Self::Unopened(_) => return None,
        };
        Some(ScriptFact {
            name,
            shown,
            time,
            activity: None,
        })
    }

    pub(crate) fn step(&self) -> Option<SharedString> {
        match self {
            Self::Open(summary) => summary.step(),
            Self::Waiting(_) => Some(QUEUED.into()),
            Self::Unopened(_) | Self::Closed(_) => None,
        }
    }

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

    pub(crate) fn running_or_queued(&self) -> Option<&Path> {
        self.running().or_else(|| self.queued())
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
                Login::Disconnected(_) | Login::LoggedOut | Login::Failed(_)
            )
        })
    }

    pub(crate) fn opened(&self) -> bool {
        matches!(self, Presence::Open(_) | Presence::Waiting(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Standing {
    NeedsYou,
    Starting,
    Running,
    Done,
    Idle,
    Offline,
}

impl Standing {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Standing::NeedsYou => "Needs you",
            Standing::Starting => "Starting",
            Standing::Running => "Running",
            Standing::Done => "Done",
            Standing::Idle => "Idle",
            Standing::Offline => "Offline",
        }
    }

    pub(crate) fn needs_you(self) -> bool {
        self == Standing::NeedsYou
    }

    pub(crate) fn working(self) -> bool {
        matches!(self, Standing::Starting | Standing::Running)
    }
}

impl Presence {
    pub(crate) fn standing(&self) -> Standing {
        match self {
            Presence::Open(summary) => summary.standing(),
            Presence::Waiting(_) => Standing::Starting,
            Presence::Unopened(_) => Standing::NeedsYou,
            Presence::Closed(_) => Standing::Offline,
        }
    }
}

pub(crate) const QUEUED: &str = "Queued";
pub(crate) const NOT_LOGGED_IN: &str = "Not logged in";

impl Summary {
    pub(crate) fn into_presence(self, queued_for_login: bool) -> Presence {
        if queued_for_login && !self.asking() {
            Presence::Waiting(Waits::ToLogIn(self))
        } else {
            Presence::Open(self)
        }
    }

    pub(crate) fn script_fact(&self) -> Option<ScriptFact<'_>> {
        let leading = self.leading_script();
        Some(ScriptFact {
            name: self.name.as_ref()?,
            shown: self.script.shown.as_ref()?,
            time: leading.and_then(ScriptSummary::time),
            activity: self
                .activity
                .as_ref()
                .filter(|_| leading.is_some_and(|script| script.phase == ScriptPhase::Running)),
        })
    }

    pub(crate) fn step(&self) -> Option<SharedString> {
        if let Some(script) = self.leading_script() {
            return match script.phase {
                ScriptPhase::Queued => Some(QUEUED.into()),
                ScriptPhase::Held => Some("Waiting to restart".into()),
                ScriptPhase::Stopping => Some("Stopping".into()),
                ScriptPhase::Finished if self.login == Login::LoggedOut => {
                    Some(NOT_LOGGED_IN.into())
                }
                _ => None,
            };
        }
        match self.login {
            Login::Loading(_) => Some("Loading".into()),
            Login::LoggingIn { attempt, of } if attempt > 1 => {
                Some(format!("Logging in, attempt {attempt} of {of}").into())
            }
            Login::LoggingIn { .. } | Login::Joining => Some("Logging in".into()),
            Login::Reconnecting => Some("Lost connection, logging back in".into()),
            Login::LoggedOut => Some(NOT_LOGGED_IN.into()),
            _ => None,
        }
    }

    pub(crate) fn asking(&self) -> bool {
        self.script
            .shown
            .as_ref()
            .is_some_and(|script| script.phase == ScriptPhase::NeedsInput)
    }

    pub(crate) fn leading_script(&self) -> Option<&ScriptSummary> {
        let script = self.script.shown.as_ref()?;
        let leads = match self.login {
            Login::ChooseServer | Login::Disconnected(_) | Login::Failed(_) | Login::Broken(_) => {
                false
            }
            _ if self.asking() => true,
            Login::Online => true,
            Login::LoggedOut => matches!(
                script.phase,
                ScriptPhase::Running
                    | ScriptPhase::Stopping
                    | ScriptPhase::Finished
                    | ScriptPhase::Failed(_)
            ),
            _ => false,
        };
        leads.then_some(script)
    }

    pub(crate) fn standing(&self) -> Standing {
        if let Some(script) = self.leading_script() {
            return match script.phase {
                ScriptPhase::NeedsInput | ScriptPhase::Failed(_) => Standing::NeedsYou,
                ScriptPhase::Queued | ScriptPhase::Held => Standing::Starting,
                ScriptPhase::Running | ScriptPhase::Stopping => Standing::Running,
                ScriptPhase::Finished => Standing::Done,
                ScriptPhase::Stopped | ScriptPhase::Loaded => Standing::Idle,
            };
        }
        match self.login {
            Login::Loading(_) | Login::LoggingIn { .. } | Login::Joining | Login::Reconnecting => {
                Standing::Starting
            }
            Login::ChooseServer | Login::Disconnected(_) | Login::Failed(_) | Login::Broken(_) => {
                Standing::NeedsYou
            }
            Login::Online => Standing::Idle,
            Login::LoggedOut => Standing::Offline,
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
