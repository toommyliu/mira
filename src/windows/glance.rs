use std::time::{Duration, Instant};

use gpui::{
    Div, FontWeight, HighlightStyle, Hsla, ParentElement as _, Pixels, SharedString, Styled as _,
    StyledText, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{StyledExt as _, Theme, h_flex, theme::tabular};

use super::{capitalized, scripts::home_relative};
use crate::{
    automation::auto_relogin::Relogin,
    domain::auth::{ConnectError, LoginError},
    tabs::{
        jobs::{ScriptPhase, ScriptSummary, ScriptTime},
        presence::{Login, Presence, Standing, Summary, Waits, labels},
        registry::{ACCOUNTS_UNREADABLE, LAUNCH_FAILED, SETTINGS_NOT_SAVED},
    },
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glance {
    pub(super) standing: Standing,
    pub(super) time: Option<(ScriptTime, SharedString)>,
    pub(super) script: Option<SharedString>,
    pub(super) path: Option<SharedString>,
    pub(super) detail: Option<SharedString>,
    explained: bool,
    pub(super) problem: Option<&'static str>,
    pub(super) relogin: Option<&'static str>,
    open: bool,
    pub(super) behind: usize,
    pub(super) playing: bool,
    pub(super) server: Option<SharedString>,
}

pub(super) fn login_cause(error: &str) -> Option<&'static str> {
    let lower = error.to_lowercase();
    let timed_out = [
        LoginError::NoServerSelection.to_string(),
        ConnectError::SelectionNotReady.to_string(),
        ConnectError::PlayerUnready.to_string(),
    ];
    if timed_out.iter().any(|known| known == error) {
        Some("Logging in timed out.")
    } else if error == ConnectError::WrongServer.to_string() {
        Some("The game connected to a different server.")
    } else if error == LoginError::StillKicked.to_string() {
        Some("The login screen stayed locked by a temporary kick.")
    } else if lower.contains("password") {
        Some("Wrong username or password.")
    } else if lower.contains("full") {
        Some("That server is full.")
    } else if lower.contains("offline") {
        Some("That server is offline.")
    } else {
        None
    }
}

fn login_failure(error: &SharedString) -> Option<SharedString> {
    if [ACCOUNTS_UNREADABLE, SETTINGS_NOT_SAVED, LAUNCH_FAILED].contains(&error.as_ref()) {
        Some(error.clone())
    } else {
        login_cause(error).map(Into::into)
    }
}

fn script_failure(message: &str) -> Option<SharedString> {
    const INTERNAL: [&str; 9] = [
        "TypeError:",
        "ReferenceError:",
        "SyntaxError:",
        "RangeError:",
        "InternalError:",
        "\n    at ",
        " threw: ",
        "the loader",
        "the player has stopped",
    ];
    if message.trim().is_empty() || INTERNAL.iter().any(|marker| message.contains(marker)) {
        Some("Script stopped with an error".into())
    } else {
        Some(capitalized(message))
            .filter(|message| message != labels::SCRIPT_FAILED)
            .map(Into::into)
    }
}

impl Glance {
    pub(super) fn of(presence: &Presence, question: Option<&str>, now: Instant) -> Self {
        let blank = || Self {
            standing: presence.standing(),
            time: None,
            script: None,
            path: None,
            detail: None,
            explained: false,
            problem: None,
            relogin: None,
            open: true,
            behind: 0,
            playing: true,
            server: None,
        };
        match presence {
            Presence::Open(summary) => Self::open(summary, question, now),
            Presence::Waiting(wait) => {
                let fact = presence.script_fact();
                let (waiting, playing) = match wait {
                    Waits::ToOpen(launch) => {
                        (launch.as_ref().map_or(0, |launch| launch.waiting), true)
                    }
                    Waits::ToLogIn(summary) => (summary.script.waiting, summary.script.playing),
                };
                Self {
                    script: fact.map(|script| script.name.clone()),
                    path: fact.map(|script| home_relative(&script.shown.entry)),
                    behind: behind(waiting, wait.queued().is_some()),
                    playing,
                    server: presence
                        .live()
                        .and_then(|s| s.place.as_ref()?.server.clone()),
                    ..blank()
                }
            }
            Presence::Unopened(error) => Self {
                detail: Some(capitalized(error).into()),
                explained: true,
                problem: Some(labels::OPEN_FAILED),
                ..blank()
            },
            Presence::Closed(last) => Self {
                path: last.as_ref().map(|last| home_relative(&last.shown.entry)),
                detail: last
                    .as_ref()
                    .map(|last| format!("{} {}", last.name, ended(&last.shown)).into()),
                open: false,
                ..blank()
            },
        }
    }

    pub(super) fn open(summary: &Summary, question: Option<&str>, now: Instant) -> Self {
        let script = summary.script_fact();
        let leading = summary.leading_script().map(|script| &script.phase);
        let time = script
            .and_then(|s| s.time)
            .filter(|_| leading != Some(&ScriptPhase::Stopped))
            .map(|time| (time, SharedString::from(script_time(time, now))));
        let question = question.filter(|_| summary.asking());
        let detail = match (question, leading) {
            (Some(question), _) => Some(question.to_owned().into()),
            (None, Some(ScriptPhase::Failed(message))) => script_failure(message),
            (None, Some(ScriptPhase::NeedsInput)) => Some(match summary.login {
                Login::LoggedOut => labels::LOGGED_OUT.into(),
                _ => labels::MISSING_INPUT.into(),
            }),
            (None, Some(_)) => script.and_then(|s| s.activity.cloned()),
            (None, None) => match &summary.login {
                Login::ChooseServer => Some(labels::CHOOSE_SERVER.into()),
                Login::Disconnected(_) => Some(labels::DISCONNECTED.into()),
                Login::Failed(error) => login_failure(error),
                Login::Broken(error) => Some(error.clone()),
                _ => None,
            },
        };
        let problem = match (leading, &summary.login) {
            _ if question.is_some() => None,
            (Some(ScriptPhase::Failed(_)), _) => Some(labels::SCRIPT_FAILED),
            (None, Login::Failed(_)) => Some(labels::LOGIN_FAILED),
            (None, Login::Broken(_)) => Some(labels::GAME_FAILED),
            _ => None,
        };
        let relogin = match &summary.login {
            _ if question.is_some() => None,
            Login::Disconnected(Relogin::GaveUp(_)) => Some("Auto-relogin gave up"),
            Login::Disconnected(Relogin::Off) => Some("Auto-relogin is off"),
            _ => None,
        };
        Self {
            standing: summary.standing(),
            problem,
            relogin,
            open: true,
            time,
            script: script.map(|s| s.name.clone()),
            path: script.map(|s| home_relative(&s.shown.entry)),
            detail,
            explained: leading.is_none()
                && matches!(summary.login, Login::Failed(_) | Login::Broken(_)),
            behind: behind(summary.script.waiting, summary.script.queued.is_some()),
            playing: summary.script.playing,
            server: summary
                .place
                .as_ref()
                .and_then(|place| place.server.clone()),
        }
    }

    pub(super) fn time_changed(&self, now: Instant) -> bool {
        self.time
            .as_ref()
            .is_some_and(|(time, label)| script_time(*time, now) != label.as_str())
    }

    fn time_label(&self) -> Option<&str> {
        self.time.as_ref().map(|(_, label)| label.as_str())
    }

    pub(super) fn label(&self) -> SharedString {
        let shows_time = matches!(self.standing, Standing::Running | Standing::Done);
        let time = self.time_label().filter(|_| shows_time);
        timed(self.standing.label(), time)
    }

    fn heading(&self) -> Option<&'static str> {
        self.problem
            .filter(|_| !(self.explained && self.detail.is_some()))
    }

    pub(super) fn first_detail_line(&self) -> Option<SharedString> {
        let Some(detail) = self.detail.as_ref() else {
            return self.heading().map(Into::into);
        };
        let line = detail.lines().next().unwrap_or_default();
        Some(match self.heading() {
            Some(problem) => format!("{problem} · {line}").into(),
            None if line.len() < detail.len() => line.to_owned().into(),
            None => detail.clone(),
        })
    }

    pub(super) fn line_detail(&self) -> Option<SharedString> {
        self.problem
            .map(Into::into)
            .or_else(|| self.first_detail_line())
    }

    pub(super) fn full_detail(&self) -> Option<SharedString> {
        let problem = self
            .heading()
            .map(|problem| timed(problem, self.time_label()));
        joined([problem, self.detail.clone(), self.relogin.map(Into::into)])
    }

    pub(super) fn sentence(&self) -> SharedString {
        joined([Some(self.label()), self.script.clone(), self.full_detail()]).unwrap_or_default()
    }
}

fn timed(text: &'static str, time: Option<&str>) -> SharedString {
    match time {
        Some(time) => format!("{text} {time}").into(),
        None => text.into(),
    }
}

fn joined(parts: [Option<SharedString>; 3]) -> Option<SharedString> {
    let mut parts = parts.into_iter().flatten();
    let first = parts.next()?;
    Some(parts.fold(first, |line, part| format!("{line} · {part}").into()))
}

fn behind(waiting: usize, showing_first: bool) -> usize {
    waiting.saturating_sub(usize::from(showing_first))
}

pub(super) fn ended(last: &ScriptSummary) -> String {
    let verb = match last.phase {
        ScriptPhase::Failed(_) => "failed",
        ScriptPhase::Finished => "finished",
        _ => "stopped",
    };
    match last.time() {
        Some(ScriptTime::Ended(at)) => format!("{verb} {}", ago(at.elapsed())),
        _ => verb.to_owned(),
    }
}

pub(super) fn script_time(time: ScriptTime, now: Instant) -> String {
    match time {
        ScriptTime::Running(since) => span(now.saturating_duration_since(since.awake())),
        ScriptTime::Ended(at) => ago(at.elapsed().max(now.saturating_duration_since(at.awake()))),
    }
}

pub(super) const DOT: Pixels = px(6.0);
const SCRIPT_FLOOR: Pixels = px(36.0);
const SHORT_SCRIPT: usize = 8;
const PARAGRAPH_LINES: usize = 3;

pub(super) struct Ink {
    pub(super) dot: Option<Hsla>,
    pub(super) name: Hsla,
    label: Hsla,
    line: Hsla,
    detail: Hsla,
}

impl Ink {
    pub(super) fn of(theme: &Theme, standing: Standing, unseen: bool) -> Self {
        let (ink, quiet) = (theme.foreground, theme.muted_foreground);
        if standing.needs_you() {
            return Self {
                dot: Some(theme.warning_dot()),
                name: ink,
                label: theme.warning,
                line: quiet,
                detail: ink,
            };
        }
        let news = unseen && standing == Standing::Done;
        if news || standing.working() {
            return Self {
                dot: news.then_some(ink),
                name: ink,
                label: quiet,
                line: quiet,
                detail: quiet,
            };
        }
        let faint = theme.faint_foreground();
        Self {
            dot: None,
            name: quiet,
            label: faint,
            line: faint,
            detail: faint,
        }
    }
}

pub(super) fn dot(ink: Option<Hsla>) -> Div {
    div()
        .flex_none()
        .size(DOT)
        .rounded_full()
        .when_some(ink, |dot, ink| dot.bg(ink))
}

fn label(theme: &Theme, standing: Standing, text: SharedString, ink: Hsla) -> Div {
    div()
        .flex_none()
        .text_caption(theme.typography)
        .font_features(tabular())
        .font_weight(if standing.needs_you() {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(ink)
        .child(text)
}

pub(super) fn state(theme: &Theme, standing: Standing) -> Div {
    let ink = Ink::of(theme, standing, false);
    h_flex()
        .min_w_0()
        .gap(theme.space(1.5))
        .when(ink.dot.is_some(), |state| state.child(dot(ink.dot)))
        .child(
            label(theme, standing, standing.label().into(), ink.label)
                .flex_initial()
                .min_w_0()
                .truncate()
                .text_size(theme.typography.body - px(1.0)),
        )
}

impl Glance {
    fn unnamed(&self) -> SharedString {
        match (self.behind, self.playing) {
            (0, _) => "No script".into(),
            (1, true) => "1 script queued".into(),
            (queued, true) => format!("{queued} scripts queued").into(),
            (1, false) => "Queue paused · 1 script".into(),
            (queued, false) => format!("Queue paused · {queued} scripts").into(),
        }
    }

    pub(super) fn paragraph(&self, theme: &Theme, ink: &Ink) -> Div {
        let detail = self
            .heading()
            .into_iter()
            .chain(self.detail.as_deref())
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join(" · ");
        let script = match &self.script {
            Some(script) if detail.is_empty() => script.to_string(),
            Some(script) => format!("{script} · "),
            None => String::new(),
        };
        let color = |ink: Hsla| HighlightStyle {
            color: Some(ink),
            ..Default::default()
        };
        let text = format!("{script}{detail}");
        let inks = [
            (0..script.len(), color(ink.line)),
            (script.len()..text.len(), color(ink.detail)),
        ];
        div()
            .text_caption(theme.typography)
            .font_weight(FontWeight::NORMAL)
            .line_clamp(PARAGRAPH_LINES)
            .text_ellipsis()
            .child(StyledText::new(text).with_highlights(inks))
    }

    pub(super) fn status(&self, theme: &Theme, ink: &Ink) -> Div {
        label(theme, self.standing, self.label(), ink.label)
    }

    pub(super) fn has_line(&self) -> bool {
        self.open || self.script.is_some() || self.detail.is_some()
    }

    pub(super) fn line(&self, theme: &Theme, ink: &Ink) -> Div {
        let text = |text: SharedString, ink| {
            div()
                .flex_initial()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(text)
        };
        let detail = self.line_detail();
        let script = match (&self.script, &detail) {
            (Some(script), _) => Some(script.clone()),
            (None, None) if self.open => Some(self.unnamed()),
            (None, _) => None,
        };
        let script = script.map(|script| {
            let short = script.chars().count() <= SHORT_SCRIPT;
            let mut drawn = text(script, ink.line);
            match (&detail, short) {
                (None, _) => drawn,
                (Some(_), true) => drawn.flex_none(),
                (Some(_), false) => {
                    drawn.style().flex_shrink = Some(9999.0);
                    drawn.min_w(SCRIPT_FLOOR)
                }
            }
        });
        let both = script.is_some() && detail.is_some();
        h_flex()
            .h(theme.typography.secondary_line)
            .gap(px(3.0))
            .text_caption(theme.typography)
            .font_weight(FontWeight::NORMAL)
            .font_features(tabular())
            .children(script)
            .when(both, |line| {
                line.child(div().flex_none().text_color(ink.line).child("·"))
            })
            .children(detail.map(|detail| text(detail, ink.detail)))
    }
}

pub(super) fn span(elapsed: Duration) -> String {
    match elapsed.as_secs() / 60 {
        0 => "<1m".to_owned(),
        minutes @ 1..60 => format!("{minutes}m"),
        minutes => format!("{}h {}m", minutes / 60, minutes % 60),
    }
}

pub(super) fn ago(elapsed: Duration) -> String {
    match elapsed.as_secs() / 60 {
        0 => "just now".to_owned(),
        minutes @ 1..60 => format!("{minutes}m ago"),
        minutes => format!("{}h ago", minutes / 60),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Arc;

    use std::path::Path;

    use super::*;
    use crate::moment::Moment;
    use crate::tabs::{
        jobs::ScriptStatus,
        presence::{
            ScriptState,
            fixtures::{online, queued, signing_in},
        },
    };

    const DISCONNECTED: Login = Login::Disconnected(Relogin::Off);

    pub(in super::super) fn phases() -> [ScriptPhase; 9] {
        [
            ScriptPhase::Loaded,
            ScriptPhase::Queued,
            ScriptPhase::Held,
            ScriptPhase::Running,
            ScriptPhase::NeedsInput,
            ScriptPhase::Stopping,
            ScriptPhase::Finished,
            ScriptPhase::Stopped,
            ScriptPhase::Failed("Bank is full".into()),
        ]
    }

    pub(in super::super) fn with_queue(
        presence: Presence,
        waiting: usize,
        playing: bool,
    ) -> Presence {
        let fill = |summary: Summary| Summary {
            script: Arc::new(ScriptStatus {
                waiting,
                playing,
                ..(*summary.script).clone()
            }),
            ..summary
        };
        match presence {
            Presence::Open(summary) => Presence::Open(fill(summary)),
            Presence::Waiting(Waits::ToLogIn(summary)) => {
                Presence::Waiting(Waits::ToLogIn(fill(summary)))
            }
            Presence::Waiting(Waits::ToOpen(Some(mut launch))) => {
                launch.waiting = waiting;
                Presence::Waiting(Waits::ToOpen(Some(launch)))
            }
            other => other,
        }
    }

    #[test]
    fn a_tab_is_busy_with_its_script_exactly_when_the_status_says_it_keeps_it() {
        for phase in phases() {
            for keeps in [true, false] {
                let script = ScriptState::test("/s/daily.ts", phase.clone(), None);
                let mut summary = Summary::test(Login::Online, Some(script));
                summary.script = Arc::new(ScriptStatus {
                    keeps,
                    ..(*summary.script).clone()
                });
                let presence = Presence::Open(summary);
                let kept = keeps.then_some(Path::new("/s/daily.ts"));
                assert_eq!(presence.busy_with(), kept, "{phase:?}");
            }
        }
    }

    #[test]
    fn every_session_state_folds_into_one_standing() {
        use Standing::{Done, Idle, NeedsYou, Offline, Running, Starting};
        let on = |phase| online("/s/a.ts", phase);
        let held_by = |login, phase| {
            let script = ScriptState::test("/s/a.ts", phase, None);
            Presence::Open(Summary::test(login, Some(script)))
        };
        let failed = ScriptPhase::Failed("Bank is full".into());
        let cases = [
            (Presence::Closed(None), Offline),
            (Presence::Waiting(Waits::ToOpen(None)), Starting),
            (Presence::Unopened("No player".into()), NeedsYou),
            (signing_in(Login::Switching), Starting),
            (held_by(Login::Switching, ScriptPhase::NeedsInput), Starting),
            (signing_in(Login::Loading(Some(40))), Starting),
            (signing_in(Login::LoggingIn { attempt: 2, of: 3 }), Starting),
            (signing_in(Login::Joining), Starting),
            (signing_in(Login::Reconnecting), Starting),
            (signing_in(Login::ChooseServer), NeedsYou),
            (signing_in(DISCONNECTED), Offline),
            (signing_in(Login::Disconnected(Relogin::On)), Offline),
            (
                signing_in(Login::Disconnected(Relogin::GaveUp("x".into()))),
                NeedsYou,
            ),
            (signing_in(Login::Failed("x".into())), NeedsYou),
            (signing_in(Login::Broken("x".into())), NeedsYou),
            (signing_in(Login::Online), Idle),
            (signing_in(Login::LoggedOut), Offline),
            (on(ScriptPhase::Loaded), Idle),
            (on(ScriptPhase::Queued), Starting),
            (on(ScriptPhase::Held), Starting),
            (on(ScriptPhase::Running), Running),
            (on(ScriptPhase::NeedsInput), NeedsYou),
            (on(ScriptPhase::Stopping), Running),
            (on(ScriptPhase::Finished), Done),
            (on(ScriptPhase::Stopped), Idle),
            (on(failed.clone()), NeedsYou),
            (
                held_by(Login::Reconnecting, ScriptPhase::NeedsInput),
                NeedsYou,
            ),
            (held_by(Login::Reconnecting, ScriptPhase::Held), Starting),
            (held_by(Login::LoggedOut, ScriptPhase::Loaded), Offline),
            (held_by(Login::LoggedOut, ScriptPhase::Running), Running),
            (held_by(Login::LoggedOut, ScriptPhase::Finished), Done),
            (held_by(Login::LoggedOut, ScriptPhase::Stopped), Offline),
            (held_by(Login::LoggedOut, failed.clone()), NeedsYou),
            (held_by(DISCONNECTED, ScriptPhase::Loaded), Offline),
            (held_by(DISCONNECTED, ScriptPhase::Queued), NeedsYou),
            (held_by(DISCONNECTED, ScriptPhase::Held), NeedsYou),
            (held_by(DISCONNECTED, ScriptPhase::Running), NeedsYou),
            (held_by(DISCONNECTED, ScriptPhase::Finished), Done),
            (held_by(DISCONNECTED, ScriptPhase::Stopped), Offline),
            (held_by(DISCONNECTED, failed), NeedsYou),
        ];
        for (presence, standing) in cases {
            assert_eq!(presence.standing(), standing, "{presence:?}");
        }
    }

    #[test]
    fn a_closed_account_says_how_its_last_script_ended() {
        let now = Instant::now();
        let row = |phase, since| {
            let last = ScriptState::test("/s/daily.ts", phase, since);
            Glance::of(&Presence::Closed(Some(last)), None, now)
        };
        let twenty = Some(now - Duration::from_secs(20 * 60));
        for (phase, since, detail) in [
            (ScriptPhase::Finished, twenty, "daily.ts finished 20m ago"),
            (ScriptPhase::Stopped, None, "daily.ts stopped"),
            (
                ScriptPhase::Failed("Bank is full".into()),
                twenty,
                "daily.ts failed 20m ago",
            ),
        ] {
            let row = row(phase, since);
            assert_eq!(row.label(), "Offline");
            assert_eq!(row.script, None);
            assert_eq!(row.detail.as_deref(), Some(detail));
        }
        let never = Glance::of(&Presence::Closed(None), None, now);
        assert_eq!(never.sentence(), "Offline");
    }

    #[test]
    fn a_script_that_ended_before_the_mac_slept_counts_the_time_asleep() {
        let ended_at = Moment::ago(Duration::from_secs(20 * 60));
        let slept = ended_at.before_sleep(Duration::from_secs(8 * 3600));
        for (at, shown) in [(ended_at, "finished 20m ago"), (slept, "finished 8h ago")] {
            let last = ScriptSummary::new("/s/daily.ts", ScriptPhase::Finished, Some(at));
            assert_eq!(ended(&last), shown);
        }
    }

    #[test]
    fn an_account_waiting_to_open_names_the_script_it_will_run() {
        let now = Instant::now();
        let to_open = Presence::Waiting(Waits::to_open(queued("/s/daily.ts")));
        let to_log_in = Presence::Waiting(Waits::ToLogIn(Summary::test(
            Login::LoggingIn { attempt: 1, of: 3 },
            Some(queued("/s/daily.ts")),
        )));
        for presence in [to_open, to_log_in] {
            let row = Glance::of(&with_queue(presence, 3, true), None, now);
            assert_eq!(row.sentence(), "Starting · daily.ts");
            assert_eq!(row.behind, 2);
        }
        let empty = Glance::of(&Presence::Waiting(Waits::ToOpen(None)), None, now);
        assert_eq!(empty.sentence(), "Starting");
    }

    #[test]
    fn an_account_that_could_not_open_says_why() {
        let row = Glance::of(
            &Presence::Unopened(LAUNCH_FAILED.into()),
            None,
            Instant::now(),
        );
        assert!(row.standing.needs_you());
        assert_eq!(row.sentence(), format!("Needs you · {LAUNCH_FAILED}"));
        assert_eq!(row.line_detail().as_deref(), Some("Couldn't open"));
        assert_eq!(row.full_detail().as_deref(), Some(LAUNCH_FAILED));
    }

    #[test]
    fn a_tab_that_is_signed_out_still_names_the_script_waiting_to_restart() {
        let now = Instant::now();
        let held = |login: Login| {
            let script = ScriptState::test("/s/daily.ts", ScriptPhase::Held, Some(now));
            Summary::test(login, Some(script))
        };
        let cases = [
            (DISCONNECTED, Some("Disconnected · Auto-relogin is off")),
            (Login::Disconnected(Relogin::On), Some("Disconnected")),
            (Login::Joining, None),
            (
                Login::Disconnected(Relogin::GaveUp("no server".into())),
                Some("Disconnected · Auto-relogin gave up"),
            ),
            (Login::Reconnecting, None),
            (Login::LoggingIn { attempt: 2, of: 3 }, None),
        ];
        for (login, state) in cases {
            let glance = Glance::open(&held(login.clone()), None, now);
            assert_eq!(glance.full_detail().as_deref(), state, "{login:?}");
            assert_eq!(glance.script.as_deref(), Some("daily.ts"), "{login:?}");
            assert_eq!(glance.path.as_deref(), Some("/s/daily.ts"), "{login:?}");
        }
    }

    #[test]
    fn a_tab_that_reads_running_or_done_always_says_for_how_long() {
        let now = Instant::now();
        let since = Some(now - Duration::from_secs(14 * 60));
        for login in [Login::Online, Login::LoggedOut] {
            for phase in phases() {
                let script = ScriptState::test("/s/daily.ts", phase.clone(), since);
                let summary = Summary::test(login.clone(), Some(script));
                let label = Glance::open(&summary, None, now).label();
                let expected = match summary.standing() {
                    Standing::Running => "Running 14m",
                    Standing::Done => "Done 14m ago",
                    standing => standing.label(),
                };
                assert_eq!(label, expected, "{login:?} {phase:?}");
            }
        }
    }

    #[test]
    fn a_tab_glance_names_its_script_and_says_what_it_waits_for_or_does() {
        let now = Instant::now();
        let minutes = |minutes: u64| Some(now - Duration::from_secs(minutes * 60));
        let tab = |login: Login, script: Option<(ScriptPhase, Option<Instant>)>| {
            Summary::test(
                login,
                script.map(|(phase, since)| ScriptState::test("/s/daily.ts", phase, since)),
            )
        };
        let online = |phase, since| tab(Login::Online, Some((phase, since)));
        let script = Some("daily.ts");
        let cases = [
            (tab(Login::Online, None), "Idle", None, None),
            (
                Summary {
                    activity: Some("18/50 Bone Dust".into()),
                    ..online(ScriptPhase::Running, minutes(14))
                },
                "Running 14m",
                script,
                Some("18/50 Bone Dust"),
            ),
            (
                online(ScriptPhase::NeedsInput, minutes(14)),
                "Needs you",
                script,
                Some("Which quest first?"),
            ),
            (
                online(ScriptPhase::Failed("bank is full".into()), minutes(3)),
                "Needs you",
                script,
                Some("Script error 3m ago · Bank is full"),
            ),
            (
                online(ScriptPhase::Finished, minutes(20)),
                "Done 20m ago",
                script,
                None,
            ),
            (
                online(ScriptPhase::Stopped, minutes(120)),
                "Idle",
                script,
                None,
            ),
            (online(ScriptPhase::Loaded, None), "Idle", script, None),
            (online(ScriptPhase::Held, None), "Starting", script, None),
            (online(ScriptPhase::Queued, None), "Starting", script, None),
            (
                online(ScriptPhase::Stopping, minutes(14)),
                "Running 14m",
                script,
                None,
            ),
            (tab(Login::Loading(Some(46)), None), "Starting", None, None),
            (
                tab(
                    Login::LoggingIn { attempt: 2, of: 3 },
                    Some((ScriptPhase::Queued, None)),
                ),
                "Starting",
                script,
                None,
            ),
            (
                tab(Login::ChooseServer, None),
                "Needs you",
                None,
                Some("Choose server"),
            ),
            (
                tab(DISCONNECTED, Some((ScriptPhase::Held, None))),
                "Needs you",
                script,
                Some("Disconnected · Auto-relogin is off"),
            ),
            (
                tab(
                    Login::Disconnected(Relogin::On),
                    Some((ScriptPhase::Held, None)),
                ),
                "Needs you",
                script,
                Some("Disconnected"),
            ),
            (
                tab(Login::Failed("wrong password".into()), None),
                "Needs you",
                None,
                Some("Wrong username or password."),
            ),
            (tab(DISCONNECTED, None), "Offline", None, None),
            (tab(Login::LoggedOut, None), "Offline", None, None),
            (
                tab(Login::LoggedOut, Some((ScriptPhase::Queued, None))),
                "Offline",
                script,
                None,
            ),
            (
                tab(Login::LoggedOut, Some((ScriptPhase::Finished, minutes(20)))),
                "Done 20m ago",
                script,
                None,
            ),
            (
                tab(
                    Login::Reconnecting,
                    Some((ScriptPhase::NeedsInput, minutes(14))),
                ),
                "Needs you",
                script,
                Some("Which quest first?"),
            ),
        ];
        for (summary, label, script, detail) in cases {
            let glance = Glance::open(&summary, Some("Which quest first?"), now);
            assert_eq!(glance.label(), label, "{summary:?}");
            assert_eq!(glance.script.as_deref(), script, "{summary:?}");
            assert_eq!(glance.full_detail().as_deref(), detail, "{summary:?}");
        }

        let failed = Glance::open(
            &online(ScriptPhase::Failed("bank is full".into()), minutes(3)),
            None,
            now,
        );
        assert_eq!(
            failed.sentence(),
            "Needs you · daily.ts · Script error 3m ago · Bank is full"
        );
        let asks_nothing = Glance::open(&online(ScriptPhase::NeedsInput, None), None, now);
        assert_eq!(
            asks_nothing.sentence(),
            "Needs you · daily.ts · Missing inputs"
        );
    }

    #[test]
    fn a_queued_script_is_not_counted_behind_itself() {
        let behind = |phase, waiting| {
            let presence = with_queue(online("/s/daily.ts", phase), waiting, true);
            Glance::of(&presence, None, Instant::now()).behind
        };
        assert_eq!(behind(ScriptPhase::Queued, 1), 0);
        assert_eq!(behind(ScriptPhase::Queued, 3), 2);
        assert_eq!(behind(ScriptPhase::Running, 3), 3);
    }

    #[test]
    fn a_row_adds_only_what_its_script_reports_or_why_it_needs_you() {
        let now = Instant::now();
        let logins = [
            Login::Switching,
            Login::Loading(Some(46)),
            Login::LoggingIn { attempt: 2, of: 3 },
            Login::Joining,
            Login::ChooseServer,
            Login::Online,
            Login::Reconnecting,
            DISCONNECTED,
            Login::LoggedOut,
            Login::Failed("wrong password".into()),
            Login::Broken("no player".into()),
        ];
        for login in logins {
            for phase in phases() {
                let script = ScriptState::test("/s/daily.ts", phase.clone(), Some(now));
                let summary = Summary {
                    activity: Some("18/50 Bone Dust".into()),
                    ..Summary::test(login.clone(), Some(script))
                };
                let glance = Glance::open(&summary, None, now);
                let detail = glance.line_detail();
                if glance.standing.needs_you() {
                    assert!(detail.is_some(), "{login:?} {phase:?}");
                    continue;
                }
                let runs = glance.standing == Standing::Running && phase == ScriptPhase::Running;
                let reported = runs.then_some("18/50 Bone Dust");
                assert_eq!(detail.as_deref(), reported, "{login:?} {phase:?}");
            }
        }
    }

    #[test]
    fn a_row_names_the_problem_and_leaves_the_message_to_the_card() {
        let now = Instant::now();
        let failed = ScriptPhase::Failed("bank is full".into());
        let script = ScriptState::test("/s/daily.ts", failed, None);
        let cases = [
            (
                Summary::test(Login::Online, Some(script)),
                "Script error",
                "Script error · Bank is full",
            ),
            (
                Summary::test(Login::Failed("wrong password".into()), None),
                "Login failed",
                "Wrong username or password.",
            ),
            (
                Summary::test(
                    Login::Broken("Close this tab and open a new one.".into()),
                    None,
                ),
                "Couldn't start",
                "Close this tab and open a new one.",
            ),
        ];
        for (summary, row, card) in cases {
            let glance = Glance::open(&summary, None, now);
            assert_eq!(glance.line_detail().as_deref(), Some(row));
            assert_eq!(glance.full_detail().as_deref(), Some(card));
        }
    }

    #[test]
    fn a_raw_error_is_not_shown_as_written() {
        let shown = |login| {
            let summary = Summary::test(login, None);
            Glance::open(&summary, None, Instant::now()).full_detail()
        };
        let failed = |error: &str| shown(Login::Failed(error.to_owned().into()));
        assert_eq!(
            failed(&ConnectError::PlayerUnready.to_string()).as_deref(),
            Some("Logging in timed out.")
        );
        assert_eq!(
            failed("the loader hasn't registered login").as_deref(),
            Some("Login failed")
        );
        assert_eq!(
            failed(SETTINGS_NOT_SAVED).as_deref(),
            Some(SETTINGS_NOT_SAVED)
        );
        for (raw, detail) in [
            (
                "TypeError: x is not a function",
                Some("Script stopped with an error"),
            ),
            ("bank is full", Some("Bank is full")),
            ("Script error", None),
        ] {
            assert_eq!(script_failure(raw).as_deref(), detail, "{raw}");
        }
    }

    #[test]
    fn an_account_waiting_to_log_in_names_only_a_script_that_will_run() {
        let now = Instant::now();
        for (phase, script) in [
            (ScriptPhase::Queued, Some("daily.ts")),
            (ScriptPhase::Held, Some("daily.ts")),
            (ScriptPhase::Stopped, None),
            (ScriptPhase::Finished, None),
            (ScriptPhase::Failed("Bank is full".into()), None),
        ] {
            let ended = ScriptState::test("/s/daily.ts", phase.clone(), None);
            let waiting = Waits::ToLogIn(Summary::test(DISCONNECTED, Some(ended)));
            let glance = Glance::of(&Presence::Waiting(waiting), None, now);
            assert_eq!(glance.script.as_deref(), script, "{phase:?}");
            assert_eq!(glance.label(), "Starting", "{phase:?}");
            assert_eq!(glance.line_detail(), None, "{phase:?}");
        }
    }

    #[test]
    fn a_waiting_queue_takes_the_place_of_no_script() {
        let idle = |waiting, playing| {
            let presence = with_queue(signing_in(Login::Online), waiting, playing);
            Glance::of(&presence, None, Instant::now()).unnamed()
        };
        assert_eq!(idle(0, true), "No script");
        assert_eq!(idle(1, true), "1 script queued");
        assert_eq!(idle(2, true), "2 scripts queued");
        assert_eq!(idle(1, false), "Queue paused · 1 script");
        assert_eq!(idle(2, false), "Queue paused · 2 scripts");
    }

    #[test]
    fn a_panel_shows_only_the_first_line_of_an_error() {
        let failed = ScriptPhase::Failed("bank is full\n  at farm (daily.ts:3)".into());
        let script = ScriptState::test("/s/daily.ts", failed, None);
        let glance = Glance::open(
            &Summary::test(Login::Online, Some(script)),
            None,
            Instant::now(),
        );
        assert_eq!(
            glance.first_detail_line().as_deref(),
            Some("Script error · Bank is full")
        );
        assert_eq!(
            glance.detail.as_deref(),
            Some("Bank is full\n  at farm (daily.ts:3)")
        );
    }

    #[test]
    fn elapsed_times_read_in_minutes_then_hours() {
        assert_eq!(span(Duration::from_secs(30)), "<1m");
        assert_eq!(span(Duration::from_secs(14 * 60)), "14m");
        assert_eq!(span(Duration::from_secs(7 * 3600)), "7h 0m");
        assert_eq!(ago(Duration::from_secs(10)), "just now");
        assert_eq!(ago(Duration::from_secs(20 * 60)), "20m ago");
        assert_eq!(ago(Duration::from_secs(3 * 3600 + 120)), "3h ago");
    }
}
