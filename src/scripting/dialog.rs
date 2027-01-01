use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::Value as Json;

use super::calls::{CallId, Replier};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Alert {
        message: String,
        title: Option<String>,
    },
    Confirm {
        message: String,
        title: Option<String>,
        confirm: Option<String>,
        cancel: Option<String>,
    },
    Prompt {
        message: String,
        title: Option<String>,
        default: Option<String>,
        placeholder: Option<String>,
    },
    Choose {
        message: String,
        title: Option<String>,
        choices: Vec<String>,
    },
}

impl Request {
    pub(crate) fn message(&self) -> &str {
        match self {
            Request::Alert { message, .. }
            | Request::Confirm { message, .. }
            | Request::Prompt { message, .. }
            | Request::Choose { message, .. } => message,
        }
    }
}

pub(crate) enum ToDialogs {
    Open(Dialog),
    Close(CallId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, serde::Serialize)]
pub(crate) struct DialogId(pub(crate) u64);

pub(crate) struct Dialog {
    pub(crate) id: CallId,
    pub(crate) reply_id: DialogId,
    pub(crate) request: Request,
    reply: Replier,
}

impl Dialog {
    pub(super) fn new(id: CallId, mut request: Request, reply: Replier) -> Self {
        if let Request::Confirm {
            confirm, cancel, ..
        } = &mut request
        {
            for label in [confirm, cancel] {
                label.take_if(|text| text.trim().is_empty());
            }
        }
        // Script call IDs can repeat when the next run starts in the same tab.
        static REPLIES: AtomicU64 = AtomicU64::new(1);
        Self {
            id,
            reply_id: DialogId(REPLIES.fetch_add(1, Ordering::Relaxed)),
            request,
            reply,
        }
    }

    pub(crate) fn accept(self, entered: &str) {
        self.reply
            .send(Ok(answer(self.request, Some(entered), None)));
    }

    pub(crate) fn cancel(self) {
        self.reply.send(Ok(answer(self.request, None, None)));
    }

    pub(crate) fn pick(self, choice: usize) {
        self.reply
            .send(Ok(answer(self.request, None, Some(choice))));
    }
}

fn answer(request: Request, entered: Option<&str>, choice: Option<usize>) -> Json {
    match request {
        Request::Alert { .. } => reply!((), ()),
        Request::Confirm { .. } => reply!(bool, entered.is_some()),
        Request::Prompt { .. } => reply!(Option<&str>, entered),
        Request::Choose { .. } => reply!(Option<usize>, choice),
    }
}

#[cfg(test)]
impl Dialog {
    pub(crate) fn test(id: u64, request: Request) -> (Self, impl Fn() -> Option<Json>) {
        let (commands, replies) = std::sync::mpsc::channel();
        let id = CallId(id);
        let answer = move || match replies.try_recv() {
            Ok(super::runtime::Command::Reply {
                reply: Ok(value), ..
            }) => Some(value),
            _ => None,
        };
        (Self::new(id, request, Replier::new(id, commands)), answer)
    }
}
