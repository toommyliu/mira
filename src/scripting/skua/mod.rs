mod compile;
mod wait;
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

use compile::Compiled;
pub(crate) use compile::{
    COMPILE_TIMEOUT, Described, Discovery, Halt, SourceScan, Sources, describe, drain_compiler,
    locate,
};
pub(crate) use worker::Inbound;
pub(super) use worker::Startup;
use worker::{Ended, Worker};

use super::{
    OperationError,
    calls::{self, Call, CallId, CallResult, Replier, ToPlayer},
    catalog::file_name,
    dialog::{self, Dialog, ToDialogs},
    feeds::{Feed, FeedId, Feeds},
    limits::Clock,
    runtime::{Command, Launch, Level, Log, Outcome, RunChannels, failed, finalize},
};
use crate::bridge::{self, Event as LoaderEvent, Loader, UnboundedSubscription};
use crate::domain::counter_attack::CounterAttacks;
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

const CALLBACKS: &[&str] = &[
    "flash.callGameFunction",
    "flash.callGameFunction0",
    "flash.getArrayObject",
    "flash.getGameObject",
    "flash.getGameObjectKey",
    "flash.getGameObjectS",
    "flash.isNull",
    "flash.selectArrayObjects",
    "flash.sendClientPacket",
    "flash.setArrayObject",
    "flash.setGameObject",
    "flash.setGameObjectKey",
    "skua.GetAuraRuleStacks",
    "skua.GetAuraSnapshots",
    "skua.GetAurasValue",
    "skua.GetMonsterAuraByID",
    "skua.GetMonsterAuraByName",
    "skua.GetPlayerAura",
    "skua.HasAnyActiveAura",
    "skua.activeQuests",
    "skua.attackPlayer",
    "skua.availableMonsters",
    "skua.canUseSkill",
    "skua.cellPlayers",
    "skua.completedQuests",
    "skua.currentClassCandidates",
    "skua.currentMonsters",
    "skua.disableDeathAd",
    "skua.dropReady",
    "skua.findAddedItem",
    "skua.findItemsById",
    "skua.findItemsByName",
    "skua.freeSlots",
    "skua.getAuraStacks",
    "skua.getMonsters",
    "skua.getTargetMonster",
    "skua.getUnmetPurchaseRequirements",
    "skua.globalCooldownRemaining",
    "skua.hasActiveAura",
    "skua.hasInventoryCategories",
    "skua.hasItem",
    "skua.hasTarget",
    "skua.inventoryBagUsedSlots",
    "skua.inventoryHasSpaceFor",
    "skua.inventoryMiscSlots",
    "skua.inventoryMiscUsedSlots",
    "skua.inventoryPool",
    "skua.isFavoriteItem",
    "skua.isKicked",
    "skua.isLoggedIn",
    "skua.isPlayerLoaded",
    "skua.mapLoaded",
    "skua.mapTitle",
    "skua.monsterDeath",
    "skua.questReady",
    "skua.rejectExcept",
    "skua.selfAuras",
    "skua.skillTurn",
    "skua.targetAuras",
    "skua.untargetSelf",
];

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
            "Mira couldn't load .NET. Quit Mira, move ~/Library/Application Support/Mira/dotnet/{} to the Trash, then retry while online to download a fresh copy.",
            dotnet::PIN.version
        )));
    }
    Halt::Failed(format!("{}\n{REPAIR}", quit(status, stderr)))
}

fn quit(status: ExitStatus, stderr: &str) -> String {
    with_output(format!("The Skua runner quit ({status})"), stderr)
}

fn with_output(mut message: String, output: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let tail = lines[lines.len().saturating_sub(6)..].join("\n");
    if tail.is_empty() {
        message.push('.');
    } else {
        message.push_str(":\n");
        message.push_str(&tail);
    }
    message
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
    Jump {
        cell: String,
        pad: String,
        auto_correct: bool,
        client_only: bool,
    },
    Events {
        id: FeedId,
    },
    Counters {
        id: FeedId,
        protect: bool,
        version: Option<i32>,
    },
    StopForCounter,
    Wait {
        condition: wait::Condition,
        timeout_ms: Option<u64>,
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

pub(super) async fn serve(
    loader: &impl Loader,
    loaded: bool,
    subscribe: impl FnOnce(Box<dyn Fn(&LoaderEvent) -> bool>) -> UnboundedSubscription,
    attacks: &CounterAttacks,
    feeds: &Feeds,
    request: Request,
) -> CallResult {
    use bridge::{Value, auth, player, skua};

    match request {
        Request::Call { function, args } => {
            let index = CALLBACKS
                .binary_search(&function.as_str())
                .map_err(|_| OperationError::NotExposed(function))?;
            let callback = CALLBACKS[index];
            let value = loader.call(callback, args.into_iter().map(bridge::from_json).collect())?;
            Ok(bridge::to_json(value))
        }
        Request::Jump {
            cell,
            pad,
            auto_correct,
            client_only,
        } => Ok(json!(
            crate::domain::player::jump_to_cell(
                loader,
                &cell,
                Some(&pad),
                auto_correct,
                client_only
            )
            .await?
        )),
        Request::Events { id } => {
            let events = subscribe(Box::new(|event| {
                !matches!(
                    event,
                    LoaderEvent::Debug { .. }
                        | LoaderEvent::Progress { .. }
                        | LoaderEvent::ConsumableCleared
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
        Request::Counters {
            id,
            version,
            protect,
        } => {
            feeds.watch_counters(id, protect, |queue| {
                let version = version?;
                Some(attacks.observe_active(move |active| {
                    queue.push(
                        json!({ "event": "counterAttack", "version": version, "faded": !active }),
                    );
                }))
            })?;
            Ok(Json::Null)
        }
        Request::StopForCounter => {
            // A slow packet handler may have held up the start until after the fade.
            if attacks.active() && crate::domain::has_avatar(loader)? {
                bridge::combat::cancel_target(loader)?;
            }
            Ok(Json::Null)
        }
        Request::Wait {
            condition,
            timeout_ms,
        } => {
            let events = subscribe(condition.filter());
            Ok(json!(condition.wait(loader, events, timeout_ms).await?))
        }
        Request::BagFreeSlots => Ok(json!(skua::free_slots(loader, "bag")?)),
        Request::MiscFreeSlots => Ok(json!(skua::free_slots(loader, "misc")?)),
        Request::BankFreeSlots => Ok(json!(skua::free_slots(loader, "bank")?)),
        Request::HouseFreeSlots => Ok(json!(skua::free_slots(loader, "house")?)),
        Request::Position => {
            let Value::List(point) = player::get_position(loader)? else {
                return Ok(Json::Null);
            };
            let coordinate = |index| match point.get(index)? {
                Value::Number(number) if number.is_finite() => Some(number.to_string()),
                _ => None,
            };
            Ok(json!({"x": coordinate(0), "y": coordinate(1)}))
        }
        Request::MapName => Ok(json!(player::get_map(loader)?)),
        Request::MapLoaded => Ok(json!(skua::map_loaded(loader)?)),
        Request::MapTitle => Ok(json!(skua::map_title(loader)?)),
        Request::IsConnected => Ok(json!(auth::is_logged_in(loader)?)),
        #[expect(
            clippy::disallowed_methods,
            reason = "Skua requests the full cell roster"
        )]
        Request::CurrentMonsters => Ok(json!(skua::current_monsters(loader)?)),
        #[expect(clippy::disallowed_methods, reason = "Skua requests all player auras")]
        Request::SelfAuras => Ok(match skua::self_auras(loader) {
            Ok(auras) => json!({"auras": auras}),
            Err(error) => json!({"error": error.to_string()}),
        }),
        #[expect(clippy::disallowed_methods, reason = "Skua requests all target auras")]
        Request::TargetAuras => Ok(json!(skua::target_auras(loader)?)),
    }
}

fn item(event: LoaderEvent) -> Option<Json> {
    let (name, key, value) = match event {
        LoaderEvent::ExtensionResponse { packet } => {
            ("extensionResponse", "packet", packet.text().to_owned())
        }
        LoaderEvent::SmartFoxDebug { line } => ("smartFoxDebug", "line", line),
        LoaderEvent::Loaded => return Some(json!({ "event": "loaded" })),
        LoaderEvent::Connection { status } => ("connection", "status", status),
        LoaderEvent::ConnectionDialog { .. }
        | LoaderEvent::ConsumableCleared
        | LoaderEvent::Debug { .. }
        | LoaderEvent::Progress { .. } => return None,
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
    let display = file_name(&launch.entry);
    let preparing = SETUP.get().is_some_and(|setup| !setup.runtime.ready());
    if preparing {
        channels
            .activity
            .send_replace(Some("Setting up .NET…".into()));
    }
    let result = compile::compile(&launch.entry, Discovery::Explicit, startup.cancelled());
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
            if clock.stopped_now() {
                return Outcome::Stopped;
            }
            return failed(format!(
                "Couldn't start the script in the Skua runner: {error}."
            ));
        }
        let mut stopping: Option<Instant> = None;
        let stop = |stopping: &mut Option<Instant>| {
            if stopping.is_none() {
                *stopping = Some(Instant::now());
                if !clock.stopped_now() {
                    let _ = self.worker.send(&json!({ "type": "stop", "run": run.0 }));
                }
            }
        };
        loop {
            if clock.graceful_stop_requested() {
                stop(&mut stopping);
            }
            let received = if clock.stopped_now() {
                commands
                    .try_recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                match stopping {
                    Some(since) => match self.grace.checked_sub(since.elapsed()) {
                        Some(left) if !left.is_zero() => commands.recv_timeout(left),
                        _ => break,
                    },
                    None => commands
                        .recv()
                        .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                }
            };
            match received {
                Ok(Command::Shutdown) | Err(_) => break,
                Ok(Command::Skua(Event::Lost(message))) => {
                    return self.end(failed(message), stopping.is_some(), clock);
                }
                Ok(command)
                    if clock.stopped_now()
                        && !matches!(
                            command,
                            Command::Stop
                                | Command::Skua(Event::Frame(
                                    Inbound::Log { .. } | Inbound::Ended { .. }
                                ))
                        ) => {}
                Ok(Command::Stop) => stop(&mut stopping),
                // Skua's typed Flash accessors catch exceptions and substitute defaults.
                // An unsupported action must reach the user even through one of those accessors.
                Ok(Command::Reply {
                    reply: Err(error @ OperationError::Bridge(bridge::BridgeError::Unsupported(_))),
                    ..
                }) => {
                    clock.finish();
                    self.abandon(stopping.unwrap_or_else(Instant::now));
                    return finalize(failed(error.to_string()), stopping.is_some(), &*self.log);
                }
                Ok(Command::Reply { id, reply }) => self.reply(id, reply),
                Ok(Command::Skua(Event::Frame(frame))) => {
                    if let Some(outcome) = self.handle(frame) {
                        return self.end(outcome, stopping.is_some(), clock);
                    }
                }
            }
        }
        self.abandon(stopping.unwrap_or_else(Instant::now));
        Outcome::Stopped
    }

    fn end(&self, outcome: Outcome, stopping: bool, clock: &Clock) -> Outcome {
        clock.finish();
        self.worker.leave(self.channels.run);
        finalize(outcome, stopping, &*self.log)
    }

    fn handle(&self, frame: Inbound) -> Option<Outcome> {
        let run = self.channels.run;
        match frame {
            Inbound::Call { id, request, .. } => match asked(request) {
                Ok(request) => (self.channels.player)(ToPlayer::Call(Call {
                    run,
                    id: CallId(id),
                    temporary_options: true,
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

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::fake_runner;
