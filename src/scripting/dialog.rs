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
    pub(super) fn new(id: CallId, request: Request, reply: Replier) -> Self {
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
        let value = match self.request {
            Request::Alert { .. } | Request::Choose { .. } => Json::Null,
            Request::Confirm { .. } => Json::Bool(true),
            Request::Prompt { .. } => Json::from(entered),
        };
        self.reply.send(Ok(value));
    }

    pub(crate) fn cancel(self) {
        let value = match self.request {
            Request::Alert { .. } | Request::Prompt { .. } | Request::Choose { .. } => Json::Null,
            Request::Confirm { .. } => Json::Bool(false),
        };
        self.reply.send(Ok(value));
    }

    pub(crate) fn pick(self, choice: usize) {
        self.reply.send(Ok(Json::from(choice)));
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
