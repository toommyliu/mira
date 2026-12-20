use std::{
    collections::VecDeque,
    mem,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use tokio::sync::watch;

use crate::bridge::{
    self, Drained, Event, Loader, Subscription,
    packets::{Sender, raw},
};

pub(crate) const MAX_LINES: usize = 5_000;
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Captured {
    Packet {
        at: SystemTime,
        from: Sender,
        text: String,
    },
    Lost {
        at: SystemTime,
    },
}

impl Captured {
    fn bytes(&self) -> usize {
        match self {
            Captured::Packet { text, .. } => text.len(),
            Captured::Lost { .. } => 0,
        }
    }
}

#[derive(Default)]
pub(crate) struct CaptureBuffer {
    pub(crate) captured: VecDeque<Captured>,
    pub(crate) evicted: u64,
    bytes: usize,
}

impl CaptureBuffer {
    fn push(&mut self, captured: Captured) {
        self.bytes += captured.bytes();
        self.captured.push_back(captured);
        while self.captured.len() > 1 && (self.captured.len() > MAX_LINES || self.bytes > MAX_BYTES)
        {
            if let Some(evicted) = self.captured.pop_front() {
                self.bytes -= evicted.bytes();
                self.evicted += 1;
            }
        }
    }
}

pub(crate) struct PacketOutbox {
    pending: Arc<Mutex<CaptureBuffer>>,
    wake: async_channel::Sender<()>,
}

#[derive(Clone)]
pub(crate) struct PacketInbox {
    pending: Arc<Mutex<CaptureBuffer>>,
    woken: async_channel::Receiver<()>,
}

pub(crate) fn pending() -> (PacketOutbox, PacketInbox) {
    let pending = Arc::default();
    let (wake, woken) = async_channel::bounded(1);
    (
        PacketOutbox {
            pending: Arc::clone(&pending),
            wake,
        },
        PacketInbox { pending, woken },
    )
}

impl PacketOutbox {
    pub(crate) fn send(&self, drained: &Drained, at: SystemTime) {
        let batch: Vec<_> = captured(drained, at).collect();
        let mut pending = self.pending.lock().unwrap();
        for captured in batch {
            pending.push(captured);
        }
        drop(pending);
        let _ = self.wake.try_send(());
    }
}

impl PacketInbox {
    pub(crate) async fn recv(&self) -> Option<CaptureBuffer> {
        self.woken.recv().await.ok()?;
        Some(self.take())
    }

    pub(crate) fn take(&self) -> CaptureBuffer {
        mem::take(&mut *self.pending.lock().unwrap())
    }
}

pub(crate) fn wants(event: &Event) -> bool {
    raw(event).is_some()
}

pub(crate) async fn capture(
    loader: impl Loader,
    subscribe: impl Fn() -> Subscription,
    mut capturing: watch::Receiver<bool>,
    outbox: PacketOutbox,
) {
    let send_server_lines = |on| {
        if let Err(error) = bridge::flash::set_server_packet_lines(&loader, on) {
            tracing::debug!(%error, on, "couldn't switch the loader's server packet lines");
        }
    };
    loop {
        if capturing.wait_for(|on| *on).await.is_err() {
            return;
        }
        let packets = subscribe();
        send_server_lines(true);
        loop {
            tokio::select! {
                changed = capturing.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if !*capturing.borrow_and_update() {
                        break;
                    }
                }
                drained = packets.drain() => outbox.send(&drained, SystemTime::now()),
            }
        }
        send_server_lines(false);
    }
}

fn captured(drained: &Drained, at: SystemTime) -> impl Iterator<Item = Captured> + '_ {
    let lost = drained.lagged.then_some(Captured::Lost { at });
    lost.into_iter()
        .chain(
            drained
                .events
                .iter()
                .filter_map(raw)
                .map(move |packet| Captured::Packet {
                    at,
                    from: packet.from,
                    text: packet.text.to_owned(),
                }),
        )
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use tokio::{
        task::LocalSet,
        time::{sleep, timeout},
    };

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::FakeLoader,
    };

    fn line(line: &str) -> Event {
        Event::SmartFoxDebug { line: line.into() }
    }

    fn received(text: &str) -> Event {
        line(&format!("[ RECEIVED ]: {text}"))
    }

    fn texts<'a>(captured: impl IntoIterator<Item = &'a Captured>) -> Vec<(Sender, String)> {
        captured
            .into_iter()
            .filter_map(|captured| match captured {
                Captured::Packet { from, text, .. } => Some((*from, text.clone())),
                Captured::Lost { .. } => None,
            })
            .collect()
    }

    fn step() -> impl Future<Output = ()> {
        sleep(Duration::from_millis(10))
    }

    fn capturing(events: &Rc<Events>, loader: FakeLoader) -> (watch::Sender<bool>, PacketInbox) {
        let (capturing, watching) = watch::channel(false);
        let (outbox, inbox) = pending();
        let subscriber = Rc::clone(events);
        tokio::task::spawn_local(capture(
            loader,
            move || subscriber.subscribe(wants),
            watching,
            outbox,
        ));
        (capturing, inbox)
    }

    fn quiet_loader() -> FakeLoader {
        FakeLoader::new(|callback, _| {
            assert_eq!(callback, "flash.setServerPacketLines");
            Ok(Value::Undefined)
        })
    }

    #[tokio::test(start_paused = true)]
    async fn only_packets_sent_while_capturing_arrive_in_order() {
        LocalSet::new()
            .run_until(async {
                let events = Rc::new(Events::default());
                let server_lines = Rc::new(RefCell::new(Vec::new()));
                let toggled = Rc::clone(&server_lines);
                let loader = FakeLoader::new(move |callback, args| {
                    assert_eq!(callback, "flash.setServerPacketLines");
                    toggled.borrow_mut().push(args[0].clone());
                    Ok(Value::Undefined)
                });
                let (capturing, inbox) = capturing(&events, loader);
                let arrived = Rc::new(RefCell::new(Vec::new()));
                let sink = Rc::clone(&arrived);
                tokio::task::spawn_local(async move {
                    while let Some(captured) = inbox.recv().await {
                        sink.borrow_mut().extend(captured.captured);
                    }
                });

                events.publish(&line("[Sending - STR]: %xt%zm%before%1%"));
                step().await;
                assert_eq!(*server_lines.borrow(), []);
                capturing.send_replace(true);
                step().await;
                assert_eq!(*server_lines.borrow(), [Value::Bool(true)]);
                events.publish(&line("[Sending - STR]: %xt%zm%afk%1%true%, (len: 24)"));
                events.publish(&line("Connection lost"));
                events.publish(&line("[ RECEIVED ]: %xt%afk%-1%, (len: 11)"));
                step().await;
                capturing.send_replace(false);
                step().await;
                events.publish(&line("[Sending - STR]: %xt%zm%after%1%"));
                step().await;
                assert_eq!(
                    *server_lines.borrow(),
                    [Value::Bool(true), Value::Bool(false)]
                );

                assert_eq!(
                    texts(&*arrived.borrow()),
                    [
                        (Sender::Client, "%xt%zm%afk%1%true%".to_owned()),
                        (Sender::Server, "%xt%afk%-1%".to_owned()),
                    ]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_paused_consumer_is_woken_once_and_finds_only_the_newest_packets_the_log_could_hold()
    {
        LocalSet::new()
            .run_until(async {
                let events = Rc::new(Events::default());
                let (capturing, inbox) = capturing(&events, quiet_loader());
                capturing.send_replace(true);
                step().await;

                let packet = |n: usize| format!("{n:06}{}", "x".repeat(4090));
                let bursts = 256;
                for burst in 0..bursts {
                    for n in burst * 64..(burst + 1) * 64 {
                        events.publish(&received(&packet(n)));
                    }
                    step().await;
                }

                let captured = inbox.recv().await.unwrap().captured;
                let kept = MAX_BYTES / packet(0).len();
                let texts = texts(&captured);
                let numbers: Vec<usize> = texts
                    .iter()
                    .map(|(_, text)| text[..6].parse().unwrap())
                    .collect();
                assert_eq!(
                    numbers,
                    (bursts * 64 - kept..bursts * 64).collect::<Vec<_>>()
                );
                assert!(
                    texts
                        .iter()
                        .zip(numbers)
                        .all(|((from, text), n)| *from == Sender::Server && *text == packet(n))
                );
                assert!(timeout(Duration::from_secs(1), inbox.recv()).await.is_err());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn pending_packets_stay_within_the_line_limit_and_an_oversized_packet_waits_alone() {
        LocalSet::new()
            .run_until(async {
                let events = Rc::new(Events::default());
                let (capturing, inbox) = capturing(&events, quiet_loader());
                capturing.send_replace(true);
                step().await;

                for burst in 0..MAX_LINES / 200 + 1 {
                    for n in burst * 200..(burst + 1) * 200 {
                        events.publish(&received(&format!("%xt%n%-1%{n}%")));
                    }
                    step().await;
                }
                let captured = inbox.recv().await.unwrap().captured;
                assert_eq!(captured.len(), MAX_LINES);
                assert_eq!(
                    texts(captured.front()),
                    [(Sender::Server, "%xt%n%-1%200%".to_owned())]
                );

                let oversized = "x".repeat(MAX_BYTES + 1);
                events.publish(&received("%xt%before%-1%"));
                events.publish(&received(&oversized));
                step().await;
                assert_eq!(
                    texts(&inbox.recv().await.unwrap().captured),
                    [(Sender::Server, oversized)]
                );

                events.publish(&received(&"x".repeat(MAX_BYTES + 1)));
                step().await;
                events.publish(&received("%xt%after%-1%"));
                step().await;
                assert_eq!(
                    texts(&inbox.recv().await.unwrap().captured),
                    [(Sender::Server, "%xt%after%-1%".to_owned())]
                );
            })
            .await;
    }

    #[test]
    fn a_lagged_mailbox_marks_the_gap_before_the_packets_that_follow_it() {
        let at = SystemTime::UNIX_EPOCH;
        let drained = Drained {
            events: vec![line("[ RECEIVED ]: %xt%ct%-1%")],
            lagged: true,
        };
        assert_eq!(
            captured(&drained, at).collect::<Vec<_>>(),
            [
                Captured::Lost { at },
                Captured::Packet {
                    at,
                    from: Sender::Server,
                    text: "%xt%ct%-1%".into(),
                },
            ]
        );
    }
}
