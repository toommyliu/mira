mod cache;
pub(super) use cache::compiler_id;

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs, io,
    os::unix::{fs::MetadataExt as _, process::CommandExt as _},
    panic::{self, AssertUnwindSafe},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant, SystemTime},
};

use futures::FutureExt as _;
use serde::Deserialize;
use serde_json::Value as Json;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    process::{ChildStderr, ChildStdout},
    signal::unix::{SignalKind, signal},
    sync::{Notify, watch},
};

use super::{REPAIR, Runner};
use crate::packages::{COLLECTIONS, SKUA, SkuaScripts};
use crate::script_inputs::{Definition, InputField, InputKind};

pub(crate) const COMPILE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_PIPE_BYTES: u64 = 8 << 20;
const LISTED_DIAGNOSTICS: usize = 8;

static COMPILER: Compiler<Arc<cache::Request>> = Compiler::new();

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Compiled {
    pub(super) assembly: PathBuf,
    pub(super) core: Option<PathBuf>,
    pub(super) class: String,
    pub(super) outputs: BTreeMap<PathBuf, String>,
    pub(super) sources: BTreeMap<PathBuf, Option<PathBuf>>,
    pub(super) source_hashes: Option<BTreeMap<PathBuf, String>>,
    pub(crate) definition: Definition,
    pub(super) unread: Option<String>,
}

impl Compiled {
    pub(super) fn has_inputs(&self) -> bool {
        self.unread.is_none() && !self.definition.fields().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Described {
    Inputs(Option<Definition>),
    Unread(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Halt {
    Stopped,
    Runtime(super::RuntimeFailure),
    Failed(String),
}

impl Halt {
    pub(super) fn into_message(self) -> Option<String> {
        match self {
            Self::Stopped => None,
            Self::Runtime(error) => Some(error.into_message()),
            Self::Failed(message) => Some(message),
        }
    }

    pub(super) fn unavailable() -> Self {
        Self::Failed(format!("C# support is missing or damaged. {REPAIR}"))
    }

    pub(crate) fn changed() -> Self {
        Self::Failed("The script changed while Mira was reading its options.".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Discovery {
    Automatic,
    Explicit,
}

type Reply = watch::Sender<Option<Result<Compiled, Halt>>>;
type Build = dyn Fn(&Reply) -> Result<Compiled, Halt> + Send + Sync;

struct Compilation {
    build: Arc<Build>,
    result: watch::Receiver<Option<Result<Compiled, Halt>>>,
}

struct Pending<K> {
    key: K,
    callers: Weak<Compilation>,
    reply: Option<Reply>,
}

struct Compiler<K> {
    queue: Mutex<Option<VecDeque<Pending<K>>>>,
    child: Mutex<()>,
    stop: Notify,
}

pub(crate) fn drain_compiler() {
    COMPILER.shutdown();
}

impl<K: Eq + Send + 'static> Compiler<K> {
    const fn new() -> Self {
        Self {
            queue: Mutex::new(Some(VecDeque::new())),
            child: Mutex::new(()),
            stop: Notify::const_new(),
        }
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Option<VecDeque<Pending<K>>>> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn shutdown(&self) {
        let Some(queue) = self.queue().take() else {
            return;
        };
        self.stop.notify_one();
        for job in queue {
            if let Some(reply) = job.reply {
                let _ = reply.send(Some(Err(Halt::Stopped)));
            }
        }
        drop(self.child.lock());
    }

    fn run_child(
        &self,
        reply: &Reply,
        spawn: impl FnOnce() -> Result<CompilerChild, Halt>,
    ) -> Result<String, Halt> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(super::not_started)?;
        let _child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.queue().is_none() || reply.is_closed() {
            return Err(Halt::Stopped);
        }
        let child = spawn()?;
        let cancelled = async {
            tokio::select! {
                () = reply.closed() => (),
                () = self.stop.notified() => (),
            }
        };
        runtime.block_on(child.finish(cancelled, Instant::now() + COMPILE_TIMEOUT))
    }

    fn submit(
        &'static self,
        key: K,
        build: impl Fn(&Reply) -> Result<Compiled, Halt> + Send + Sync + 'static,
    ) -> Result<Arc<Compilation>, Halt> {
        let mut state = self.queue();
        let queue = state.as_mut().ok_or(Halt::Stopped)?;
        let start = queue.is_empty();
        queue.retain(|job| job.reply.is_none() || job.callers.strong_count() != 0);
        if let Some(existing) = queue
            .iter()
            .filter(|job| job.key == key)
            .find_map(|job| job.callers.upgrade())
        {
            return Ok(existing);
        }
        if start {
            thread::Builder::new()
                .name("mira-skua-compiler".into())
                .spawn(move || self.drive())
                .map_err(|error| Halt::Failed(format!("Couldn't start compilation: {error}.")))?;
        }
        let (reply, result) = watch::channel(None);
        let compilation = Arc::new(Compilation {
            build: Arc::new(build),
            result,
        });
        queue.push_back(Pending {
            key,
            callers: Arc::downgrade(&compilation),
            reply: Some(reply),
        });
        Ok(compilation)
    }

    fn drive(&self) {
        loop {
            let mut state = self.queue();
            let Some(queue) = state.as_mut() else { return };
            let Some(job) = queue.front_mut() else { return };
            let Some(build) = job.callers.upgrade().map(|caller| caller.build.clone()) else {
                queue.pop_front();
                if queue.is_empty() {
                    return;
                }
                continue;
            };
            let reply = job.reply.take().unwrap();
            drop(state);

            let result = panic::catch_unwind(AssertUnwindSafe(|| build(&reply)));
            drop(build);
            let mut state = self.queue();
            let Some(queue) = state.as_mut() else {
                let _ = reply.send(Some(Err(Halt::Stopped)));
                return;
            };
            queue.pop_front();
            let finished = queue.is_empty();
            drop(state);
            if let Ok(result) = result {
                let _ = reply.send(Some(result));
            }
            if finished {
                return;
            }
        }
    }
}

pub(super) fn compile(
    entry: &Path,
    discovery: Discovery,
    cancelled: impl Future<Output = ()>,
) -> Result<(Runner, Compiled, Arc<SkuaScripts>), Halt> {
    tokio::pin!(cancelled);
    if cancelled.as_mut().now_or_never().is_some() {
        return Err(Halt::Stopped);
    }
    let setup = super::setup()?;
    if !setup.runtime.has_host() {
        return Err(Halt::unavailable());
    }
    setup
        .runtime
        .wait(discovery == Discovery::Explicit, cancelled.as_mut())?;
    // Even an external entry can read managed data through ClientFileSources at run time.
    let files = SkuaScripts::acquire(&setup.home, &setup.packages, entry)
        .map_err(|error| Halt::Failed(format!("Couldn’t open Skua scripts: {error}")))?;
    let files = Arc::new(files);
    let request = request(entry, || cancelled.as_mut().now_or_never().is_some())?;
    let compiled = match request.load() {
        Some(compiled) => compiled,
        None => futures::executor::block_on(wait(shared(&request, &files)?, cancelled.as_mut()))?,
    };
    if cancelled.as_mut().now_or_never().is_some() {
        return Err(Halt::Stopped);
    }
    Ok((request.runner, compiled, files))
}

fn request(entry: &Path, stopped: impl FnOnce() -> bool) -> Result<cache::Request, Halt> {
    let setup = super::setup()?;
    let scripts = setup.home.join(SKUA.folder);
    let (root, relative) = locate(entry, &scripts);
    let identity = compiler_id(&setup.runtime.bundle)?;
    if stopped() {
        return Err(Halt::Stopped);
    }
    let cache = setup.cache.join("compiled");
    let runner = Runner {
        bundle: &setup.runtime.bundle,
        dotnet: &setup.runtime.executable,
        home: &setup.home,
        identity,
    };
    let packages = if root == scripts {
        let own = relative.components().next().map(Component::as_os_str);
        COLLECTIONS
            .map(|collection| collection.folder)
            .into_iter()
            .filter(|folder| *folder != SKUA.folder)
            .filter(|folder| !own.is_some_and(|own| own.eq_ignore_ascii_case(folder)))
            .collect()
    } else {
        Vec::new()
    };
    cache::Request::new(entry, root, packages, cache, runner)
}

fn shared(job: &cache::Request, files: &Arc<SkuaScripts>) -> Result<Arc<Compilation>, Halt> {
    let request = Arc::new(job.clone());
    let files = Arc::clone(files);
    COMPILER.submit(request.clone(), move |reply| {
        let _reservation = &files;
        build(&request, reply)
    })
}

async fn wait(
    compilation: Arc<Compilation>,
    cancelled: impl Future<Output = ()>,
) -> Result<Compiled, Halt> {
    let mut result = compilation.result.clone();
    tokio::select! {
        biased;
        () = cancelled => Err(Halt::Stopped),
        result = result.wait_for(Option::is_some) => match result {
            Ok(value) => value.as_ref().unwrap().clone(),
            Err(_) => Err(Halt::Failed("The Skua compiler stopped unexpectedly.".into())),
        },
    }
}

fn build(job: &cache::Request, reply: &Reply) -> Result<Compiled, Halt> {
    if let Some(compiled) = job.load() {
        return Ok(compiled);
    }
    let started = SystemTime::now();
    let runner = &job.runner;
    let entry = job.entry.strip_prefix(&job.root).unwrap_or(&job.entry);
    let mut process = runner.command();
    process
        .arg("compile")
        .env("MIRA_SKUA_COMPILER_ID", &runner.identity)
        .arg("--scripts")
        .arg(&job.root)
        .arg("--cache")
        .arg(&job.cache)
        .arg("--entry")
        .arg(entry);
    if !job.packages.is_empty() {
        process.arg("--packages").arg(job.packages.join(","));
    }
    if reply.is_closed() {
        return Err(Halt::Stopped);
    }
    let stdout = COMPILER.run_child(reply, || CompilerChild::spawn(&mut process))?;
    let output = stdout.trim_end().lines().next_back().unwrap_or_default();
    let compiled = parse(output).map_err(Halt::Failed)?;
    if &request(&job.entry, || reply.is_closed())? != job {
        return Err(Halt::changed());
    }
    job.save(&compiled, output, started)?;
    Ok(compiled)
}

pub(crate) fn locate<'a>(entry: &'a Path, scripts: &'a Path) -> (&'a Path, &'a Path) {
    let root = entry
        .ancestors()
        .skip(1)
        .find(|folder| folder.join("CoreBots.cs").is_file())
        .unwrap_or(scripts);
    (root, entry.strip_prefix(root).unwrap_or(entry))
}

fn find(path: &Path) -> io::Result<PathBuf> {
    let missing = match fs::canonicalize(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => error,
        found => return found,
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(missing);
    };
    for child in fs::read_dir(find(parent)?)? {
        let child = child?;
        if child.file_name().eq_ignore_ascii_case(name) {
            return fs::canonicalize(child.path());
        }
    }
    Err(missing)
}

#[derive(PartialEq, Eq, serde::Serialize)]
struct SourceStamp {
    target: PathBuf,
    identity: (u64, u64),
    changed: SystemTime,
}

impl SourceStamp {
    fn checked(
        path: &Path,
        target: Option<&Path>,
        started: SystemTime,
    ) -> Result<Option<Self>, Halt> {
        let current = Self::read(path)?;
        if current.as_ref().map(|file| file.target.as_path()) != target
            || current.as_ref().is_some_and(|file| file.changed > started)
        {
            return Err(Halt::changed());
        }
        Ok(current)
    }

    fn read(path: &Path) -> Result<Option<Self>, Halt> {
        let target = match find(path) {
            Ok(target) => target,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(Halt::changed()),
        };
        let file = fs::metadata(&target).map_err(|_| Halt::changed())?;
        Self::new(target, file).map(Some)
    }

    fn new(target: PathBuf, file: fs::Metadata) -> Result<Self, Halt> {
        let changed = SystemTime::UNIX_EPOCH
            .checked_add(Duration::new(
                file.ctime().try_into().map_err(|_| Halt::changed())?,
                file.ctime_nsec().try_into().map_err(|_| Halt::changed())?,
            ))
            .ok_or_else(Halt::changed)?;
        Ok(Self {
            target,
            identity: (file.dev(), file.ino()),
            changed,
        })
    }
}

pub(crate) struct Sources {
    pub(crate) selected: PathBuf,
    files: Vec<(PathBuf, Option<SourceStamp>)>,
}

#[derive(Default)]
pub(crate) struct SourceScan<'a>(HashMap<&'a Path, Result<Option<SourceStamp>, Halt>>);

impl Sources {
    pub(crate) fn unchanged<'a>(&'a self, scan: &mut SourceScan<'a>) -> bool {
        self.files.iter().all(|(path, stamp)| {
            scan.0
                .entry(path)
                .or_insert_with(|| SourceStamp::read(path))
                .as_ref()
                .is_ok_and(|current| current == stamp)
        })
    }

    #[cfg(test)]
    pub(crate) fn single(path: &Path) -> Self {
        Self {
            selected: fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()),
            files: vec![(path.to_owned(), SourceStamp::read(path).unwrap())],
        }
    }
}

pub(crate) fn describe(
    entry: &Path,
    discovery: Discovery,
    cancelled: impl Future<Output = ()>,
) -> Result<(Described, Sources), Halt> {
    tokio::pin!(cancelled);
    if cancelled.as_mut().now_or_never().is_some() {
        return Err(Halt::Stopped);
    }
    let started = SystemTime::now();
    let selected = SourceStamp::read(entry)?.ok_or_else(Halt::changed)?;
    let (_, mut compiled, _reservation) = compile(entry, discovery, cancelled)?;
    if let Some(target) = compiled.sources.remove(entry)
        && target.as_ref() != Some(&selected.target)
    {
        return Err(Halt::changed());
    }
    let described = match compiled.unread {
        Some(reason) => Described::Unread(reason),
        None => Described::Inputs(compiled.has_inputs().then_some(compiled.definition)),
    };
    let mut files = Vec::with_capacity(compiled.sources.len() + 1);
    for (path, target) in compiled.sources {
        let current = SourceStamp::checked(&path, target.as_deref(), started)?;
        files.push((path, current));
    }
    if SourceStamp::read(entry)?.as_ref() != Some(&selected) {
        return Err(Halt::changed());
    }
    let target = selected.target.clone();
    files.push((entry.to_owned(), Some(selected)));
    Ok((
        described,
        Sources {
            selected: target,
            files,
        },
    ))
}

struct CompilerChild {
    child: Child,
    reaped: bool,
}

impl Drop for CompilerChild {
    fn drop(&mut self) {
        if !self.reaped {
            unsafe { libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }
}

impl CompilerChild {
    fn spawn(process: &mut Command) -> Result<Self, Halt> {
        let child = process
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(super::not_started)?;
        Ok(Self {
            child,
            reaped: false,
        })
    }

    async fn finish(
        mut self,
        cancelled: impl Future<Output = ()>,
        deadline: Instant,
    ) -> Result<String, Halt> {
        let stdout =
            ChildStdout::from_std(self.child.stdout.take().unwrap()).map_err(super::not_started)?;
        let stderr =
            ChildStderr::from_std(self.child.stderr.take().unwrap()).map_err(super::not_started)?;
        let mut exited = signal(SignalKind::child()).map_err(super::not_started)?;
        tokio::select! {
            biased;
            () = cancelled => Err(Halt::Stopped),
            () = tokio::time::sleep_until(deadline.into()) => Err(Halt::Failed(format!(
                "The Skua compiler didn't finish within {} seconds.",
                COMPILE_TIMEOUT.as_secs()
            ))),
            result = async {
                let (stdout, stderr) = tokio::try_join!(drain(stdout), drain(stderr))?;
                loop {
                    if let Some(status) = self.child.try_wait().map_err(|error| {
                        Halt::Failed(format!("Lost track of the Skua compiler: {error}."))
                    })? {
                        self.reaped = true;
                        return if status.success() {
                            Ok(stdout)
                        } else {
                            Err(super::startup_failure(status, &stderr))
                        };
                    }
                    exited.recv().await.ok_or_else(|| Halt::Failed("Lost track of the Skua compiler.".into()))?;
                }
            } => result,
        }
    }
}

async fn drain(pipe: impl AsyncRead + Unpin) -> Result<String, Halt> {
    let mut bytes = Vec::new();
    let n = pipe
        .take(MAX_PIPE_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "couldn't read Skua compiler output");
            Halt::Failed("Couldn't read the Skua compiler's output. Try again.".into())
        })?;
    if n as u64 > MAX_PIPE_BYTES {
        return Err(Halt::Failed(
            "The Skua compiler produced too much output.".into(),
        ));
    }
    Ok(String::from_utf8(bytes).unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Printed {
    Ok(Raw),
    Error(Failure),
}

#[derive(Deserialize)]
struct Raw {
    assembly: PathBuf,
    core: Option<PathBuf>,
    class: String,
    #[serde(default)]
    outputs: BTreeMap<PathBuf, String>,
    #[serde(default)]
    sources: BTreeMap<PathBuf, Option<PathBuf>>,
    #[serde(rename = "sourceHashes")]
    source_hashes: Option<BTreeMap<PathBuf, String>>,
    options: RawOptions,
}

#[derive(Deserialize)]
struct RawOptions {
    fields: Vec<RawField>,
    unread: Option<String>,
}

#[derive(Deserialize)]
struct RawField {
    key: String,
    group: Option<String>,
    label: String,
    description: Option<String>,
    kind: RawKind,
    default: Json,
    #[serde(default)]
    options: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum RawKind {
    Boolean,
    Text,
    Integer,
    Number,
    Select,
}

#[derive(Deserialize)]
struct Failure {
    message: String,
    #[serde(default)]
    diagnostics: Vec<Diagnostic>,
}

#[derive(Deserialize)]
struct Diagnostic {
    file: String,
    line: u32,
    column: u32,
    message: String,
}

fn parse(stdout: &str) -> Result<Compiled, String> {
    let line = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| format!("The Skua compiler didn't say what happened. {REPAIR}"))?;
    let printed: Printed = serde_json::from_str(line).map_err(|error| {
        format!("The Skua compiler said something Mira can't read: {error}. {REPAIR}")
    })?;
    let raw = match printed {
        Printed::Ok(raw) => raw,
        Printed::Error(failure) => return Err(explain(failure)),
    };
    let fields = raw
        .options
        .fields
        .into_iter()
        .map(field)
        .collect::<Result<_, _>>()?;
    Ok(Compiled {
        assembly: raw.assembly,
        core: raw.core,
        class: raw.class,
        outputs: raw.outputs,
        sources: raw.sources,
        source_hashes: raw.source_hashes,
        definition: Definition::new(fields),
        unread: raw.options.unread,
    })
}

fn field(raw: RawField) -> Result<InputField, String> {
    let number = |integer| InputKind::Number {
        integer,
        min: None,
        max: None,
        default: Some(raw.default.as_f64().unwrap_or_default()),
    };
    let kind = match raw.kind {
        RawKind::Boolean => InputKind::Boolean {
            default: raw.default.as_bool().unwrap_or_default(),
        },
        RawKind::Text => InputKind::Text {
            required: false,
            default: raw.default.as_str().unwrap_or_default().to_owned(),
        },
        RawKind::Integer => number(true),
        RawKind::Number => number(false),
        RawKind::Select if raw.options.is_empty() => {
            return Err(format!("The Skua option {} has no choices.", raw.label));
        }
        RawKind::Select => InputKind::Select {
            default: raw
                .default
                .as_str()
                .filter(|default| raw.options.iter().any(|option| option == default))
                .or(raw.options.first().map(String::as_str))
                .map(str::to_owned),
            options: raw.options,
        },
    };
    Ok(InputField {
        key: raw.key,
        group: raw.group,
        label: raw.label,
        description: raw.description,
        kind,
    })
}

fn explain(failure: Failure) -> String {
    let mut message = failure.message;
    for diagnostic in failure.diagnostics.iter().take(LISTED_DIAGNOSTICS) {
        message.push_str(&format!(
            "\n{}:{}:{}: {}",
            diagnostic.file, diagnostic.line, diagnostic.column, diagnostic.message
        ));
    }
    let more = failure.diagnostics.len().saturating_sub(LISTED_DIAGNOSTICS);
    if more > 0 {
        message.push_str(&format!("\n…and {more} more"));
    }
    message
}

#[cfg(test)]
mod tests {
    use std::{
        future::{pending, poll_fn},
        sync::mpsc,
        task::Poll,
    };

    use tokio::sync::{Notify, oneshot};

    use super::*;

    #[tokio::test]
    async fn compiler_turns_are_fifo_and_skip_cancelled_callers() {
        static COMPILER: Compiler<&str> = Compiler::new();
        let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(Notify::new());
        let enqueue = |name| {
            let started = started.clone();
            let release = release.clone();
            COMPILER
                .submit(name, move |_| {
                    started.send(name).unwrap();
                    if name == "active" {
                        futures::executor::block_on(release.notified());
                    }
                    Err(Halt::changed())
                })
                .unwrap()
        };
        let active = tokio::spawn(wait(enqueue("active"), pending()));
        assert_eq!(starts.recv().await, Some("active"));
        let stop = Arc::new(Notify::new());
        let cancelled = tokio::spawn(wait(enqueue("cancelled"), stop.clone().notified_owned()));
        let (checked, mut checks) = tokio::sync::mpsc::unbounded_channel();
        let next = tokio::spawn(wait(
            enqueue("next"),
            poll_fn(move |_| {
                checked.send(()).unwrap();
                Poll::Pending
            }),
        ));
        let last = tokio::spawn(wait(enqueue("last"), pending()));
        assert_eq!(checks.recv().await, Some(()));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), checks.recv())
                .await
                .is_err()
        );
        stop.notify_one();
        assert_eq!(cancelled.await.unwrap(), Err(Halt::Stopped));
        assert!(starts.try_recv().is_err());
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            assert_eq!(active.await.unwrap(), Err(Halt::changed()));
            assert_eq!(next.await.unwrap(), Err(Halt::changed()));
            assert_eq!(last.await.unwrap(), Err(Halt::changed()));
        })
        .await
        .unwrap();
        assert_eq!(starts.try_recv(), Ok("next"));
        assert_eq!(starts.try_recv(), Ok("last"));
        assert!(starts.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_shared_build_advances_while_its_first_caller_is_inside_poll_and_cancels() {
        static COMPILER: Compiler<&str> = Compiler::new();
        let release = Arc::new(Notify::new());
        let active = COMPILER
            .submit("active", {
                let release = release.clone();
                move |_| {
                    futures::executor::block_on(release.notified());
                    Err(Halt::changed())
                }
            })
            .unwrap();
        let finish = Arc::new(Notify::new());
        let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
        let enqueue = || {
            let started = started.clone();
            let finish = finish.clone();
            COMPILER
                .submit("shared", move |_| {
                    started.send(()).unwrap();
                    futures::executor::block_on(finish.notified());
                    Err(Halt::changed())
                })
                .unwrap()
        };
        let stop = Arc::new(Notify::new());
        let (entered, paused) = oneshot::channel();
        let (resume, proceed) = mpsc::channel();
        let first = wait(enqueue(), stop.clone().notified_owned());
        let first = tokio::task::spawn_blocking(move || {
            let mut first = std::pin::pin!(first);
            let mut entered = Some(entered);
            futures::executor::block_on(poll_fn(|cx| {
                let result = first.as_mut().poll(cx);
                if let Some(entered) = entered.take() {
                    assert!(result.is_pending());
                    entered.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                result
            }))
        });
        paused.await.unwrap();
        release.notify_one();
        assert_eq!(wait(active, pending()).await, Err(Halt::changed()));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), starts.recv())
                .await
                .unwrap(),
            Some(())
        );
        let (joined, waiting) = oneshot::channel();
        let second = tokio::spawn(wait(enqueue(), async {
            joined.send(()).unwrap();
            pending().await
        }));
        waiting.await.unwrap();
        stop.notify_one();
        resume.send(()).unwrap();
        assert_eq!(first.await.unwrap(), Err(Halt::Stopped));
        finish.notify_one();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), second)
                .await
                .unwrap()
                .unwrap(),
            Err(Halt::changed())
        );
        assert!(starts.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_panicking_compiler_releases_its_turn() {
        static COMPILER: Compiler<&str> = Compiler::new();
        let failed = COMPILER
            .submit("failed", |_| panic!("compiler panic"))
            .unwrap();
        let next = COMPILER.submit("next", |_| Err(Halt::changed())).unwrap();
        assert!(
            matches!(wait(failed, pending()).await, Err(Halt::Failed(message)) if message.contains("unexpectedly"))
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), wait(next, pending()))
                .await
                .unwrap(),
            Err(Halt::changed())
        );
    }

    #[test]
    fn compiler_output_becomes_an_entry_and_its_inputs() {
        let compiled = parse(concat!(
            "warming up\n",
            r#"{"ok":{"assembly":"/c/e.dll","core":"/c/core.dll","class":"FreeDailyBoost","options":{"configure":true,"fields":["#,
            r#"{"key":"Collect","group":null,"label":"Collect","description":"Pick it up","kind":"boolean","default":true},"#,
            r#"{"key":"Select:Sword","group":"Select","label":"Sword","description":null,"kind":"boolean","default":false},"#,
            r#"{"key":"Name","group":null,"label":"Name","description":null,"kind":"text","default":null},"#,
            r#"{"key":"Count","group":null,"label":"Count","description":null,"kind":"integer","default":3},"#,
            r#"{"key":"Mode","group":null,"label":"Mode","description":null,"kind":"select","default":"Gone","options":["Solo Mode","Farm Mode"]}"#,
            "]}}}\n"
        ))
        .unwrap();
        assert_eq!(compiled.unread, None);
        assert!(compiled.has_inputs());
        let unread = parse(
            r#"{"ok":{"assembly":"/c/e.dll","core":null,"class":"Lich","options":{"fields":[],"unread":"Object reference not set"}}}"#,
        )
        .unwrap();
        assert!(!unread.has_inputs());
        assert_eq!(unread.unread.as_deref(), Some("Object reference not set"));
        assert_eq!(compiled.assembly, PathBuf::from("/c/e.dll"));
        assert_eq!(compiled.core, Some(PathBuf::from("/c/core.dll")));
        assert_eq!(compiled.class, "FreeDailyBoost");
        let fields = compiled.definition.fields();
        let kinds: Vec<(&str, Option<&str>, &InputKind)> = fields
            .iter()
            .map(|field| (field.key.as_str(), field.group.as_deref(), &field.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("Collect", None, &InputKind::Boolean { default: true }),
                (
                    "Select:Sword",
                    Some("Select"),
                    &InputKind::Boolean { default: false }
                ),
                (
                    "Name",
                    None,
                    &InputKind::Text {
                        required: false,
                        default: String::new()
                    }
                ),
                (
                    "Count",
                    None,
                    &InputKind::Number {
                        integer: true,
                        min: None,
                        max: None,
                        default: Some(3.0)
                    }
                ),
                (
                    "Mode",
                    None,
                    &InputKind::Select {
                        options: vec!["Solo Mode".into(), "Farm Mode".into()],
                        default: Some("Solo Mode".into())
                    }
                ),
            ]
        );
        assert_eq!(
            compiled.definition.resolve(&serde_json::Map::new()),
            Ok(serde_json::from_str(
                r#"{"Collect":true,"Select:Sword":false,"Name":"","Count":3,"Mode":"Solo Mode"}"#
            )
            .unwrap())
        );
    }

    #[test]
    fn a_script_compiles_against_the_nearest_folder_with_core_bots_or_the_package() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-skua-locate-{:x}", u64::from_ne_bytes(random)));
        let package = temp.join("skua/Scripts");
        let clone = temp.join("dev/Scripts");
        for folder in [&package, &clone] {
            std::fs::create_dir_all(folder.join("Farm")).unwrap();
            std::fs::write(folder.join("CoreBots.cs"), "").unwrap();
        }
        let mine = temp.join("mine/Gold.cs");
        assert_eq!(
            locate(&package.join("Farm/GoldFarm.cs"), &package),
            (package.as_path(), Path::new("Farm/GoldFarm.cs"))
        );
        assert_eq!(
            locate(&clone.join("Farm/GoldFarm.cs"), &package),
            (clone.as_path(), Path::new("Farm/GoldFarm.cs"))
        );
        assert_eq!(locate(&mine, &package), (package.as_path(), mine.as_path()));
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn warm_launch_checks_sources_outputs_and_each_callers_cancellation() {
        use crate::scripting::fake_skua_runner;
        use std::{env, os::unix::fs::symlink, process::Command as Process};
        const CHILD: &str = "MIRA_TEST_COMPILE_CACHE";
        let Some(root) = env::var_os(CHILD) else {
            let root = fs::canonicalize(env::temp_dir())
                .unwrap()
                .join(format!("mira-compile-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            let status = Process::new(env::current_exe().unwrap())
                .args(["--exact", thread::current().name().unwrap()])
                .env(CHILD, &root)
                .env("PATH", &root)
                .status()
                .unwrap();
            fs::remove_dir_all(root).unwrap();
            assert!(status.success());
            return;
        };
        let root = PathBuf::from(root);
        let resources = root.join("Resources");
        let bundle = resources.join("skua");
        fake_skua_runner(
            &resources,
            r#"#!/bin/sh
set -eu
[ "$1" = compile ]
echo "$MIRA_SKUA_COMPILER_ID" >> "$MIRA_SKUA_DIR/starts"
while [ ! -f "$MIRA_SKUA_DIR/release" ]; do /bin/sleep .01; done
/bin/mkdir -p "$5/entry" "$5/core"
outputs=
digest=dc51b8c96c2d745df3bd5590d990230a482fd247123599548e0632fdbf97fc22
for file in entry/Entry.dll entry/Entry.pdb entry/class.txt entry/options.json entry/options.json.sha256 core/SkuaCore.dll core/SkuaCore.pdb entry/build.sha256 core/build.sha256; do
    echo ok > "$5/$file"
    outputs="${outputs:+$outputs,}\"$5/$file\":\"$digest\""
done
if [ -f "$MIRA_SKUA_DIR/replace" ]; then
    echo replaced > "$5/entry/Entry.dll"
fi
hash() {
    digest=$(/usr/bin/openssl dgst -sha256 < "$1")
    echo "${digest##* }"
}
helper=$(/bin/realpath "$3/Sub/Helper.cs")
farms=null
hashes="\"$3/$7\":\"$(hash "$3/$7")\",\"$3/Sub/Helper.cs\":\"$(hash "$helper")\""
if [ -f "$3/CoreFarms.cs" ]; then
    farms=\"$(/bin/realpath "$3/CoreFarms.cs")\"
    hashes="$hashes,\"$3/CoreFarms.cs\":\"$(hash "$3/CoreFarms.cs")\""
fi
read -r count < "$helper"
if [ -d "$3/Next" ]; then
    /bin/mv "$3/Sub" "$3/Old"
    /bin/mv "$3/Next" "$3/Sub"
fi
/bin/cat <<JSON
{"ok":{"assembly":"$5/entry/Entry.dll","core":"$5/core/SkuaCore.dll","class":"Probe","outputs":{$outputs},"sources":{"$3/$7":"$(/bin/realpath "$3/$7")","$3/Sub/Helper.cs":"$helper","$3/CoreFarms.cs":$farms},"sourceHashes":{$hashes},"options":{"fields":[{"key":"N","kind":"integer","label":"Count","default":$count}]}}}
JSON
"#,
        );
        super::super::init(
            crate::packages::dotnet::init(
                &resources,
                root.join("private"),
                Default::default(),
                Default::default(),
            ),
            root.clone(),
            root.join("packages"),
            root.join("cache"),
        );
        let scripts = root.join("Scripts");
        fs::create_dir_all(scripts.join("Sub")).unwrap();
        let entry = scripts.join("Probe.cs");
        fs::write(&entry, "//cs_include Sub/Helper.cs").unwrap();
        fs::write(scripts.join("CoreBots.cs"), "").unwrap();
        let helper = scripts.join("Sub/Helper.cs");
        fs::write(&helper, "1\n").unwrap();
        let starts = || {
            fs::read_to_string(root.join("starts"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let stop = Notify::new();
        let cancel = Notify::new();
        let (done, finished) = mpsc::channel();
        let (ready, joined) = mpsc::channel();
        let reserve =
            || Arc::new(SkuaScripts::acquire(&root, &root.join("packages"), &entry).unwrap());
        let job = request(&entry, || false).unwrap();
        let other = request(&scripts.join("Waiting.cs"), || false).unwrap();
        let (queued, queue) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| {
                let _ = done.send(compile(&entry, Discovery::Automatic, stop.notified()));
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while starts() == 0 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            let second = shared(&job, &reserve()).unwrap();
            scope.spawn(|| {
                let waiting = wait(shared(&other, &reserve()).unwrap(), async {
                    ready.send(()).unwrap();
                    cancel.notified().await;
                });
                let _ = queued.send(futures::executor::block_on(waiting));
            });
            joined.recv_timeout(Duration::from_secs(5)).unwrap();
            stop.notify_one();
            cancel.notify_one();
            let stopped = finished.recv_timeout(Duration::from_secs(2));
            let waiting = queue.recv_timeout(Duration::from_secs(2));
            fs::write(root.join("release"), "").unwrap();
            assert!(matches!(stopped, Ok(Err(Halt::Stopped))));
            assert!(matches!(waiting, Ok(Err(Halt::Stopped))));
            assert_eq!(
                futures::executor::block_on(wait(second, pending()))
                    .unwrap()
                    .class,
                "Probe"
            );
        });
        let check = |expected: usize, count: i32| {
            let (runner, compiled, _files) =
                compile(&entry, Discovery::Explicit, pending()).unwrap();
            let values = compiled
                .definition
                .resolve(&serde_json::Map::new())
                .unwrap();
            assert_eq!(values["N"], count);
            assert_eq!(starts(), expected);
            (runner, compiled)
        };
        check(1, 1);
        let home = fs::File::open(&root).unwrap();
        let (_, _, reservation) = compile(&entry, Discovery::Explicit, pending()).unwrap();
        assert!(matches!(home.try_lock(), Err(fs::TryLockError::WouldBlock)));
        drop(reservation);
        home.try_lock().unwrap();
        home.unlock().unwrap();
        assert_eq!(starts(), 1);
        fs::write(scripts.join("Unrelated.cs"), "").unwrap();
        check(1, 1);
        fs::write(&helper, "2\n").unwrap();
        check(2, 2);
        let target = root.join("Other.cs");
        fs::write(&target, "3\n").unwrap();
        fs::remove_file(&helper).unwrap();
        symlink(&target, &helper).unwrap();
        check(3, 3);
        fs::write(scripts.join("CoreFarms.cs"), "").unwrap();
        check(4, 3);
        fs::write(&entry, "//changed").unwrap();
        let (_, compiled) = check(5, 3);
        fs::remove_file(compiled.core.unwrap()).unwrap();
        check(6, 3);
        fs::write(compiled.assembly, "damaged").unwrap();
        check(7, 3);
        let finder = bundle.join(".DS_Store");
        fs::write(&finder, "created").unwrap();
        check(7, 3);
        fs::remove_file(finder).unwrap();
        check(7, 3);
        for (index, file) in [
            "Mira.Skua.Protocol.dll",
            "Mira.Skua.Api.dll",
            "Microsoft.CodeAnalysis.CSharp.dll",
            "Skua.Core.Models.dll",
            "Mira.Skua.runtimeconfig.json",
            "Mira.Skua.Bot.dll",
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(bundle.join(file), "updated").unwrap();
            check(8 + index, 3);
            check(8 + index, 3);
        }

        let replace = root.join("replace");
        fs::write(&replace, "").unwrap();
        fs::write(&target, "7\n").unwrap();
        assert!(
            matches!(compile(&entry, Discovery::Explicit, pending()), Err(error) if error == Halt::changed())
        );
        fs::remove_file(replace).unwrap();
        check(15, 7);
        check(15, 7);
        fs::File::open(&target)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        check(16, 7);
        check(16, 7);

        let previous = root.join("previous");
        fs::rename(&scripts, &previous).unwrap();
        fs::create_dir_all(scripts.join("Sub")).unwrap();
        for name in ["Probe.cs", "CoreBots.cs", "CoreFarms.cs"] {
            fs::copy(previous.join(name), scripts.join(name)).unwrap();
        }
        symlink(&target, &helper).unwrap();
        check(17, 7);
        check(17, 7);
        let starts = fs::read_to_string(root.join("starts")).unwrap();
        let mut compilers = starts.lines().rev();
        assert_eq!(compilers.next(), compilers.next());

        fs::remove_file(&helper).unwrap();
        fs::copy(&target, &helper).unwrap();
        check(18, 7);
        fs::create_dir(scripts.join("Next")).unwrap();
        fs::write(scripts.join("Next/Helper.cs"), "8\n").unwrap();
        fs::write(&entry, "//edit").unwrap();
        assert!(
            matches!(compile(&entry, Discovery::Explicit, pending()), Err(error) if error == Halt::changed())
        );
        check(20, 8);
        check(20, 8);
        let host = bundle.join("Mira.Skua.dll");
        let script = fs::read_to_string(&host).unwrap();
        fs::write(
            host,
            script.replace(r#"read -r count < "$helper""#, "count=9"),
        )
        .unwrap();
        check(21, 9);
        check(21, 9);
        let starts = fs::read_to_string(root.join("starts")).unwrap();
        let mut compilers = starts.lines().rev();
        assert_ne!(compilers.next(), compilers.next());
    }

    #[test]
    #[ignore = "needs scripts/build-skua"]
    fn only_scripts_outside_a_copied_package_use_and_follow_the_installed_one() {
        use std::{env, process::Command as Process};
        const CHILD: &str = "MIRA_TEST_PACKAGED_INCLUDE";
        let Some(home) = env::var_os(CHILD).map(PathBuf::from) else {
            let home = tempfile::tempdir().unwrap();
            let status = Process::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", thread::current().name().unwrap()])
                .env(CHILD, home.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        };
        super::super::init(
            crate::packages::dotnet::init(
                &env::current_dir().unwrap().join("target/Resources"),
                home.join("private"),
                Default::default(),
                Default::default(),
            ),
            home.clone(),
            home.join("packages"),
            home.join("cache"),
        );
        let write = |path: &str, text: &str| {
            let path = home.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        };
        let helper =
            |count| format!("public static class Shared {{ public const int Count = {count}; }}");
        write("Scripts/UltrasLW/Shared.cs", &helper(1));
        let probe = r#"//cs_include Scripts/UltrasLW/shared.cs
public class Probe {
    public List<IOption> Options = [new Option<int>("N", "N", "", Shared.Count)];
    public void ScriptMain(IScriptInterface bot) {}
}"#;
        let entry = write("Scripts/Probe.cs", probe);
        let copy = write("Scripts/UltrasLW/Probe.cs", probe);
        let compiles = |entry: &Path, count: i32| {
            let warm = || request(entry, || false).unwrap().load().is_some();
            assert!(!warm());
            let (_, compiled, _files) = compile(entry, Discovery::Explicit, pending()).unwrap();
            assert!(compiled.sources.contains_key(entry));
            let values = compiled
                .definition
                .resolve(&serde_json::Map::new())
                .unwrap();
            assert_eq!(values["N"], count);
            assert!(warm());
        };
        compiles(&entry, 1);
        write("UltrasLW/Shared.cs", &helper(2));
        write("UltrasLW/Probe.cs", "");
        compiles(&entry, 2);
        compiles(&copy, 1);
        write("UltrasLW/Shared.cs", &helper(3));
        compiles(&entry, 3);
        fs::remove_dir_all(home.join("UltrasLW")).unwrap();
        write("UltrasLW", "");
        compiles(&entry, 1);
        fs::remove_file(home.join("UltrasLW")).unwrap();
        write("UltrasLW/Shared.cs", &helper(4));
        compiles(&entry, 4);
    }

    fn assert_reaped(pid: u32) {
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    fn shutdown_with_deadline(compiler: &'static Compiler<&'static str>) {
        let (done, drained) = mpsc::channel();
        thread::spawn(move || {
            compiler.shutdown();
            let _ = done.send(());
        });
        drained.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn shutdown_skips_a_stalled_cache_read_and_prevents_a_late_spawn() {
        static COMPILER: Compiler<&str> = Compiler::new();
        let (started, reading) = mpsc::channel();
        let (attempt, result) = mpsc::channel();
        let resume = Arc::new(Notify::new());
        let active = COMPILER
            .submit("active", {
                let resume = resume.clone();
                move |reply| {
                    started.send(()).unwrap();
                    futures::executor::block_on(resume.notified());
                    let child = COMPILER.run_child(reply, || Err(Halt::changed()));
                    attempt.send(child).unwrap();
                    Err(Halt::changed())
                }
            })
            .unwrap();
        reading.recv_timeout(Duration::from_secs(2)).unwrap();
        shutdown_with_deadline(&COMPILER);
        resume.notify_one();
        assert_eq!(
            result.recv_timeout(Duration::from_secs(2)).unwrap(),
            Err(Halt::Stopped)
        );
        assert_eq!(
            futures::executor::block_on(wait(active, pending())),
            Err(Halt::Stopped)
        );
    }

    #[test]
    fn shutdown_reaps_the_compiler_and_rejects_pending_and_late_builds() {
        static COMPILER: Compiler<&str> = Compiler::new();
        let (started, pid) = mpsc::channel();
        let active = COMPILER
            .submit("active", move |reply| {
                COMPILER.run_child(reply, || {
                    let child = CompilerChild::spawn(Command::new("/bin/sleep").arg("30"))?;
                    started.send(child.child.id()).unwrap();
                    Ok(child)
                })?;
                Err(Halt::changed())
            })
            .unwrap();
        let pid = pid.recv_timeout(Duration::from_secs(2)).unwrap();
        let queued = COMPILER
            .submit("queued", |_| panic!("started during shutdown"))
            .unwrap();
        shutdown_with_deadline(&COMPILER);
        assert_reaped(pid);
        for build in [active, queued] {
            assert_eq!(
                futures::executor::block_on(wait(build, pending())),
                Err(Halt::Stopped)
            );
        }
        assert!(matches!(
            COMPILER.submit("late", |_| unreachable!()),
            Err(Halt::Stopped)
        ));
    }

    #[tokio::test]
    async fn the_last_caller_leaving_reaps_a_silent_compiler_before_handoff() {
        static COMPILER: Compiler<&str> = Compiler::new();
        let (checked, mut checks) = tokio::sync::mpsc::unbounded_channel();
        let active = COMPILER
            .submit("active", move |reply| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let child = CompilerChild::spawn(Command::new("/bin/sleep").arg("30"))?;
                let pid = child.child.id();
                let mut closed = std::pin::pin!(reply.closed());
                let stopped = poll_fn(|cx| {
                    checked.send(pid).unwrap();
                    closed.as_mut().poll(cx)
                });
                runtime.block_on(child.finish(stopped, Instant::now() + COMPILE_TIMEOUT))?;
                Err(Halt::changed())
            })
            .unwrap();
        let stop = Arc::new(Notify::new());
        let active = tokio::spawn(wait(active, stop.clone().notified_owned()));
        let pid = checks.recv().await.unwrap();
        let next = COMPILER
            .submit("next", move |_| {
                assert_reaped(pid);
                Err(Halt::changed())
            })
            .unwrap();
        let next = tokio::spawn(wait(next, pending()));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), checks.recv())
                .await
                .is_err()
        );
        stop.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            assert_eq!(active.await.unwrap(), Err(Halt::Stopped));
            assert_eq!(next.await.unwrap(), Err(Halt::changed()));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn excessive_compiler_output_stops_the_process_before_the_deadline() {
        for redirect in ["", ">&2"] {
            let child = CompilerChild::spawn(Command::new("/bin/sh").args([
                "-c",
                &format!(
                    "/usr/bin/head -c {} /dev/zero {redirect}; exec /bin/sleep 30",
                    MAX_PIPE_BYTES + 1
                ),
            ]))
            .unwrap();
            let pid = child.child.id();
            let deadline = Instant::now() + Duration::from_secs(3);
            let halt = child.finish(pending(), deadline).await;
            assert!(matches!(halt, Err(Halt::Failed(_))), "{halt:?}");
            assert!(Instant::now() < deadline);
            assert_reaped(pid);
        }
    }

    #[tokio::test]
    async fn a_compiler_that_never_finishes_is_killed_at_the_deadline() {
        let child = CompilerChild::spawn(Command::new("/bin/sleep").arg("30")).unwrap();
        let pid = child.child.id();
        let started = Instant::now();
        let halt = child
            .finish(pending(), started + Duration::from_millis(100))
            .await;
        assert!(matches!(halt, Err(Halt::Failed(_))), "{halt:?}");
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_reaped(pid);
    }

    #[test]
    fn compile_errors_name_the_file_and_line() {
        let diagnostics: Vec<String> = (1..=10)
            .map(|line| {
                format!(r#"{{"file":"CoreBots.cs","line":{line},"column":2,"message":"bad"}}"#)
            })
            .collect();
        let printed = format!(
            r#"{{"error":{{"message":"Couldn't compile Dailies/X.cs","diagnostics":[{}]}}}}"#,
            diagnostics.join(",")
        );
        let message = parse(&printed).unwrap_err();
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(lines.first(), Some(&"Couldn't compile Dailies/X.cs"));
        assert_eq!(lines.get(1), Some(&"CoreBots.cs:1:2: bad"));
        assert_eq!(lines.len(), 1 + LISTED_DIAGNOSTICS + 1);
        assert_eq!(lines.last(), Some(&"…and 2 more"));
        assert!(parse("").is_err());
        assert!(parse("not json").is_err());
    }
}
