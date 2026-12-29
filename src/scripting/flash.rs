use serde::Deserialize;
use serde_json::Value as Json;

use super::{OperationError, calls::CallResult, skua::lite};
use crate::bridge::{self, BridgeError, Loader};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Get { path: String },
    GetStatic { path: String },
    IsNull { path: String },
    Set { path: String, value: Json },
    Call { path: String, args: Vec<Json> },
}

pub(super) fn serve(loader: &impl Loader, request: Request) -> CallResult {
    Ok(match request {
        Request::Get { path } => reply!(
            serde_json::Value,
            if let Some(s) = loader.session() {
                lite::get(s, &path)
            } else {
                bridge::flash::get_game_object(loader, &path)
                    .and_then(parse)
                    .map_err(|error| failed("get", path, error))?
            }
        ),
        Request::GetStatic { path } => reply!(
            serde_json::Value,
            if let Some(s) = loader.session() {
                lite::get(s, &path)
            } else {
                bridge::flash::get_game_object_s(loader, &path)
                    .and_then(parse)
                    .map_err(|error| failed("getStatic", path, error))?
            }
        ),
        Request::IsNull { path } => reply!(
            bool,
            if let Some(s) = loader.session() {
                lite::is_null(s, &path)
            } else {
                bridge::flash::is_null(loader, &path)
                    .map_err(|error| failed("isNull", path, error))?
            }
        ),
        Request::Set { path, value } => reply!(
            (),
            if loader.session().is_none() {
                bridge::flash::set_game_object(loader, &path, bridge::from_json(value))
                    .map_err(|error| failed("set", path, error))?
            }
        ),
        Request::Call { path, args } => reply!(serde_json::Value, {
            if let Some(s) = loader.session() {
                lite::call(s, &path, &args)
            } else {
                let args = args.into_iter().map(bridge::from_json).collect();
                bridge::flash::call_game_function(loader, &path, args)
                    .and_then(parse)
                    .map_err(|error| failed("call", path, error))?
            }
        }),
    })
}

fn failed(method: &'static str, path: String, error: BridgeError) -> OperationError {
    match error {
        BridgeError::Threw { message, .. } => OperationError::Flash {
            method,
            path,
            message,
        },
        other => other.into(),
    }
}

fn parse(json: Option<String>) -> Result<Json, BridgeError> {
    json.map_or(Ok(Json::Null), |json| {
        serde_json::from_str(&json).map_err(|error| BridgeError::Threw {
            callback: "flash",
            message: format!("sent {json:?}, which isn't JSON ({error})"),
        })
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;

    use super::*;
    use crate::{bridge::Value, domain::testing::FakeLoader};

    #[test]
    fn each_request_calls_its_export_and_replies_with_parsed_json() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let seen = calls.clone();
        let loader = FakeLoader::new(move |callback, args| {
            seen.borrow_mut().push((callback, args.to_vec()));
            Ok(match callback {
                "flash.getGameObject" => Value::String(r#"{"intHP":2500,"auras":[]}"#.into()),
                "flash.getGameObjectS" => Value::String(r#""1.2.3""#.into()),
                "flash.isNull" => Value::Bool(true),
                _ => Value::Undefined,
            })
        });
        let path = || "world.myAvatar".to_owned();
        let replies: Vec<_> = [
            Request::Get { path: path() },
            Request::GetStatic { path: path() },
            Request::IsNull { path: path() },
            Request::Set {
                path: path(),
                value: json!({ "a": [1] }),
            },
            Request::Call {
                path: path(),
                args: vec![json!("Enter"), json!(2)],
            },
        ]
        .into_iter()
        .map(|request| serve(&loader, request))
        .collect();
        assert_eq!(
            replies,
            [
                Ok(json!({ "intHP": 2500, "auras": [] })),
                Ok(json!("1.2.3")),
                Ok(json!(true)),
                Ok(json!(null)),
                Ok(json!(null)),
            ]
        );
        let path = || Value::String(path());
        assert_eq!(
            calls.take(),
            [
                ("flash.getGameObject", vec![path()]),
                ("flash.getGameObjectS", vec![path()]),
                ("flash.isNull", vec![path()]),
                (
                    "flash.setGameObject",
                    vec![path(), bridge::from_json(json!({ "a": [1] }))]
                ),
                (
                    "flash.callGameFunction",
                    vec![path(), "Enter".into(), Value::Number(2.0)]
                ),
            ]
        );
    }

    #[test]
    fn game_errors_name_the_method_and_path() {
        let loader = FakeLoader::new(|callback, _| {
            Err(BridgeError::Threw {
                callback,
                message: "TypeError: Error #1006: moveTo is not a function.".into(),
            })
        });
        let failure = serve(
            &loader,
            Request::Call {
                path: "world.moveTo".into(),
                args: vec![],
            },
        )
        .unwrap_err();
        assert_eq!(
            failure.to_string(),
            r#"Flash.call("world.moveTo") failed: TypeError: Error #1006: moveTo is not a function."#
        );
        let stopped = FakeLoader::new(|_, _| Err(BridgeError::Stopped));
        assert_eq!(
            serve(
                &stopped,
                Request::IsNull {
                    path: "world".into()
                }
            ),
            Err(BridgeError::Stopped.into())
        );
    }
}
