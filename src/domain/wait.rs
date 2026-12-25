use std::time::Duration;

use tokio::time::{Instant, timeout_at};

use crate::bridge::{BridgeError, Drained, Event, Subscription};

pub(crate) const RECHECK: Duration = Duration::from_secs(1);

pub(crate) struct Recheck {
    pub(super) quiet: Duration,
    pub(super) after_packet: Duration,
}

impl From<Duration> for Recheck {
    fn from(quiet: Duration) -> Self {
        Self {
            quiet,
            after_packet: quiet,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Waited<T> {
    Ready(T),
    TimedOut,
    Disconnected,
}

pub(crate) async fn until<T>(
    events: Subscription,
    within: Option<Duration>,
    recheck: impl Into<Recheck>,
    mut wakes: impl FnMut(&Event) -> bool,
    mut check: impl FnMut() -> Result<Option<T>, BridgeError>,
) -> Result<Waited<T>, BridgeError> {
    let deadline = within.and_then(|within| Instant::now().checked_add(within));
    let recheck = recheck.into();
    let mut delay = recheck.quiet;
    while !events.saw_disconnect() {
        let ready = check()?;
        if events.saw_disconnect() {
            return Ok(Waited::Disconnected);
        }
        if let Some(value) = ready {
            return Ok(Waited::Ready(value));
        }
        let now = Instant::now();
        if deadline.is_some_and(|end| now >= end) {
            return Ok(Waited::TimedOut);
        }
        let fallback = now + delay;
        let wake = deadline.map_or(fallback, |end| end.min(fallback));
        let changed = next(&events, Some(wake), |batch| {
            (batch.lagged || batch.events.iter().any(&mut wakes)).then_some(())
        })
        .await;
        match changed {
            Waited::Ready(()) => delay = recheck.after_packet,
            Waited::TimedOut => {}
            Waited::Disconnected => break,
        }
    }
    Ok(Waited::Disconnected)
}

pub(super) async fn next<T>(
    events: &Subscription,
    by: Option<Instant>,
    mut matching: impl FnMut(Drained) -> Option<T>,
) -> Waited<T> {
    let next = async {
        loop {
            let batch = events.drain().await;
            if events.saw_disconnect() {
                return Waited::Disconnected;
            }
            if let Some(value) = matching(batch) {
                return Waited::Ready(value);
            }
            if by.is_some_and(|end| Instant::now() >= end) {
                return Waited::TimedOut;
            }
        }
    };
    match by {
        Some(end) => timeout_at(end, next).await.unwrap_or(Waited::TimedOut),
        None => next.await,
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::sleep;

    use super::*;
    use crate::bridge::{Events, MAILBOX_CAPACITY};

    #[tokio::test(start_paused = true)]
    async fn disconnect_wins_over_an_update_even_when_the_queue_overflows() {
        for before in [1, MAILBOX_CAPACITY] {
            let events = Events::default();
            let mut reads = 0;
            let wait = until(
                events.subscribe(|_| true),
                None,
                RECHECK,
                |_| true,
                || {
                    reads += 1;
                    Ok((reads > 1).then_some(()))
                },
            );
            let (result, ()) = tokio::join!(biased; wait, async {
                for _ in 0..before {
                    events.publish(&Event::Loaded);
                }
                events.publish(&Event::Connection { status: "OnConnectionLost".into() });
            });
            assert_eq!(result, Ok(Waited::Disconnected));
            assert_eq!(reads, 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unrelated_traffic_does_not_postpone_local_checks_or_the_deadline() {
        let events = Events::default();
        let started = Instant::now();
        let mut checked = Vec::new();
        let wait = until(
            events.subscribe(|_| true),
            Some(Duration::from_millis(2_450)),
            RECHECK,
            |_| false,
            || {
                checked.push(started.elapsed().as_millis());
                Ok(None::<()>)
            },
        );
        let (result, ()) = tokio::join!(wait, async {
            for _ in 0..24 {
                sleep(Duration::from_millis(100)).await;
                events.publish(&Event::Loaded);
            }
        });
        assert_eq!(result, Ok(Waited::TimedOut));
        assert_eq!(checked, [0, 1_000, 2_000, 2_450]);
    }
}
