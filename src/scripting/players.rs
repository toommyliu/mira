use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    bridge::Loader,
    domain::{arguments::Name, players},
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
}

pub(super) fn serve(loader: &impl Loader, request: Request) -> CallResult {
    Ok(match request {
        Request::All => reply!(Vec<players::RoomPlayer>, players::all(loader)?),
        Request::Get { username } => reply!(
            Option<players::RoomPlayer>,
            players::get(loader, username.as_str())?
        ),
    })
}
