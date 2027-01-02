use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::{DateTime, Local};
use gpui::{Context, SharedString, Task};

use super::jobs::RunEvent;
use crate::{
    automation::watchdog::{WatchdogAction, WatchdogTrigger},
    scripting::{Level, Limit, Outcome},
};

const MAX_ENTRIES: usize = 5_000;
const MAX_BYTES: usize = 4 << 20;
const MAX_TEXT: usize = 16 << 10;
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LogEntryId(u64);

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LogEntry {
    pub(crate) id: LogEntryId,
    pub(crate) at: DateTime<Local>,
    pub(crate) level: Level,
    pub(crate) body: Body,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Body {
    Output {
        text: SharedString,
        repeats: u32,
    },
    Run {
        script: SharedString,
        says: SharedString,
        detail: Option<SharedString>,
        starts: bool,
    },
}

impl LogEntry {
    pub(crate) fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let found = |text: &str| text.to_lowercase().contains(query);
        match &self.body {
            Body::Output { text, .. } => found(text),
            Body::Run {
                script,
                says,
                detail,
                ..
            } => found(&format!("{script} {says}")) || detail.as_deref().is_some_and(found),
        }
    }

    fn bytes(&self) -> usize {
        match &self.body {
            Body::Output { text, .. } => text.len(),
            Body::Run {
                script,
                says,
                detail,
                ..
            } => script.len() + says.len() + detail.as_ref().map_or(0, |detail| detail.len()),
        }
    }

    fn repeats(&mut self, other: &LogEntry) -> bool {
        match (&mut self.body, &other.body) {
            (
                Body::Output { text, repeats },
                Body::Output {
                    text: next,
                    repeats: more,
                },
            ) if self.level == other.level
                && text == next
                && self.at.date_naive() == other.at.date_naive() =>
            {
                *repeats = repeats.saturating_add(*more);
                self.at = other.at;
                true
            }
            _ => false,
        }
    }
}

const PAGE_ENTRIES: usize = 100;
const PAGE_BYTES: usize = 64 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct Cursor {
    cleared: u64,
    next: u64,
    repeats: u32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ScriptLogPage {
    pub(crate) reset: Option<u64>,
    pub(crate) gap: bool,
    pub(crate) repeat: Option<ScriptLogLine>,
    pub(crate) lines: Vec<ScriptLogLine>,
    pub(crate) more: bool,
    pub(crate) cursor: Cursor,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptLogLine {
    pub(crate) id: u64,
    pub(crate) at: i64,
    pub(crate) level: Level,
    pub(crate) text: SharedString,
    pub(crate) detail: Option<SharedString>,
    pub(crate) run: bool,
    pub(crate) repeats: u32,
}

impl ScriptLogLine {
    fn of(entry: &LogEntry) -> Self {
        let (text, detail, run) = match &entry.body {
            Body::Output { text, .. } => (text.clone(), None, false),
            Body::Run {
                script,
                says,
                detail,
                ..
            } => (format!("{script} {says}").into(), detail.clone(), true),
        };
        Self {
            id: entry.id.0,
            at: entry.at.timestamp_millis(),
            level: entry.level,
            text,
            detail,
            run,
            repeats: repeats(entry),
        }
    }
}

fn repeats(entry: &LogEntry) -> u32 {
    match entry.body {
        Body::Output { repeats, .. } => repeats,
        Body::Run { .. } => 1,
    }
}

#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: usize,
}

impl Budget {
    fn fits(&mut self, entry: &LogEntry) -> bool {
        if self.entries == PAGE_ENTRIES
            || self.entries > 0 && self.bytes + entry.bytes() > PAGE_BYTES
        {
            return false;
        }
        self.entries += 1;
        self.bytes += entry.bytes();
        true
    }
}

impl RunEvent {
    fn describe(&self) -> (Level, String, Option<String>) {
        let info = |says: &str| (Level::Info, says.to_owned(), None);
        let warn = |says: &str| (Level::Warn, says.to_owned(), None);
        match self {
            RunEvent::Started { place: None } => info("started"),
            RunEvent::Started {
                place: Some((at, of)),
            } => info(&format!("started · {at} of {of} in the queue")),
            RunEvent::Ended { outcome, took } => match outcome {
                Outcome::Completed => info(&format!("finished in {}", duration(*took))),
                Outcome::Stopped => info("stopped"),
                Outcome::Exited { logout: true, .. } => info("exited and logged out"),
                Outcome::Exited { logout: false, .. } => info("exited"),
                Outcome::Failed { message, stack } => (
                    Level::Error,
                    "failed".into(),
                    Some(match stack {
                        Some(stack) => format!("{message}\n{stack}"),
                        None => message.clone(),
                    }),
                ),
                Outcome::Killed(Limit::Turn) => (
                    Level::Error,
                    "stopped after running too long without responding".into(),
                    None,
                ),
                Outcome::Killed(Limit::Memory) => (
                    Level::Error,
                    "was stopped for using too much memory".into(),
                    None,
                ),
            },
            RunEvent::PlayerFailed(error) => (
                Level::Error,
                "stopped because the player failed".into(),
                Some(error.clone()),
            ),
            RunEvent::Scheduled => info("stopped for a scheduled setup"),
            RunEvent::Interrupted => warn("lost the connection and restarts after reconnecting"),
            RunEvent::NotRestarted => warn("didn't restart because a different account signed in"),
            RunEvent::CharacterChanged => {
                warn("is stopping because a different character signed in")
            }
            RunEvent::RetreatFailed(error) => {
                warn(&format!("couldn't move somewhere safe: {error}"))
            }
            RunEvent::Watchdog { fired, action } => {
                let minutes = match fired.minutes {
                    1 => "1 minute".to_owned(),
                    minutes => format!("{minutes} minutes"),
                };
                let why = match fired.trigger {
                    WatchdogTrigger::Stalled => format!("made no progress for {minutes}"),
                    WatchdogTrigger::Elapsed => format!("ran for {minutes}"),
                };
                let then = match (fired.action, action) {
                    (_, WatchdogAction::Relogin) => "relogs and restarts",
                    (WatchdogAction::Restart, WatchdogAction::Restart) => "restarts",
                    (WatchdogAction::Relogin, WatchdogAction::Restart) => {
                        "restarts without relogging because no login was captured"
                    }
                };
                warn(&format!("{why} and {then}"))
            }
        }
    }
}

pub(crate) fn duration(took: Duration) -> String {
    let seconds = took.as_secs();
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[derive(Clone, Default)]
struct Entries {
    items: VecDeque<LogEntry>,
    bytes: usize,
    next: u64,
}

impl Entries {
    fn push(&mut self, mut entry: LogEntry) {
        if let Some(last) = self.items.back_mut()
            && last.repeats(&entry)
        {
            return;
        }
        entry.id = LogEntryId(self.next);
        self.next += 1;
        self.bytes += entry.bytes();
        self.items.push_back(entry);
        while self.items.len() > MAX_ENTRIES || self.bytes > MAX_BYTES && self.items.len() > 1 {
            if let Some(dropped) = self.items.pop_front() {
                self.bytes -= dropped.bytes();
            }
        }
    }

    fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }
}

struct LogInbox {
    pending: Mutex<Entries>,
    wake: async_channel::Sender<()>,
}

#[derive(Clone)]
pub(crate) struct Sink(Arc<LogInbox>);

impl Sink {
    pub(crate) fn push(&self, level: Level, text: &str) {
        let entry = LogEntry {
            id: LogEntryId(0),
            at: Local::now(),
            level,
            body: Body::Output {
                text: clip(text),
                repeats: 1,
            },
        };
        self.0.pending.lock().unwrap().push(entry);
        let _ = self.0.wake.try_send(());
    }
}

fn clip(text: &str) -> SharedString {
    if text.len() <= MAX_TEXT {
        return text.into();
    }
    let mut end = MAX_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… ({} more bytes)", &text[..end], text.len() - end).into()
}

pub(crate) struct ScriptLog {
    entries: Entries,
    cleared: u64,
    inbox: Arc<LogInbox>,
    _drain: Task<()>,
}

impl ScriptLog {
    pub(crate) fn kept(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            cleared: self.cleared,
            inbox: self.inbox.clone(),
            _drain: Task::ready(()),
        }
    }

    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let (wake, woken) = async_channel::bounded(1);
        let drain = cx.spawn(async move |this, cx| {
            let mut next = cx.background_executor().now();
            loop {
                let mut queued = woken.try_recv().is_ok();
                if !queued && woken.recv().await.is_err() {
                    break;
                }
                let now = cx.background_executor().now();
                if now < next {
                    cx.background_executor().timer(next - now).await;
                    queued = woken.try_recv().is_ok();
                }
                if this.update(cx, |this, cx| this.take(cx)).is_err() {
                    break;
                }
                next = cx.background_executor().now() + FRAME;
                // During a burst, let more lines queue without waking the task twice per frame.
                if queued {
                    cx.background_executor().timer(FRAME).await;
                }
            }
        });
        Self {
            entries: Entries::default(),
            cleared: 0,
            inbox: Arc::new(LogInbox {
                pending: Mutex::new(Entries::default()),
                wake,
            }),
            _drain: drain,
        }
    }

    pub(crate) fn sink(&self) -> Sink {
        Sink(self.inbox.clone())
    }

    pub(crate) fn entries(&self) -> &VecDeque<LogEntry> {
        &self.entries.items
    }

    pub(crate) fn get(&self, id: LogEntryId) -> Option<&LogEntry> {
        let first = self.entries.items.front()?.id.0;
        let index = usize::try_from(id.0.checked_sub(first)?).ok()?;
        self.entries.items.get(index)
    }

    pub(crate) fn next_id(&self) -> LogEntryId {
        LogEntryId(self.entries.next)
    }

    pub(crate) fn cleared(&self) -> u64 {
        self.cleared
    }

    pub(crate) fn run(&mut self, script: SharedString, event: RunEvent, cx: &mut Context<Self>) {
        self.take(cx);
        let (level, says, detail) = event.describe();
        self.entries.push(LogEntry {
            id: LogEntryId(0),
            at: Local::now(),
            level,
            body: Body::Run {
                script,
                says: says.into(),
                detail: detail.as_deref().map(clip),
                starts: matches!(event, RunEvent::Started { .. }),
            },
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn record(
        &mut self,
        at: DateTime<Local>,
        level: Level,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        self.take(cx);
        self.entries.push(LogEntry {
            id: LogEntryId(0),
            at,
            level,
            body: Body::Output {
                text: clip(text),
                repeats: 1,
            },
        });
        cx.notify();
    }

    pub(crate) fn page(&self, after: Option<Cursor>) -> ScriptLogPage {
        let items = &self.entries.items;
        let first = items.front().map_or(self.entries.next, |entry| entry.id.0);
        let mut page = ScriptLogPage {
            reset: None,
            gap: false,
            repeat: None,
            lines: Vec::new(),
            more: false,
            cursor: Cursor {
                cleared: self.cleared,
                next: self.entries.next,
                repeats: 0,
            },
        };
        let start = match after {
            Some(cursor) if cursor.cleared == self.cleared => {
                page.cursor.repeats = cursor.repeats;
                let last = cursor.next.checked_sub(1).map(LogEntryId);
                if let Some(entry) = last.and_then(|id| self.get(id))
                    && repeats(entry) != cursor.repeats
                {
                    page.repeat = Some(ScriptLogLine::of(entry));
                    page.cursor.repeats = repeats(entry);
                }
                page.gap = cursor.next < first;
                cursor.next.max(first)
            }
            _ => {
                page.reset = Some(self.cleared);
                let mut budget = Budget::default();
                let newest = items.iter().rev().take_while(|entry| budget.fits(entry));
                newest.last().map_or(self.entries.next, |entry| entry.id.0)
            }
        };
        let offset = usize::try_from(start - first).unwrap_or(usize::MAX);
        let mut budget = Budget::default();
        for entry in items.iter().skip(offset) {
            if !budget.fits(entry) {
                page.more = true;
                break;
            }
            page.lines.push(ScriptLogLine::of(entry));
            page.cursor.next = entry.id.0 + 1;
            page.cursor.repeats = repeats(entry);
        }
        page
    }

    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        *self.inbox.pending.lock().unwrap() = Entries::default();
        self.entries.clear();
        self.cleared += 1;
        cx.notify();
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        let pending = std::mem::take(&mut *self.inbox.pending.lock().unwrap());
        let Some(first) = pending.items.front() else {
            return;
        };
        let dropped = first.id.0;
        if dropped > 0 {
            // Keep one contiguous suffix so readers see the gap and repeats
            // cannot span missing lines.
            self.entries.clear();
            self.entries.next += dropped;
        }
        for entry in pending.items {
            self.entries.push(entry);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;

    fn settle(cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
    }

    fn texts(log: &Entity<ScriptLog>, cx: &TestAppContext) -> Vec<(Level, String, u32)> {
        log.read_with(cx, |log, _| {
            log.entries()
                .iter()
                .map(|entry| match &entry.body {
                    Body::Output { text, repeats } => (entry.level, text.to_string(), *repeats),
                    Body::Run { script, says, .. } => (entry.level, format!("{script} {says}"), 1),
                })
                .collect()
        })
    }

    #[gpui::test]
    fn a_quiet_log_waits_for_more_output_before_scheduling_another_frame(cx: &mut TestAppContext) {
        let log = cx.new(ScriptLog::new);
        let sink = log.read_with(cx, |log, _| log.sink());
        cx.run_until_parked();

        sink.push(Level::Info, "started");
        cx.run_until_parked();
        assert!(!cx.dispatcher.advance_clock_to_next_timer());

        sink.push(Level::Info, "finished");
        cx.run_until_parked();
        assert_eq!(texts(&log, cx).len(), 1);
        settle(cx);
        assert_eq!(texts(&log, cx).len(), 2);
    }

    #[gpui::test]
    fn a_reader_catches_up_on_new_lines_repeats_clears_and_evictions(cx: &mut TestAppContext) {
        let log = cx.new(ScriptLog::new);
        let at = Local::now();
        let record = |log: &Entity<ScriptLog>, text: String, cx: &mut TestAppContext| {
            log.update(cx, |log, cx| log.record(at, Level::Info, &text, cx));
        };
        let texts = |page: &ScriptLogPage| -> Vec<String> {
            page.lines
                .iter()
                .map(|line| line.text.to_string())
                .collect()
        };
        for n in 0..150 {
            record(&log, format!("line {n}"), cx);
        }
        let first = log.read_with(cx, |log, _| log.page(None));
        assert_eq!(first.reset, Some(0));
        assert_eq!(first.lines.len(), 100);
        assert_eq!(first.lines[0].text, "line 50");
        assert!(!first.more);

        record(&log, "line 149".into(), cx);
        record(&log, "line 150".into(), cx);
        let next = log.read_with(cx, |log, _| log.page(Some(first.cursor)));
        assert_eq!(next.reset, None);
        assert_eq!(
            next.repeat
                .as_ref()
                .map(|line| (line.text.to_string(), line.repeats)),
            Some(("line 149".into(), 2))
        );
        assert_eq!(texts(&next), ["line 150"]);

        log.update(cx, |log, cx| log.clear(cx));
        record(&log, "after the clear".into(), cx);
        let cleared = log.read_with(cx, |log, _| log.page(Some(next.cursor)));
        assert_eq!(cleared.reset, Some(1));
        assert_eq!(texts(&cleared), ["after the clear"]);

        for n in 0..MAX_ENTRIES + 10 {
            record(&log, format!("burst {n}"), cx);
        }
        let caught_up = log.read_with(cx, |log, _| log.page(Some(cleared.cursor)));
        assert!(caught_up.gap);
        assert!(caught_up.more);
        assert_eq!(caught_up.lines.len(), PAGE_ENTRIES);
        assert_eq!(caught_up.lines[0].text, "burst 10");
        let rest = log.read_with(cx, |log, _| log.page(Some(caught_up.cursor)));
        assert!(!rest.gap);
        assert_eq!(rest.lines[0].text, "burst 110");
    }

    #[gpui::test]
    fn a_gap_in_pending_output_breaks_a_repeat_and_reaches_the_reader_once(
        cx: &mut TestAppContext,
    ) {
        let log = cx.new(ScriptLog::new);
        let sink = log.read_with(cx, |log, _| log.sink());
        let page = |after, cx: &TestAppContext| log.read_with(cx, |log, _| log.page(after));
        sink.push(Level::Info, "working");
        settle(cx);
        let before = page(None, cx);

        let huge = "x".repeat(MAX_TEXT);
        sink.push(Level::Info, &huge);
        sink.push(Level::Info, "working");
        for n in 1..MAX_BYTES / MAX_TEXT {
            sink.push(Level::Info, &format!("{n}{huge}"));
        }
        settle(cx);
        let first = page(Some(before.cursor), cx);
        assert!(first.gap);
        assert_eq!(first.repeat, None);
        assert_eq!(first.lines[0].text, "working");
        assert!(first.more);
        assert!(!page(Some(first.cursor), cx).gap);

        sink.push(Level::Info, "unread");
        log.update(cx, |log, cx| log.clear(cx));
        let cleared = page(Some(first.cursor), cx);
        sink.push(Level::Info, "new");
        settle(cx);
        assert!(!page(Some(cleared.cursor), cx).gap);
    }

    #[gpui::test]
    fn back_to_back_repeats_collapse_and_anything_between_them_breaks_the_streak(
        cx: &mut TestAppContext,
    ) {
        let log = cx.new(ScriptLog::new);
        let sink = log.read_with(cx, |log, _| log.sink());
        for _ in 0..3 {
            sink.push(Level::Info, "waiting for a respawn");
        }
        settle(cx);
        sink.push(Level::Info, "waiting for a respawn");
        sink.push(Level::Warn, "waiting for a respawn");
        sink.push(Level::Info, "killed 1/5");
        sink.push(Level::Info, "killed 1/5");
        settle(cx);
        log.update(cx, |log, cx| {
            log.run(
                "Hunt".into(),
                RunEvent::Ended {
                    outcome: Outcome::Completed,
                    took: Duration::from_secs(192),
                },
                cx,
            );
        });
        sink.push(Level::Info, "killed 1/5");
        settle(cx);

        assert_eq!(
            texts(&log, cx),
            [
                (Level::Info, "waiting for a respawn".into(), 4),
                (Level::Warn, "waiting for a respawn".into(), 1),
                (Level::Info, "killed 1/5".into(), 2),
                (Level::Info, "Hunt finished in 3m".into(), 1),
                (Level::Info, "killed 1/5".into(), 1),
            ]
        );
    }

    #[gpui::test]
    fn output_logged_before_a_run_ends_lands_above_its_end_row(cx: &mut TestAppContext) {
        let log = cx.new(ScriptLog::new);
        let sink = log.read_with(cx, |log, _| log.sink());
        sink.push(Level::Error, "boom");
        log.update(cx, |log, cx| {
            let failed = Outcome::Failed {
                message: "boom".into(),
                stack: Some("    at default (main.ts:3:9)".into()),
            };
            log.run(
                "Hunt".into(),
                RunEvent::Ended {
                    outcome: failed,
                    took: Duration::ZERO,
                },
                cx,
            );
        });

        log.read_with(cx, |log, _| {
            let rows: Vec<_> = log.entries().iter().map(|entry| &entry.body).collect();
            assert_eq!(
                rows,
                [
                    &Body::Output {
                        text: "boom".into(),
                        repeats: 1
                    },
                    &Body::Run {
                        script: "Hunt".into(),
                        says: "failed".into(),
                        detail: Some("boom\n    at default (main.ts:3:9)".into()),
                        starts: false,
                    },
                ]
            );
        });
    }

    #[gpui::test]
    fn the_log_keeps_its_newest_entries_and_clear_drops_unread_output(cx: &mut TestAppContext) {
        let log = cx.new(ScriptLog::new);
        let sink = log.read_with(cx, |log, _| log.sink());
        for line in 0..MAX_ENTRIES + 10 {
            sink.push(Level::Info, &format!("line {line}"));
        }
        settle(cx);
        log.read_with(cx, |log, _| {
            assert_eq!(log.entries().len(), MAX_ENTRIES);
            let first = log.entries().front().unwrap();
            assert_eq!(
                first.body,
                Body::Output {
                    text: "line 10".into(),
                    repeats: 1
                }
            );
            assert_eq!(log.get(first.id), Some(first));
            assert_eq!(log.get(log.next_id()), None);
        });

        let huge = "x".repeat(MAX_TEXT * 2);
        for _ in 0..MAX_BYTES / MAX_TEXT + 10 {
            sink.push(Level::Info, &huge);
            sink.push(Level::Info, "between");
        }
        settle(cx);
        log.read_with(cx, |log, _| {
            let bytes: usize = log.entries().iter().map(LogEntry::bytes).sum();
            assert!(bytes <= MAX_BYTES, "kept {bytes} bytes");
            assert!(
                log.entries()
                    .iter()
                    .all(|entry| entry.bytes() < MAX_TEXT + 64)
            );
        });

        sink.push(Level::Info, "unread");
        log.update(cx, |log, cx| log.clear(cx));
        settle(cx);
        assert_eq!(texts(&log, cx), []);
    }

    #[gpui::test]
    fn output_keeps_arriving_whole_after_the_byte_budget_has_turned_over(cx: &mut TestAppContext) {
        let log = cx.new(ScriptLog::new);
        let sink = log.read_with(cx, |log, _| log.sink());
        let huge = "x".repeat(MAX_TEXT);
        for _ in 0..3 {
            for _ in 0..MAX_BYTES / MAX_TEXT / 2 {
                sink.push(Level::Info, &huge);
                sink.push(Level::Info, "between");
            }
            settle(cx);
        }
        let line = "y".repeat(1024);
        for n in 0..100 {
            sink.push(Level::Info, &format!("after {n} {line}"));
        }
        settle(cx);
        let after = texts(&log, cx)
            .into_iter()
            .filter(|(_, text, _)| text.starts_with("after"))
            .count();
        assert_eq!(after, 100);
    }
}
