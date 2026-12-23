#[cfg(test)]
use std::path::Path;

use gpui::{App, AsyncApp, SharedString};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::{RemoteService, devices::DeviceId, now};
use crate::{
    accounts::setups::SetupId,
    fleet::{
        commands::{self, Attention, SavedSetup, SetupLaunchRequest, Unstarted},
        view::SetupView,
    },
    tabs::setup::DispatchOutcome,
};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Conflicts {
    Replace,
    Enqueue,
    Skip,
}

pub(super) enum Order {
    Start { conflicts: Option<Conflicts> },
    Stop,
}

pub(super) struct Command {
    pub(super) device: DeviceId,
    pub(super) id: SetupId,
    pub(super) name: String,
    pub(super) order: Order,
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Revoked,
    Gone,
    NoScript,
    NoMembers,
    PlayersFailed,
    Conflicts(Vec<String>),
    Broken,
    DotnetUnavailable,
    Inputs,
    InputsUnreadable,
    Window,
    Unreadable,
}

impl From<Unstarted> for Refusal {
    fn from(unstarted: Unstarted) -> Self {
        match unstarted {
            Unstarted::Withdrawn => Refusal::Revoked,
            Unstarted::Unreadable => Refusal::Unreadable,
            Unstarted::Gone => Refusal::Gone,
            Unstarted::NoScript => Refusal::NoScript,
            Unstarted::NoMembers => Refusal::NoMembers,
            Unstarted::PlayersFailed => Refusal::PlayersFailed,
            Unstarted::DotnetUnavailable { .. } => Refusal::DotnetUnavailable,
            Unstarted::ScriptBroken(_) => Refusal::Broken,
            Unstarted::Conflicts(busy) => Refusal::Conflicts(busy.names()),
            Unstarted::NeedsInputs(_) => Refusal::Inputs,
            Unstarted::InputsUnreadable(_) => Refusal::InputsUnreadable,
        }
    }
}

pub(super) type Reply = oneshot::Sender<Result<(), Refusal>>;

pub(super) fn handle(command: Command, reply: Reply, cx: &mut App) {
    if !cx.has_global::<RemoteService>() || reply.is_closed() {
        return;
    }
    cx.spawn(async move |cx| {
        let done = commit(command, cx).await;
        let _ = reply.send(done);
    })
    .detach();
}

async fn commit(command: Command, cx: &mut AsyncApp) -> Result<(), Refusal> {
    let setup = SavedSetup::Displayed {
        id: command.id,
        name: &command.name,
    };
    let conflicts = match command.order {
        Order::Stop => {
            let _ = crate::accounts::sync(cx).await;
            return cx.update(|cx| stop(&command.device, setup, cx));
        }
        Order::Start { conflicts } => conflicts,
    };
    let reached = commands::start_setup(
        SetupLaunchRequest {
            setup,
            conflicts: match conflicts {
                None => commands::Conflicts::Ask,
                Some(Conflicts::Replace) => commands::Conflicts::Replace,
                Some(Conflicts::Enqueue) => commands::Conflicts::Enqueue,
                Some(Conflicts::Skip) => commands::Conflicts::Skip,
            },
            attention: Attention::Front,
        },
        |cx| holds(&command.device, cx),
        cx,
    )
    .await?;
    match reached.await {
        DispatchOutcome::Reached | DispatchOutcome::Withdrawn => Ok(()),
        DispatchOutcome::Unreached => Err(Refusal::Window),
    }
}

fn stop(device: &DeviceId, setup: SavedSetup<'_>, cx: &mut App) -> Result<(), Refusal> {
    if !holds(device, cx) {
        return Err(Refusal::Revoked);
    }
    let setup = setup.resolve(cx)?.clone();
    commands::stop_setup(&setup, cx);
    Ok(())
}

fn holds(device: &DeviceId, cx: &App) -> bool {
    super::devices(cx).is_some_and(|devices| devices.holds(device, now()))
}

#[cfg(test)]
pub(crate) struct Sent(oneshot::Receiver<Result<(), Refusal>>);

#[cfg(test)]
impl Sent {
    pub(crate) fn reply(&mut self) -> Option<Result<(), String>> {
        let reply = self.0.try_recv().ok()?;
        Some(reply.map_err(|refusal| format!("{refusal:?}")))
    }
}

#[cfg(test)]
pub(crate) fn start_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    send(id, name, Order::Start { conflicts: None }, cx)
}

#[cfg(test)]
pub(crate) fn stop_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    send(id, name, Order::Stop, cx)
}

#[cfg(test)]
fn send(id: SetupId, name: &str, order: Order, cx: &mut App) -> Sent {
    let devices = super::devices(cx).expect("the remote is set up");
    let command = Command {
        device: devices.list(now())[0].id.clone(),
        id,
        name: name.into(),
        order,
    };
    let (reply, replied) = oneshot::channel();
    handle(command, reply, cx);
    Sent(replied)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Row {
    id: SetupId,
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

pub(super) fn rows(setups: &[SetupView]) -> Vec<Row> {
    setups
        .iter()
        .map(|view| Row {
            id: view.setup.id(),
            name: view.setup.name.clone(),
            script: view.summary.clone(),
            members: view.members.len(),
            running: view.running,
            waiting: view.waiting,
            done: view.done,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;
    use crate::{
        accounts::{
            self, AccountId,
            setups::{Setup, Setups, Step},
        },
        fleet::view::MemberView,
        tabs::presence::{MemberStatus, Presence},
    };

    const PHONE: [(&str, &str, u64); 1] = [("Phone", "https://phone.test", 0)];
    const NEEDS_KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#;

    fn save_setups(folder: &Path, setups: &[(u128, &str, Vec<PathBuf>)]) {
        std::fs::write(
            folder.join("accounts.json"),
            json!({ "accounts": [{ "name": "Main", "username": "main", "password": "saved" }] })
                .to_string(),
        )
        .unwrap();
        let setups = setups.iter().map(|(id, name, scripts)| {
            let queue = scripts.iter().map(Step::of).collect();
            Setup::new((*name).into(), vec![AccountId::of("main")], queue)
                .with_id(SetupId::numbered(*id))
        });
        Setups::from_list(setups.collect()).save(&folder.join("setups.json"));
    }

    fn replace(id: u128, name: &str, cx: &mut App) -> oneshot::Receiver<Result<(), Refusal>> {
        let conflicts = Some(Conflicts::Replace);
        send(SetupId::numbered(id), name, Order::Start { conflicts }, cx).0
    }

    #[gpui::test]
    fn a_setup_whose_script_would_fail_to_start_is_refused_before_anything_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-setups");
        let script = |name: &str, source: &str| {
            let path = folder.join(name);
            std::fs::write(&path, source).unwrap();
            path
        };
        let broken = script("broken.ts", "Army.\nexport default function* () {}");
        let hunt = script("hunt.ts", NEEDS_KILLS);
        let daily = script("daily.ts", "export default function* () {}");
        save_setups(
            &folder,
            &[
                (1, "Broken", vec![broken.clone()]),
                (2, "Hunt", vec![hunt.clone()]),
                (3, "Later", vec![daily, broken]),
                (4, "Empty", vec![]),
            ],
        );
        cx.update(|cx| {
            crate::script_inputs::init(folder.join("script-inputs.json"), cx);
            crate::remote::fake(&folder, &PHONE, None, None, cx);
        });
        let replace = |id, name: &str, cx: &mut gpui::TestAppContext| {
            let mut replied = cx.update(|cx| replace(id, name, cx));
            cx.run_until_parked();
            replied.try_recv().unwrap()
        };

        assert_eq!(replace(1, "Broken", cx), Err(Refusal::Broken));
        assert_eq!(replace(2, "Hunt", cx), Err(Refusal::Inputs));
        assert_eq!(replace(3, "Later", cx), Err(Refusal::Broken));
        assert_eq!(replace(4, "Empty", cx), Err(Refusal::NoScript));
        cx.update(|cx| {
            let kills = json!({ "kills": 5 }).as_object().unwrap().clone();
            crate::script_inputs::save(&hunt, kills, cx);
        });
        assert_eq!(
            replace(2, "Hunt", cx),
            Err(Refusal::Window),
            "a ready script reaches the start, which has no game client to open"
        );
        let damaged = folder.join("damaged.json");
        std::fs::write(&damaged, "{").unwrap();
        cx.update(|cx| crate::script_inputs::init(damaged, cx));
        assert_eq!(replace(2, "Hunt", cx), Err(Refusal::InputsUnreadable));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn edited_at_each_moment_before_a_dashboard_start(
        name: &str,
        edit: impl Fn(&Path),
        refusal: Refusal,
    ) {
        for moment in 0.. {
            let cx = gpui::TestAppContext::single();
            let folder = crate::test_support::scratch(&format!("remote-setups-{name}-{moment}"));
            let hunt = folder.join("hunt.ts");
            std::fs::write(&hunt, "export default function* () {}").unwrap();
            save_setups(&folder, &[(1, "Hunt", vec![hunt])]);
            let mut replied = cx.update(|cx| {
                crate::script_inputs::init(folder.join("script-inputs.json"), cx);
                crate::remote::fake(&folder, &PHONE, None, None, cx);
                replace(1, "Hunt", cx)
            });
            for _ in 0..moment {
                assert!(cx.executor().tick());
            }
            let started = replied.try_recv();
            if started.is_err() {
                edit(&folder);
                cx.update(accounts::reload);
                cx.run_until_parked();
                assert_eq!(
                    replied.try_recv().unwrap().as_ref(),
                    Err(&refusal),
                    "edited after {moment} ticks"
                );
            }
            cx.quit();
            std::fs::remove_dir_all(&folder).unwrap();
            if let Ok(started) = started {
                assert_eq!(started, Err(Refusal::Window));
                assert!(moment > 1);
                return;
            }
        }
    }

    #[test]
    fn a_setup_deleted_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "deleted",
            |folder| save_setups(folder, &[]),
            Refusal::Gone,
        );
    }

    #[test]
    fn a_setup_renamed_before_its_dashboard_start_never_starts() {
        edited_at_each_moment_before_a_dashboard_start(
            "renamed",
            |folder| save_setups(folder, &[(1, "Boss", vec![folder.join("hunt.ts")])]),
            Refusal::Gone,
        );
    }

    #[test]
    fn a_setup_given_another_script_before_its_dashboard_start_checks_the_new_one() {
        edited_at_each_moment_before_a_dashboard_start(
            "rescripted",
            |folder| {
                let legion = folder.join("legion.ts");
                std::fs::write(&legion, NEEDS_KILLS).unwrap();
                save_setups(folder, &[(1, "Hunt", vec![legion])]);
            },
            Refusal::Inputs,
        );
    }

    #[gpui::test]
    fn a_setup_row_names_its_scripts_and_leaves_out_what_it_lacks(cx: &mut gpui::TestAppContext) {
        let setup = |id, name: &str, scripts: &[&str]| {
            let queue = scripts.iter().map(Step::of).collect();
            Setup::new(name.into(), vec![AccountId::of("main")], queue)
                .with_id(SetupId::numbered(id))
        };
        let setups = [
            setup(1, "Daily", &["/s/daily.ts"]),
            setup(2, "Farm", &["/s/hunt.ts", "/s/boss.ts", "/s/hunt.ts"]),
            setup(3, "Empty", &[]),
        ];
        let closed = MemberView {
            presence: Presence::Closed(None),
            status: MemberStatus::NotOpen,
        };
        let accounts = [(AccountId::of("main"), closed)].into();
        let rows =
            cx.update(|cx| rows(&setups.map(|setup| SetupView::read(&setup, &accounts, cx))));
        assert_eq!(
            serde_json::to_value(rows).unwrap(),
            json!([
                { "id": "00000000-0000-4000-8000-000000000001", "name": "Daily",
                  "script": "daily.ts", "members": 1, "running": 0, "done": 0 },
                { "id": "00000000-0000-4000-8000-000000000002", "name": "Farm",
                  "script": "hunt.ts + 2 more", "members": 1, "running": 0, "done": 0 },
                { "id": "00000000-0000-4000-8000-000000000003", "name": "Empty",
                  "members": 1, "running": 0, "done": 0 },
            ])
        );
    }
}
