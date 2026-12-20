use serde::Deserialize;
use serde_json::{Value, json};

use crate::domain::roster::Viewer;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    All,
    Get {
        username: String,
    },
    Watch {
        username: String,
        after: Option<u64>,
    },
}

pub(super) async fn serve(viewer: &Viewer, request: Request) -> Value {
    match request {
        Request::All => json!(viewer.all()),
        Request::Get { username } => json!(viewer.get(&username)),
        Request::Watch { username, after } => {
            let (version, status) = viewer.changed(&username, after).await;
            json!({ "version": version, "status": status })
        }
    }
}
