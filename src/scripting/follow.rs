use std::{cell::RefCell, rc::Rc};

use serde::Deserialize;
use tokio::sync::{Mutex, watch};

use super::{
    OperationError,
    calls::{CallId, CallResult},
};
use crate::{
    bridge::{self, Event, Loader, Subscription},
    domain::{
        arguments::Name,
        auth::{self, Logins},
        follow::{Follow, Lost},
        roster::Viewer,
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Start { username: Name },
    Next,
    Stop,
}

#[derive(Default)]
pub(crate) struct Following(RefCell<Option<Rc<Leading>>>);

struct Leading {
    owner: CallId,
    stop: watch::Sender<bool>,
    follow: Mutex<Follow>,
}

impl Following {
    pub(super) fn cancel(&self, id: CallId) {
        self.0.borrow_mut().take_if(|leading| leading.owner == id);
    }
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    roster: &Viewer,
    logins: &Logins,
    following: &Following,
    id: CallId,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Start { username } => reply!((), {
            if following.0.borrow().is_some() {
                return Err(OperationError::Refused(
                    "This script is already following a player. Stop it first.",
                ));
            }
            let leader = username.as_str();
            if leader.is_empty() {
                return Err(OperationError::Refused("Player.follow needs a username."));
            }
            let me = match auth::username(loader)? {
                Some(me) if bridge::auth::is_logged_in(loader)? => me,
                _ => return Err(OperationError::Refused("Log in before following a player.")),
            };
            if username.matches(&me) {
                return Err(OperationError::Refused(
                    "Player.follow can't follow this tab's own character.",
                ));
            }
            *following.0.borrow_mut() = Some(Rc::new(Leading {
                owner: id,
                stop: watch::Sender::new(false),
                follow: Mutex::new(Follow::new(leader, &me, &subscribe)),
            }));
        }),
        Request::Next => reply!(Option<Lost>, {
            let leading = following.0.borrow().clone();
            if let Some(leading) = leading {
                let mut stop = leading.stop.subscribe();
                leading
                    .follow
                    .lock()
                    .await
                    .next(loader, &subscribe, roster, logins, &mut stop)
                    .await?
            } else {
                None
            }
        }),
        Request::Stop => reply!((), {
            let leading = following.0.borrow_mut().take();
            if let Some(leading) = leading {
                leading.stop.send_replace(true);
                drop(leading.follow.lock().await);
            }
        }),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::Value;
    use tokio::{task::LocalSet, time::sleep};

    use super::*;
    use crate::{
        bridge::{Events, Value as Flash},
        domain::{
            roster::{PlayerPlace, PlayerPresence, Roster},
            testing::{FakeLoader, readiness},
        },
    };

    fn quoted(text: &str) -> Flash {
        Flash::String(serde_json::to_string(text).unwrap())
    }

    fn start(username: &str) -> Request {
        Request::Start {
            username: username.into(),
        }
    }

    #[tokio::test]
    async fn a_follow_does_not_start_on_a_logged_out_tab_that_remembers_its_username() {
        let loader = FakeLoader::new(|callback, _| {
            Ok(match callback {
                "flash.getGameObjectS" => quoted("Follower"),
                "auth.isLoggedIn" => Flash::Bool(false),
                other => panic!("unexpected call {other}"),
            })
        });
        let (events, roster) = (Events::default(), Roster::default());
        let started = serve(
            &loader,
            |wants| events.subscribe(wants),
            &roster.seat().viewer(),
            &Logins::default(),
            &Following::default(),
            CallId(1),
            start("Leader"),
        )
        .await;
        assert_eq!(
            started,
            Err(OperationError::Refused("Log in before following a player."))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_follow_starts_once_per_script_never_on_this_tab_and_again_after_stop() {
        LocalSet::new()
            .run_until(async {
                let loader = Rc::new(FakeLoader::new(|callback, args| {
                    Ok(match callback {
                        "flash.getGameObjectS" if args == ["loginInfo.strUsername".into()] => {
                            quoted("Follower")
                        }
                        "auth.isLoggedIn" => Flash::Bool(true),
                        "player.getReadiness" => readiness(true, true, true),
                        "player.isAlive" => Flash::Bool(true),
                        "player.getAvatarState" => Flash::Number(1.0),
                        "world.isActionAvailable" => Flash::Bool(true),
                        "player.getCell" => Flash::String("Enter".into()),
                        "players.get" | "player.goToPlayer" => Flash::Null,
                        other => panic!("unexpected call {other} {args:?}"),
                    })
                }));
                let events = Rc::new(Events::default());
                let roster = Roster::default();
                let mut seat = roster.seat();
                seat.publish(Some(PlayerPresence {
                    username: "Follower".into(),
                    place: Some(PlayerPlace {
                        server: "Twilly".into(),
                        map: "battleon".into(),
                        room: Some(1),
                        house: None,
                        cell: "Enter".into(),
                        pad: "Spawn".into(),
                    }),
                    script: None,
                }));
                let viewer = seat.viewer();
                let logins = Rc::new(Logins::default());
                let following = Rc::new(Following::default());
                let ask = |request: Request| {
                    let (loader, events, viewer, logins, following) = (
                        loader.clone(),
                        events.clone(),
                        viewer.clone(),
                        logins.clone(),
                        following.clone(),
                    );
                    tokio::task::spawn_local(async move {
                        serve(
                            &loader,
                            |wants| events.subscribe(wants),
                            &viewer,
                            &logins,
                            &following,
                            CallId(1),
                            request,
                        )
                        .await
                    })
                };
                let refused = |message| Err(OperationError::Refused(message));

                assert_eq!(
                    ask(start(" follower ")).await.unwrap(),
                    refused("Player.follow can't follow this tab's own character.")
                );
                assert_eq!(ask(start("Leader")).await.unwrap(), Ok(Value::Null));
                assert_eq!(
                    ask(start("Other")).await.unwrap(),
                    refused("This script is already following a player. Stop it first.")
                );

                let next = ask(Request::Next);
                sleep(Duration::from_secs(1)).await;
                assert_eq!(loader.count("player.goToPlayer"), 1);
                let stop = ask(Request::Stop);
                sleep(Duration::from_secs(10)).await;
                assert!(!next.is_finished() && !stop.is_finished());
                assert_eq!(stop.await.unwrap(), Ok(Value::Null));
                assert_eq!(next.await.unwrap(), Ok(Value::Null));
                assert_eq!(loader.count("player.goToPlayer"), 1);
                assert_eq!(ask(Request::Next).await.unwrap(), Ok(Value::Null));
                assert_eq!(ask(Request::Stop).await.unwrap(), Ok(Value::Null));

                assert_eq!(ask(start("Leader")).await.unwrap(), Ok(Value::Null));
                let next = ask(Request::Next);
                sleep(Duration::from_secs(1)).await;
                assert_eq!(loader.count("player.goToPlayer"), 2);
                next.abort();
            })
            .await;
    }
}
