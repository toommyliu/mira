#[cfg(test)]
use std::path::Path;

use gpui::{App, AsyncApp, SharedString};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::{RemoteService, devices::DeviceId, now};
use crate::{
    accounts::setups::SetupId,
    fleet::view::{SetupScript, SetupView},
    tabs::{
        launches::Attention,
        setup::{
            self, DispatchOutcome, SavedSetup, SetupCoordinator, SetupLaunchRequest, StartMode,
            Unstarted,
        },
    },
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
    Stop {
        revision: String,
    },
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
    Stale,
    NoScript,
    PlayersFailed,
    Conflicts(Vec<String>),
    Broken,
    DotnetUnavailable,
    Inputs,
    InputsUnreadable,
    Window,
    Unreadable,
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
    let (mode, conflicts) = match command.order {
        Order::Stop { revision } => {
            return cx.update(|cx| stop(&command.device, setup, &revision, cx));
        }
        Order::Start { mode, conflicts } => (mode, conflicts),
    };
    let start = match mode {
        Mode::Continue => StartMode::Continue,
        Mode::Fresh => StartMode::Fresh,
    };
    let reached = setup::start_as_saved(
        SetupLaunchRequest {
            setup,
            start,
            conflicts: match conflicts {
                None => setup::Conflicts::Ask,
                Some(Conflicts::Replace) => setup::Conflicts::Replace,
                Some(Conflicts::Skip) => setup::Conflicts::Leave,
            },
            attention: Attention::Front,
            script: None,
        },
        |cx| holds(&command.device, cx),
        cx,
    )
    .await
    .map_err(|unstarted| match unstarted {
        Unstarted::Withdrawn => Refusal::Revoked,
        Unstarted::Unreadable | Unstarted::SaveScript(_) => Refusal::Unreadable,
        Unstarted::Gone => Refusal::Gone,
        Unstarted::NoScript => Refusal::NoScript,
        Unstarted::PlayersFailed => Refusal::PlayersFailed,
        Unstarted::DotnetUnavailable(_) => Refusal::DotnetUnavailable,
        Unstarted::ScriptBroken(_) => Refusal::Broken,
        Unstarted::Conflicts(conflicts) => Refusal::Conflicts(conflicts.names),
        Unstarted::NeedsInputs(_) => Refusal::Inputs,
        Unstarted::InputsUnreadable(_) => Refusal::InputsUnreadable,
    })?;
    match reached.await {
        DispatchOutcome::Reached => Ok(()),
        DispatchOutcome::Unreached => Err(Refusal::Window),
    }
}

fn revision(setup: SetupId, cx: &App) -> Option<String> {
    let version = cx
        .try_global::<SetupCoordinator>()?
        .latest_request_revision(setup)?;
    let instance = &cx.try_global::<RemoteService>()?.instance;
    Some(format!("{instance}-{version}"))
}

fn stop(device: &DeviceId, setup: SavedSetup<'_>, seen: &str, cx: &mut App) -> Result<(), Refusal> {
    if !holds(device, cx) {
        return Err(Refusal::Revoked);
    }
    let setup = setup
        .resolve(cx)
        .map_err(|error| {
            tracing::error!(%error, "couldn't read the saved setups");
            Refusal::Unreadable
        })?
        .ok_or(Refusal::Gone)?;
    if revision(setup.id(), cx).as_deref() != Some(seen) {
        return Err(Refusal::Stale);
    }
    setup::stop_saved_setup(&setup.clone(), cx);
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
pub(crate) fn start_fresh(id: SetupId, name: &str, cx: &mut App) -> Sent {
    send(
        id,
        name,
        Order::Start {
            mode: Mode::Fresh,
            conflicts: None,
        },
        cx,
    )
}

#[cfg(test)]
pub(crate) fn stop_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    let revision = revision(id, cx).unwrap_or_default();
    send(id, name, Order::Stop { revision }, cx)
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
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

pub(super) fn rows(setups: &[SetupView], instance: &str) -> Vec<Row> {
    setups
        .iter()
        .map(|view| Row {
            id: view.setup.id(),
            name: view.setup.name.clone(),
            script: view.script.as_ref().map(|script| match script {
                SetupScript::Single { name, .. } => name.clone(),
                SetupScript::Multiple => "Multiple scripts".into(),
            }),
            members: view.members.len(),
            running: view.running,
            waiting: view.waiting,
            done: view.done.len(),
            revision: view
                .revision
                .filter(|_| view.running + view.waiting > 0)
                .map(|revision| format!("{instance}-{revision}")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::accounts::{
        AccountsStore,
        setups::{Member, Setup},
    };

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
                    { "id": 1, "name": "Broken", "script": broken, "members": main },
                    { "id": 2, "name": "Hunt", "script": hunt, "members": main },
                    { "id": 3, "name": "Override", "script": hunt,
                      "members": [{ "username": "main", "assignment": { "script": broken } }] },
                    { "id": 4, "name": "Duplicate", "script": hunt,
                      "members": [{ "username": "main" }, { "username": "Main" }] },
                    { "id": 5, "name": "Custom", "script": hunt,
                      "members": [{ "username": "main", "assignment": { "script": hunt } }] },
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
        let replace = |id, name: &str, cx: &mut gpui::TestAppContext| {
            let (reply, mut replied) = oneshot::channel();
            let command = Command {
                device: device.clone(),
                id: SetupId::numbered(id),
                name: name.into(),
                order: Order::Start {
                    mode: Mode::Fresh,
                    conflicts: Some(Conflicts::Replace),
                },
            };
            cx.update(|cx| handle(command, reply, cx));
            cx.run_until_parked();
            replied.try_recv().unwrap()
        };

        assert_eq!(replace(1, "Broken", cx), Err(Refusal::Broken));
        assert_eq!(replace(2, "Hunt", cx), Err(Refusal::Inputs));
        assert_eq!(replace(3, "Override", cx), Err(Refusal::Broken));
        assert_eq!(replace(5, "Custom", cx), Err(Refusal::Inputs));
        cx.update(|cx| {
            let kills = json!({ "kills": 5 }).as_object().unwrap().clone();
            crate::script_inputs::save(&hunt, kills, cx);
        });
        assert_eq!(replace(4, "Duplicate", cx), Err(Refusal::Unreadable));
        assert!(!cx.read(|cx| cx.has_global::<SetupCoordinator>()));
        assert_eq!(
            replace(2, "Hunt", cx),
            Err(Refusal::Window),
            "a ready script reaches the start, which has no game client to open"
        );
        let damaged = folder.join("damaged.json");
        std::fs::write(&damaged, "{").unwrap();
        cx.update(|cx| crate::script_inputs::init(damaged, cx));
        assert_eq!(replace(5, "Custom", cx), Err(Refusal::InputsUnreadable));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn save_setups(folder: &Path, setups: &[(Option<u64>, &str, &Path)]) {
        let setups: Vec<_> = setups
            .iter()
            .map(|(id, name, script)| {
                json!({ "id": id, "name": name, "script": script, "members": [{ "username": "main" }] })
            })
            .collect();
        std::fs::write(
            folder.join("accounts.json"),
            json!({
                "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
                "setups": setups,
            })
            .to_string(),
        )
        .unwrap();
    }

    fn edited_at_each_moment_before_a_dashboard_start(
        name: &str,
        edit: impl Fn(&Path),
        refusal: Refusal,
    ) {
        for moment in 0.. {
            let cx = gpui::TestAppContext::single();
            let folder = std::env::temp_dir().join(format!(
                "mira-remote-setups-{name}-{moment}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).unwrap();
            let hunt = folder.join("hunt.ts");
            std::fs::write(&hunt, "export default function* () {}").unwrap();
            save_setups(&folder, &[(Some(1), "Hunt", &hunt)]);
            let (reply, mut replied) = oneshot::channel();
            cx.update(|cx| {
                crate::script_inputs::init(folder.join("script-inputs.json"), cx);
                crate::remote::fake(
                    &folder,
                    &[("Phone", "https://phone.test", 0)],
                    None,
                    None,
                    cx,
                );
                let command = Command {
                    device: crate::remote::devices(cx).unwrap().list(now())[0]
                        .id
                        .clone(),
                    id: SetupId::numbered(1),
                    name: "Hunt".into(),
                    order: Order::Start {
                        mode: Mode::Fresh,
                        conflicts: Some(Conflicts::Replace),
                    },
                };
                handle(command, reply, cx);
            });
            for _ in 0..moment {
                assert!(cx.executor().tick());
            }
            let started = cx.read(|cx| cx.has_global::<SetupCoordinator>());
            if !started {
                edit(&folder);
                let _blocked = crate::data_file::block_replacement(folder.join("accounts.json"));
                cx.update(AccountsStore::reload);
                cx.run_until_parked();
                assert_eq!(
                    replied.try_recv().unwrap().as_ref(),
                    Err(&refusal),
                    "edited after {moment} ticks"
                );
            }
            cx.quit();
            std::fs::remove_dir_all(&folder).unwrap();
            if started {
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
            |folder| save_setups(folder, &[(Some(1), "Boss", &folder.join("hunt.ts"))]),
            Refusal::Gone,
        );
    }

    #[test]
    fn a_dashboard_start_refuses_an_id_assigned_only_in_memory() {
        edited_at_each_moment_before_a_dashboard_start(
            "unsaved",
            |folder| save_setups(folder, &[(None, "Hunt", &folder.join("hunt.ts"))]),
            Refusal::Gone,
        );
    }

    #[test]
    fn a_setup_given_another_script_before_its_dashboard_start_checks_the_new_one() {
        edited_at_each_moment_before_a_dashboard_start(
            "rescripted",
            |folder| {
                let legion = folder.join("legion.ts");
                std::fs::write(
                    &legion,
                    r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#,
                )
                .unwrap();
                save_setups(folder, &[(Some(1), "Hunt", &legion)]);
            },
            Refusal::Inputs,
        );
    }

    #[gpui::test]
    fn a_setup_row_names_its_script_and_leaves_out_what_it_lacks(cx: &mut gpui::TestAppContext) {
        let members = |usernames: &[&str]| {
            usernames
                .iter()
                .map(|username| Member {
                    assignment: None,
                    username: (*username).into(),
                })
                .collect()
        };
        let daily = Setup::new(
            SetupId::numbered(1),
            "Daily".into(),
            Some("/s/daily.ts".into()),
            members(&["main", "alt1", "alt2"]),
        );
        let empty = Setup::new(
            SetupId::numbered(2),
            "Empty".into(),
            None,
            members(&["main"]),
        );
        let rows = cx.update(|cx| {
            rows(
                &[daily, empty].map(|setup| SetupView::read(&setup, &Default::default(), cx)),
                "abc",
            )
        });
        assert_eq!(
            serde_json::to_value(rows).unwrap(),
            json!([
                { "id": 1, "name": "Daily", "script": "daily.ts", "members": 3, "running": 0, "done": 0 },
                { "id": 2, "name": "Empty", "members": 1, "running": 0, "done": 0 },
            ])
        );
    }
}
