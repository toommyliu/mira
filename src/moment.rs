use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::App;

// Instant stops while the Mac sleeps, so a Moment also keeps the wall time.
#[derive(Clone, Copy, Debug, Hash, PartialEq)]
pub(crate) struct Moment {
    awake: Instant,
    unix_ms: u64,
}

impl Moment {
    pub(crate) fn now() -> Self {
        Self {
            awake: Instant::now(),
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        }
    }

    pub(crate) fn now_in(cx: &App) -> Self {
        Self {
            awake: cx.background_executor().now(),
            ..Self::now()
        }
    }

    pub(crate) fn since(self, earlier: Self) -> Duration {
        let wall = self.unix_ms.saturating_sub(earlier.unix_ms);
        Duration::from_millis(wall).max(self.awake.saturating_duration_since(earlier.awake))
    }

    pub(crate) fn unix_ms(self) -> u64 {
        self.unix_ms
    }

    pub(crate) fn elapsed(self) -> Duration {
        Self::now().since(self)
    }

    pub(crate) fn awake(self) -> Instant {
        self.awake
    }
}

#[cfg(test)]
impl Moment {
    pub(crate) fn of(awake: Instant, unix_ms: u64) -> Self {
        Self { awake, unix_ms }
    }

    pub(crate) fn ago(awake: Duration) -> Self {
        Self::at(Instant::now() - awake)
    }

    pub(crate) fn at(awake: Instant) -> Self {
        let unix_ms = Self::now().unix_ms;
        Self {
            awake,
            unix_ms: unix_ms.saturating_sub(awake.elapsed().as_millis() as u64),
        }
    }

    pub(crate) fn before_sleep(self, asleep: Duration) -> Self {
        Self {
            unix_ms: self.unix_ms - asleep.as_millis() as u64,
            ..self
        }
    }

    pub(crate) fn pass(&mut self, awake: Duration, asleep: Duration) {
        self.awake += awake;
        self.unix_ms += (awake + asleep).as_millis() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_counts_sleep_and_survives_the_clock_moving_back() {
        let minute = Duration::from_secs(60);
        let earlier = Moment::ago(minute);
        assert!(earlier.before_sleep(minute).elapsed() >= 2 * minute);

        let clock_moved_back = Moment::of(earlier.awake(), Moment::now().unix_ms() + 3_600_000);
        assert!(clock_moved_back.elapsed() >= minute);
    }
}
