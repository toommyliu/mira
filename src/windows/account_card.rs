use std::{
    path::Path,
    time::{Duration, Instant},
};

use gpui::SharedString;

use super::{capitalized, scripts::home_relative};
use crate::{
    accounts::Account,
    tabs::{
        jobs::{ScriptPhase, ScriptSummary},
        presence::{Login, MemberStatus, Presence, Summary, open_status, status},
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mood {
    Quiet,
    Plain,
    Warning,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CardAction {
    EditLogin,
    Restart,
    LogIn,
    Show,
    Stop,
    Launch,
}

impl CardAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            CardAction::EditLogin => "Edit login",
            CardAction::Restart => "Restart",
            CardAction::LogIn => "Log in",
            CardAction::Show => "Show",
            CardAction::Stop => "Stop",
            CardAction::Launch => "Launch",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct CardLine {
    pub(super) text: SharedString,
    pub(super) mood: Mood,
    pub(super) path: Option<SharedString>,
    pub(super) detail: Option<(SharedString, SharedString)>,
    pub(super) activity: Option<SharedString>,
    pub(super) time: Option<SharedString>,
    about: About,
}

impl CardLine {
    fn new(text: impl Into<SharedString>, mood: Mood) -> Self {
        Self {
            text: text.into(),
            mood,
            path: None,
            detail: None,
            activity: None,
            time: None,
            about: About::Login,
        }
    }

    fn error(
        text: impl Into<SharedString>,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
    ) -> Self {
        Self {
            detail: Some((title.into(), message.into())),
            ..Self::new(text, Mood::Danger)
        }
    }

    fn path(mut self, path: &Path) -> Self {
        self.path = Some(home_relative(path));
        self.about = About::Script;
        self
    }

    fn time(mut self, time: Option<String>) -> Self {
        self.time = time.map(Into::into);
        self
    }
}

#[derive(Clone, Debug)]
pub(super) enum CardJob {
    Loading(Option<u8>),
    Line(CardLine),
}

#[derive(Clone, Debug)]
pub(super) struct Card {
    pub(super) status: MemberStatus,
    pub(super) state: SharedString,
    pub(super) job: CardJob,
    pub(super) held: Option<CardLine>,
    pub(super) place: CardLine,
    pub(super) who: Option<SharedString>,
    pub(super) actions: Vec<CardAction>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum About {
    Script,
    Login,
}

impl Card {
    pub(super) fn about(&self) -> About {
        match &self.job {
            CardJob::Line(line) => line.about,
            CardJob::Loading(_) => About::Login,
        }
    }

    pub(super) fn matches(&self, account: &Account, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let job = match &self.job {
            CardJob::Line(line) => line.text.as_ref(),
            CardJob::Loading(_) => "",
        };
        let held = self.held.as_ref().map(|line| line.text.as_ref());
        [
            account.name.as_str(),
            account.username.as_str(),
            self.status.label(),
            &self.state,
            &self.place.text,
            self.who.as_deref().unwrap_or_default(),
            job,
            held.unwrap_or_default(),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(&query))
    }
}

pub(super) fn card(account: &Account, presence: &Presence, done: bool, now: Instant) -> Card {
    let status = status(presence, done);
    let saved = CardLine::new(account.server.clone().unwrap_or_default(), Mood::Quiet);
    let closed = |state: &str, job: CardJob, action: Option<CardAction>| Card {
        status,
        state: state.to_owned().into(),
        job,
        held: None,
        place: saved.clone(),
        who: None,
        actions: action.into_iter().collect(),
    };
    match presence {
        Presence::Open(summary) => open(summary, status, saved, now),
        Presence::Waiting(waits) => closed(
            "Queued",
            CardJob::Line(match waits.queued() {
                Some((name, entry)) => CardLine::new(name.clone(), Mood::Quiet).path(entry),
                None => CardLine::new("", Mood::Quiet),
            }),
            None,
        ),
        Presence::Unopened(error) => closed(
            "Couldn't open",
            CardJob::Line(CardLine::error(
                error.clone(),
                "Couldn't open",
                error.clone(),
            )),
            None,
        ),
        Presence::Closed(last) => closed(
            "Not open",
            last.as_ref().map_or_else(
                || CardJob::Line(CardLine::new("", Mood::Quiet)),
                |last| CardJob::Line(ended(&last.name, &last.shown, now)),
            ),
            Some(CardAction::Launch),
        ),
    }
}

fn open(summary: &Summary, status: MemberStatus, saved: CardLine, now: Instant) -> Card {
    let place = match &summary.place {
        Some(place) => CardLine::new(
            [&place.server, &place.area]
                .into_iter()
                .flatten()
                .map(SharedString::as_ref)
                .collect::<Vec<_>>()
                .join(" · "),
            Mood::Plain,
        ),
        None => saved,
    };
    let who = summary.character.as_ref().and_then(|character| {
        let parts: Vec<String> = [
            character.level.map(|level| format!("Lv {level}")),
            character.class.as_ref().map(ToString::to_string),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(" · ").into())
    });
    let (state, job) = job(summary, now);
    let held = held(summary);
    Card {
        status,
        state: state.into(),
        job,
        actions: actions(summary, held.is_some()),
        held,
        place,
        who,
    }
}

fn held(summary: &Summary) -> Option<CardLine> {
    let script = summary.script.shown.as_ref()?;
    let waits = summary.login != Login::Online && script.phase == ScriptPhase::Held;
    let name = summary.name.as_ref().filter(|_| waits)?;
    Some(waiting_to_restart(name, script))
}

fn waiting_to_restart(name: &SharedString, script: &ScriptSummary) -> CardLine {
    CardLine::new(format!("Waiting to restart {name}"), Mood::Quiet).path(&script.entry)
}

fn actions(summary: &Summary, names_held: bool) -> Vec<CardAction> {
    let script = &summary.script;
    let stop = script.can_stop.then_some(CardAction::Stop);
    let signed_out = |login: Option<CardAction>| {
        let stop = stop.filter(|_| names_held);
        login.into_iter().chain(stop).collect()
    };
    match &summary.login {
        Login::Online => {
            let show = script.asks.then_some(CardAction::Show);
            let restart = script.can_retry.then_some(CardAction::Restart);
            let actions: Vec<CardAction> = show.into_iter().chain(stop).chain(restart).collect();
            if actions.is_empty() && script.can_run {
                vec![CardAction::Show]
            } else {
                actions
            }
        }
        Login::ChooseServer => signed_out(Some(CardAction::Show)),
        Login::Disconnected => signed_out(Some(CardAction::LogIn)),
        Login::Failed(_) => signed_out(Some(CardAction::EditLogin)),
        Login::Loading(_)
        | Login::LoggingIn { .. }
        | Login::Retrying { .. }
        | Login::Reconnecting
        | Login::Broken(_) => signed_out(None),
    }
}

fn job(summary: &Summary, now: Instant) -> (String, CardJob) {
    let line = |text: String, mood| CardJob::Line(CardLine::new(text, mood));
    match &summary.login {
        Login::Loading(percent) => (
            percent.map_or_else(
                || "Loading".to_owned(),
                |percent| format!("Loading {percent}%"),
            ),
            CardJob::Loading(*percent),
        ),
        Login::LoggingIn { attempt: 1, .. } => {
            ("Logging in".into(), line("Logging in".into(), Mood::Quiet))
        }
        Login::LoggingIn { attempt, of } => (
            format!("Logging in {attempt}/{of}"),
            line(
                format!("Logging in, attempt {attempt} of {of}"),
                Mood::Quiet,
            ),
        ),
        Login::Retrying { attempt, of } => (
            format!("Retrying {attempt}/{of}"),
            line(format!("Retrying, attempt {attempt} of {of}"), Mood::Quiet),
        ),
        Login::Reconnecting => (
            "Reconnecting".into(),
            line("Lost connection, logging back in".into(), Mood::Quiet),
        ),
        Login::ChooseServer => (
            "Choose server".into(),
            line("Pick a server in the game".into(), Mood::Warning),
        ),
        Login::Disconnected => (
            "Disconnected".into(),
            line("Disconnected, auto relogin is off".into(), Mood::Warning),
        ),
        Login::Failed(error) => (
            "Login failed".into(),
            CardJob::Line(CardLine::error(
                capitalized(error),
                "Login failed",
                capitalized(error),
            )),
        ),
        Login::Broken(error) => (
            "Couldn't start".into(),
            CardJob::Line(CardLine::error(
                capitalized(error),
                "Couldn't start",
                capitalized(error),
            )),
        ),
        Login::Online => match summary.script.shown.as_ref().zip(summary.name.as_ref()) {
            Some((script, name)) => {
                let text = |text: String, mood| {
                    CardJob::Line(CardLine::new(text, mood).path(&script.entry))
                };
                match &script.phase {
                    ScriptPhase::Starting | ScriptPhase::Running => (
                        "Running".into(),
                        CardJob::Line(CardLine {
                            activity: summary.activity.clone(),
                            ..CardLine::new(name.clone(), Mood::Plain)
                                .path(&script.entry)
                                .time(script.since.map(|since| span(now - since)))
                        }),
                    ),
                    ScriptPhase::Asking | ScriptPhase::NeedsInput => (
                        "Needs input".into(),
                        text(format!("{name} is waiting for you"), Mood::Warning),
                    ),
                    ScriptPhase::Stopping => (
                        "Stopping".into(),
                        text(format!("Stopping {name}"), Mood::Quiet),
                    ),
                    ScriptPhase::Failed(_) | ScriptPhase::Killed(_) => {
                        let message = script.phase.failure().unwrap_or_default();
                        (
                            "Script failed".into(),
                            CardJob::Line(
                                CardLine::error(
                                    capitalized(message),
                                    format!("{name} failed"),
                                    capitalized(message),
                                )
                                .path(&script.entry),
                            ),
                        )
                    }
                    ScriptPhase::Queued => ("Queued".into(), text(name.to_string(), Mood::Quiet)),
                    ScriptPhase::Held => (
                        "Waiting to restart".into(),
                        CardJob::Line(waiting_to_restart(name, script)),
                    ),
                    ScriptPhase::Loaded => ("Online".into(), text(name.to_string(), Mood::Quiet)),
                    ScriptPhase::Finished | ScriptPhase::Exited | ScriptPhase::Stopped => {
                        ("Online".into(), CardJob::Line(ended(name, script, now)))
                    }
                }
            }
            None => (
                "Online".into(),
                CardJob::Line(CardLine {
                    about: About::Script,
                    ..CardLine::new("No script", Mood::Quiet)
                }),
            ),
        },
    }
}

fn ended(name: &SharedString, script: &ScriptSummary, now: Instant) -> CardLine {
    if let Some(message) = script.phase.failure() {
        return CardLine::error(
            format!("{name} failed: {message}"),
            format!("{name} failed"),
            capitalized(message),
        )
        .path(&script.entry);
    }
    let text = match &script.phase {
        ScriptPhase::Finished | ScriptPhase::Exited => format!("{name} finished"),
        _ => format!("{name} stopped"),
    };
    let text = match script.since {
        Some(since) => format!("{text} {}", ago(now - since)),
        None => text,
    };
    CardLine::new(text, Mood::Quiet).path(&script.entry)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glance {
    pub(super) status: MemberStatus,
    pub(super) state: SharedString,
    pub(super) about: Option<SharedString>,
    pub(super) activity: Option<SharedString>,
    pub(super) time: Option<SharedString>,
    pub(super) note: Option<SharedString>,
    pub(super) server: Option<SharedString>,
    pub(super) script: Option<SharedString>,
    pub(super) queued: usize,
    pub(super) error: Option<SharedString>,
}

impl Glance {
    pub(super) fn quiet(state: impl Into<SharedString>) -> Self {
        Self {
            status: MemberStatus::Idle,
            state: state.into(),
            about: None,
            activity: None,
            time: None,
            note: None,
            server: None,
            script: None,
            queued: 0,
            error: None,
        }
    }

    pub(super) fn sentence(&self) -> SharedString {
        [
            Some(&self.state),
            self.about.as_ref(),
            self.activity.as_ref().or(self.time.as_ref()),
        ]
        .into_iter()
        .flatten()
        .map(SharedString::as_ref)
        .collect::<Vec<_>>()
        .join(" · ")
        .into()
    }
}

pub(super) fn glance(summary: &Summary, now: Instant) -> Glance {
    let online = summary.login == Login::Online;
    let script = summary.script.shown.as_ref().filter(|_| online);
    let phase = script.map(|script| &script.phase);
    let finished = matches!(phase, Some(ScriptPhase::Finished | ScriptPhase::Exited));
    let status = match open_status(summary) {
        MemberStatus::Idle if finished => MemberStatus::Done,
        status => status,
    };
    let server = summary
        .place
        .as_ref()
        .and_then(|place| place.server.clone());
    let (state, job) = job(summary, now);
    let line = match job {
        CardJob::Line(line) => Some(line),
        CardJob::Loading(_) => None,
    };
    let held = held(summary);
    let state = match phase {
        Some(ScriptPhase::Finished | ScriptPhase::Exited) => MemberStatus::Done.label().into(),
        Some(ScriptPhase::Stopped) => "Stopped".into(),
        Some(ScriptPhase::Failed(_) | ScriptPhase::Killed(_)) => {
            MemberStatus::Failed.label().into()
        }
        _ => state.into(),
    };
    let error = line
        .as_ref()
        .and_then(|line| line.detail.as_ref())
        .map(|(_, message)| message.clone());
    let time = script.and_then(|script| {
        let elapsed = now.saturating_duration_since(script.since?);
        match script.phase {
            ScriptPhase::Starting | ScriptPhase::Running => Some(span(elapsed)),
            ScriptPhase::Finished
            | ScriptPhase::Exited
            | ScriptPhase::Stopped
            | ScriptPhase::Failed(_)
            | ScriptPhase::Killed(_) => Some(ago(elapsed)),
            ScriptPhase::Loaded
            | ScriptPhase::Queued
            | ScriptPhase::Held
            | ScriptPhase::Asking
            | ScriptPhase::NeedsInput
            | ScriptPhase::Stopping => None,
        }
    });
    let explains = |line: &CardLine| {
        line.detail.is_none()
            && !line.text.is_empty()
            && (line.about == About::Login || line.mood == Mood::Warning)
    };
    Glance {
        status,
        state,
        about: error
            .clone()
            .or_else(|| held.as_ref().map(|held| held.text.clone()))
            .or_else(|| summary.name.clone().filter(|_| online)),
        activity: summary.activity.clone(),
        time: time.map(Into::into),
        note: line
            .as_ref()
            .filter(|line| explains(line))
            .map(|line| line.text.clone()),
        server,
        script: held.or(line).and_then(|line| line.path),
        queued: summary.script.waiting,
        error,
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

    use super::*;
    use crate::{
        scripting::Limit,
        tabs::{
            jobs::ScriptStatus,
            presence::{
                ScriptState, Waits,
                fixtures::{online, queued, signing_in},
            },
        },
    };

    pub(in super::super) fn phases() -> [ScriptPhase; 13] {
        [
            ScriptPhase::Loaded,
            ScriptPhase::Queued,
            ScriptPhase::Held,
            ScriptPhase::Asking,
            ScriptPhase::Starting,
            ScriptPhase::Running,
            ScriptPhase::NeedsInput,
            ScriptPhase::Stopping,
            ScriptPhase::Finished,
            ScriptPhase::Exited,
            ScriptPhase::Stopped,
            ScriptPhase::Failed("Bank is full".into()),
            ScriptPhase::Killed(Limit::Turn),
        ]
    }

    #[test]
    fn a_card_takes_stop_restart_and_show_from_the_status_flags_in_every_phase() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: None,
        };
        let now = Instant::now();
        for phase in phases() {
            for flags in 0..8 {
                let (asks, can_stop, can_retry) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
                let script = ScriptState::test("/s/daily.ts", phase.clone(), None);
                let mut summary = Summary::test(Login::Online, Some(script));
                summary.script = Arc::new(ScriptStatus {
                    asks,
                    can_stop,
                    can_retry,
                    can_run: false,
                    ..(*summary.script).clone()
                });
                let card = card(&account, &Presence::Open(summary), false, now);
                let allowed = [
                    asks.then_some(CardAction::Show),
                    can_stop.then_some(CardAction::Stop),
                    can_retry.then_some(CardAction::Restart),
                ];
                let allowed: Vec<CardAction> = allowed.into_iter().flatten().collect();
                assert_eq!(card.actions, allowed, "{phase:?}");
            }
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
    fn a_card_offers_restart_only_for_a_script_that_failed() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: None,
        };
        let now = Instant::now();
        for phase in phases() {
            let failed = phase.failure().is_some();
            let ended = matches!(
                phase,
                ScriptPhase::Finished | ScriptPhase::Exited | ScriptPhase::Stopped
            );
            let actions = card(&account, &online("/s/daily.ts", phase.clone()), false, now).actions;
            assert_eq!(actions.contains(&CardAction::Restart), failed, "{phase:?}");
            if ended {
                assert_eq!(actions, [CardAction::Show], "{phase:?}");
            }
        }
    }

    #[test]
    fn a_card_leads_with_its_login_action_and_falls_back_to_show_on_an_idle_tab() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: None,
        };
        let now = Instant::now();
        let actions = |login: Login, phase: Option<ScriptPhase>| {
            let script = phase.map(|phase| ScriptState::test("/s/daily.ts", phase, None));
            let presence = Presence::Open(Summary::test(login, script));
            card(&account, &presence, false, now).actions
        };
        assert_eq!(actions(Login::Online, None), [CardAction::Show]);
        assert_eq!(
            actions(Login::Online, Some(ScriptPhase::Loaded)),
            [CardAction::Show]
        );
        assert_eq!(actions(Login::Online, Some(ScriptPhase::Stopping)), []);
        assert_eq!(actions(Login::Reconnecting, None), []);
        assert_eq!(
            actions(Login::Reconnecting, Some(ScriptPhase::Held)),
            [CardAction::Stop]
        );
        assert_eq!(
            actions(Login::Disconnected, Some(ScriptPhase::Held)),
            [CardAction::LogIn, CardAction::Stop]
        );
        assert_eq!(
            actions(Login::Failed("x".into()), Some(ScriptPhase::Finished)),
            [CardAction::EditLogin]
        );
        assert_eq!(actions(Login::ChooseServer, None), [CardAction::Show]);
    }

    #[test]
    fn a_signed_out_card_offers_its_login_action_and_stop_only_for_the_script_it_names() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: None,
        };
        let now = Instant::now();
        let logins = [
            (Login::Loading(Some(40)), None),
            (Login::LoggingIn { attempt: 2, of: 3 }, None),
            (Login::Retrying { attempt: 2, of: 3 }, None),
            (Login::Reconnecting, None),
            (Login::ChooseServer, Some(CardAction::Show)),
            (Login::Disconnected, Some(CardAction::LogIn)),
            (Login::Failed("x".into()), Some(CardAction::EditLogin)),
            (Login::Broken("x".into()), None),
        ];
        for (login, action) in logins {
            for phase in phases() {
                for flags in 0..8 {
                    let script = ScriptState::test("/s/daily.ts", phase.clone(), None);
                    let mut summary = Summary::test(login.clone(), Some(script));
                    let can_stop = flags & 2 != 0;
                    summary.script = Arc::new(ScriptStatus {
                        asks: flags & 1 != 0,
                        can_stop,
                        can_retry: flags & 4 != 0,
                        ..(*summary.script).clone()
                    });
                    let card = card(&account, &Presence::Open(summary), false, now);
                    let named = card.held.is_some();
                    assert_eq!(named, phase == ScriptPhase::Held, "{login:?} {phase:?}");
                    let stop = (named && can_stop).then_some(CardAction::Stop);
                    let offered: Vec<CardAction> = action.into_iter().chain(stop).collect();
                    assert_eq!(card.actions, offered, "{login:?} {phase:?} {flags}");
                }
            }
        }
    }

    #[test]
    fn every_session_state_reads_as_one_of_seven_words() {
        let failed = ScriptPhase::Failed("Bank is full".into());
        let cases = [
            (Presence::Closed(None), MemberStatus::NotOpen),
            (
                Presence::Waiting(Waits::ToOpen(None)),
                MemberStatus::Starting,
            ),
            (Presence::Unopened("No player".into()), MemberStatus::Failed),
            (signing_in(Login::Loading(Some(40))), MemberStatus::Starting),
            (
                signing_in(Login::LoggingIn { attempt: 2, of: 3 }),
                MemberStatus::Starting,
            ),
            (
                signing_in(Login::Retrying { attempt: 1, of: 3 }),
                MemberStatus::Starting,
            ),
            (signing_in(Login::Reconnecting), MemberStatus::Starting),
            (signing_in(Login::ChooseServer), MemberStatus::NeedsYou),
            (signing_in(Login::Disconnected), MemberStatus::NeedsYou),
            (signing_in(Login::Failed("x".into())), MemberStatus::Failed),
            (signing_in(Login::Broken("x".into())), MemberStatus::Failed),
            (signing_in(Login::Online), MemberStatus::Idle),
            (
                online("/s/a.ts", ScriptPhase::Running),
                MemberStatus::Running,
            ),
            (
                online("/s/a.ts", ScriptPhase::Stopping),
                MemberStatus::Running,
            ),
            (
                online("/s/a.ts", ScriptPhase::Queued),
                MemberStatus::Starting,
            ),
            (
                online("/s/a.ts", ScriptPhase::NeedsInput),
                MemberStatus::NeedsYou,
            ),
            (online("/s/a.ts", failed), MemberStatus::Failed),
            (online("/s/a.ts", ScriptPhase::Finished), MemberStatus::Idle),
            (online("/s/a.ts", ScriptPhase::Stopped), MemberStatus::Idle),
        ];
        for (presence, expected) in cases {
            assert_eq!(status(&presence, false), expected, "{presence:?}");
        }
    }

    #[test]
    fn done_only_replaces_a_quiet_status() {
        assert_eq!(status(&Presence::Closed(None), true), MemberStatus::Done);
        assert_eq!(
            status(&online("/s/a.ts", ScriptPhase::Finished), true),
            MemberStatus::Done
        );
        assert_eq!(
            status(&online("/s/a.ts", ScriptPhase::Running), true),
            MemberStatus::Running
        );
        assert_eq!(
            status(&signing_in(Login::Disconnected), true),
            MemberStatus::NeedsYou
        );
    }

    #[test]
    fn a_card_says_when_its_script_ended_and_which_script_is_queued() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: Some("Twig".into()),
        };
        let now = Instant::now();
        let ended = Presence::Closed(Some(ScriptState::test(
            "/s/daily.ts",
            ScriptPhase::Finished,
            Some(now - Duration::from_secs(20 * 60)),
        )));
        let job = |presence: &Presence| match card(&account, presence, false, now).job {
            CardJob::Line(line) => (
                line.text.to_string(),
                line.time.map(|time| time.to_string()),
            ),
            CardJob::Loading(_) => (String::new(), None),
        };
        assert_eq!(job(&ended).0, "daily.ts finished 20m ago");
        let queued = Presence::Waiting(Waits::ToOpen(Some(queued("/s/daily.ts"))));
        assert_eq!(job(&queued), ("daily.ts".to_owned(), None));
        let held = online("/s/daily.ts", ScriptPhase::Held);
        assert_eq!(job(&held).0, "Waiting to restart daily.ts");
        let idle = signing_in(Login::Online);
        assert_eq!(card(&account, &idle, true, now).status, MemberStatus::Done);
        assert_eq!(card(&account, &idle, true, now).about(), About::Script);
        let loading = signing_in(Login::Loading(None));
        assert_eq!(card(&account, &loading, false, now).about(), About::Login);
        assert_eq!(
            card(&account, &Presence::Closed(None), false, now)
                .place
                .text,
            "Twig"
        );
        let failed = online(
            "/s/daily.ts",
            ScriptPhase::Failed("couldn't join house-12345678, the room is full".into()),
        );
        let CardJob::Line(line) = card(&account, &failed, false, now).job else {
            panic!("a failed script names its error");
        };
        assert_eq!(line.text, "Couldn't join house-12345678, the room is full");
        assert_eq!(
            line.detail,
            Some((
                "daily.ts failed".into(),
                "Couldn't join house-12345678, the room is full".into()
            ))
        );
    }

    #[test]
    fn a_tab_that_is_signed_out_still_names_the_script_waiting_to_restart() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: Some("Twig".into()),
        };
        let now = Instant::now();
        let held = |login: Login| {
            let script = ScriptState::test("/s/daily.ts", ScriptPhase::Held, Some(now));
            Summary::test(login, Some(script))
        };
        let cases = [
            (Login::Disconnected, "Disconnected"),
            (Login::Reconnecting, "Reconnecting"),
            (Login::LoggingIn { attempt: 2, of: 3 }, "Logging in 2/3"),
            (Login::Retrying { attempt: 2, of: 3 }, "Retrying 2/3"),
        ];
        for (login, state) in cases {
            let glance = glance(&held(login.clone()), now);
            assert_eq!(
                glance.sentence(),
                format!("{state} · Waiting to restart daily.ts"),
                "{login:?}"
            );
            assert_eq!(glance.script.as_deref(), Some("/s/daily.ts"), "{login:?}");

            let card = card(&account, &Presence::Open(held(login.clone())), false, now);
            assert_eq!(card.state, state, "{login:?}");
            assert_eq!(card.about(), About::Login, "{login:?}");
            let script = card.held.as_ref().expect("the card names the script");
            assert_eq!(script.text, "Waiting to restart daily.ts", "{login:?}");
            assert_eq!(script.path.as_deref(), Some("/s/daily.ts"), "{login:?}");
            assert!(card.matches(&account, "restart daily"), "{login:?}");
        }
        let online = card(&account, &Presence::Open(held(Login::Online)), false, now);
        assert!(online.held.is_none(), "an online card says it once");
        let signed_out = Presence::Open(held(Login::Disconnected));
        let actions = card(&account, &signed_out, false, now).actions;
        assert_eq!(actions, [CardAction::LogIn, CardAction::Stop]);
        let away = glance(&held(Login::Disconnected), now);
        assert_eq!(away.status, MemberStatus::NeedsYou);
        assert_eq!(
            away.note.as_deref(),
            Some("Disconnected, auto relogin is off")
        );
    }

    #[test]
    fn a_tab_glance_leads_with_its_state_then_the_script_or_the_error() {
        let now = Instant::now();
        let minutes = |minutes: u64| Some(now - Duration::from_secs(minutes * 60));
        let tab = |login: Login, script: Option<(ScriptPhase, Option<Instant>)>| Summary {
            place: Some(crate::tabs::presence::Place {
                server: Some("Twig".into()),
                area: None,
                cell: None,
            }),
            ..Summary::test(
                login,
                script.map(|(phase, since)| ScriptState::test("/s/daily.ts", phase, since)),
            )
        };
        let online = |phase, since| tab(Login::Online, Some((phase, since)));
        let failed = ScriptPhase::Failed("bank is full".into());
        let cases = [
            (tab(Login::Online, None), MemberStatus::Idle, "Online"),
            (
                online(ScriptPhase::Running, minutes(14)),
                MemberStatus::Running,
                "Running · daily.ts · 14m",
            ),
            (
                online(ScriptPhase::NeedsInput, minutes(14)),
                MemberStatus::NeedsYou,
                "Needs input · daily.ts",
            ),
            (
                online(ScriptPhase::Stopping, minutes(14)),
                MemberStatus::Running,
                "Stopping · daily.ts",
            ),
            (
                online(ScriptPhase::Queued, None),
                MemberStatus::Starting,
                "Queued · daily.ts",
            ),
            (
                online(ScriptPhase::Held, None),
                MemberStatus::Starting,
                "Waiting to restart · daily.ts",
            ),
            (
                online(failed, minutes(3)),
                MemberStatus::Failed,
                "Failed · Bank is full · 3m ago",
            ),
            (
                online(ScriptPhase::Finished, minutes(20)),
                MemberStatus::Done,
                "Done · daily.ts · 20m ago",
            ),
            (
                online(ScriptPhase::Stopped, minutes(2)),
                MemberStatus::Idle,
                "Stopped · daily.ts · 2m ago",
            ),
            (
                tab(Login::Loading(Some(46)), None),
                MemberStatus::Starting,
                "Loading 46%",
            ),
            (
                tab(
                    Login::LoggingIn { attempt: 2, of: 3 },
                    Some((ScriptPhase::Queued, None)),
                ),
                MemberStatus::Starting,
                "Logging in 2/3",
            ),
            (
                tab(Login::Reconnecting, None),
                MemberStatus::Starting,
                "Reconnecting",
            ),
            (
                tab(Login::ChooseServer, None),
                MemberStatus::NeedsYou,
                "Choose server",
            ),
            (
                tab(Login::Disconnected, None),
                MemberStatus::NeedsYou,
                "Disconnected",
            ),
            (
                tab(Login::Failed("wrong password".into()), None),
                MemberStatus::Failed,
                "Login failed · Wrong password",
            ),
        ];
        for (summary, status, sentence) in cases {
            let glance = glance(&summary, now);
            assert_eq!(glance.status, status, "{summary:?}");
            assert_eq!(glance.sentence(), sentence, "{summary:?}");
        }

        let ready = glance(&online(ScriptPhase::Loaded, None), now);
        assert_eq!(ready.status, MemberStatus::Idle);
        assert_eq!(ready.sentence(), "Online · daily.ts");
        assert_eq!(ready.script.as_deref(), Some("/s/daily.ts"));
        let loaded = Some((ScriptPhase::Loaded, None));
        let away = glance(&tab(Login::Disconnected, loaded), now);
        assert_eq!(away.sentence(), "Disconnected");
        assert_eq!(away.script, None);

        let waiting = glance(&online(ScriptPhase::NeedsInput, minutes(1)), now);
        assert_eq!(waiting.note.as_deref(), Some("daily.ts is waiting for you"));
        let disconnected = glance(&tab(Login::Disconnected, None), now);
        assert_eq!(
            disconnected.note.as_deref(),
            Some("Disconnected, auto relogin is off")
        );
        let failed = glance(
            &online(ScriptPhase::Failed("bank is full".into()), None),
            now,
        );
        assert_eq!(failed.error.as_deref(), Some("Bank is full"));
        assert_eq!(failed.script.as_deref(), Some("/s/daily.ts"));
        assert_eq!(failed.note, None);
        let running = glance(&online(ScriptPhase::Running, minutes(1)), now);
        assert_eq!((running.note, running.error), (None, None));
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
