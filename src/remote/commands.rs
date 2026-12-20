#[cfg(test)]
use crate::tabs::registry::TabPlayer;
use std::path::PathBuf;

use gpui::{App, AppContext as _, AsyncApp};
use serde::{
    Deserialize, Serialize,
    de::value::{Error, StrDeserializer},
};
use tokio::sync::oneshot;

use super::{catalog, devices::DeviceId, now};
use crate::{
    script_inputs,
    scripting::Launch,
    tabs::{
        access::{Rejected, TabCommand, TabControls, TabHandle},
        inspector::{StartBlocker, ready_to_run},
        registry::TabRegistry,
    },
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

    fn allowed(self, controls: &TabControls) -> bool {
        match self {
            Action::Run => controls.run,
            Action::Replace => controls.replace,
            Action::Stop => controls.stop,
            Action::Login => controls.login,
        }
    }
}

pub(super) fn actions(controls: &TabControls) -> Vec<Action> {
    [Action::Run, Action::Replace, Action::Stop, Action::Login]
        .into_iter()
        .filter(|action| action.allowed(controls))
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
    DotnetUnavailable,
    Inputs,
}

impl From<StartBlocker> for Refusal {
    fn from(blocker: StartBlocker) -> Self {
        match blocker {
            StartBlocker::DotnetUnavailable => Refusal::DotnetUnavailable,
            StartBlocker::Broken => Refusal::Broken,
            StartBlocker::Inputs => Refusal::Inputs,
        }
    }
}

type Reply = oneshot::Sender<Result<(), Refusal>>;

impl From<Rejected> for Refusal {
    fn from(rejection: Rejected) -> Self {
        match rejection {
            Rejected::Gone => Self::Gone,
            Rejected::Stopped => Self::NotNow,
        }
    }
}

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
            let _ = reply.send(view.dispatch(TabCommand::Stop, cx).map_err(Into::into));
        }
        Order::Login => {
            let _ = reply.send(view.dispatch(TabCommand::Login, cx).map_err(Into::into));
        }
        Order::Run(script) | Order::Replace(script) => {
            let Some(listed) = catalog::find(script, cx) else {
                catalog::expire(cx);
                let _ = reply.send(Err(Refusal::Script));
                return;
            };
            let script = script.clone();
            cx.spawn(async move |cx| {
                let result = start(&command, &script, listed, &reply, cx).await;
                if result == Err(Refusal::Script) {
                    cx.update(catalog::expire);
                }
                let _ = reply.send(result);
            })
            .detach();
        }
    }
}

fn check(command: &Command, cx: &App) -> Result<TabHandle, Refusal> {
    if !super::devices(cx).is_some_and(|devices| devices.holds(&command.device, now())) {
        return Err(Refusal::Revoked);
    }
    let view = TabRegistry::find(command.tab, cx).ok_or(Refusal::Gone)?;
    if view.controls.revision != command.revision {
        return Err(Refusal::Stale);
    }
    if !command.order.action().allowed(&view.controls) {
        return Err(Refusal::NotNow);
    }
    Ok(view)
}

async fn start(
    command: &Command,
    script: &str,
    (entry, identity): (PathBuf, catalog::Identity),
    reply: &Reply,
    cx: &mut AsyncApp,
) -> Result<(), Refusal> {
    let unchanged = |cx: &AsyncApp| {
        let entry = entry.clone();
        cx.background_spawn(async move { catalog::identity(&entry) == Some(identity) })
    };
    let current = |cx: &mut App| {
        if reply.is_closed() {
            return Err(Refusal::NotNow);
        }
        let view = check(command, cx)?;
        let (path, file) = catalog::find(script, cx).ok_or(Refusal::Script)?;
        if path != entry || file != identity {
            return Err(Refusal::Script);
        }
        Ok((view, path))
    };

    // Reading Skua options can run the script's constructor.
    if crate::packages::is_skua_script(&entry) && !unchanged(cx).await {
        return Err(Refusal::Script);
    }
    let read = cx.update(|cx| -> Result<_, Refusal> {
        let (view, entry) = current(cx)?;
        Ok(view.check_inputs(entry, cx))
    })?;
    let read = read.await.ok_or(Refusal::NotNow)?;
    if !unchanged(cx).await {
        return Err(Refusal::Script);
    }
    cx.update(|cx| {
        let (view, entry) = current(cx)?;
        let inputs = script_inputs::saved(&entry, cx);
        let inputs = ready_to_run(&read, &inputs)?;
        let command = if matches!(command.order, Order::Replace(_)) {
            TabCommand::Replace(entry)
        } else {
            TabCommand::Run(Launch { entry, inputs })
        };
        Ok(view.dispatch(command, cx)?)
    })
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
pub(crate) fn send(
    view: &gpui::Entity<impl TabPlayer>,
    action: &str,
    script: Option<&std::path::Path>,
    cx: &mut App,
) -> Sent {
    let script = script.map(|script| catalog::list_only(script, cx));
    let order = match (Action::parse(action), script) {
        (Some(Action::Run), Some(script)) => Order::Run(script),
        (Some(Action::Replace), Some(script)) => Order::Replace(script),
        (Some(Action::Stop), None) => Order::Stop,
        (Some(Action::Login), None) => Order::Login,
        _ => panic!("{action} is not a tab command"),
    };
    let devices = super::devices(cx).expect("the remote is set up");
    let command = Command {
        device: devices.list(now())[0].id.clone(),
        tab: view.read(cx).tab_id().number(),
        revision: view.read(cx).control_revision(),
        order,
    };
    let (reply, replied) = oneshot::channel();
    handle(command, reply, cx);
    Sent(replied)
}
