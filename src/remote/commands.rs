use gpui::{App, AppContext as _, Entity};
use serde::{
    Deserialize, Serialize,
    de::value::{Error, StrDeserializer},
};
use tokio::sync::oneshot;

use super::{catalog, devices::DeviceId, now, tabs};
use crate::{
    ruffle_view::{self, InputsRead, RuffleView},
    script_inputs,
    scripting::{Declared, Supplied},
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

pub(super) enum Order {
    Run(String),
    Replace(String),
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
    pub(super) device: DeviceId,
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
}

type Reply = oneshot::Sender<Result<(), Refusal>>;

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
    match &command.order {
        Order::Stop => {
            view.update(cx, |view, cx| view.stop_script(cx));
            let _ = reply.send(Ok(()));
        }
        Order::Login => {
            let queued = ruffle_view::log_in(&view, cx);
            let _ = reply.send(if queued { Ok(()) } else { Err(Refusal::Gone) });
        }
        Order::Run(script) | Order::Replace(script) => {
            let script = script.clone();
            start(command, script, reply, cx);
        }
    }
}

fn check(command: &Command, cx: &App) -> Result<Entity<RuffleView>, Refusal> {
    if !super::devices(cx).is_some_and(|devices| devices.holds(&command.device, now())) {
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

fn start(command: Command, script: String, reply: Reply, cx: &mut App) {
    let Some((entry, identity)) = catalog::find(&script, cx) else {
        let _ = reply.send(Err(Refusal::Script));
        return;
    };
    let read = ruffle_view::read_inputs(entry.clone(), cx);
    cx.spawn(async move |cx| {
        let read = read.await;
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
            let listed = catalog::find(&script, cx) == Some((entry.clone(), identity));
            let started = check(&command, cx).and_then(|view| {
                if !unchanged || !listed {
                    return Err(Refusal::Script);
                }
                preflight(&read, &script_inputs::saved(&entry, cx))?;
                view.update(cx, |view, cx| view.load_script(entry, true, cx));
                Ok(())
            });
            let _ = reply.send(started);
        });
    })
    .detach();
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
