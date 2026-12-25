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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{bridge::Value, domain::testing::FakeLoader};

    #[test]
    fn out_of_game_reads_are_empty() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "players.getAll" => Ok(Value::List(vec![])),
            "players.get" => Ok(Value::Null),
            other => panic!("{other} was called while out of game"),
        });
        for (request, expected) in [
            (Request::All, json!([])),
            (
                Request::Get {
                    username: "player1".into(),
                },
                json!(null),
            ),
        ] {
            assert_eq!(serve(&loader, request.clone()), Ok(expected), "{request:?}");
        }
    }
}
