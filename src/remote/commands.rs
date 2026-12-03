use gpui::App;
use serde::{
    Deserialize, Serialize,
    de::value::{Error, StrDeserializer},
};
use tokio::sync::oneshot;

use super::{devices::DeviceId, now, tabs};
use crate::ruffle_view::RuffleView;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Stop,
}

impl Action {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Self::deserialize(StrDeserializer::<Error>::new(name)).ok()
    }

    fn allowed(self, view: &RuffleView) -> bool {
        match self {
            Action::Stop => view.can_stop(),
        }
    }
}

pub(super) fn actions(view: &RuffleView) -> Vec<Action> {
    [Action::Stop]
        .into_iter()
        .filter(|action| action.allowed(view))
        .collect()
}

pub(super) struct Command {
    pub(super) device: DeviceId,
    pub(super) tab: u64,
    pub(super) revision: u64,
    pub(super) action: Action,
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Revoked,
    Gone,
    NotNow,
    Stale,
}

pub(super) fn handle(command: Command, reply: oneshot::Sender<Result<(), Refusal>>, cx: &mut App) {
    if reply.is_closed() {
        return;
    }
    let _ = reply.send(commit(command, cx));
}

fn commit(command: Command, cx: &mut App) -> Result<(), Refusal> {
    if !super::devices(cx).is_some_and(|devices| devices.holds(&command.device, now())) {
        return Err(Refusal::Revoked);
    }
    let view = tabs::find(command.tab, cx).ok_or(Refusal::Gone)?;
    view.update(cx, |view, cx| {
        if view.control_revision() != command.revision {
            return Err(Refusal::Stale);
        }
        if !command.action.allowed(view) {
            return Err(Refusal::NotNow);
        }
        match command.action {
            Action::Stop => view.stop_script(cx),
        }
        Ok(())
    })
}
