use std::{
    fs,
    path::{Path, PathBuf},
};

use futures::FutureExt as _;
use gpui::{App, AppContext as _, SharedString, Task};

use super::registry::TabRegistry;
use crate::{
    script_inputs::{self, Declared, Definition, ExtractError, Meta, Supplied},
    scripting::{self, catalog::file_name},
};

#[derive(Debug, Clone)]
pub(crate) enum InputError {
    Script(&'static str, String),
    DotnetUnavailable(scripting::RuntimeFailure),
}

impl InputError {
    pub(crate) fn invalid(message: String) -> Self {
        Self::Script("This script's inputs are invalid", message)
    }
}

pub(crate) type InputRead = Result<Declared, InputError>;
pub(crate) type Inspected = (InputRead, Option<SharedString>);

fn read_skua(
    script: &Path,
    discovery: scripting::SkuaDiscovery,
    cancelled: impl Future<Output = ()>,
) -> Option<Inspected> {
    match scripting::describe_skua(script, discovery, cancelled) {
        Ok((described, _)) => Some(skua_read(Ok(described))),
        Err(scripting::SkuaHalt::Failed(message)) => Some(skua_read(Err(message))),
        Err(scripting::SkuaHalt::Runtime(message)) => {
            Some((Err(InputError::DotnetUnavailable(message)), None))
        }
        Err(scripting::SkuaHalt::Stopped) => None,
    }
}

pub(crate) fn read_for_tab(
    script: PathBuf,
    exit: crate::session::PlayerExit,
    discovery: scripting::SkuaDiscovery,
    cx: &mut App,
) -> impl Future<Output = Option<Inspected>> + use<> {
    read_until(async move { exit.wait().await }, script, discovery, cx)
}

pub(crate) fn read_for_remote(
    script: PathBuf,
    cx: &mut App,
) -> impl Future<Output = Option<Inspected>> + use<> {
    let discovery = scripting::SkuaDiscovery::Explicit;
    read_until(stopping(cx), script, discovery, cx)
}

fn read_until<S: Future<Output = ()> + Send + 'static>(
    stopped: S,
    script: PathBuf,
    discovery: scripting::SkuaDiscovery,
    cx: &mut App,
) -> impl Future<Output = Option<Inspected>> + use<S> {
    if !crate::packages::is_skua_script(&script) {
        return read_static(script, cx)
            .map(|read| Some((read, None)))
            .left_future();
    }
    let (mut send, result) = tokio::sync::oneshot::channel();
    let started = crate::worker::Worker::spawn("mira-skua-inputs", move || {
        let read = read_skua(&script, discovery, async {
            tokio::select! {
                () = stopped => (),
                () = send.closed() => (),
            }
        });
        let _ = send.send(read);
    })
    .map(|worker| drop(TabRegistry::track(worker, (), None, cx)));
    async move {
        if let Err(error) = started {
            return Some(skua_read(Err(error.to_string())));
        }
        result.await.unwrap_or_else(|_| {
            Some(skua_read(Err(
                "The input check stopped unexpectedly.".into()
            )))
        })
    }
    .right_future()
}

#[derive(Default)]
pub(super) struct ScriptInspector {
    stopped: tokio::sync::watch::Sender<bool>,
}

impl ScriptInspector {
    pub(super) fn stop(&self) {
        self.stopped.send_replace(true);
    }
}

fn stopping(cx: &App) -> impl Future<Output = ()> + Send + use<> {
    let stop = cx
        .try_global::<TabRegistry>()
        .map(|tabs| tabs.inspector.stopped.subscribe());
    async move {
        if let Some(mut stop) = stop {
            let _ = stop.wait_for(|stopped| *stopped).await;
        } else {
            std::future::pending().await
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static START_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn read_for_start(script: PathBuf, cx: &App) -> Task<InputRead> {
    #[cfg(test)]
    START_READS.set(START_READS.get() + 1);
    if !crate::packages::is_skua_script(&script) {
        return read_static(script, cx);
    }
    let stopped = stopping(cx);
    cx.background_spawn(async move {
        read_skua(&script, scripting::SkuaDiscovery::Explicit, stopped)
            .unwrap_or_else(|| skua_read(Err("The input check stopped unexpectedly.".into())))
            .0
    })
}

pub(crate) fn read_static(script: PathBuf, cx: &App) -> Task<InputRead> {
    cx.background_spawn(async move {
        let display = file_name(&script);
        let unreadable = |error| {
            InputError::Script(
                "This script can't be read",
                format!("Couldn't read {display}: {error}"),
            )
        };
        if crate::packages::is_skua_script(&script) {
            fs::File::open(&script).map_err(unreadable)?;
            return Ok(Declared {
                meta: Meta::default(),
                inputs: Ok(None),
            });
        }
        let text = fs::read_to_string(&script).map_err(unreadable)?;
        script_inputs::extract(&display, &script, &text).map_err(|error| match error {
            ExtractError::Syntax(message) => {
                InputError::Script("This script has a syntax error", message)
            }
            ExtractError::Meta(message) => {
                InputError::Script("This script's meta is invalid", message)
            }
        })
    })
}

pub(crate) fn skua_read(described: Result<scripting::SkuaDescribed, String>) -> Inspected {
    let (inputs, unread) = match described {
        Err(message) => {
            return (
                Err(InputError::Script("Couldn't load Skua options", message)),
                None,
            );
        }
        Ok(scripting::SkuaDescribed::Inputs(definition)) => (definition, None),
        Ok(scripting::SkuaDescribed::Unread(reason)) => (None, Some(reason.into())),
    };
    let declared = Declared {
        meta: Meta::default(),
        inputs: Ok(inputs),
    };
    (Ok(declared), unread)
}

#[derive(Debug, PartialEq)]
pub(crate) enum StartBlocker {
    Broken,
    DotnetUnavailable,
    Inputs,
}

pub(crate) fn input_definition(read: &InputRead) -> Result<Option<&Definition>, StartBlocker> {
    read.as_ref()
        .map_err(|error| match error {
            InputError::DotnetUnavailable(_) => StartBlocker::DotnetUnavailable,
            InputError::Script(..) => StartBlocker::Broken,
        })?
        .inputs
        .as_ref()
        .map(Option::as_ref)
        .map_err(|_| StartBlocker::Broken)
}

pub(crate) fn ready_to_run(read: &InputRead, saved: &Supplied) -> Result<Supplied, StartBlocker> {
    let Some(definition) = input_definition(read)? else {
        return Ok(saved.clone());
    };
    let Supplied::Values(values) = saved else {
        return Err(StartBlocker::Inputs);
    };
    definition
        .resolve(values)
        .map(Supplied::Values)
        .map_err(|_| StartBlocker::Inputs)
}
