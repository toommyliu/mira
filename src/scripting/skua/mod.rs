mod compile;
mod worker;

use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command as Process, ExitStatus, Stdio},
    sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, mpsc},
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Map, Value as Json, json};

use compile::{Compiled, compile};
pub(crate) use compile::{Described, Halt, SourceScan, Sources, describe, locate};
pub(crate) use worker::Inbound;
pub(super) use worker::Startup;
use worker::{Ended, Worker};

use super::{
    calls::{self, Call, CallId, Replier, Reply, ToPlayer},
    dialog::{self, Dialog, ToDialogs},
    feeds::{Feed, FeedId, Feeds},
    inputs::{self, Supplied, Values},
    limits::Clock,
    runtime::{Command, Launch, Level, Link, Log, Outcome, finalize},
};
use crate::bridge::{
    self, CallError, EXPORTS, Event as LoaderEvent, Loader, UnboundedSubscription,
};
use crate::packages::{
    SkuaScripts,
    runner::{Source, Verified},
};

const POLL: Duration = Duration::from_millis(25);
const STOP_GRACE: Duration = Duration::from_secs(10);
const NO_DOTNET: &str = "Skua scripts need .NET 10 or later. Install it from dot.net.";
const RUNTIME: &str = "Microsoft.NETCore.App ";
const RUNTIME_MAJOR: u32 = 10;
const SHELL_WAIT: Duration = Duration::from_secs(5);
const PROBE_WAIT: Duration = Duration::from_secs(5);
const NO_RUNTIME: &str = "Skua scripts need the .NET 10 runtime or later. Install it from dot.net.";
const NO_RUNNER: &str =
    "This copy of Mira can't run Skua scripts because its Skua runner is missing.";
const INSTALL: &str = "Skua scripts need C# support. Install C# support in Packages.";
const REPAIR: &str = "Repair C# support in Packages.";
const CALLABLE: [&str; 2] = ["skua.", "flash."];

struct Setup {
    source: Source,
    home: PathBuf,
    packages: PathBuf,
    cache: PathBuf,
}

static SETUP: OnceLock<Setup> = OnceLock::new();
static DOTNET: Mutex<Option<Arc<Dotnet>>> = Mutex::new(None);

struct Dotnet {
    path: PathBuf,
    direct_host: Option<compile::Stamp>,
    frameworks: Option<Vec<PathBuf>>,
}

pub(crate) fn init(source: Source, home: PathBuf, packages: PathBuf, cache: PathBuf) {
    let _ = SETUP.set(Setup {
        source,
        home,
        packages,
        cache,
    });
}

pub(crate) fn is_entry(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "cs")
}

fn setup() -> Result<&'static Setup, String> {
    SETUP.get().ok_or_else(|| NO_RUNNER.to_owned())
}

fn lock_while_running<'a, T>(
    mutex: &'a Mutex<T>,
    stopped: &dyn Fn() -> bool,
) -> Option<MutexGuard<'a, T>> {
    while !stopped() {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => thread::sleep(POLL),
        }
    }
    None
}

#[derive(Clone, PartialEq, Eq)]
enum Program {
    Standalone(Arc<Verified>),
    Developer {
        dotnet: PathBuf,
        dll: PathBuf,
        identity: Option<String>,
    },
}

#[derive(Clone, PartialEq, Eq)]
struct Runner {
    program: Program,
    home: PathBuf,
}

impl Setup {
    fn select(&self, stopped: &dyn Fn() -> bool) -> Result<Runner, Halt> {
        let failed = |error: anyhow::Error| Halt::Failed(format!("{error:#}"));
        let program = if let Some(runner) = self.source.load().map_err(failed)? {
            let verified = runner.verified().map_err(failed)?;
            if stopped() {
                return Err(Halt::Stopped);
            }
            match verified {
                Some(verified) => Program::Standalone(verified),
                None if runner.managed().map_err(failed)? => {
                    return Err(Halt::Failed(format!(
                        "C# support is damaged or incompatible. {REPAIR}"
                    )));
                }
                None => return Err(Halt::Failed(INSTALL.into())),
            }
        } else {
            let dll = self
                .source
                .developer_dll()
                .filter(|dll| dll.is_file())
                .ok_or_else(|| Halt::Failed(NO_RUNNER.into()))?;
            let found = dotnet(stopped);
            if stopped() {
                return Err(Halt::Stopped);
            }
            let dotnet = found.ok_or_else(|| Halt::Failed(NO_DOTNET.into()))?;
            let identity = compile::developer_id(&dotnet, &dll).map_err(|error| {
                Halt::Failed(format!("Couldn't check the Skua runtime: {error}."))
            })?;
            Program::Developer {
                dotnet: dotnet.path.clone(),
                dll,
                identity,
            }
        };
        Ok(Runner {
            program,
            home: self.home.clone(),
        })
    }
}

impl Runner {
    fn compiler_id(&self) -> Option<&str> {
        match &self.program {
            Program::Standalone(verified) => Some(verified.digest()),
            Program::Developer { identity, .. } => identity.as_deref(),
        }
    }

    fn cache(&self, root: &Path) -> PathBuf {
        match &self.program {
            Program::Standalone(verified) => root.join(verified.digest()),
            Program::Developer { .. } => root.join("developer"),
        }
    }

    fn command(&self) -> Process {
        let mut process = match &self.program {
            Program::Standalone(verified) => Process::new(verified.host()),
            Program::Developer { dotnet, dll, .. } => {
                let mut process = Process::new(dotnet);
                process.arg(dll);
                process
            }
        };
        process
            .env("MIRA_SKUA_DIR", &self.home)
            .stdin(Stdio::null());
        process
    }

    fn not_started(&self, error: &io::Error) -> String {
        match self.program {
            Program::Standalone(_) => format!("Couldn't start the C# runner: {error}. {REPAIR}"),
            Program::Developer { .. } if error.kind() == io::ErrorKind::NotFound => {
                NO_DOTNET.into()
            }
            Program::Developer { .. } => format!("Couldn't start dotnet: {error}."),
        }
    }

    fn quit(&self, status: ExitStatus, stderr: &str) -> String {
        if status.code() == Some(150) || stderr.contains("You must install or update .NET") {
            return match self.program {
                Program::Standalone(_) => {
                    format!("The bundled C# runtime couldn't start. {REPAIR}")
                }
                Program::Developer { .. } => NO_RUNTIME.into(),
            };
        }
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
}

fn dotnet(stopped: &dyn Fn() -> bool) -> Option<Arc<Dotnet>> {
    let mut found = lock_while_running(&DOTNET, stopped)?;
    if let Some(dotnet) = found.as_ref()
        && let Some(stamp) = &dotnet.direct_host
        && fs::metadata(&dotnet.path).is_ok_and(|file| compile::Stamp::from(file) == *stamp)
    {
        return Some(dotnet.clone());
    }
    let shell = env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    *found = usable(
        on_path(env::var_os("PATH"))
            .into_iter()
            .chain(std::iter::once_with(|| from_login_shell(&shell, stopped)).flatten()),
        stopped,
    )
    .map(Arc::new);
    found.clone()
}

fn usable(
    candidates: impl IntoIterator<Item = PathBuf>,
    stopped: &dyn Fn() -> bool,
) -> Option<Dotnet> {
    candidates
        .into_iter()
        .take_while(|_| !stopped())
        .find_map(|path| probe(path, PROBE_WAIT, stopped))
}

fn probe(path: PathBuf, wait: Duration, stopped: &dyn Fn() -> bool) -> Option<Dotnet> {
    let file = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
    let listed = env::temp_dir().join(format!("mira-dotnet-runtimes-{}", std::process::id()));
    let spawned = fs::File::create(&listed).and_then(|output| {
        Process::new(&path)
            .arg("--list-runtimes")
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(Stdio::null())
            .spawn()
    });
    let finished = spawned.is_ok_and(|mut child| {
        exited(&mut child, Instant::now() + wait, stopped).is_some_and(|status| status.success())
    });
    let text = fs::read_to_string(&listed);
    let _ = fs::remove_file(&listed);
    if !finished {
        return None;
    }
    let text = text.ok()?;
    let mut runtimes = text
        .lines()
        .filter_map(|line| line.strip_prefix(RUNTIME))
        .filter(|runtime| {
            runtime
                .split_once('.')
                .and_then(|(major, _)| major.parse::<u32>().ok())
                .is_some_and(|major| major >= RUNTIME_MAJOR)
        })
        .peekable();
    runtimes.peek()?;
    let frameworks: Option<Vec<_>> = runtimes
        .map(|runtime| {
            let (_, location) = runtime.split_once(" [")?;
            let root = PathBuf::from(location.strip_suffix(']')?);
            root.is_absolute().then_some(root)
        })
        .collect();
    let direct_host = frameworks.as_ref().and_then(|roots| {
        let host = fs::canonicalize(&path).ok()?;
        let shared = host.parent()?.join("shared/Microsoft.NETCore.App");
        roots
            .iter()
            .all(|root| root == &shared)
            .then(|| file.into())
    });
    Some(Dotnet {
        path,
        direct_host,
        frameworks,
    })
}

fn exited(child: &mut Child, deadline: Instant, stopped: &dyn Fn() -> bool) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if !stopped() && Instant::now() < deadline => thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn on_path(path: Option<OsString>) -> Vec<PathBuf> {
    path.iter()
        .flat_map(env::split_paths)
        .map(|dir| dir.join("dotnet"))
        .collect()
}

fn from_login_shell(shell: &OsStr, stopped: &dyn Fn() -> bool) -> Vec<PathBuf> {
    if stopped() {
        return Vec::new();
    }
    which_all(shell, stopped)
        .unwrap_or_default()
        .lines()
        .map(|line| PathBuf::from(line.trim()))
        .filter(|dotnet| dotnet.is_absolute() && dotnet.is_file())
        .collect()
}

fn which_all(shell: &OsStr, stopped: &dyn Fn() -> bool) -> Option<String> {
    let answer = env::temp_dir().join(format!("mira-dotnet-{}", std::process::id()));
    let mut child = Process::new(shell)
        .args([
            "-l",
            "-i",
            "-c",
            r#"/usr/bin/which -a dotnet > "$MIRA_DOTNET""#,
        ])
        .env("MIRA_DOTNET", &answer)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let status = exited(&mut child, Instant::now() + SHELL_WAIT, stopped);
    let text = fs::read_to_string(&answer);
    let _ = fs::remove_file(&answer);
    status?.success().then_some(())?;
    text.ok()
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
}

fn asked(mut request: Json) -> Result<calls::Request, serde_json::Error> {
    if request.get("domain").and_then(Json::as_str) != Some("skua") {
        return serde_json::from_value(request);
    }
    if let Some(fields) = request.as_object_mut() {
        fields.remove("domain");
    }
    serde_json::from_value(request).map(calls::Request::Skua)
}

pub(super) fn serve(
    loader: &impl Loader,
    loaded: bool,
    subscribe: impl FnOnce(Box<dyn Fn(&LoaderEvent) -> bool>) -> UnboundedSubscription,
    feeds: &Feeds,
    request: Request,
) -> Reply {
    match request {
        Request::Call { function, args } => {
            let callback = EXPORTS
                .iter()
                .copied()
                .find(|name| *name == function)
                .filter(|name| CALLABLE.iter().any(|prefix| name.starts_with(prefix)))
                .ok_or(CallError::NotExposed(function))?;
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
    link: Link,
    has_inputs: tokio::sync::oneshot::Sender<bool>,
    startup: &Startup,
) -> Outcome {
    let display = launch.entry.file_name().map_or_else(
        || launch.entry.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let (runner, compiled, files) = match compile(&launch.entry, &|| clock.stop_requested()) {
        Ok(compiled) => compiled,
        Err(Halt::Stopped) => return Outcome::Stopped,
        Err(Halt::Failed(message)) => {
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
    let worker = match worker::attach(runner, link.run, &link.commands, clock, startup) {
        Ok(worker) => worker,
        Err(Halt::Stopped) => return Outcome::Stopped,
        Err(Halt::Failed(message)) => return failed(message),
    };
    Session {
        files: Some(files),
        worker,
        link,
        log,
        grace: STOP_GRACE,
    }
    .run(&compiled, &launch.entry, options, clock, commands)
}

fn options(display: &str, compiled: &Compiled, supplied: &Supplied) -> Result<Values, String> {
    match (&compiled.unread, supplied) {
        (Some(_), Supplied::Values(values)) => Ok(values.clone()),
        _ => inputs::resolve(display, &compiled.definition, supplied),
    }
}

struct Session {
    files: Option<Arc<SkuaScripts>>,
    worker: Arc<Worker>,
    link: Link,
    log: Log,
    grace: Duration,
}

impl Drop for Session {
    fn drop(&mut self) {
        if thread::panicking() {
            self.abandon(Instant::now());
        }
    }
}

impl Session {
    fn abandon(&mut self, since: Instant) {
        if let Some(files) = self.files.take() {
            self.worker
                .abandon(self.link.run, since + self.grace, files);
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
        let run = self.link.run;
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
        let run = self.link.run;
        match frame {
            Inbound::Call { id, request, .. } => match asked(request) {
                Ok(request) => (self.link.player)(ToPlayer::Call(Call {
                    run,
                    id: CallId(id),
                    request,
                    reply: Replier::new(CallId(id), self.link.commands.clone()),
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
                (self.link.dialogs)(ToDialogs::Open(Dialog::new(
                    id,
                    request,
                    Replier::new(id, self.link.commands.clone()),
                )));
            }
            Inbound::Cancel { id, .. } => {
                (self.link.player)(ToPlayer::Cancel {
                    run,
                    id: CallId(id),
                });
                (self.link.dialogs)(ToDialogs::Close(CallId(id)));
            }
            Inbound::Log { level, text, .. } => (self.log)(level.into(), &text),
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

    fn reply(&self, id: CallId, reply: Reply) {
        let run = self.link.run.0;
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
            "run": self.link.run.0,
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
