use std::ops::Range;

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeDelta, TimeZone as _, Utc};
use chrono_tz::America::New_York;
use serde::Deserialize;

use super::state::Player;
use crate::bridge::{Format, Packet, Packets};

const TOLERANCE: TimeDelta = TimeDelta::minutes(5);

#[derive(Deserialize)]
#[serde(from = "Vec<serde_json::Value>")]
pub(crate) struct LoginResponse {
    success: bool,
    server_time: Option<NaiveDateTime>,
    pub(super) player: Option<Player>,
}

impl Packet for LoginResponse {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "loginResponse";
    const ALIASES: &'static [&'static str] = &["loginIterator"];
}

impl From<Vec<serde_json::Value>> for LoginResponse {
    fn from(fields: Vec<serde_json::Value>) -> Self {
        let field = |index: usize| fields.get(index).and_then(serde_json::Value::as_str);
        let success = matches!(field(2), Some("1" | "true"))
            || (field(0) == Some("loginResponse") && field(2) == Some("True"));
        let player = (|| {
            let name = field(4)?.trim();
            let id = field(3)?.parse::<i32>().ok()?;
            (success && id > 0 && !name.is_empty()).then(|| Player {
                name: name.to_owned(),
                id,
            })
        })();
        Self {
            success,
            server_time: field(6).and_then(parse),
            player,
        }
    }
}

fn parse(text: &str) -> Option<NaiveDateTime> {
    let field = |range: Range<usize>| text.get(range)?.parse().ok();
    let year = text.get(0..4)?.parse().ok()?;
    NaiveDate::from_ymd_opt(year, field(5..7)?, field(8..10)?)?.and_hms_opt(
        field(11..13)?,
        field(14..16)?,
        field(17..19)?,
    )
}

fn mismatch(server: NaiveDateTime, now: DateTime<Utc>) -> Option<NaiveDateTime> {
    let read = New_York.from_local_datetime(&server);
    let agrees = [read.earliest(), read.latest()]
        .into_iter()
        .flatten()
        .any(|at| (at.to_utc() - now).abs() <= TOLERANCE);
    (!agrees).then(|| now.with_timezone(&New_York).naive_local())
}

pub(crate) async fn watch(logins: Packets<LoginResponse>, clock: impl Fn() -> DateTime<Utc>) {
    loop {
        let Ok(login) = logins.next().await else {
            continue;
        };
        if !login.success {
            continue;
        }
        let Some(server) = login.server_time else {
            tracing::debug!("couldn't read the server's clock from the login response");
            continue;
        };
        if let Some(new_york) = mismatch(server, clock()) {
            tracing::warn!(
                %server,
                %new_york,
                "the server's clock disagrees with New York time, so reset schedules may run at the wrong time"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::NaiveTime;
    use chrono_tz::America::Los_Angeles;
    use serde_json::json;
    use tokio::{task::LocalSet, time::Instant};

    use super::*;
    use crate::{
        bridge::{Event, Events, MAILBOX_CAPACITY, Response},
        domain::testing::warnings_from,
    };

    #[derive(Clone, Copy)]
    struct Clock {
        start: DateTime<Utc>,
        origin: Instant,
    }

    impl Clock {
        fn now(self) -> DateTime<Utc> {
            self.start + (Instant::now() - self.origin)
        }
    }

    struct Tab(Events);

    impl Tab {
        fn watching(start: &str) -> Self {
            let clock = Clock {
                start: utc(start),
                origin: Instant::now(),
            };
            let events = Events::default();
            tokio::task::spawn_local(watch(
                Packets::subscribe(|wants| events.subscribe(wants)),
                move || clock.now(),
            ));
            Self(events)
        }

        fn answer(&self, success: bool, server_time: &str) {
            self.0.publish(&Event::ExtensionResponse {
                packet: response(success, server_time),
            });
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    async fn warnings_after(test: impl AsyncFnOnce()) -> usize {
        let warnings = warnings_from("mira::domain::server_clock");
        LocalSet::new().run_until(test()).await;
        warnings.count()
    }

    #[tokio::test(start_paused = true)]
    async fn a_successful_login_from_a_server_an_hour_ahead_warns() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2026-12-11T20:00:00Z");
            tab.answer(true, "2026-12-11T16:00:00");
            settle().await;
        });
        assert_eq!(warnings.await, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_successful_login_from_an_accurate_server_is_silent() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2026-12-11T20:00:00Z");
            tab.answer(true, "2026-12-11T15:00:00");
            settle().await;
        });
        assert_eq!(warnings.await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_accurate_login_just_before_new_york_falls_back_is_silent_minutes_later() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2027-11-07T05:59:58Z");
            tab.answer(true, "2027-11-07T01:59:58");
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        });
        assert_eq!(warnings.await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_accurate_login_read_just_after_new_york_falls_back_is_silent() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2027-11-07T06:00:01Z");
            tab.answer(true, "2027-11-07T01:59:59");
            settle().await;
        });
        assert_eq!(warnings.await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_accurate_login_read_just_after_new_york_springs_forward_is_silent() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2027-03-14T07:00:01Z");
            tab.answer(true, "2027-03-14T01:59:59");
            settle().await;
        });
        assert_eq!(warnings.await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_showing_an_hour_new_york_skips_warns() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2027-03-14T07:30:00Z");
            tab.answer(true, "2027-03-14T02:30:00");
            settle().await;
        });
        assert_eq!(warnings.await, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_login_is_silent_about_the_server_clock() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2026-12-11T20:00:00Z");
            tab.answer(false, "2026-12-11T16:00:00");
            settle().await;
        });
        assert_eq!(warnings.await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn every_successful_login_checks_the_server_clock() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2026-12-11T20:00:00Z");
            tab.answer(true, "2026-12-11T16:00:00");
            settle().await;
            tab.answer(true, "2026-12-11T16:00:01");
            settle().await;
        });
        assert_eq!(warnings.await, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_after_the_watcher_falls_behind_still_checks_the_server_clock() {
        let warnings = warnings_after(async || {
            let tab = Tab::watching("2026-12-11T20:00:00Z");
            for _ in 0..=MAILBOX_CAPACITY {
                tab.answer(true, "2026-12-11T15:00:00");
            }
            settle().await;
            tab.answer(true, "2026-12-11T16:00:00");
            settle().await;
        });
        assert_eq!(warnings.await, 1);
    }

    fn response(success: bool, time: &str) -> Response {
        let packet = json!({
            "type": "str",
            "dataObj": [
                "loginResponse", "-1", success.to_string(), "42", "player1", "", time, "0,1,2",
            ],
        });
        Response::from(packet.to_string())
    }

    fn login(time: &str) -> Option<NaiveDateTime> {
        response(true, time)
            .read::<LoginResponse>()
            .expect("a login response")
            .server_time
    }

    fn utc(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    #[test]
    fn a_server_on_new_york_winter_time_is_silent() {
        let now = utc("2026-12-11T20:00:00Z");
        let los_angeles = now.with_timezone(&Los_Angeles).naive_local();
        let server = (los_angeles + TimeDelta::hours(3))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();

        assert_eq!(mismatch(login(&server).unwrap(), now), None);
    }

    #[test]
    fn a_server_that_stays_on_standard_time_in_summer_warns() {
        let now = utc("2027-07-01T16:00:00Z");
        let server = login("2027-07-01T11:00:00.317").unwrap();

        let new_york = NaiveDate::from_ymd_opt(2027, 7, 1)
            .unwrap()
            .and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap());
        assert_eq!(mismatch(server, now), Some(new_york));
    }

    #[test]
    fn a_clock_four_minutes_off_is_silent() {
        let now = utc("2026-12-11T20:00:00Z");

        assert_eq!(mismatch(login("2026-12-11T15:04:00").unwrap(), now), None);
        assert_eq!(mismatch(login("2026-12-11T14:56:00").unwrap(), now), None);
        assert!(mismatch(login("2026-12-11T15:06:00").unwrap(), now).is_some());
    }

    #[test]
    fn an_unreadable_server_clock_has_no_time_to_compare() {
        for time in [
            "",
            "garbage",
            "2026-12-11",
            "2026-13-11T15:00:00",
            "２０２６-12-11T15:00",
        ] {
            assert_eq!(login(time), None, "{time:?}");
        }
    }

    #[test]
    fn a_failed_login_is_read_without_a_server_clock() {
        let packet = json!({
            "type": "str",
            "dataObj": ["loginResponse", "-1", "false", "-1", "", "Invalid login"],
        });
        let login = Response::from(packet.to_string())
            .read::<LoginResponse>()
            .expect("a login response");

        assert!(!login.success);
        assert_eq!(login.server_time, None);
    }

    #[test]
    fn new_york_time_follows_daylight_saving() {
        let summer = Utc.with_ymd_and_hms(2027, 7, 1, 16, 0, 0).unwrap();
        let server = login("2027-07-01T12:00:00").unwrap();

        assert_eq!(mismatch(server, summer), None);
    }
}
