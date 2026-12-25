use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{
    arguments::Name,
    roster::{ListedPlayer, Viewer},
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    All,
    Get { username: Name },
    Watch { username: Name, after: Option<u64> },
}

#[derive(Serialize)]
struct Watched {
    version: u64,
    status: Option<ListedPlayer>,
}

pub(super) async fn serve(viewer: &Viewer, request: Request) -> Value {
    match request {
        Request::All => reply!(Vec<ListedPlayer>, viewer.all()),
        Request::Get { username } => reply!(Option<ListedPlayer>, viewer.get(username.as_str())),
        Request::Watch { username, after } => reply!(Watched, {
            let (version, status) = viewer.changed(username.as_str(), after).await;
            Watched { version, status }
        }),
    }
}
