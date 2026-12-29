use std::{
    collections::VecDeque,
    ops::{Range, RangeInclusive},
    time::{Duration, SystemTime},
};

use gpui::{Context, SharedString, Task};

use crate::{
    automation::packets::{CaptureBuffer, Captured, MAX_BYTES, MAX_LINES, PacketInbox},
    bridge::packets::Sender,
};

const PREVIEW: usize = 300;
const FRAME: Duration = Duration::from_millis(16);

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Line {
    Packet(Packet),
    Lost { at: SystemTime },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Packet {
    pub(crate) at: SystemTime,
    pub(crate) from: Sender,
    pub(crate) text: SharedString,
    pub(crate) preview: SharedString,
}

impl Line {
    fn bytes(&self) -> usize {
        match self {
            Line::Packet(packet) if packet.preview == packet.text => packet.text.len(),
            Line::Packet(packet) => packet.text.len() + packet.preview.len(),
            Line::Lost { .. } => 0,
        }
    }
}

#[derive(Default)]
pub(crate) struct PacketLog {
    capture: Option<(PacketInbox, Task<()>)>,
    lines: VecDeque<Line>,
    bytes: usize,
    dropped: u64,
}

impl PacketLog {
    pub(crate) fn new(
        inbox: PacketInbox,
        exit: crate::session::PlayerExit,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut log = Self::default();
        log.attach(inbox, exit, cx);
        log
    }

    pub(super) fn attach(
        &mut self,
        inbox: PacketInbox,
        exit: crate::session::PlayerExit,
        cx: &mut Context<Self>,
    ) {
        if let Some((old, _)) = self.capture.take() {
            self.append_pending(old.take());
            cx.notify();
        }
        let receiver = inbox.clone();
        let drain = cx.spawn(async move |log, cx| {
            while let Some(batch) = receiver.recv().await {
                if exit.failure().is_some() {
                    break;
                }
                if !batch.captured.is_empty()
                    && log
                        .update(cx, |log, cx| {
                            log.append_pending(batch);
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
                cx.background_executor().timer(FRAME).await;
            }
        });
        self.capture = Some((inbox, drain));
    }

    fn append_pending(&mut self, pending: CaptureBuffer) {
        if pending.evicted > 0 {
            // The evicted packets were newer than every line already displayed.
            self.retire_displayed();
            self.dropped += pending.evicted;
        }
        self.extend(pending.captured);
    }

    pub(crate) fn extend(&mut self, batch: impl IntoIterator<Item = Captured>) {
        for captured in batch {
            let line = match captured {
                Captured::Packet { at, from, text } => {
                    let preview = preview(&text);
                    let text = SharedString::from(text);
                    Line::Packet(Packet {
                        at,
                        from,
                        preview: preview.unwrap_or_else(|| text.clone()),
                        text,
                    })
                }
                Captured::Lost { at } => Line::Lost { at },
            };
            self.bytes += line.bytes();
            self.lines.push_back(line);
        }
        while self.lines.len() > 1 && (self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES) {
            if let Some(line) = self.lines.pop_front() {
                self.bytes -= line.bytes();
                self.dropped += 1;
            }
        }
    }

    pub(super) fn stop_capture(&mut self) {
        self.capture = None;
    }

    pub(crate) fn clear(&mut self) {
        if let Some((inbox, _)) = &self.capture {
            let pending = inbox.take();
            self.dropped += pending.evicted + pending.captured.len() as u64;
        }
        self.retire_displayed();
    }

    fn retire_displayed(&mut self) {
        self.dropped += self.lines.len() as u64;
        self.lines.clear();
        self.bytes = 0;
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    pub(crate) fn line(&self, id: u64) -> Option<&Line> {
        let index = id.checked_sub(self.dropped)?;
        self.lines.get(usize::try_from(index).ok()?)
    }

    pub(crate) fn lines(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter()
    }

    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) from: Option<Sender>,
    pub(crate) query: String,
}

#[derive(Default)]
struct Search {
    needle: String,
    scratch: String,
}

impl Search {
    const CHUNK_BYTES: usize = 4 * 1024;

    fn matches(&mut self, text: &str) -> bool {
        match self.needle.as_bytes() {
            [] => true,
            [byte] => {
                text.as_bytes().contains(byte)
                    || (byte.is_ascii_lowercase()
                        && text.as_bytes().contains(&byte.to_ascii_uppercase()))
            }
            needle if needle.len() > text.len() => false,
            needle if text.as_bytes()[..needle.len()].eq_ignore_ascii_case(needle) => true,
            needle => {
                // A match can start on the last byte of a chunk and finish in the next one.
                let step = needle.len().max(Self::CHUNK_BYTES);
                (0..=text.len() - needle.len()).step_by(step).any(|offset| {
                    let start = text.floor_char_boundary(offset);
                    let end = text.ceil_char_boundary(offset + step + needle.len() - 1);
                    text[start..end].clone_into(&mut self.scratch);
                    self.scratch.make_ascii_lowercase();
                    self.scratch.contains(&self.needle)
                })
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Visible {
    filter: Filter,
    search: Search,
    ids: VecDeque<u64>,
    scanned: u64,
    dropped: u64,
}

impl Visible {
    pub(crate) fn refresh(&mut self, log: &PacketLog, filter: &Filter) {
        let changed = *filter != self.filter;
        let mut narrow = false;
        if changed {
            let needle = filter.query.trim().to_ascii_lowercase();
            // Extending the search can only remove matches from the rows already scanned.
            let extends =
                needle.starts_with(&self.search.needle) || needle.ends_with(&self.search.needle);
            if filter.from != self.filter.from || !extends {
                self.ids.clear();
                self.scanned = 0;
            } else {
                narrow = needle != self.search.needle;
            }
            self.filter.clone_from(filter);
            self.search.needle = needle;
        }
        let mut shows = |&id: &u64| match log.line(id) {
            Some(Line::Lost { .. }) => self.search.needle.is_empty(),
            Some(Line::Packet(packet)) => {
                filter.from.is_none_or(|from| from == packet.from)
                    && self.search.matches(&packet.text)
            }
            None => false,
        };
        if narrow {
            self.ids.retain(&mut shows);
        }
        let first = log.dropped();
        while self.ids.front().is_some_and(|id| *id < first) {
            self.ids.pop_front();
            if !changed {
                self.dropped += 1;
            }
        }
        let end = first + log.len() as u64;
        self.ids
            .extend((self.scanned.max(first)..end).filter(shows));
        self.scanned = end;
        // Retain at most one chunk plus its overlap between batches.
        if self.search.scratch.capacity() > 2 * Search::CHUNK_BYTES {
            self.search.scratch = String::new();
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.ids.len()
    }

    pub(crate) fn id(&self, index: usize) -> Option<u64> {
        self.ids.get(index).copied()
    }

    pub(crate) fn rows(&self, ids: RangeInclusive<u64>) -> Range<usize> {
        let start = self.ids.partition_point(|id| id < ids.start());
        let end = self.ids.partition_point(|id| id <= ids.end());
        start..end
    }

    pub(crate) fn index_of(&self, id: u64) -> Option<usize> {
        self.ids.binary_search(&id).ok()
    }

    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }
}

fn preview(text: &str) -> Option<SharedString> {
    let cut = text
        .char_indices()
        .nth(PREVIEW)
        .map_or(text.len(), |(at, _)| at);
    let multiline = text[..cut].contains(['\n', '\r', '\t']);
    if cut == text.len() && !multiline {
        return None;
    }
    let mut preview: String = text[..cut]
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    if cut < text.len() {
        preview.push('…');
    }
    Some(preview.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        automation::packets,
        bridge::{Drained, Event},
    };

    fn packet(from: Sender, text: impl Into<String>) -> Captured {
        Captured::Packet {
            at: SystemTime::UNIX_EPOCH,
            from,
            text: text.into(),
        }
    }

    fn texts(log: &PacketLog) -> Vec<SharedString> {
        log.lines()
            .filter_map(|line| match line {
                Line::Packet(packet) => Some(packet.text.clone()),
                Line::Lost { .. } => None,
            })
            .collect()
    }

    #[test]
    fn the_log_keeps_the_newest_lines_within_its_line_limit() {
        let mut log = PacketLog::default();
        log.extend((0..MAX_LINES + 3).map(|n| packet(Sender::Client, format!("%xt%zm%n%1%{n}%"))));
        log.extend(vec![packet(Sender::Server, "%xt%last%-1%")]);
        assert_eq!(log.len(), MAX_LINES);
        assert_eq!(log.dropped(), 4);
        assert_eq!(texts(&log)[0], "%xt%zm%n%1%4%");
        assert_eq!(texts(&log)[MAX_LINES - 1], "%xt%last%-1%");
    }

    #[test]
    fn large_packets_drop_older_lines_once_the_log_holds_too_much_text() {
        let mut log = PacketLog::default();
        let big = |n: usize| packet(Sender::Server, format!("{n}{}", "x".repeat(MAX_BYTES / 3)));
        log.extend(vec![big(1), big(2), big(3)]);
        assert_eq!(log.len(), 2);
        log.extend(vec![packet(Sender::Server, "x".repeat(MAX_BYTES * 2))]);
        assert_eq!(log.len(), 1);
        assert_eq!(log.dropped(), 3);
    }

    #[test]
    fn previews_are_one_short_line_and_short_packets_are_their_own_preview() {
        let mut log = PacketLog::default();
        log.extend(vec![
            packet(Sender::Client, "%xt%zm%afk%1%true%"),
            packet(Sender::Server, "<msg>\n<body/>\n</msg>"),
            packet(Sender::Server, "é".repeat(PREVIEW + 1)),
        ]);
        let previews: Vec<_> = log
            .lines()
            .filter_map(|line| match line {
                Line::Packet(packet) => Some(packet.preview.to_string()),
                Line::Lost { .. } => None,
            })
            .collect();
        assert_eq!(previews[0], "%xt%zm%afk%1%true%");
        assert_eq!(previews[1], "<msg> <body/> </msg>");
        assert_eq!(previews[2], format!("{}…", "é".repeat(PREVIEW)));
    }

    fn send(outbox: &packets::PacketOutbox, text: &str) {
        outbox.send(
            &Drained {
                events: vec![Event::SmartFoxDebug {
                    line: format!("[ RECEIVED ]: {text}"),
                }],
                lagged: false,
            },
            SystemTime::UNIX_EPOCH,
        );
    }

    #[gpui::test]
    fn reattaching_keeps_line_ids_and_flushes_the_old_inbox(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;

        let (old, inbox) = packets::pending();
        let exit = crate::session::PlayerExit::default();
        let log = cx.new(|cx| PacketLog::new(inbox, exit.clone(), cx));
        send(&old, "cleared");
        log.update(cx, |log, _| log.clear());
        send(&old, "visible");
        cx.run_until_parked();
        let visible = log.read_with(cx, |log, _| log.line(1).unwrap().clone());
        send(&old, "pending");
        exit.shutdown();
        let (new, inbox) = packets::pending();
        log.update(cx, |log, cx| log.attach(inbox, Default::default(), cx));
        send(&new, "new");
        cx.run_until_parked();
        log.read_with(cx, |log, _| {
            assert_eq!(log.line(1), Some(&visible));
            assert_eq!(texts(log), ["visible", "pending", "new"]);
        });
    }

    #[gpui::test]
    fn clearing_during_the_drain_delay_retires_unread_packets(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let (outbox, inbox) = packets::pending();
        let log = cx.new(|cx| PacketLog::new(inbox, Default::default(), cx));
        let send = |text: &str| send(&outbox, text);

        send("visible");
        cx.run_until_parked();
        log.read_with(cx, |log, _| assert_eq!(texts(log), ["visible"]));
        send("unread");
        log.update(cx, |log, _| log.clear());
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        log.read_with(cx, |log, _| assert_eq!((log.len(), log.dropped()), (0, 2)));

        send("next");
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        log.read_with(cx, |log, _| {
            assert_eq!(texts(log), ["next"]);
            assert!(log.line(2).is_some());
        });
        send(&"x".repeat(MAX_BYTES + 1));
        send("after oversize");
        log.update(cx, |log, _| log.clear());
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        log.read_with(cx, |log, _| assert_eq!((log.len(), log.dropped()), (0, 5)));
    }

    #[tokio::test]
    async fn a_backlog_drained_late_shows_the_same_lines_as_one_drained_as_it_arrived() {
        let received = |text: String| Event::SmartFoxDebug {
            line: format!("[ RECEIVED ]: {text}"),
        };
        let small = |range: Range<usize>| range.map(|n| received(format!("%xt%n%-1%{n}%")));
        let chunks = [
            Drained {
                events: small(0..4_000).collect(),
                lagged: false,
            },
            Drained {
                events: small(4_000..6_000).collect(),
                lagged: true,
            },
            Drained {
                events: vec![received("x".repeat(MAX_BYTES + 1))],
                lagged: false,
            },
            Drained {
                events: small(6_000..6_050).collect(),
                lagged: true,
            },
            Drained {
                events: (0..3_000)
                    .map(|n| received(format!("{n:06}{}\n{}", "x".repeat(400), "y".repeat(3_689))))
                    .collect(),
                lagged: false,
            },
            Drained {
                events: small(6_050..11_040).collect(),
                lagged: true,
            },
        ];

        let (outbox, inbox) = packets::pending();
        let mut live = PacketLog::default();
        for chunk in &chunks {
            outbox.send(chunk, SystemTime::UNIX_EPOCH);
            live.append_pending(inbox.recv().await.unwrap());
        }
        let mut late = PacketLog::default();
        for chunk in &chunks {
            outbox.send(chunk, SystemTime::UNIX_EPOCH);
        }
        late.append_pending(inbox.recv().await.unwrap());

        assert!(live.lines().any(|line| matches!(line, Line::Lost { .. })));
        let received = chunks
            .iter()
            .map(|chunk| chunk.events.len() + usize::from(chunk.lagged))
            .sum::<usize>();
        assert_eq!(live.dropped() + live.len() as u64, received as u64);
        assert_eq!(late.dropped(), live.dropped());
        assert_eq!(
            late.lines().collect::<Vec<_>>(),
            live.lines().collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn pending_eviction_retires_previous_log_rows_and_their_ids() {
        let (outbox, inbox) = packets::pending();
        let mut log = PacketLog::default();
        log.extend(vec![packet(Sender::Client, "existing")]);
        for text in ["x".repeat(MAX_BYTES + 1), "newest".to_owned()] {
            let drained = Drained {
                lagged: false,
                events: vec![Event::SmartFoxDebug {
                    line: format!("[ RECEIVED ]: {text}"),
                }],
            };
            outbox.send(&drained, SystemTime::UNIX_EPOCH);
        }
        log.append_pending(inbox.recv().await.unwrap());
        assert_eq!(texts(&log), ["newest"]);
        assert_eq!(log.dropped(), 2);
        assert!(log.line(0).is_none());
        assert!(log.line(2).is_some());
    }

    #[test]
    fn packet_search_is_literal_and_folds_only_ascii_in_the_full_text() {
        let mut log = PacketLog::default();
        let filler = "a".repeat(Search::CHUNK_BYTES - 1);
        log.extend(vec![
            packet(Sender::Server, format!("{filler}É{filler}XÉ.[a]+?\\Z")),
            packet(Sender::Server, format!("{filler}xYzXé.[A]+?\\z")),
            packet(Sender::Server, format!("{filler}pxyzÉxaaz")),
            packet(Sender::Client, "XÉ.[A]+?\\z"),
            Captured::Lost {
                at: SystemTime::UNIX_EPOCH,
            },
        ]);
        let mut visible = Visible::default();
        let mut search = |query: &str| {
            let filter = Filter {
                from: Some(Sender::Server),
                query: query.into(),
            };
            visible.refresh(&log, &filter);
            visible.ids.clone()
        };
        assert_eq!(search("\u{2003}xÉ.[A]+?\\z \t"), [0]);
        assert_eq!(search("xyz"), [1, 2]);
        assert_eq!(search("z"), [0, 1, 2]);
        assert_eq!(search("."), [0, 1]);
        assert_eq!(search(" \n\t"), [0, 1, 2, 4]);
    }

    #[test]
    fn editing_a_search_includes_new_packets_and_restores_excluded_rows() {
        let mut log = PacketLog::default();
        let mut visible = Visible::default();
        let mut search = |log: &PacketLog, from, query: &str| {
            visible.refresh(
                log,
                &Filter {
                    from,
                    query: query.into(),
                },
            );
            visible.ids.clone()
        };
        log.extend(vec![
            packet(Sender::Server, "getDrops"),
            packet(Sender::Server, "getQuests"),
            packet(Sender::Client, "getDrop"),
        ]);
        assert_eq!(search(&log, Some(Sender::Server), "get"), [0, 1]);
        log.extend(vec![packet(Sender::Server, "getDrop")]);
        assert_eq!(search(&log, Some(Sender::Server), " GETd"), [0, 3]);
        assert_eq!(search(&log, None, "getDrop"), [0, 2, 3]);
        assert_eq!(search(&log, None, "get"), [0, 1, 2, 3]);
        assert_eq!(search(&log, None, "quest"), [1]);
        assert_eq!(search(&log, None, "getquest"), [1]);

        log.clear();
        log.extend(vec![packet(Sender::Server, "getQuests")]);
        assert_eq!(search(&log, None, " GETQUEST "), [4]);
        assert_eq!(visible.dropped(), 0);
    }

    #[test]
    fn a_long_query_matches_across_appends_and_clear() {
        let mut log = PacketLog::default();
        let mut visible = Visible::default();
        let filter = Filter {
            from: None,
            query: format!("{}B", "A".repeat(Search::CHUNK_BYTES)),
        };
        let prefix = "a".repeat(3 * filter.query.len());
        log.extend(vec![
            packet(Sender::Server, prefix.clone()),
            packet(Sender::Server, "ab"),
        ]);
        visible.refresh(&log, &filter);
        assert_eq!(visible.len(), 0);

        let hit = || packet(Sender::Server, format!("{prefix}b"));
        log.extend(vec![hit()]);
        visible.refresh(&log, &filter);
        assert_eq!(visible.ids, [2]);

        log.clear();
        log.extend(vec![hit()]);
        visible.refresh(&log, &filter);
        assert_eq!(visible.ids, [3]);
        assert_eq!(visible.dropped(), 1);
    }

    #[test]
    fn the_filtered_view_follows_a_growing_log_and_its_dropped_lines() {
        let mut log = PacketLog::default();
        let mut visible = Visible::default();
        let filter = Filter {
            from: Some(Sender::Server),
            query: "AFK".into(),
        };
        log.extend(vec![
            packet(Sender::Server, "%xt%afk%-1%"),
            packet(Sender::Client, "%xt%zm%afk%1%"),
            packet(Sender::Server, "%xt%ct%-1%"),
        ]);
        visible.refresh(&log, &filter);
        assert_eq!(visible.ids, [0]);

        log.extend((0..MAX_LINES).map(|n| {
            packet(
                Sender::Server,
                if n % 2 == 0 {
                    "%xt%afk%-1%"
                } else {
                    "%xt%ct%-1%"
                },
            )
        }));
        visible.refresh(&log, &filter);
        assert_eq!(visible.len(), MAX_LINES / 2);
        assert_eq!(visible.dropped(), 1);
        assert!(visible.ids.iter().all(|&id| matches!(
            log.line(id),
            Some(Line::Packet(packet)) if packet.text == "%xt%afk%-1%"
        )));

        visible.refresh(&log, &Filter::default());
        assert_eq!(visible.len(), MAX_LINES);
        assert_eq!(visible.index_of(log.dropped() + 1), Some(1));
    }
}
