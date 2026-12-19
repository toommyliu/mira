mod compile;
mod worker;

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command as Process, ExitStatus, Stdio},
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Map, Value as Json, json};

use compile::{Compiled, compile};
pub(crate) use compile::{
    Described, Discovery, Halt, SourceScan, Sources, describe, drain_compiler, locate,
};
pub(crate) use worker::Inbound;
pub(super) use worker::Startup;
use worker::{Ended, Worker};

use super::{
    OperationError,
    calls::{self, Call, CallId, CallResult, Replier, ToPlayer},
    dialog::{self, Dialog, ToDialogs},
    feeds::{Feed, FeedId, Feeds},
    limits::Clock,
    runtime::{Command, Launch, Level, Log, Outcome, RunChannels, finalize},
};
use crate::bridge::{self, EXPORTS, Event as LoaderEvent, Loader, UnboundedSubscription};
use crate::packages::{
    SkuaScripts,
    dotnet::{self, DotnetError, DotnetProgress, HOST, REPAIR},
};
use crate::script_inputs::{self, Supplied, Values};

const STOP_GRACE: Duration = Duration::from_secs(10);
const REQUIRED: &[&str] = &[
    HOST,
    "Mira.Skua.Api.dll",
    "Microsoft.CodeAnalysis.CSharp.dll",
    "Mira.Skua.deps.json",
    "Mira.Skua.runtimeconfig.json",
];
const CALLABLE: [&str; 2] = ["skua.", "flash."];

struct Setup {
    runtime: Arc<DotnetProgress>,
    home: PathBuf,
    packages: PathBuf,
    cache: PathBuf,
}

static SETUP: OnceLock<Setup> = OnceLock::new();

pub(crate) fn init(runtime: Arc<DotnetProgress>, home: PathBuf, packages: PathBuf, cache: PathBuf) {
    let _ = SETUP.set(Setup {
        runtime,
        home,
        packages,
        cache,
    });
}

impl From<DotnetError> for Halt {
    fn from(error: DotnetError) -> Self {
        match error {
            DotnetError::Stopped => Self::Stopped,
            DotnetError::Setup(message) => Self::Runtime(RuntimeFailure::Setup(message)),
            DotnetError::Runner(message) => Self::Runtime(RuntimeFailure::Runner(message)),
        }
    }
}

fn setup() -> Result<&'static Setup, Halt> {
    SETUP.get().ok_or_else(Halt::unavailable)
}

#[derive(Clone, PartialEq, Eq)]
struct Runner {
    bundle: &'static Path,
    dotnet: &'static Path,
    home: &'static Path,
    identity: String,
}

impl Runner {
    fn command(&self) -> Process {
        let mut process = Process::new(self.dotnet);
        process.arg(self.bundle.join(HOST));
        process.env("MIRA_SKUA_DIR", self.home).stdin(Stdio::null());
        process
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeFailure {
    Setup(String),
    Runner(String),
}

impl RuntimeFailure {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::Setup(message) | Self::Runner(message) => message,
        }
    }
}

fn not_started(error: io::Error) -> Halt {
    let message = format!("Couldn't start the C# runner ({error}). Restart Mira and try again.");
    if matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    ) || error.raw_os_error() == Some(libc::ENOEXEC)
    {
        Halt::Runtime(RuntimeFailure::Runner(message))
    } else {
        Halt::Failed(message)
    }
}

fn startup_failure(status: ExitStatus, stderr: &str) -> Halt {
    // macOS preserves the low byte of .NET's missing host, CoreCLR and framework exit codes.
    if matches!(status.code(), Some(131 | 135 | 150)) {
        return Halt::Runtime(RuntimeFailure::Runner(format!(
            "Mira couldn’t load .NET. Quit Mira, move ~/Library/Application Support/Mira/dotnet/{} to the Trash, then retry while online to download a fresh copy.",
            dotnet::PIN.version
        )));
    }
    Halt::Failed(format!("{}\n{REPAIR}", quit(status, stderr)))
}

fn quit(status: ExitStatus, stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let tail = lines[lines.len().saturating_sub(6)..].join("\n");
    if tail.is_empty() {
        format!("The Skua runner quit ({status}).")
    } else {
        format!("The Skua runner quit ({status}):\n{tail}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    Frame(Inbound),
    Lost(String),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Call {
        function: String,
        #[serde(default)]
        args: Vec<Json>,
    },
    Events {
        id: FeedId,
    },
    BagFreeSlots,
    MiscFreeSlots,
    BankFreeSlots,
    HouseFreeSlots,
    Position,
    MapName,
    MapLoaded,
    MapTitle,
    IsConnected,
    CurrentMonsters,
    SelfAuras,
    TargetAuras,
}

fn asked(mut request: Json) -> Result<calls::ScriptRequest, serde_json::Error> {
    if request.get("domain").and_then(Json::as_str) != Some("skua") {
        return serde_json::from_value(request);
    }
    if let Some(fields) = request.as_object_mut() {
        fields.remove("domain");
    }
    serde_json::from_value(request).map(calls::ScriptRequest::Skua)
}

pub(super) fn serve(
    loader: &impl Loader,
    loaded: bool,
    subscribe: impl FnOnce(Box<dyn Fn(&LoaderEvent) -> bool>) -> UnboundedSubscription,
    feeds: &Feeds,
    request: Request,
) -> CallResult {
    use bridge::{bank, flash, house, inventory, player, skua};

    match request {
        Request::Call { function, args } => {
            let callback = EXPORTS
                .iter()
                .copied()
                .find(|name| *name == function)
                .filter(|name| CALLABLE.iter().any(|prefix| name.starts_with(prefix)))
                .ok_or(OperationError::NotExposed(function))?;
            let value = loader.call(callback, args.into_iter().map(bridge::from_json).collect())?;
            Ok(bridge::to_json(value))
        }
        Request::Events { id } => {
            let events = subscribe(Box::new(|event| {
                !matches!(
                    event,
                    LoaderEvent::Debug { .. } | LoaderEvent::Progress { .. }
                )
            }));
            let primed = loaded
                .then_some(LoaderEvent::Loaded)
                .and_then(item)
                .into_iter()
                .collect();
            feeds.open(
                id,
                Feed::new(events, |event, items| items.extend(item(event))).primed(primed),
            );
            Ok(Json::Null)
        }
        Request::BagFreeSlots => Ok(json!(
            inventory::get_slots(loader)
                .unwrap_or_default()
                .wrapping_sub(skua::inventory_bag_used_slots(loader)?)
        )),
        Request::MiscFreeSlots => Ok(json!(
            skua::inventory_misc_slots(loader)?
                .wrapping_sub(skua::inventory_misc_used_slots(loader)?)
        )),
        Request::BankFreeSlots => Ok(json!(
            bank::get_slots(loader)
                .unwrap_or_default()
                .wrapping_sub(bank::get_used_slots(loader).unwrap_or_default())
        )),
        Request::HouseFreeSlots => Ok(json!(
            house::get_slots(loader)
                .unwrap_or_default()
                .wrapping_sub(house::get_used_slots(loader).unwrap_or_default())
        )),
        Request::Position => Ok(json!({
            "x": flash::get_game_object(loader, "world.myAvatar.pMC.x").unwrap_or_default(),
            "y": flash::get_game_object(loader, "world.myAvatar.pMC.y").unwrap_or_default(),
        })),
        Request::MapName => {
            if flash::is_null(loader, "world")? {
                return Ok(Json::Null);
            }
            Ok(Json::from(player::get_map(loader).unwrap_or_default()))
        }
        Request::MapLoaded => Ok(json!(map_loaded(loader)?)),
        Request::MapTitle => {
            if !map_loaded(loader)? {
                return Ok(Json::Null);
            }
            Ok(json!(game_value::<String>(
                loader,
                "ui.mcInterface.areaList.title.t1.text"
            )))
        }
        Request::IsConnected => Ok(json!(
            !flash::is_null(loader, "sfc")? && game_value::<bool>(loader, "sfc.isConnected")
        )),
        Request::CurrentMonsters => {
            let Some(monsters) = skua::get_monsters(loader)? else {
                return Ok(Json::Null);
            };
            if monsters == "[]" {
                return Ok(Json::Null);
            }
            let cell = player::get_cell(loader).unwrap_or_default();
            Ok(Json::Object(Map::from_iter([
                ("cell".into(), Json::from(cell)),
                ("monsters".into(), Json::String(monsters)),
            ])))
        }
        Request::SelfAuras => {
            let Some(name) = flash::get_game_object_s(loader, "loginInfo.strUsername")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
            else {
                return Ok(Json::Null);
            };
            Ok(Json::Object(aura_result(skua::get_player_aura(
                loader,
                &name.to_lowercase(),
            ))))
        }
        Request::TargetAuras => {
            let target = skua::get_target_monster(loader)?;
            let mut result = match target_id(target.as_deref()) {
                Some(id) => {
                    let mut fields = aura_result(skua::get_monster_aura_by_id(loader, id));
                    fields.insert("id".into(), Json::from(id));
                    fields
                }
                None => Map::new(),
            };
            result.insert("target".into(), Json::from(target));
            Ok(Json::Object(result))
        }
    }
}

fn aura_result(result: Result<Option<String>, bridge::BridgeError>) -> Map<String, Json> {
    Map::from_iter([match result {
        Ok(auras) => ("auras".into(), Json::from(auras)),
        Err(error) => ("error".into(), Json::String(error.to_string())),
    }])
}

fn target_id(target: Option<&str>) -> Option<i32> {
    let raw = target.unwrap_or_default().trim();
    if matches!(raw, "" | "null" | "{}") {
        return Some(0);
    }
    let fields = serde_json::from_str::<Map<String, Json>>(raw).ok()?;
    let Some((_, value)) = fields
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("MonMapID"))
    else {
        return Some(0);
    };
    match value {
        Json::String(id) => id.trim().parse().ok(),
        _ => value.as_i64()?.try_into().ok(),
    }
}

fn game_value<T: serde::de::DeserializeOwned + Default>(loader: &impl Loader, path: &str) -> T {
    bridge::flash::get_game_object(loader, path)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn map_loaded(loader: &impl Loader) -> Result<bool, bridge::BridgeError> {
    Ok(!game_value::<bool>(loader, "world.mapLoadInProgress")
        && bridge::flash::is_null(loader, "mcConnDetail.stage")?)
}

fn item(event: LoaderEvent) -> Option<Json> {
    let (name, key, value) = match event {
        LoaderEvent::ExtensionResponse { packet } => {
            ("extensionResponse", "packet", packet.text().to_owned())
        }
        LoaderEvent::SmartFoxDebug { line } => ("smartFoxDebug", "line", line),
        LoaderEvent::Loaded => return Some(json!({ "event": "loaded" })),
        LoaderEvent::Connection { status } => ("connection", "status", status),
        LoaderEvent::Debug { .. } | LoaderEvent::Progress { .. } => return None,
    };
    Some(Json::Object(Map::from_iter([
        ("event".into(), name.into()),
        (key.into(), Json::String(value)),
    ])))
}

pub(super) fn execute(
    launch: &Launch,
    clock: &Arc<Clock>,
    commands: &mpsc::Receiver<Command>,
    log: Log,
    channels: RunChannels,
    has_inputs: tokio::sync::oneshot::Sender<bool>,
    startup: &Startup,
) -> Outcome {
    let display = launch.entry.file_name().map_or_else(
        || launch.entry.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let preparing = SETUP.get().is_some_and(|setup| !setup.runtime.ready());
    if preparing {
        channels
            .activity
            .send_replace(Some("Setting up .NET…".into()));
    }
    let result = compile(&launch.entry, Discovery::Explicit, startup.cancelled());
    if preparing {
        channels.activity.send_replace(None);
    }
    let (runner, compiled, files) = match result {
        Ok(compiled) => compiled,
        Err(error) => {
            let Some(message) = error.into_message() else {
                return Outcome::Stopped;
            };
            let _ = has_inputs.send(true);
            return failed(message);
        }
    };
    let _ = has_inputs.send(compiled.has_inputs());
    if let Some(reason) = &compiled.unread {
        log(
            Level::Warn,
            &format!(
                "Mira couldn't read {display}'s options, so it starts with its defaults and any values you saved. {reason}"
            ),
        );
    }
    let options = match options(&display, &compiled, &launch.inputs) {
        Ok(options) => options,
        Err(message) => return failed(message),
    };
    let worker = match worker::attach(runner, channels.run, &channels.commands, clock, startup) {
        Ok(worker) => worker,
        Err(error) => return error.into_message().map_or(Outcome::Stopped, failed),
    };
    Session {
        files: Some(files),
        worker,
        channels,
        log,
        grace: STOP_GRACE,
    }
    .run(&compiled, &launch.entry, options, clock, commands)
}

fn options(display: &str, compiled: &Compiled, supplied: &Supplied) -> Result<Values, String> {
    match (&compiled.unread, supplied) {
        (Some(_), Supplied::Values(values)) => Ok(values.clone()),
        _ => script_inputs::resolve(display, &compiled.definition, supplied),
    }
}

struct Session {
    files: Option<Arc<SkuaScripts>>,
    worker: Arc<Worker>,
    channels: RunChannels,
    log: Log,
    grace: Duration,
}

impl Drop for Session {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.abandon(Instant::now());
        }
    }
}

impl Session {
    fn abandon(&mut self, since: Instant) {
        if let Some(files) = self.files.take() {
            self.worker
                .abandon(self.channels.run, since + self.grace, files);
        }
    }

    fn run(
        mut self,
        compiled: &Compiled,
        entry: &Path,
        options: Values,
        clock: &Clock,
        commands: &mpsc::Receiver<Command>,
    ) -> Outcome {
        let run = self.channels.run;
        if clock.stop_requested() {
            self.worker.leave(run);
            return Outcome::Stopped;
        }
        let sent = self.worker.send(&json!({
            "type": "start",
            "run": run.0,
            "assembly": compiled.assembly,
            "core": compiled.core,
            "class": compiled.class,
            "script": entry,
            "options": options,
        }));
        if let Err(error) = sent {
            self.worker.leave(run);
            return failed(format!(
                "Couldn't start the script in the Skua runner: {error}."
            ));
        }
        let mut stopping: Option<Instant> = None;
        let stop = |stopping: &mut Option<Instant>| {
            if stopping.is_none() {
                *stopping = Some(Instant::now());
                let _ = self.worker.send(&json!({ "type": "stop", "run": run.0 }));
            }
        };
        loop {
            if clock.stopped_now() {
                break;
            }
            if clock.stop_requested() {
                stop(&mut stopping);
            }
            let received = match stopping {
                Some(since) => match self.grace.checked_sub(since.elapsed()) {
                    Some(left) if !left.is_zero() => commands.recv_timeout(left),
                    _ => break,
                },
                None => commands
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match received {
                Ok(Command::Stop) if clock.stopped_now() => break,
                Ok(Command::Stop) => stop(&mut stopping),
                Ok(Command::Reply { id, reply }) => self.reply(id, reply),
                Ok(Command::Skua(Event::Frame(frame))) => {
                    if let Some(outcome) = self.handle(frame) {
                        self.worker.leave(run);
                        return finalize(outcome, stopping.is_some(), &*self.log);
                    }
                }
                Ok(Command::Skua(Event::Lost(message))) => {
                    return finalize(failed(message), stopping.is_some(), &*self.log);
                }
                Err(_) => break,
            }
        }
        self.abandon(stopping.unwrap_or_else(Instant::now));
        Outcome::Stopped
    }

    fn handle(&self, frame: Inbound) -> Option<Outcome> {
        let run = self.channels.run;
        match frame {
            Inbound::Call { id, request, .. } => match asked(request) {
                Ok(request) => (self.channels.player)(ToPlayer::Call(Call {
                    run,
                    id: CallId(id),
                    request,
                    reply: Replier::new(CallId(id), self.channels.commands.clone()),
                })),
                Err(error) => self.refuse(id, &format!("Mira can't serve that request: {error}")),
            },
            Inbound::Ask { id, request, .. } => {
                let request = match serde_json::from_value(request) {
                    Ok(request) => request,
                    Err(error) => {
                        self.refuse(id, &format!("Mira can't show that dialog: {error}"));
                        return None;
                    }
                };
                if let dialog::Request::Alert { message, title } = &request {
                    match title {
                        Some(title) => (self.log)(Level::Info, &format!("{title}\n{message}")),
                        None => (self.log)(Level::Info, message),
                    }
                }
                let id = CallId(id);
                (self.channels.dialogs)(ToDialogs::Open(Dialog::new(
                    id,
                    request,
                    Replier::new(id, self.channels.commands.clone()),
                )));
            }
            Inbound::Cancel { id, .. } => {
                (self.channels.player)(ToPlayer::Cancel {
                    run,
                    id: CallId(id),
                });
                (self.channels.dialogs)(ToDialogs::Close(CallId(id)));
            }
            Inbound::Log { level, text, .. } => {
                let message = text
                    .split_at_checked("[HH:MM:SS]".len())
                    .filter(|(stamp, _)| chrono::NaiveTime::parse_from_str(stamp, "[%T]").is_ok())
                    .and_then(|(_, rest)| rest.strip_prefix(' '))
                    .unwrap_or(&text);
                (self.log)(level.into(), message);
            }
            Inbound::Ended { outcome, .. } => {
                return Some(match outcome {
                    Ended::Completed => Outcome::Completed,
                    Ended::Stopped => Outcome::Stopped,
                    Ended::Failed { message, stack } => Outcome::Failed { message, stack },
                });
            }
            Inbound::Ready { .. } => {}
        }
        None
    }

    fn reply(&self, id: CallId, reply: CallResult) {
        let run = self.channels.run.0;
        let sent = self.worker.send(&match reply {
            Ok(value) => json!({ "type": "reply", "run": run, "id": id.0, "ok": value }),
            Err(error) => {
                json!({ "type": "reply", "run": run, "id": id.0, "error": error.to_string() })
            }
        });
        if sent.is_err_and(|error| error.kind() == io::ErrorKind::InvalidInput) {
            self.refuse(id.0, "Mira's answer was larger than 16 MiB.");
        }
    }

    fn refuse(&self, id: u64, message: &str) {
        let _ = self.worker.send(&json!({
            "type": "reply",
            "run": self.channels.run.0,
            "id": id,
            "error": message,
        }));
    }
}

fn failed(message: String) -> Outcome {
    Outcome::Failed {
        message,
        stack: None,
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::fake_runner;
