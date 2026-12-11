use gpui::{App, AppContext as _, AsyncApp, SharedString};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::{Remote, devices::DeviceId, now};
use crate::{
    accounts::Accounts,
    ruffle_view::{self, Attention, SetupStart, Unready, Unstartable},
    script_inputs,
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
    Broken,
    Inputs,
    Window,
    Unreadable,
}

impl From<Unready> for Refusal {
    fn from(unready: Unready) -> Self {
        match unready {
            Unready::Broken => Refusal::Broken,
            Unready::Inputs => Refusal::Inputs,
        }
    }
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
        if reply.is_closed() {
            return;
        }
        let done = commit(command, accounts, cx).await;
        let _ = reply.send(done);
    })
    .detach();
}

async fn commit(
    command: Command,
    accounts: Result<Accounts, String>,
    cx: &mut AsyncApp,
) -> Result<(), Refusal> {
    let (_, setup) = cx.update(|cx| held(&command, &accounts, cx))?;
    let (mode, conflicts) = match &command.order {
        Order::Stop => {
            cx.update(|cx| ruffle_view::stop_saved_setup(setup, cx));
            return Ok(());
        }
        Order::Start { mode, conflicts } => (*mode, *conflicts),
    };
    let script = setup.script.clone().ok_or(Refusal::NoScript)?;
    let read = cx
        .update(|cx| ruffle_view::read_inputs(script.clone(), cx))
        .await;
    let start = match mode {
        Mode::Continue => SetupStart::Continue,
        Mode::Fresh => SetupStart::Fresh,
    };
    let replace = conflicts.map(|conflicts| conflicts == Conflicts::Replace);
    let started = cx.update(|cx| {
        let (accounts, setup) = held(&command, &accounts, cx)?;
        ruffle_view::ready_to_run(&read, &script_inputs::saved(&script, cx))?;
        ruffle_view::start_saved_setup(setup, accounts.list(), start, replace, Attention::Front, cx)
            .map_err(|unstartable| match unstartable {
                Unstartable::NoScript => Refusal::NoScript,
                Unstartable::Conflicts(accounts) => {
                    Refusal::Conflicts(accounts.into_iter().map(|account| account.name).collect())
                }
                Unstartable::InputsUnreadable => Refusal::Inputs,
            })
    })?;
    started.await.then_some(()).ok_or(Refusal::Window)
}

fn held<'a>(
    command: &Command,
    accounts: &'a Result<Accounts, String>,
    cx: &App,
) -> Result<(&'a Accounts, &'a Setup), Refusal> {
    if !super::devices(cx).is_some_and(|devices| devices.holds(&command.device, now())) {
        return Err(Refusal::Revoked);
    }
    let accounts = accounts.as_ref().map_err(|error| {
        tracing::error!(%error, "couldn't read the saved setups");
        Refusal::Unreadable
    })?;
    let setup = accounts.setup(&command.setup).ok_or(Refusal::Gone)?;
    Ok((accounts, setup))
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Row {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<SharedString>,
    members: usize,
    running: usize,
    #[serde(skip_serializing_if = "is_zero")]
    waiting: usize,
    done: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

pub(super) fn rows(setups: &[Setup], cx: &App) -> Vec<Row> {
    setups
        .iter()
        .map(|setup| {
            let (running, waiting) = ruffle_view::setup_at_work(setup, cx);
            Row {
                name: setup.name.clone(),
                script: setup
                    .script
                    .as_deref()
                    .map(|script| ruffle_view::script_name(script, cx)),
                members: setup.members.len(),
                running,
                waiting,
                done: ruffle_view::setup_done(setup, cx).len(),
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
    fn a_setup_whose_script_would_fail_to_start_is_refused_before_anything_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder =
            std::env::temp_dir().join(format!("mira-remote-setups-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let script = |name: &str, source: &str| {
            let path = folder.join(name);
            std::fs::write(&path, source).unwrap();
            path
        };
        let broken = script("broken.ts", "Army.\nexport default function* () {}");
        let hunt = script(
            "hunt.ts",
            r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#,
        );
        let main = json!([{ "username": "main" }]);
        std::fs::write(
            folder.join("accounts.json"),
            serde_json::to_vec(&json!({
                "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
                "setups": [
                    { "name": "Broken", "script": broken, "members": main },
                    { "name": "Hunt", "script": hunt, "members": main },
                ],
            }))
            .unwrap(),
        )
        .unwrap();
        let device = cx.update(|cx| {
            crate::script_inputs::init(folder.join("script-inputs.json"), cx);
            crate::remote::fake(
                &folder,
                &[("Phone", "https://phone.test", 0)],
                None,
                None,
                cx,
            );
            crate::remote::devices(cx).unwrap().list(now())[0]
                .id
                .clone()
        });
        let replace = |setup: &str, cx: &mut gpui::TestAppContext| {
            let (reply, mut replied) = oneshot::channel();
            let command = Command {
                device: device.clone(),
                setup: setup.into(),
                order: Order::Start {
                    mode: Mode::Fresh,
                    conflicts: Some(Conflicts::Replace),
                },
            };
            cx.update(|cx| handle(command, reply, cx));
            cx.run_until_parked();
            replied.try_recv().unwrap()
        };

        assert_eq!(replace("Broken", cx), Err(Refusal::Broken));
        assert_eq!(replace("Hunt", cx), Err(Refusal::Inputs));
        cx.update(|cx| {
            let kills = json!({ "kills": 5 }).as_object().unwrap().clone();
            crate::script_inputs::save(&hunt, kills, cx);
        });
        assert_eq!(
            replace("Hunt", cx),
            Err(Refusal::Window),
            "a ready script reaches the start, which has no game client to open"
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_setup_row_names_its_script_and_leaves_out_what_it_lacks(cx: &mut gpui::TestAppContext) {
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
        let rows = cx.update(|cx| rows(&[daily, empty], cx));
        assert_eq!(
            serde_json::to_value(rows).unwrap(),
            json!([
                { "name": "Daily", "script": "daily.ts", "members": 3, "running": 0, "done": 0 },
                { "name": "Empty", "members": 1, "running": 0, "done": 0 },
            ])
        );
    }
}
