// The wire generator reads the Rust type at each reply site. Move pre-encoded
// JSON straight through so draining a subscription never copies its events.
macro_rules! reply {
    (serde_json::Value, $value:expr $(,)?) => {{
        let value: serde_json::Value = $value;
        value
    }};
    (Vec<Value>, $value:expr $(,)?) => {
        serde_json::Value::Array($value)
    };
    ($ty:ty, $value:expr $(,)?) => {{
        let value: $ty = $value;
        serde_json::to_value(value).expect("script replies are JSON data")
    }};
}

mod army;
mod auth;
mod automation;
mod bank;
mod beep;
mod calls;
pub(crate) mod catalog;
mod combat;
mod dialog;
mod drops;
mod environment;
mod events;
mod feeds;
mod flash;
mod follow;
mod fs;
mod house;
mod http;
mod inventory;
mod items;
mod limits;
mod loop_taunt;
mod modules;
mod packets;
mod player;
mod players;
mod quests;
mod reply;
mod runtime;
mod script;
mod session;
mod shops;
mod skua;
mod typings;
mod world;

#[cfg(test)]
pub(crate) use calls::CallId;
pub(crate) use calls::{Calls, GameSession, OperationError, ToPlayer, answer};
pub(crate) use dialog::{Dialog, DialogId, Request as DialogRequest, ToDialogs};
pub(crate) use fs::init as init_files;
pub(crate) use limits::Limits;
pub(crate) use runtime::{Launch, Level, Limit, Outcome, Run, RunTerminal, ScriptExecution};
#[cfg(test)]
pub(crate) use skua::fake_runner as fake_skua_runner;
pub(crate) use skua::{
    COMPILE_TIMEOUT as SKUA_COMPILE_TIMEOUT, Described as SkuaDescribed,
    Discovery as SkuaDiscovery, Halt as SkuaHalt, RuntimeFailure, SourceScan as SkuaSourceScan,
    Sources as SkuaSources, describe as describe_skua, drain_compiler, init as init_skua_runner,
    locate as locate_skua,
};
#[cfg(test)]
pub(crate) use tests::lite as lite_tests;
pub(crate) use typings::{
    begin_package_link, install_types, link_importable, link_packages, link_types,
};
#[cfg(test)]
mod tests;
