use std::{collections::HashMap, path::PathBuf, time::Instant};

use gpui::{App, AppContext as _, SharedString};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::{Remote, devices::DeviceId, now};
use crate::{
    accounts::{AccountId, Accounts},
    ruffle_view::{self, SetupStart, Unstartable},
    setups::Setup,
};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Continue,
    Fresh,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Conflicts {
    Replace,
    Skip,
}

pub(super) enum Order {
    Start {
        mode: Mode,
        conflicts: Option<Conflicts>,
    },
    Stop,
}

pub(super) struct Command {
    pub(super) device: DeviceId,
    pub(super) setup: String,
    pub(super) order: Order,
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Revoked,
    Gone,
    NoScript,
    Conflicts(Vec<String>),
    Inputs,
    Window,
    Unreadable,
}

pub(super) type Reply = oneshot::Sender<Result<(), Refusal>>;

pub(super) fn handle(command: Command, reply: Reply, cx: &mut App) {
    let Some(path) = cx
        .try_global::<Remote>()
        .map(|remote| remote.accounts.clone())
        .filter(|_| !reply.is_closed())
    else {
        return;
    };
    let read = cx.background_spawn(async move { Accounts::open(path) });
    cx.spawn(async move |cx| {
        let accounts = read.await;
        cx.update(|cx| {
            if !reply.is_closed() {
                let _ = reply.send(commit(command, accounts, cx));
            }
        });
    })
    .detach();
}

fn commit(
    command: Command,
    accounts: Result<Accounts, String>,
    cx: &mut App,
) -> Result<(), Refusal> {
    if !super::devices(cx).is_some_and(|devices| devices.holds(&command.device, now())) {
        return Err(Refusal::Revoked);
    }
    let accounts = accounts.map_err(|error| {
        tracing::error!(%error, "couldn't read the saved setups");
        Refusal::Unreadable
    })?;
    let setup = accounts.setup(&command.setup).ok_or(Refusal::Gone)?;
    let (mode, conflicts) = match command.order {
        Order::Stop => {
            ruffle_view::stop_saved_setup(setup, cx);
            return Ok(());
        }
        Order::Start { mode, conflicts } => (mode, conflicts),
    };
    let start = match mode {
        Mode::Continue => SetupStart::Continue,
        Mode::Fresh => SetupStart::Fresh,
    };
    let replace = conflicts.map(|conflicts| conflicts == Conflicts::Replace);
    match ruffle_view::start_saved_setup(setup, accounts.list(), start, replace, cx) {
        Ok(None) => Ok(()),
        Ok(Some(error)) => {
            tracing::error!(%error, "couldn't open a game window for a setup");
            Err(Refusal::Window)
        }
        Err(Unstartable::NoScript) => Err(Refusal::NoScript),
        Err(Unstartable::Conflicts(accounts)) => Err(Refusal::Conflicts(
            accounts.into_iter().map(|account| account.name).collect(),
        )),
        Err(Unstartable::InputsUnreadable) => Err(Refusal::Inputs),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Row {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<SharedString>,
    members: usize,
    running: usize,
    done: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    started: Option<u64>,
}

pub(super) fn rows(
    setups: &[Setup],
    running: &HashMap<AccountId, PathBuf>,
    unix_ms: impl Fn(Instant) -> u64,
    cx: &App,
) -> Vec<Row> {
    setups
        .iter()
        .map(|setup| {
            let script = setup.script.as_deref();
            Row {
                name: setup.name.clone(),
                script: script.map(|script| ruffle_view::script_name(script, cx)),
                members: setup.members.len(),
                running: setup
                    .members
                    .iter()
                    .filter(|member| {
                        running
                            .get(&member.id())
                            .is_some_and(|entry| Some(entry.as_path()) == script)
                    })
                    .count(),
                done: ruffle_view::setup_done(setup, cx).len(),
                started: ruffle_view::setup_started(&setup.name, cx).map(&unix_ms),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::setups::Member;

    #[gpui::test]
    fn a_setup_row_counts_the_members_running_its_own_script(cx: &mut gpui::TestAppContext) {
        let members = |usernames: &[&str]| {
            usernames
                .iter()
                .map(|username| Member {
                    username: (*username).into(),
                })
                .collect()
        };
        let daily = Setup::new(
            "Daily".into(),
            Some("/s/daily.ts".into()),
            members(&["main", "alt1", "alt2"]),
        );
        let empty = Setup::new("Empty".into(), None, members(&["main"]));
        let running = HashMap::from([
            (AccountId::of("main"), PathBuf::from("/s/daily.ts")),
            (AccountId::of("alt1"), PathBuf::from("/s/hunt.ts")),
        ]);
        let rows = cx.update(|cx| rows(&[daily, empty], &running, |_| 0, cx));
        assert_eq!(
            serde_json::to_value(rows).unwrap(),
            json!([
                { "name": "Daily", "script": "daily.ts", "members": 3, "running": 1, "done": 0 },
                { "name": "Empty", "members": 1, "running": 0, "done": 0 },
            ])
        );
    }
}
