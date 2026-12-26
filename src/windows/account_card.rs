use std::{
    path::Path,
    time::{Duration, Instant},
};

use gpui::SharedString;

use super::{capitalized, scripts::home_relative};
use crate::{
    accounts::Account,
    automation::auto_relogin::Relogin,
    tabs::{
        jobs::{ScriptPhase, ScriptSummary, ScriptTime},
        presence::{Login, Presence, Standing, Summary, Waits},
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mood {
    Quiet,
    Plain,
    Warning,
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
            ..Self::new(text, Mood::Warning)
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
    pub(super) standing: Standing,
    pub(super) state: SharedString,
    pub(super) job: CardJob,
    pub(super) held: Option<CardLine>,
    pub(super) queue: Option<SharedString>,
    pub(super) place: CardLine,
    pub(super) who: Option<SharedString>,
    pub(super) actions: Vec<CardAction>,
    redacted: Option<SharedString>,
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
        if let Some(alias) = &self.redacted {
            return [alias, &self.place.text]
                .iter()
                .any(|text| text.to_lowercase().contains(&query));
        }
        let job = match &self.job {
            CardJob::Line(line) => line.text.as_ref(),
            CardJob::Loading(_) => "",
        };
        let held = self.held.as_ref().map(|line| line.text.as_ref());
        [
            account.name.as_str(),
            account.username.as_str(),
            self.standing.label(),
            &self.state,
            &self.place.text,
            self.who.as_deref().unwrap_or_default(),
            job,
            held.unwrap_or_default(),
            self.queue.as_deref().unwrap_or_default(),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(&query))
    }
}

pub(super) fn card(account: &Account, presence: &Presence, now: Instant) -> Card {
    build_card(account.server.as_deref(), presence, now, None)
}

pub(super) fn redacted_card(
    alias: SharedString,
    account: &Account,
    presence: &Presence,
    now: Instant,
) -> Card {
    build_card(account.server.as_deref(), presence, now, Some(alias))
}

fn build_card(
    server: Option<&str>,
    presence: &Presence,
    now: Instant,
    redacted: Option<SharedString>,
) -> Card {
    let standing = presence.standing();
    let saved = CardLine::new(server.unwrap_or_default().to_owned(), Mood::Quiet);
    let closed = |state: &str, job: CardJob, action: Option<CardAction>| Card {
        standing,
        state: state.to_owned().into(),
        job,
        held: None,
        queue: None,
        place: saved.clone(),
        who: None,
        actions: action.into_iter().collect(),
        redacted: redacted.clone(),
    };
    match presence {
        Presence::Open(summary) => open(summary, standing, saved, now, redacted),
        Presence::Waiting(waits) => {
            let queued = waits.queued();
            let named = queued.map(|_| &ScriptPhase::Queued);
            Card {
                queue: match waits {
                    Waits::ToOpen(launch) => launch
                        .as_ref()
                        .and_then(|launch| queue_label(launch.waiting, true, named)),
                    Waits::ToLogIn(summary) => {
                        queue_label(summary.script.waiting, summary.script.playing, named)
                    }
                },
                ..closed(
                    "Queued",
                    CardJob::Line(match queued {
                        Some((name, entry)) => CardLine::new(name.clone(), Mood::Quiet).path(entry),
                        None => CardLine::new("", Mood::Quiet),
                    }),
                    None,
                )
            }
        }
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

fn open(
    summary: &Summary,
    standing: Standing,
    saved: CardLine,
    now: Instant,
    redacted: Option<SharedString>,
) -> Card {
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
    let held = held(summary);
    let script = &summary.script;
    let named = match held {
        Some(_) => Some(&ScriptPhase::Held),
        None => summary.leading_script().map(|script| &script.phase),
    };
    Card {
        standing,
        state: says(summary, time(summary, now).as_deref()).into(),
        job: job(summary, now),
        actions: actions(summary, held.is_some()),
        queue: queue_label(script.waiting, script.playing, named),
        held,
        place,
        who,
        redacted,
    }
}

fn queue_label(waiting: usize, playing: bool, named: Option<&ScriptPhase>) -> Option<SharedString> {
    let (count, follows) = match named {
        Some(ScriptPhase::Queued) => (waiting.saturating_sub(1), true),
        Some(
            ScriptPhase::Held
            | ScriptPhase::Running
            | ScriptPhase::NeedsInput
            | ScriptPhase::Stopping,
        ) => (waiting, true),
        Some(
            ScriptPhase::Loaded
            | ScriptPhase::Finished
            | ScriptPhase::Stopped
            | ScriptPhase::Failed(_),
        )
        | None => (waiting, false),
    };
    let label = match (follows, playing) {
        _ if count == 0 => return None,
        (true, true) => format!("+{count} queued"),
        (true, false) => format!("+{count} paused"),
        (false, true) => format!("{count} queued"),
        (false, false) => format!("{count} queued · paused"),
    };
    Some(label.into())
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
        login if summary.asking() || (*login == Login::LoggedOut && script.live) => {
            let show = script.asks.then_some(CardAction::Show);
            show.into_iter().chain(stop).collect()
        }
        Login::ChooseServer => signed_out(Some(CardAction::Show)),
        Login::Disconnected(_) | Login::LoggedOut => signed_out(Some(CardAction::LogIn)),
        Login::Failed(_) => signed_out(Some(CardAction::EditLogin)),
        Login::Loading(_)
        | Login::LoggingIn { .. }
        | Login::Joining
        | Login::Reconnecting
        | Login::Broken(_) => signed_out(None),
    }
}

fn time(summary: &Summary, now: Instant) -> Option<String> {
    Some(match summary.leading_script()?.time()? {
        ScriptTime::Running(since) => span(now.saturating_duration_since(since)),
        ScriptTime::Ended(at) => ago(now.saturating_duration_since(at)),
    })
}

fn says(summary: &Summary, time: Option<&str>) -> String {
    let with_time = |text: &str| match time {
        Some(time) => format!("{text} {time}"),
        None => text.to_owned(),
    };
    if let Some(script) = summary.leading_script() {
        return match script.phase {
            ScriptPhase::Loaded => "Online".to_owned(),
            ScriptPhase::Queued => "Queued".to_owned(),
            ScriptPhase::Held => "Waiting to restart".to_owned(),
            ScriptPhase::Running => with_time("Running"),
            ScriptPhase::NeedsInput => "Waiting for your answer".to_owned(),
            ScriptPhase::Stopping => "Stopping".to_owned(),
            ScriptPhase::Finished if summary.login == Login::LoggedOut => {
                format!("{}, not logged in", with_time("Done"))
            }
            ScriptPhase::Finished => with_time("Done"),
            ScriptPhase::Stopped => with_time("Stopped"),
            ScriptPhase::Failed(_) => with_time("Script failed"),
        };
    }
    match summary.login {
        Login::Loading(_) => "Loading".to_owned(),
        Login::LoggingIn { attempt, of } => logging_in(attempt, of),
        Login::Joining => "Logging in".to_owned(),
        Login::ChooseServer => "Needs you".to_owned(),
        Login::Online => "Online".to_owned(),
        Login::Reconnecting => RECONNECTING.to_owned(),
        Login::Disconnected(Relogin::GaveUp(_)) => "Auto relogin gave up".to_owned(),
        Login::Disconnected(Relogin::Off) => "Auto relogin is off".to_owned(),
        Login::Disconnected(Relogin::On) => "Needs you".to_owned(),
        Login::LoggedOut => "Not logged in".to_owned(),
        Login::Failed(_) => "Login failed".to_owned(),
        Login::Broken(_) => "Couldn't start".to_owned(),
    }
}

const RECONNECTING: &str = "Lost connection, logging back in";

fn logging_in(attempt: u32, of: u32) -> String {
    match attempt {
        ..=1 => "Logging in".to_owned(),
        _ => format!("Logging in, attempt {attempt} of {of}"),
    }
}

fn job(summary: &Summary, now: Instant) -> CardJob {
    let line = |text: &str, mood| CardJob::Line(CardLine::new(text.to_owned(), mood));
    let failed = |title: &'static str, error: &SharedString| {
        CardJob::Line(CardLine::error(
            capitalized(error),
            title,
            capitalized(error),
        ))
    };
    if let Some((script, name)) = summary.leading_script().zip(summary.name.as_ref()) {
        return script_job(summary, script, name, now);
    }
    match &summary.login {
        Login::Loading(percent) => CardJob::Loading(*percent),
        Login::LoggingIn { attempt, of } => line(&logging_in(*attempt, *of), Mood::Quiet),
        Login::Joining => line("Logging in", Mood::Quiet),
        Login::Reconnecting => line(RECONNECTING, Mood::Quiet),
        Login::ChooseServer => line("Pick a server in the game", Mood::Warning),
        Login::Disconnected(relogin) => {
            let text = match relogin {
                Relogin::GaveUp(_) => "Disconnected, auto relogin gave up",
                Relogin::Off => "Disconnected, auto relogin is off",
                Relogin::On => "Disconnected",
            };
            line(text, Mood::Warning)
        }
        Login::Failed(error) => failed("Login failed", error),
        Login::Broken(error) => failed("Couldn't start", error),
        Login::Online | Login::LoggedOut => {
            let script = &summary.script;
            let shown = script
                .shown
                .as_ref()
                .filter(|shown| !matches!(shown.phase, ScriptPhase::Queued | ScriptPhase::Held));
            if let Some((shown, name)) = shown.zip(summary.name.as_ref()) {
                return script_job(summary, shown, name, now);
            }
            if summary.login == Login::LoggedOut {
                return line("Not logged in", Mood::Quiet);
            }
            let text = if script.shown.is_none() && script.waiting == 0 {
                "No script"
            } else {
                ""
            };
            CardJob::Line(CardLine {
                about: About::Script,
                ..CardLine::new(text, Mood::Quiet)
            })
        }
    }
}

fn script_job(
    summary: &Summary,
    script: &ScriptSummary,
    name: &SharedString,
    now: Instant,
) -> CardJob {
    let text = |text: String, mood| CardLine::new(text, mood).path(&script.entry);
    CardJob::Line(match &script.phase {
        ScriptPhase::Running => CardLine {
            activity: summary.activity.clone(),
            ..text(name.to_string(), Mood::Plain).time(time(summary, now))
        },
        ScriptPhase::NeedsInput => text(format!("{name} is waiting for you"), Mood::Warning),
        ScriptPhase::Stopping => text(format!("Stopping {name}"), Mood::Quiet),
        ScriptPhase::Failed(message) => CardLine::error(
            capitalized(message),
            format!("{name} failed"),
            capitalized(message),
        )
        .path(&script.entry),
        ScriptPhase::Queued | ScriptPhase::Loaded => text(name.to_string(), Mood::Quiet),
        ScriptPhase::Held => waiting_to_restart(name, script),
        ScriptPhase::Finished | ScriptPhase::Stopped => ended(name, script, now),
    })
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
        ScriptPhase::Finished => format!("{name} finished"),
        _ => format!("{name} stopped"),
    };
    let text = match script.time() {
        Some(ScriptTime::Ended(at)) => format!("{text} {}", ago(now - at)),
        _ => text,
    };
    CardLine::new(text, Mood::Quiet).path(&script.entry)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glance {
    pub(super) standing: Standing,
    pub(super) time: Option<SharedString>,
    pub(super) says: SharedString,
    pub(super) script: Option<SharedString>,
    pub(super) path: Option<SharedString>,
    pub(super) detail: Option<SharedString>,
    pub(super) queued: usize,
    pub(super) server: Option<SharedString>,
}

impl Glance {
    pub(super) fn waiting_to_log_in(self) -> Self {
        Self {
            standing: Standing::Starting,
            time: None,
            says: "Queued".into(),
            detail: None,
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
        Some(match detail.lines().next() {
            Some(line) if line.len() < detail.len() => line.to_owned().into(),
            _ => detail.clone(),
        })
    }

    pub(super) fn sentence(&self) -> SharedString {
        [Some(&self.says), self.script.as_ref(), self.detail.as_ref()]
            .into_iter()
            .flatten()
            .map(SharedString::as_ref)
            .collect::<Vec<_>>()
            .join(" · ")
            .into()
    }
}

pub(super) fn glance(summary: &Summary, question: Option<&str>, now: Instant) -> Glance {
    let time = time(summary, now);
    let detail = match summary.leading_script().map(|script| &script.phase) {
        Some(ScriptPhase::Failed(message)) => Some(capitalized(message).into()),
        Some(ScriptPhase::NeedsInput) => {
            Some(question.unwrap_or("Missing input").to_owned().into())
        }
        Some(ScriptPhase::Running) => summary.activity.clone(),
        Some(_) => None,
        None => match &summary.login {
            Login::ChooseServer => Some("Choose a server".into()),
            Login::Disconnected(_) => Some("Disconnected".into()),
            Login::Failed(error) | Login::Broken(error) => Some(capitalized(error).into()),
            _ => None,
        },
    };
    Glance {
        standing: summary.standing(),
        says: says(summary, time.as_deref()).into(),
        time: time.map(Into::into),
        script: summary.name.clone(),
        path: summary
            .script
            .shown
            .as_ref()
            .map(|script| home_relative(&script.entry)),
        detail,
        queued: summary.script.waiting,
        server: summary
            .place
            .as_ref()
            .and_then(|place| place.server.clone()),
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
    use crate::tabs::{
        jobs::ScriptStatus,
        presence::{
            ScriptState, Waits,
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

    fn queue_on(presence: &Presence) -> (String, Option<String>) {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: None,
        };
        let card = card(&account, presence, Instant::now());
        let script = match &card.job {
            CardJob::Line(line) => line.text.to_string(),
            CardJob::Loading(_) => String::new(),
        };
        if let Some(queue) = &card.queue {
            assert!(card.matches(&account, queue), "search finds {queue}");
        }
        (script, card.queue.map(|queue| queue.to_string()))
    }

    #[test]
    fn a_card_counts_the_scripts_behind_the_one_it_names() {
        let cases = [
            (ScriptPhase::Running, "daily.ts"),
            (ScriptPhase::NeedsInput, "daily.ts is waiting for you"),
            (ScriptPhase::Stopping, "Stopping daily.ts"),
            (ScriptPhase::Held, "Waiting to restart daily.ts"),
        ];
        for (phase, script) in cases {
            let tab = |waiting, playing| {
                queue_on(&with_queue(
                    online("/s/daily.ts", phase.clone()),
                    waiting,
                    playing,
                ))
            };
            let queue = |label: &str| (script.to_owned(), Some(label.to_owned()));
            assert_eq!(tab(2, true), queue("+2 queued"), "{phase:?}");
            assert_eq!(tab(2, false), queue("+2 paused"), "{phase:?}");
            assert_eq!(tab(0, true), (script.to_owned(), None), "{phase:?}");
        }
    }

    #[test]
    fn a_queued_script_is_left_out_of_the_count_behind_it() {
        let logging_in = |script| {
            Presence::Waiting(Waits::ToLogIn(Summary::test(
                Login::LoggingIn { attempt: 1, of: 3 },
                script,
            )))
        };
        let tabs = [
            Presence::Waiting(Waits::to_open(queued("/s/daily.ts"))),
            logging_in(Some(queued("/s/daily.ts"))),
            online("/s/daily.ts", ScriptPhase::Queued),
        ];
        for tab in tabs {
            let one = with_queue(tab.clone(), 1, true);
            assert_eq!(queue_on(&one), ("daily.ts".into(), None), "{tab:?}");
            let three = with_queue(tab.clone(), 3, true);
            assert_eq!(
                queue_on(&three),
                ("daily.ts".into(), Some("+2 queued".into())),
                "{tab:?}"
            );
        }
        assert_eq!(
            queue_on(&with_queue(logging_in(None), 2, false)),
            (String::new(), Some("2 queued · paused".into()))
        );
    }

    #[test]
    fn a_paused_queue_takes_the_place_of_no_script() {
        let idle = signing_in(Login::Online);
        assert_eq!(queue_on(&idle), ("No script".into(), None));
        assert_eq!(
            queue_on(&with_queue(idle, 2, false)),
            (String::new(), Some("2 queued · paused".into()))
        );
    }

    #[test]
    fn a_paused_queue_shows_beside_the_script_that_ended_or_was_loaded() {
        let cases = [
            (ScriptPhase::Loaded, "daily.ts"),
            (ScriptPhase::Finished, "daily.ts finished"),
            (ScriptPhase::Stopped, "daily.ts stopped"),
            (ScriptPhase::Failed("bank is full".into()), "Bank is full"),
        ];
        for (phase, script) in cases {
            let tab = with_queue(online("/s/daily.ts", phase.clone()), 3, false);
            assert_eq!(
                queue_on(&tab),
                (script.to_owned(), Some("3 queued · paused".into())),
                "{phase:?}"
            );
        }
    }

    #[test]
    fn a_signed_out_card_counts_every_script_it_does_not_name() {
        let loading = Presence::Open(Summary::test(
            Login::Loading(Some(40)),
            Some(queued("/s/daily.ts")),
        ));
        let (_, queue) = queue_on(&with_queue(loading, 3, true));
        assert_eq!(queue.as_deref(), Some("3 queued"));
        let held = Presence::Open(Summary::test(
            DISCONNECTED,
            Some(ScriptState::test("/s/daily.ts", ScriptPhase::Held, None)),
        ));
        let (_, queue) = queue_on(&with_queue(held, 2, true));
        assert_eq!(queue.as_deref(), Some("+2 queued"));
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
                let card = card(&account, &Presence::Open(summary), now);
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
            let ended = matches!(phase, ScriptPhase::Finished | ScriptPhase::Stopped);
            let actions = card(&account, &online("/s/daily.ts", phase.clone()), now).actions;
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
            card(&account, &presence, now).actions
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
            actions(DISCONNECTED, Some(ScriptPhase::Held)),
            [CardAction::LogIn, CardAction::Stop]
        );
        assert_eq!(
            actions(Login::Failed("x".into()), Some(ScriptPhase::Finished)),
            [CardAction::EditLogin]
        );
        assert_eq!(actions(Login::ChooseServer, None), [CardAction::Show]);
        assert_eq!(actions(Login::LoggedOut, None), [CardAction::LogIn]);
        assert_eq!(
            actions(Login::LoggedOut, Some(ScriptPhase::Finished)),
            [CardAction::LogIn]
        );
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
            (Login::Reconnecting, None),
            (Login::Joining, None),
            (Login::ChooseServer, Some(CardAction::Show)),
            (DISCONNECTED, Some(CardAction::LogIn)),
            (Login::Disconnected(Relogin::On), Some(CardAction::LogIn)),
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
                    let card = card(&account, &Presence::Open(summary), now);
                    let named = card.held.is_some();
                    assert_eq!(named, phase == ScriptPhase::Held, "{login:?} {phase:?}");
                    let asking = phase == ScriptPhase::NeedsInput;
                    let stop = ((named || asking) && can_stop).then_some(CardAction::Stop);
                    let first = match asking {
                        true => (flags & 1 != 0).then_some(CardAction::Show),
                        false => action,
                    };
                    let offered: Vec<CardAction> = first.into_iter().chain(stop).collect();
                    assert_eq!(card.actions, offered, "{login:?} {phase:?} {flags}");
                }
            }
        }
    }

    #[test]
    fn a_script_that_logged_out_and_kept_going_can_still_be_stopped() {
        let account = Account {
            name: "Main".into(),
            username: "main".into(),
            password: String::new(),
            server: None,
        };
        let offered = |phase: ScriptPhase, asks: bool| {
            let script = ScriptState::test("/s/daily.ts", phase, None);
            let mut summary = Summary::test(Login::LoggedOut, Some(script));
            summary.script = Arc::new(ScriptStatus {
                live: true,
                asks,
                can_stop: true,
                ..(*summary.script).clone()
            });
            card(&account, &Presence::Open(summary), Instant::now()).actions
        };
        assert_eq!(offered(ScriptPhase::Running, false), [CardAction::Stop]);
        assert_eq!(
            offered(ScriptPhase::NeedsInput, true),
            [CardAction::Show, CardAction::Stop]
        );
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
        let job = |presence: &Presence| match card(&account, presence, now).job {
            CardJob::Line(line) => (
                line.text.to_string(),
                line.time.map(|time| time.to_string()),
            ),
            CardJob::Loading(_) => (String::new(), None),
        };
        assert_eq!(job(&ended).0, "daily.ts finished 20m ago");
        let queued = Presence::Waiting(Waits::to_open(queued("/s/daily.ts")));
        assert_eq!(job(&queued), ("daily.ts".to_owned(), None));
        let held = online("/s/daily.ts", ScriptPhase::Held);
        assert_eq!(job(&held).0, "Waiting to restart daily.ts");
        let idle = signing_in(Login::Online);
        assert_eq!(card(&account, &idle, now).state, "Online");
        assert_eq!(card(&account, &idle, now).about(), About::Script);
        let finished = online("/s/daily.ts", ScriptPhase::Finished);
        assert_eq!(card(&account, &finished, now).state, "Done");
        let logged_out = |phase| {
            let script = ScriptState::test("/s/daily.ts", phase, Some(now));
            Presence::Open(Summary::test(Login::LoggedOut, Some(script)))
        };
        assert_eq!(job(&idle).0, "No script");
        assert_eq!(job(&signing_in(Login::LoggedOut)).0, "Not logged in");
        assert_eq!(job(&logged_out(ScriptPhase::Loaded)).0, "daily.ts");
        assert_eq!(
            job(&logged_out(ScriptPhase::Finished)).0,
            "daily.ts finished just now"
        );
        assert_eq!(job(&logged_out(ScriptPhase::Held)).0, "Not logged in");
        let loading = signing_in(Login::Loading(None));
        assert_eq!(card(&account, &loading, now).about(), About::Login);
        assert_eq!(
            card(&account, &Presence::Closed(None), now).place.text,
            "Twig"
        );
        let failed = online(
            "/s/daily.ts",
            ScriptPhase::Failed("couldn't join house-12345678, the room is full".into()),
        );
        let CardJob::Line(line) = card(&account, &failed, now).job else {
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
            (DISCONNECTED, "Auto relogin is off"),
            (Login::Disconnected(Relogin::On), "Needs you"),
            (
                Login::Disconnected(Relogin::GaveUp("no server".into())),
                "Auto relogin gave up",
            ),
            (Login::Joining, "Logging in"),
            (Login::Reconnecting, "Lost connection, logging back in"),
            (Login::LoggingIn { attempt: 1, of: 3 }, "Logging in"),
            (
                Login::LoggingIn { attempt: 2, of: 3 },
                "Logging in, attempt 2 of 3",
            ),
        ];
        for (login, state) in cases {
            let glance = glance(&held(login.clone()), None, now);
            assert_eq!(glance.says, state, "{login:?}");
            assert_eq!(glance.script.as_deref(), Some("daily.ts"), "{login:?}");
            assert_eq!(glance.path.as_deref(), Some("/s/daily.ts"), "{login:?}");

            let card = card(&account, &Presence::Open(held(login.clone())), now);
            assert_eq!(card.state, state, "{login:?}");
            assert_eq!(card.about(), About::Login, "{login:?}");
            let script = card.held.as_ref().expect("the card names the script");
            assert_eq!(script.text, "Waiting to restart daily.ts", "{login:?}");
            assert_eq!(script.path.as_deref(), Some("/s/daily.ts"), "{login:?}");
            assert!(card.matches(&account, "restart daily"), "{login:?}");
        }
        let online = card(&account, &Presence::Open(held(Login::Online)), now);
        assert!(online.held.is_none(), "an online card says it once");
        let signed_out = Presence::Open(held(DISCONNECTED));
        let actions = card(&account, &signed_out, now).actions;
        assert_eq!(actions, [CardAction::LogIn, CardAction::Stop]);
    }

    #[test]
    fn a_tab_that_reads_running_or_done_always_says_for_how_long() {
        let now = Instant::now();
        let since = Some(now - Duration::from_secs(14 * 60));
        for login in [Login::Online, Login::LoggedOut] {
            for phase in phases() {
                let script = ScriptState::test("/s/daily.ts", phase.clone(), since);
                let summary = Summary::test(login.clone(), Some(script));
                let label = glance(&summary, None, now).label();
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
                "Waiting for your answer",
                script,
                Some("Which quest first?"),
            ),
            (
                online(ScriptPhase::Failed("bank is full".into()), minutes(3)),
                "Needs you",
                "Script failed 3m ago",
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
                Some("Choose a server"),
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
                "Waiting for your answer",
                script,
                Some("Which quest first?"),
            ),
        ];
        for (summary, label, says, script, detail) in cases {
            let glance = glance(&summary, Some("Which quest first?"), now);
            assert_eq!(glance.label(), label, "{summary:?}");
            assert_eq!(glance.says, says, "{summary:?}");
            assert_eq!(glance.script.as_deref(), script, "{summary:?}");
            assert_eq!(glance.detail.as_deref(), detail, "{summary:?}");
        }

        let failed = glance(
            &online(ScriptPhase::Failed("bank is full".into()), minutes(3)),
            None,
            now,
        );
        assert_eq!(
            failed.sentence(),
            "Script failed 3m ago · daily.ts · Bank is full"
        );
        let asks_nothing = glance(&online(ScriptPhase::NeedsInput, None), None, now);
        assert_eq!(asks_nothing.detail.as_deref(), Some("Missing input"));
    }

    #[test]
    fn a_row_shows_only_the_first_line_of_an_error() {
        let failed = ScriptPhase::Failed("bank is full\n  at farm (daily.ts:3)".into());
        let script = ScriptState::test("/s/daily.ts", failed, None);
        let glance = glance(
            &Summary::test(Login::Online, Some(script)),
            None,
            Instant::now(),
        );
        assert_eq!(glance.first_detail_line().as_deref(), Some("Bank is full"));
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
