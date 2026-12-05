use std::{
    fs,
    path::{Path, PathBuf},
};

use gpui::{App, AppContext as _, Entity, Task};
use serde::{
    Deserialize, Serialize,
    de::value::{Error, StrDeserializer},
};
use tokio::sync::oneshot;

use super::{
    catalog::{self, Identity},
    devices::DeviceId,
    now, tabs,
};
use crate::{
    ruffle_view::{self, InputsRead, RuffleView},
    script_inputs,
    scripting::{self, Declared, Supplied},
};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Run,
    Replace,
    Stop,
    Login,
}

impl Action {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<Error>::new(name)).ok()
    }

    fn allowed(self, view: &RuffleView) -> bool {
        match self {
            Action::Run => view.can_run(),
            Action::Replace => view.can_replace(),
            Action::Stop => view.can_stop(),
            Action::Login => view.can_log_in(),
        }
    }
}

pub(super) fn actions(view: &RuffleView) -> Vec<Action> {
    [Action::Run, Action::Replace, Action::Stop, Action::Login]
        .into_iter()
        .filter(|action| action.allowed(view))
        .collect()
}

pub(super) enum Principal {
    Device(DeviceId),
    Local,
}

impl Principal {
    pub(super) fn holds(&self, cx: &App) -> bool {
        match self {
            Principal::Device(device) => {
                super::web(cx).is_some()
                    && super::devices(cx).is_some_and(|devices| devices.holds(device, now()))
            }
            Principal::Local => super::command_line_open(cx),
        }
    }
}

pub(super) enum Source {
    Listed(String),
    File(PathBuf),
}

pub(super) enum Order {
    Run(Source),
    Replace(Source),
    Stop,
    Login,
}

impl Order {
    fn action(&self) -> Action {
        match self {
            Order::Run(_) => Action::Run,
            Order::Replace(_) => Action::Replace,
            Order::Stop => Action::Stop,
            Order::Login => Action::Login,
        }
    }
}

pub(super) struct Command {
    pub(super) principal: Principal,
    pub(super) tab: u64,
    pub(super) revision: u64,
    pub(super) order: Order,
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Revoked,
    Gone,
    NotNow,
    Stale,
    Script,
    Broken,
    Inputs,
    Skua,
}

type Reply = oneshot::Sender<Result<Option<u64>, Refusal>>;

pub(super) fn handle(command: Command, reply: Reply, cx: &mut App) {
    if reply.is_closed() {
        return;
    }
    let view = match check(&command, cx) {
        Ok(view) => view,
        Err(refusal) => {
            let _ = reply.send(Err(refusal));
            return;
        }
    };
    match command.order {
        Order::Stop => {
            view.update(cx, |view, cx| view.stop_script(cx));
            let _ = reply.send(Ok(None));
        }
        Order::Login => {
            let queued = ruffle_view::log_in(&view, cx);
            let _ = reply.send(if queued { Ok(None) } else { Err(Refusal::Gone) });
        }
        Order::Run(_) | Order::Replace(_) => start(command, reply, cx),
    }
}

fn check(command: &Command, cx: &App) -> Result<Entity<RuffleView>, Refusal> {
    if !command.principal.holds(cx) {
        return Err(Refusal::Revoked);
    }
    let view = tabs::find(command.tab, cx).ok_or(Refusal::Gone)?;
    let tab = view.read(cx);
    if tab.control_revision() != command.revision {
        return Err(Refusal::Stale);
    }
    if !command.order.action().allowed(tab) {
        return Err(Refusal::NotNow);
    }
    Ok(view)
}

fn start(command: Command, reply: Reply, cx: &mut App) {
    let found: Task<Result<(PathBuf, Identity), Refusal>> = match &command.order {
        Order::Run(Source::Listed(id)) | Order::Replace(Source::Listed(id)) => {
            Task::ready(catalog::find(id, cx).ok_or(Refusal::Script))
        }
        Order::Run(Source::File(path)) | Order::Replace(Source::File(path)) => {
            let path = path.clone();
            cx.background_spawn(async move { file(&path) })
        }
        Order::Stop | Order::Login => return,
    };
    cx.spawn(async move |cx| {
        let (entry, identity) = match found.await {
            Ok(found) => found,
            Err(refusal) => {
                let _ = reply.send(Err(refusal));
                return;
            }
        };
        let read = cx
            .update(|cx| ruffle_view::read_inputs(entry.clone(), cx))
            .await;
        let unchanged = cx
            .background_spawn({
                let entry = entry.clone();
                async move { catalog::identity(&entry) == Some(identity) }
            })
            .await;
        cx.update(|cx| {
            if reply.is_closed() {
                return;
            }
            let listed = match &command.order {
                Order::Run(Source::Listed(id)) | Order::Replace(Source::Listed(id)) => {
                    catalog::find(id, cx) == Some((entry.clone(), identity))
                }
                _ => true,
            };
            let started = check(&command, cx).and_then(|view| {
                if !unchanged || !listed {
                    return Err(Refusal::Script);
                }
                preflight(&read, &script_inputs::saved(&entry, cx))?;
                Ok(view.update(cx, |view, cx| view.start_run(entry, cx)))
            });
            let _ = reply.send(started);
        });
    })
    .detach();
}

fn file(path: &Path) -> Result<(PathBuf, Identity), Refusal> {
    let entry = fs::canonicalize(path).map_err(|_| Refusal::Script)?;
    let identity = catalog::identity(&entry).ok_or(Refusal::Script)?;
    if scripting::is_skua(&entry) {
        scripting::skua_ready().map_err(|_| Refusal::Skua)?;
    } else if !entry
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(scripting::runnable)
    {
        return Err(Refusal::Script);
    }
    Ok((entry, identity))
}

fn preflight(read: &InputsRead, saved: &Supplied) -> Result<(), Refusal> {
    match read {
        Err(_) | Ok(Declared { inputs: Err(_), .. }) => Err(Refusal::Broken),
        Ok(_) if ruffle_view::needs_inputs(read, saved) => Err(Refusal::Inputs),
        Ok(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::scripting;

    #[test]
    fn a_script_that_would_fail_to_start_is_refused_before_the_run_changes() {
        let read = |source: &str| -> InputsRead {
            scripting::extract("hunt.ts", Path::new("hunt.ts"), source)
                .map_err(|error| ("This script has an error", error.into_message()))
        };
        let saved = |kills: Option<u64>| {
            let values = kills
                .map(|kills| json!({ "kills": kills }))
                .unwrap_or(json!({}));
            Supplied::Values(values.as_object().unwrap().clone())
        };
        let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;

        assert_eq!(
            preflight(
                &Err(("This script can't be read", String::new())),
                &saved(None)
            ),
            Err(Refusal::Broken)
        );
        assert_eq!(
            preflight(&read("Army.\nexport default function* () {}"), &saved(None)),
            Err(Refusal::Broken)
        );
        assert_eq!(
            preflight(&read("export const inputs = { kills: {} };"), &saved(None)),
            Err(Refusal::Broken)
        );
        assert_eq!(preflight(&read(kills), &saved(None)), Err(Refusal::Inputs));
        assert_eq!(
            preflight(&read(kills), &Supplied::StoreUnreadable),
            Err(Refusal::Inputs)
        );
        assert_eq!(preflight(&read(kills), &saved(Some(5))), Ok(()));
        assert_eq!(
            preflight(&read("export default function* () {}"), &saved(None)),
            Ok(())
        );
    }
}
