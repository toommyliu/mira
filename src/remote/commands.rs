use gpui::{App, AppContext as _, Entity};
use serde::{
    Deserialize, Serialize,
    de::value::{Error, StrDeserializer},
};
use tokio::sync::oneshot;

use super::{catalog, devices::DeviceId, now, tabs};
use crate::{
    ruffle_view::{self, RuffleView, Unready},
    script_inputs,
    scripting::Launch,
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
            Action::Login => view.signed_out(),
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

impl From<Unready> for Refusal {
    fn from(unready: Unready) -> Self {
        match unready {
            Unready::Broken => Refusal::Broken,
            Unready::Inputs => Refusal::Inputs,
        }
    }
}

type Reply = oneshot::Sender<Result<(), Refusal>>;

// The player thread can publish a failure between eligibility and dispatch.
fn dispatched(view: &RuffleView) -> Result<(), Refusal> {
    view.player_running().then_some(()).ok_or(Refusal::NotNow)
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
            match view.read(cx).account_id() {
                Some(account) => ruffle_view::stop_accounts(&[account], cx),
                None => view.update(cx, |view, cx| view.stop_script(cx)),
            }
            let _ = reply.send(dispatched(view.read(cx)));
        }
        Order::Login => {
            let queued = ruffle_view::log_in(&view, cx);
            let _ = reply.send(if queued {
                dispatched(view.read(cx))
            } else {
                Err(Refusal::Gone)
            });
        }
        Order::Run(script) | Order::Replace(script) => {
            let script = script.clone();
            start(&view, command, script, reply, cx);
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

fn start(view: &Entity<RuffleView>, command: Command, script: String, reply: Reply, cx: &mut App) {
    let Some((entry, identity)) = catalog::find(&script, cx) else {
        let _ = reply.send(Err(Refusal::Script));
        return;
    };
    let read = view.update(cx, |view, cx| view.check_script_inputs(entry.clone(), cx));
    cx.spawn(async move |cx| {
        let Some(read) = read.await else {
            let _ = reply.send(Err(Refusal::NotNow));
            return;
        };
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
                let inputs = script_inputs::saved(&entry, cx);
                let inputs = ruffle_view::ready_to_run(&read, &inputs)?;
                view.update(cx, |view, cx| {
                    if matches!(command.order, Order::Replace(_)) {
                        view.load_script(entry, true, cx);
                    } else {
                        view.start_script(Launch { entry, inputs }, cx);
                    }
                    dispatched(view)
                })
            });
            let _ = reply.send(started);
        });
    })
    .detach();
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
    view: &Entity<RuffleView>,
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
