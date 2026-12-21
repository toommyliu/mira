#[cfg(test)]
use crate::tabs::registry::TabPlayer;

use gpui::App;
use serde::{
    Deserialize,
    de::value::{Error, StrDeserializer},
};
use tokio::sync::oneshot;

use super::{devices::DeviceId, now};
pub(super) use crate::fleet::commands::{
    TabAction as Action, TabOrder as Order, TabRefusal as Refusal,
};
use crate::tabs::script_catalog::ScriptCatalog;
use crate::{fleet::commands::tab_command, tabs::access::TabControls};

impl Action {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<Error>::new(name)).ok()
    }
}

pub(super) fn actions(controls: &TabControls) -> Vec<Action> {
    [Action::Run, Action::Replace, Action::Stop, Action::Login]
        .into_iter()
        .filter(|action| action.allowed(controls))
        .collect()
}

pub(super) struct Command {
    pub(super) device: DeviceId,
    pub(super) tab: u64,
    pub(super) revision: u64,
    pub(super) order: Order,
}

type Reply = oneshot::Sender<Result<(), Refusal>>;

pub(super) fn handle(command: Command, mut reply: Reply, cx: &mut App) {
    if reply.is_closed() {
        return;
    }
    let authorized = move |cx: &App| {
        super::devices(cx).is_some_and(|devices| devices.holds(&command.device, now()))
    };
    let send = |result, reply: Reply, cx: &mut App| {
        if result == Err(Refusal::Script) {
            ScriptCatalog::invalidate(cx);
        }
        let _ = reply.send(result);
    };
    match tab_command(
        command.tab,
        command.revision,
        command.order,
        authorized,
        ScriptCatalog::resolve_id,
        cx,
    ) {
        Ok(Some(start)) => {
            cx.spawn(async move |cx| {
                tokio::select! {
                    biased;
                    () = reply.closed() => {}
                    result = start => cx.update(|cx| send(result, reply, cx)),
                }
            })
            .detach();
        }
        Ok(None) => send(Ok(()), reply, cx),
        Err(error) => send(Err(error), reply, cx),
    }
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
    let script = script.map(|script| ScriptCatalog::list_only(script, cx));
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
