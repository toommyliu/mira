use std::time::{Duration, Instant};

use gpui::{
    Div, FontWeight, HighlightStyle, Hsla, ParentElement as _, Pixels, SharedString, Styled as _,
    StyledText, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{StyledExt as _, Theme, h_flex, theme::tabular};

use super::{capitalized, scripts::home_relative};
use crate::{
    automation::auto_relogin::Relogin,
    tabs::{
        jobs::{ScriptPhase, ScriptSummary, ScriptTime},
        presence::{Login, Presence, Standing, Summary, Waits},
    },
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glance {
    pub(super) standing: Standing,
    pub(super) time: Option<SharedString>,
    pub(super) says: SharedString,
    pub(super) script: Option<SharedString>,
    pub(super) path: Option<SharedString>,
    pub(super) detail: Option<SharedString>,
    pub(super) step: Option<SharedString>,
    problem: Option<&'static str>,
    open: bool,
    pub(super) queued: usize,
    pub(super) playing: bool,
    pub(super) server: Option<SharedString>,
}

impl Glance {
    pub(super) fn of(presence: &Presence, question: Option<&str>, now: Instant) -> Self {
        Self::seen(presence, question, now).with_step()
    }

    fn seen(presence: &Presence, question: Option<&str>, now: Instant) -> Self {
        let standing = presence.standing();
        let blank = Self {
            standing,
            time: None,
            says: standing.label().into(),
            script: None,
            path: None,
            detail: None,
            step: None,
            problem: None,
            open: true,
            queued: 0,
            playing: true,
            server: None,
        };
        match presence {
            Presence::Open(summary) => Self::open(summary, question, now),
            Presence::Waiting(Waits::ToLogIn(summary)) => {
                let glance = Self::open(summary, question, now).waiting_to_log_in();
                match summary.script.shown.as_ref().map(|script| &script.phase) {
                    Some(
                        ScriptPhase::Loaded
                        | ScriptPhase::Finished
                        | ScriptPhase::Stopped
                        | ScriptPhase::Failed(_),
                    ) => Self {
                        script: None,
                        path: None,
                        ..glance
                    },
                    _ => glance,
                }
            }
            Presence::Waiting(Waits::ToOpen(launch)) => match launch {
                Some(launch) => Self {
                    says: QUEUED.into(),
                    step: Some(QUEUED.into()),
                    script: Some(launch.script.name.clone()),
                    path: Some(home_relative(&launch.script.shown.entry)),
                    queued: launch.waiting,
                    ..blank
                },
                None => Self {
                    says: QUEUED.into(),
                    step: Some(QUEUED.into()),
                    ..blank
                },
            },
            Presence::Unopened(error) => Self {
                says: OPEN_FAILED.into(),
                detail: Some(capitalized(error).into()),
                problem: Some(OPEN_FAILED),
                ..blank
            },
            Presence::Closed(last) => Self {
                path: last.as_ref().map(|last| home_relative(&last.shown.entry)),
                detail: last
                    .as_ref()
                    .map(|last| format!("{} {}", last.name, ended(&last.shown, now)).into()),
                open: false,
                ..blank
            },
        }
    }

    pub(super) fn open(summary: &Summary, question: Option<&str>, now: Instant) -> Self {
        let time = time(summary, now);
        let question = question.filter(|_| summary.asking());
        let leading = summary.leading_script().map(|script| &script.phase);
        let detail = match (question, leading) {
            (Some(question), _) => Some(question.to_owned().into()),
            (None, Some(ScriptPhase::Failed(message))) => Some(capitalized(message).into()),
            (None, Some(ScriptPhase::NeedsInput)) => Some(match summary.login {
                Login::LoggedOut => NOT_LOGGED_IN.into(),
                _ => "Missing input".into(),
            }),
            (None, Some(ScriptPhase::Running)) => summary.activity.clone(),
            (None, Some(_)) => None,
            (None, None) => match &summary.login {
                Login::ChooseServer => Some("Choose server".into()),
                Login::Disconnected(_) => Some("Disconnected".into()),
                Login::Failed(error) | Login::Broken(error) => Some(capitalized(error).into()),
                _ => None,
            },
        };
        let problem = match (leading, &summary.login) {
            _ if question.is_some() => None,
            (Some(ScriptPhase::Failed(_)), _) => Some(SCRIPT_FAILED),
            (None, Login::Failed(_)) => Some(LOGIN_FAILED),
            (None, Login::Broken(_)) => Some(GAME_FAILED),
            _ => None,
        };
        let says: SharedString = says(summary, question.is_some(), time.as_deref()).into();
        let standing = summary.standing();
        let step = match standing {
            Standing::NeedsYou => None,
            Standing::Done => (summary.login == Login::LoggedOut).then(|| NOT_LOGGED_IN.into()),
            Standing::Running if leading == Some(&ScriptPhase::Running) => None,
            _ => (says != ONLINE).then(|| says.clone()),
        };
        Self {
            standing,
            problem,
            open: true,
            says,
            step,
            time: time.map(Into::into),
            script: summary.name.clone(),
            path: summary
                .script
                .shown
                .as_ref()
                .map(|script| home_relative(&script.entry)),
            detail,
            queued: summary.script.waiting,
            playing: summary.script.playing,
            server: summary
                .place
                .as_ref()
                .and_then(|place| place.server.clone()),
        }
    }

    pub(super) fn waiting_to_log_in(self) -> Self {
        Self {
            standing: Standing::Starting,
            time: None,
            says: QUEUED.into(),
            detail: None,
            step: Some(QUEUED.into()),
            problem: None,
            ..self
        }
    }

    fn with_step(self) -> Self {
        let counts_its_queue = self.script.is_none() && self.queued > 0;
        let step = self.step.clone().filter(|_| !counts_its_queue);
        Self {
            detail: self.detail.clone().or(step),
            ..self
        }
    }

    pub(super) fn label(&self) -> SharedString {
        match &self.time {
            Some(time) if matches!(self.standing, Standing::Running | Standing::Done) => {
                format!("{} {time}", self.standing.label()).into()
            }
            _ => self.standing.label().into(),
        }
    }

    pub(super) fn first_detail_line(&self) -> Option<SharedString> {
        let detail = self.detail.as_ref()?;
        let line = detail.lines().next().unwrap_or_default();
        Some(match self.problem {
            Some(problem) => format!("{problem} · {line}").into(),
            None if line.len() < detail.len() => line.to_owned().into(),
            None => detail.clone(),
        })
    }

    pub(super) fn sentence(&self) -> SharedString {
        let detail = self.detail.as_ref().filter(|_| self.detail != self.step);
        [Some(&self.says), self.script.as_ref(), detail]
            .into_iter()
            .flatten()
            .map(SharedString::as_ref)
            .collect::<Vec<_>>()
            .join(" · ")
            .into()
    }
}

pub(super) fn ended(last: &ScriptSummary, now: Instant) -> String {
    let verb = match last.phase {
        ScriptPhase::Failed(_) => "failed",
        ScriptPhase::Finished => "finished",
        _ => "stopped",
    };
    match last.time() {
        Some(ScriptTime::Ended(at)) => {
            format!("{verb} {}", ago(now.saturating_duration_since(at)))
        }
        _ => verb.to_owned(),
    }
}

fn time(summary: &Summary, now: Instant) -> Option<String> {
    Some(match summary.leading_script()?.time()? {
        ScriptTime::Running(since) => span(now.saturating_duration_since(since)),
        ScriptTime::Ended(at) => ago(now.saturating_duration_since(at)),
    })
}

fn says(summary: &Summary, asked: bool, time: Option<&str>) -> String {
    let with_time = |text: &str| match time {
        Some(time) => format!("{text} {time}"),
        None => text.to_owned(),
    };
    if asked {
        return "Waiting for you".to_owned();
    }
    if let Some(script) = summary.leading_script() {
        return match script.phase {
            ScriptPhase::Loaded => ONLINE.to_owned(),
            ScriptPhase::Queued => QUEUED.to_owned(),
            ScriptPhase::Held => "Waiting to restart".to_owned(),
            ScriptPhase::Running => with_time("Running"),
            ScriptPhase::NeedsInput => "Needs you".to_owned(),
            ScriptPhase::Stopping => "Stopping".to_owned(),
            ScriptPhase::Finished if summary.login == Login::LoggedOut => {
                format!("{}, not logged in", with_time("Done"))
            }
            ScriptPhase::Finished => with_time("Done"),
            ScriptPhase::Stopped => with_time("Stopped"),
            ScriptPhase::Failed(_) => with_time(SCRIPT_FAILED),
        };
    }
    match summary.login {
        Login::Loading(_) => "Loading".to_owned(),
        Login::LoggingIn { attempt, of } => logging_in(attempt, of),
        Login::Joining => LOGGING_IN.to_owned(),
        Login::ChooseServer | Login::Disconnected(Relogin::On) => "Needs you".to_owned(),
        Login::Online => ONLINE.to_owned(),
        Login::Reconnecting => RECONNECTING.to_owned(),
        Login::Disconnected(Relogin::GaveUp(_)) => "Auto relogin gave up".to_owned(),
        Login::Disconnected(Relogin::Off) => "Auto relogin is off".to_owned(),
        Login::LoggedOut => NOT_LOGGED_IN.to_owned(),
        Login::Failed(_) => LOGIN_FAILED.to_owned(),
        Login::Broken(_) => GAME_FAILED.to_owned(),
    }
}

pub(super) const SCRIPT_FAILED: &str = "Script error";
pub(super) const LOGIN_FAILED: &str = "Login failed";
pub(super) const GAME_FAILED: &str = "Couldn't start";
pub(super) const OPEN_FAILED: &str = "Couldn't open";
const ONLINE: &str = "Online";
const QUEUED: &str = "Queued";
const NOT_LOGGED_IN: &str = "Not logged in";
const LOGGING_IN: &str = "Logging in";
const RECONNECTING: &str = "Lost connection, logging back in";

fn logging_in(attempt: u32, of: u32) -> String {
    match attempt {
        ..=1 => LOGGING_IN.to_owned(),
        _ => format!("Logging in, attempt {attempt} of {of}"),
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
        match (self.queued, self.playing) {
            (0, _) => "No script".into(),
            (queued, true) => format!("{queued} queued").into(),
            (queued, false) => format!("{queued} queued · paused").into(),
        }
    }

    pub(super) fn paragraph(&self, theme: &Theme, ink: &Ink) -> Div {
        let detail = self.detail.as_deref().unwrap_or_default();
        let detail = self
            .problem
            .into_iter()
            .chain([detail])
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
        let detail = self.first_detail_line();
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
    fn an_account_waiting_to_open_names_the_script_it_will_run() {
        let now = Instant::now();
        let to_open = Presence::Waiting(Waits::to_open(queued("/s/daily.ts")));
        let to_log_in = Presence::Waiting(Waits::ToLogIn(Summary::test(
            Login::LoggingIn { attempt: 1, of: 3 },
            Some(queued("/s/daily.ts")),
        )));
        for presence in [to_open, to_log_in] {
            let row = Glance::of(&with_queue(presence, 3, true), None, now);
            assert_eq!(row.sentence(), "Queued · daily.ts");
            assert_eq!(row.queued, 3);
        }
        let empty = Glance::of(&Presence::Waiting(Waits::ToOpen(None)), None, now);
        assert_eq!(empty.sentence(), "Queued");
    }

    #[test]
    fn an_account_that_could_not_open_says_why() {
        let row = Glance::of(
            &Presence::Unopened("no window".into()),
            None,
            Instant::now(),
        );
        assert!(row.standing.needs_you());
        assert_eq!(row.sentence(), "Couldn't open · No window");
        assert_eq!(
            row.first_detail_line().as_deref(),
            Some("Couldn't open · No window")
        );
    }

    #[test]
    fn a_tab_that_is_signed_out_still_names_the_script_waiting_to_restart() {
        let now = Instant::now();
        let held = |login: Login| {
            let script = ScriptState::test("/s/daily.ts", ScriptPhase::Held, Some(now));
            Summary::test(login, Some(script))
        };
        let cases = [
            (DISCONNECTED, "Auto relogin is off"),
            (Login::Disconnected(Relogin::On), "Needs you"),
            (Login::Joining, "Logging in"),
            (
                Login::Disconnected(Relogin::GaveUp("no server".into())),
                "Auto relogin gave up",
            ),
            (Login::Reconnecting, "Lost connection, logging back in"),
            (Login::LoggingIn { attempt: 1, of: 3 }, "Logging in"),
            (
                Login::LoggingIn { attempt: 2, of: 3 },
                "Logging in, attempt 2 of 3",
            ),
        ];
        for (login, state) in cases {
            let glance = Glance::open(&held(login.clone()), None, now);
            assert_eq!(glance.says, state, "{login:?}");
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
            (tab(Login::Online, None), "Idle", "Online", None, None),
            (
                Summary {
                    activity: Some("18/50 Bone Dust".into()),
                    ..online(ScriptPhase::Running, minutes(14))
                },
                "Running 14m",
                "Running 14m",
                script,
                Some("18/50 Bone Dust"),
            ),
            (
                online(ScriptPhase::NeedsInput, minutes(14)),
                "Needs you",
                "Waiting for you",
                script,
                Some("Which quest first?"),
            ),
            (
                online(ScriptPhase::Failed("bank is full".into()), minutes(3)),
                "Needs you",
                "Script error 3m ago",
                script,
                Some("Bank is full"),
            ),
            (
                online(ScriptPhase::Finished, minutes(20)),
                "Done 20m ago",
                "Done 20m ago",
                script,
                None,
            ),
            (
                online(ScriptPhase::Stopped, minutes(120)),
                "Idle",
                "Stopped 2h ago",
                script,
                None,
            ),
            (
                online(ScriptPhase::Loaded, None),
                "Idle",
                "Online",
                script,
                None,
            ),
            (
                online(ScriptPhase::Held, None),
                "Starting",
                "Waiting to restart",
                script,
                None,
            ),
            (
                online(ScriptPhase::Queued, None),
                "Starting",
                "Queued",
                script,
                None,
            ),
            (
                online(ScriptPhase::Stopping, minutes(14)),
                "Running 14m",
                "Stopping",
                script,
                None,
            ),
            (
                tab(Login::Loading(Some(46)), None),
                "Starting",
                "Loading",
                None,
                None,
            ),
            (
                tab(
                    Login::LoggingIn { attempt: 2, of: 3 },
                    Some((ScriptPhase::Queued, None)),
                ),
                "Starting",
                "Logging in, attempt 2 of 3",
                script,
                None,
            ),
            (
                tab(Login::ChooseServer, None),
                "Needs you",
                "Needs you",
                None,
                Some("Choose server"),
            ),
            (
                tab(DISCONNECTED, Some((ScriptPhase::Held, None))),
                "Needs you",
                "Auto relogin is off",
                script,
                Some("Disconnected"),
            ),
            (
                tab(
                    Login::Disconnected(Relogin::On),
                    Some((ScriptPhase::Held, None)),
                ),
                "Needs you",
                "Needs you",
                script,
                Some("Disconnected"),
            ),
            (
                tab(Login::Failed("wrong password".into()), None),
                "Needs you",
                "Login failed",
                None,
                Some("Wrong password"),
            ),
            (
                tab(DISCONNECTED, None),
                "Offline",
                "Not logged in",
                None,
                None,
            ),
            (
                tab(Login::LoggedOut, None),
                "Offline",
                "Not logged in",
                None,
                None,
            ),
            (
                tab(Login::LoggedOut, Some((ScriptPhase::Finished, minutes(20)))),
                "Done 20m ago",
                "Done 20m ago, not logged in",
                script,
                None,
            ),
            (
                tab(
                    Login::Reconnecting,
                    Some((ScriptPhase::NeedsInput, minutes(14))),
                ),
                "Needs you",
                "Waiting for you",
                script,
                Some("Which quest first?"),
            ),
        ];
        for (summary, label, says, script, detail) in cases {
            let glance = Glance::open(&summary, Some("Which quest first?"), now);
            assert_eq!(glance.label(), label, "{summary:?}");
            assert_eq!(glance.says, says, "{summary:?}");
            assert_eq!(glance.script.as_deref(), script, "{summary:?}");
            assert_eq!(glance.detail.as_deref(), detail, "{summary:?}");
        }

        let failed = Glance::open(
            &online(ScriptPhase::Failed("bank is full".into()), minutes(3)),
            None,
            now,
        );
        assert_eq!(
            failed.sentence(),
            "Script error 3m ago · daily.ts · Bank is full"
        );
        let asks_nothing = Glance::open(&online(ScriptPhase::NeedsInput, None), None, now);
        assert_eq!(
            asks_nothing.sentence(),
            "Needs you · daily.ts · Missing input"
        );
    }

    #[test]
    fn a_managed_account_adds_what_its_status_leaves_out() {
        let now = Instant::now();
        let ago = now - Duration::from_secs(2 * 3600);
        let ran = |phase| {
            let script = ScriptState::test("/s/daily.ts", phase, Some(ago));
            Presence::Open(Summary::test(Login::Online, Some(script)))
        };
        let logged_out = |phase| {
            let script = ScriptState::test("/s/daily.ts", phase, Some(ago));
            Summary::test(Login::LoggedOut, Some(script))
        };
        let waiting = Waits::ToLogIn(Summary::test(Login::LoggedOut, None));
        let cases = [
            (signing_in(Login::Online), "Idle", None),
            (
                signing_in(Login::LoggedOut),
                "Offline",
                Some("Not logged in"),
            ),
            (
                signing_in(Login::Loading(None)),
                "Starting",
                Some("Loading"),
            ),
            (
                signing_in(Login::LoggingIn { attempt: 2, of: 3 }),
                "Starting",
                Some("Logging in, attempt 2 of 3"),
            ),
            (Presence::Waiting(waiting), "Starting", Some("Queued")),
            (ran(ScriptPhase::Loaded), "Idle", None),
            (
                ran(ScriptPhase::Held),
                "Starting",
                Some("Waiting to restart"),
            ),
            (ran(ScriptPhase::Running), "Running 2h 0m", None),
            (
                ran(ScriptPhase::Stopping),
                "Running 2h 0m",
                Some("Stopping"),
            ),
            (ran(ScriptPhase::Stopped), "Idle", Some("Stopped 2h ago")),
            (ran(ScriptPhase::Finished), "Done 2h ago", None),
            (
                Presence::Open(logged_out(ScriptPhase::Finished)),
                "Done 2h ago",
                Some("Not logged in"),
            ),
        ];
        for (presence, label, detail) in cases {
            let glance = Glance::of(&presence, None, now);
            assert_eq!(glance.label(), label, "{presence:?}");
            assert_eq!(glance.detail.as_deref(), detail, "{presence:?}");
        }
        let done = Presence::Open(logged_out(ScriptPhase::Finished));
        let done = Glance::of(&done, None, now);
        assert_eq!(done.sentence(), "Done 2h ago, not logged in · daily.ts");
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
            assert_eq!(glance.detail.as_deref(), Some("Queued"), "{phase:?}");
        }
    }

    #[test]
    fn a_paused_queue_leaves_the_login_step_to_the_account_page() {
        let presence = with_queue(signing_in(Login::Reconnecting), 2, false);
        let glance = Glance::of(&presence, None, Instant::now());
        assert_eq!(glance.detail, None);
        assert_eq!(glance.unnamed(), "2 queued · paused");
        assert_eq!(glance.step.as_deref(), Some(RECONNECTING));
    }

    #[test]
    fn a_waiting_queue_takes_the_place_of_no_script() {
        let idle = |waiting, playing| {
            let presence = with_queue(signing_in(Login::Online), waiting, playing);
            Glance::of(&presence, None, Instant::now()).unnamed()
        };
        assert_eq!(idle(0, true), "No script");
        assert_eq!(idle(2, true), "2 queued");
        assert_eq!(idle(2, false), "2 queued · paused");
    }

    #[test]
    fn a_row_shows_only_the_first_line_of_an_error() {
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
