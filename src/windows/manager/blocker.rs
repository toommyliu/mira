use std::{path::PathBuf, sync::Arc};

use gpui::SharedString;
use mira_ui::Tone;

use crate::{
    scripting::DialogRequest,
    tabs::{
        access::TabSummary,
        dialogs::ActiveDialog,
        jobs::ScriptPhase,
        presence::{Login, Presence},
    },
};

#[derive(Clone, PartialEq)]
pub(super) enum Blocker {
    Prompt(Option<Arc<ActiveDialog>>),
    MissingInput(PathBuf),
    ChooseServer,
    Disconnected,
    LoginFailed(SharedString),
    PlayerStopped(SharedString),
    ScriptFailed(SharedString),
    Unopened(SharedString),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Fix {
    Answer,
    SetInputs,
    Connect,
    LogIn,
    EditLogin,
    CloseTab,
    Restart,
    TryAgain,
}

impl Fix {
    pub(super) fn label(self) -> &'static str {
        match self {
            Fix::Answer => "Answer",
            Fix::SetInputs => "Set inputs",
            Fix::Connect => "Connect",
            Fix::LogIn => "Log in",
            Fix::EditLogin => "Edit login",
            Fix::CloseTab => "Close tab",
            Fix::Restart => "Restart",
            Fix::TryAgain => "Try again",
        }
    }
}

impl Blocker {
    pub(super) fn of(presence: &Presence, tab: Option<&TabSummary>) -> Option<Self> {
        let summary = match presence {
            Presence::Unopened(error) => return Some(Blocker::Unopened(error.clone())),
            Presence::Open(summary) => summary,
            Presence::Waiting(_) | Presence::Closed(_) => return None,
        };
        match &summary.login {
            Login::ChooseServer => Some(Blocker::ChooseServer),
            Login::Disconnected => Some(Blocker::Disconnected),
            Login::Failed(error) => Some(Blocker::LoginFailed(error.clone())),
            Login::Broken(error) => Some(Blocker::PlayerStopped(error.clone())),
            Login::Online => {
                let dialog = tab.and_then(|tab| tab.active_dialog.clone());
                if dialog.is_some() {
                    return Some(Blocker::Prompt(dialog));
                }
                let script = summary.script.shown.as_ref()?;
                match &script.phase {
                    ScriptPhase::NeedsInput => Some(Blocker::Prompt(None)),
                    ScriptPhase::Asking => Some(Blocker::MissingInput(script.entry.clone())),
                    phase @ (ScriptPhase::Failed(_) | ScriptPhase::Killed(_)) => {
                        Some(Blocker::ScriptFailed(
                            phase.failure().unwrap_or_default().to_owned().into(),
                        ))
                    }
                    _ => None,
                }
            }
            Login::Loading(_)
            | Login::LoggingIn { .. }
            | Login::Retrying { .. }
            | Login::Reconnecting => None,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Blocker::Prompt(_) => "Script prompt",
            Blocker::MissingInput(_) => "Missing input",
            Blocker::ChooseServer => "Choose server",
            Blocker::Disconnected => "Disconnected",
            Blocker::LoginFailed(_) => "Login failed",
            Blocker::PlayerStopped(_) => "Player stopped",
            Blocker::ScriptFailed(_) => "Script failed",
            Blocker::Unopened(_) => "Couldn't open",
        }
    }

    pub(super) fn tone(&self) -> Tone {
        match self {
            Blocker::Prompt(_)
            | Blocker::MissingInput(_)
            | Blocker::ChooseServer
            | Blocker::Disconnected => Tone::Attention,
            Blocker::LoginFailed(_)
            | Blocker::PlayerStopped(_)
            | Blocker::ScriptFailed(_)
            | Blocker::Unopened(_) => Tone::Danger,
        }
    }

    pub(super) fn fix(&self) -> Fix {
        match self {
            Blocker::Prompt(_) => Fix::Answer,
            Blocker::MissingInput(_) => Fix::SetInputs,
            Blocker::ChooseServer => Fix::Connect,
            Blocker::Disconnected => Fix::LogIn,
            Blocker::LoginFailed(_) => Fix::EditLogin,
            Blocker::PlayerStopped(_) => Fix::CloseTab,
            Blocker::ScriptFailed(_) => Fix::Restart,
            Blocker::Unopened(_) => Fix::TryAgain,
        }
    }

    pub(super) fn detail(&self, script: impl Fn(&std::path::Path) -> SharedString) -> SharedString {
        match self {
            Blocker::Prompt(Some(dialog)) => first_line(match &dialog.request {
                DialogRequest::Alert { message, .. }
                | DialogRequest::Confirm { message, .. }
                | DialogRequest::Prompt { message, .. }
                | DialogRequest::Choose { message, .. } => message,
            }),
            Blocker::Prompt(None) => "The script is waiting for an answer.".into(),
            Blocker::MissingInput(entry) => {
                format!("{} needs inputs before it can start.", script(entry)).into()
            }
            Blocker::ChooseServer => "Pick a server to finish logging in.".into(),
            Blocker::Disconnected => "Auto relogin is off.".into(),
            Blocker::LoginFailed(error)
            | Blocker::PlayerStopped(error)
            | Blocker::ScriptFailed(error)
            | Blocker::Unopened(error) => capitalized(error),
        }
    }
}

fn first_line(text: &str) -> SharedString {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
        .into()
}

fn capitalized(text: &str) -> SharedString {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()).into(),
        None => SharedString::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::presence::{ScriptState, Summary, Waits};

    fn online(phase: ScriptPhase) -> Presence {
        Presence::Open(Summary::test(
            Login::Online,
            Some(ScriptState::test("/scripts/daily.ts", phase, None)),
        ))
    }

    #[test]
    fn each_blocked_state_names_its_exact_blocker_and_fix() {
        let signed_in = |login| Presence::Open(Summary::test(login, None));
        let cases = [
            (
                online(ScriptPhase::NeedsInput),
                "Script prompt",
                Fix::Answer,
            ),
            (online(ScriptPhase::Asking), "Missing input", Fix::SetInputs),
            (
                signed_in(Login::ChooseServer),
                "Choose server",
                Fix::Connect,
            ),
            (signed_in(Login::Disconnected), "Disconnected", Fix::LogIn),
            (
                signed_in(Login::Failed("wrong password".into())),
                "Login failed",
                Fix::EditLogin,
            ),
            (
                signed_in(Login::Broken("player crashed".into())),
                "Player stopped",
                Fix::CloseTab,
            ),
            (
                online(ScriptPhase::Failed("Bank is full".into())),
                "Script failed",
                Fix::Restart,
            ),
            (
                Presence::Unopened("no window".into()),
                "Couldn't open",
                Fix::TryAgain,
            ),
        ];
        for (presence, label, fix) in cases {
            let blocker = Blocker::of(&presence, None).expect(label);
            assert_eq!((blocker.label(), blocker.fix()), (label, fix));
        }
        let failed = Blocker::of(&online(ScriptPhase::Failed("bank is full".into())), None);
        assert_eq!(failed.unwrap().detail(|_| "".into()), "Bank is full");
    }

    #[test]
    fn working_idle_and_closed_accounts_have_no_blocker() {
        for presence in [
            online(ScriptPhase::Running),
            online(ScriptPhase::Finished),
            Presence::Open(Summary::test(Login::Loading(Some(40)), None)),
            Presence::Waiting(Waits::ToOpen(None)),
            Presence::Closed(None),
        ] {
            assert!(Blocker::of(&presence, None).is_none());
        }
    }
}
