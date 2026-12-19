mod cache;
pub(super) use cache::compiler_id;

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Read},
    os::unix::{fs::MetadataExt as _, process::CommandExt as _},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, TryLockError, Weak, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use serde::Deserialize;
use serde_json::Value as Json;

use super::{
    super::inputs::{Definition, Field, Kind},
    REPAIR, Runner,
};
use crate::packages::{SKUA_FOLDER, SkuaScripts};

const POLL: Duration = Duration::from_millis(25);
const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_PIPE_BYTES: u64 = 8 << 20;
const LISTED_DIAGNOSTICS: usize = 8;

static COMPILING: Mutex<()> = Mutex::new(());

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
        Self::Failed("The script changed. Load its options again.".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Discovery {
    Installed([u8; 32]),
    Explicit,
}

struct Pending {
    discovery: Discovery,
    request: cache::Request,
    callers: Weak<()>,
    replies: Vec<mpsc::Sender<Result<Compiled, Halt>>>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

pub(super) fn compile(
    entry: &Path,
    discovery: Discovery,
    stopped: &dyn Fn() -> bool,
) -> Result<(Runner, Compiled, Arc<SkuaScripts>), Halt> {
    if stopped() {
        return Err(Halt::Stopped);
    }
    let setup = super::setup()?;
    if !setup.bundle.join(super::HOST).is_file() {
        return Err(Halt::unavailable());
    }
    setup
        .runtime
        .wait(discovery == Discovery::Explicit, stopped)?;
    // Even an external entry can read managed data through ClientFileSources at run time.
    let files = SkuaScripts::acquire(&setup.home, &setup.packages, entry)
        .map_err(|error| Halt::Failed(format!("Couldn’t open Skua scripts: {error}")))?;
    let files = Arc::new(files);
    let request = request(entry, stopped)?;
    if discovery != Discovery::Explicit && request.root != setup.home.join(SKUA_FOLDER) {
        return Err(Halt::changed());
    }
    let compiled = match request.load() {
        Some(compiled) => compiled,
        None => shared(&request, discovery, &files, stopped)?,
    };
    if stopped() {
        return Err(Halt::Stopped);
    }
    Ok((request.runner, compiled, files))
}

fn request(entry: &Path, stopped: &dyn Fn() -> bool) -> Result<cache::Request, Halt> {
    let setup = super::setup()?;
    let scripts = setup.home.join(SKUA_FOLDER);
    let (root, _) = locate(entry, &scripts);
    let identity = compiler_id(&setup.bundle)?;
    if stopped() {
        return Err(Halt::Stopped);
    }
    let cache = setup.cache.join("compiled");
    let runner = Runner {
        bundle: &setup.bundle,
        dotnet: &setup.runtime.executable,
        home: &setup.home,
        identity,
    };
    cache::Request::new(entry, root, cache, runner)
}

fn shared(
    job: &cache::Request,
    discovery: Discovery,
    files: &Arc<SkuaScripts>,
    stopped: &dyn Fn() -> bool,
) -> Result<Compiled, Halt> {
    let (send, receive) = mpsc::channel();
    let mut pending = PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _caller = if let Some((caller, flight)) = pending
        .iter_mut()
        .filter(|flight| flight.request == *job && flight.discovery == discovery)
        .find_map(|flight| Some((flight.callers.upgrade()?, flight)))
    {
        flight.replies.push(send);
        caller
    } else {
        let caller = Arc::new(());
        let callers = Arc::downgrade(&caller);
        let request = job.clone();
        // The last caller may cancel before the compiler process has exited.
        let reservation = Arc::clone(files);
        thread::Builder::new()
            .spawn(move || {
                let result = panic::catch_unwind(AssertUnwindSafe(|| {
                    build(&request, discovery, &|| callers.strong_count() == 0)
                }));
                drop(reservation);
                let mut pending = PENDING
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let index = pending
                    .iter()
                    .position(|flight| flight.callers.ptr_eq(&callers))
                    .unwrap();
                let flight = pending.swap_remove(index);
                drop(pending);
                if let Ok(result) = result {
                    for reply in flight.replies {
                        let _ = reply.send(result.clone());
                    }
                }
            })
            .map_err(|error| Halt::Failed(format!("Couldn't start compilation: {error}.")))?;
        pending.push(Pending {
            discovery,
            request: job.clone(),
            callers: Arc::downgrade(&caller),
            replies: vec![send],
        });
        caller
    };
    drop(pending);
    while !stopped() {
        match receive.recv_timeout(POLL) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Halt::Failed(
                    "The Skua compiler stopped unexpectedly.".into(),
                ));
            }
        }
    }
    Err(Halt::Stopped)
}

fn build(
    job: &cache::Request,
    discovery: Discovery,
    stopped: &dyn Fn() -> bool,
) -> Result<Compiled, Halt> {
    let _turn = loop {
        if stopped() {
            return Err(Halt::Stopped);
        }
        match COMPILING.try_lock() {
            Ok(guard) => break guard,
            Err(TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => thread::sleep(POLL),
        }
    };
    if let Some(compiled) = job.load() {
        return Ok(compiled);
    }
    let started = SystemTime::now();
    let runner = &job.runner;
    let entry = job.entry.strip_prefix(&job.root).unwrap_or(&job.entry);
    let mut process = runner.command();
    match discovery {
        Discovery::Explicit => process.arg("compile"),
        Discovery::Installed(hash) => {
            process.args(["compile-installed", "--receipt", &hex::encode(hash)])
        }
    };
    process
        .process_group(0)
        .env("MIRA_SKUA_COMPILER_ID", &runner.identity)
        .arg("--scripts")
        .arg(&job.root)
        .arg("--cache")
        .arg(&job.cache)
        .arg("--entry")
        .arg(entry)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stopped() {
        return Err(Halt::Stopped);
    }
    let mut child = process.spawn().map_err(super::not_started)?;
    let stdout = finish(&mut child, stopped, Instant::now() + TIMEOUT)?;
    let output = stdout.trim_end().lines().next_back().unwrap_or_default();
    let compiled = parse(output).map_err(Halt::Failed)?;
    if &request(&job.entry, stopped)? != job {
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
        let target = match fs::canonicalize(path) {
            Ok(target) => target,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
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
    stopped: &dyn Fn() -> bool,
) -> Result<(Described, Sources), Halt> {
    if stopped() {
        return Err(Halt::Stopped);
    }
    let started = SystemTime::now();
    let selected = SourceStamp::read(entry)?.ok_or_else(Halt::changed)?;
    let (_, mut compiled, _reservation) = compile(entry, discovery, stopped)?;
    if stopped() {
        return Err(Halt::Stopped);
    }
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

fn finish(
    child: &mut Child,
    stopped: &dyn Fn() -> bool,
    deadline: Instant,
) -> Result<String, Halt> {
    let (failure, errors) = mpsc::channel();
    let stdout = drain(child.stdout.take(), failure.clone());
    let stderr = drain(child.stderr.take(), failure);
    let halt = loop {
        if stopped() {
            break Halt::Stopped;
        }
        if Instant::now() >= deadline {
            break Halt::Failed(format!(
                "The Skua compiler didn't finish within {} seconds.",
                TIMEOUT.as_secs()
            ));
        }
        match errors.recv_timeout(POLL) {
            Ok(error) => break error,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => (),
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(stdout.join().unwrap_or_default()),
            Ok(Some(status)) => {
                return Err(super::startup_failure(
                    status,
                    &stderr.join().unwrap_or_default(),
                ));
            }
            Ok(None) => thread::sleep(POLL),
            Err(error) => break Halt::Failed(format!("Lost track of the Skua compiler: {error}.")),
        }
    };
    unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
    let _ = child.wait();
    Err(halt)
}

fn drain(
    pipe: Option<impl Read + Send + 'static>,
    failure: mpsc::Sender<Halt>,
) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            match pipe.take(MAX_PIPE_BYTES + 1).read_to_end(&mut bytes) {
                Ok(n) if n as u64 <= MAX_PIPE_BYTES => (),
                Ok(_) => {
                    let _ = failure.send(Halt::Failed(
                        "The Skua compiler produced too much output.".into(),
                    ));
                }
                Err(error) => {
                    tracing::warn!(%error, "couldn't read Skua compiler output");
                    let _ = failure.send(Halt::Failed(
                        "Couldn't read the Skua compiler's output. Try again.".into(),
                    ));
                }
            }
        }
        String::from_utf8(bytes).unwrap_or_default()
    })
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

fn field(raw: RawField) -> Result<Field, String> {
    let number = |integer| Kind::Number {
        integer,
        min: None,
        max: None,
        default: Some(raw.default.as_f64().unwrap_or_default()),
    };
    let kind = match raw.kind {
        RawKind::Boolean => Kind::Boolean {
            default: raw.default.as_bool().unwrap_or_default(),
        },
        RawKind::Text => Kind::Text {
            required: false,
            default: raw.default.as_str().unwrap_or_default().to_owned(),
        },
        RawKind::Integer => number(true),
        RawKind::Number => number(false),
        RawKind::Select if raw.options.is_empty() => {
            return Err(format!("The Skua option {} has no choices.", raw.label));
        }
        RawKind::Select => Kind::Select {
            default: raw
                .default
                .as_str()
                .filter(|default| raw.options.iter().any(|option| option == default))
                .or(raw.options.first().map(String::as_str))
                .map(str::to_owned),
            options: raw.options,
        },
    };
    Ok(Field {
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
    use super::*;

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
        let kinds: Vec<(&str, Option<&str>, &Kind)> = fields
            .iter()
            .map(|field| (field.key.as_str(), field.group.as_deref(), &field.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("Collect", None, &Kind::Boolean { default: true }),
                (
                    "Select:Sword",
                    Some("Select"),
                    &Kind::Boolean { default: false }
                ),
                (
                    "Name",
                    None,
                    &Kind::Text {
                        required: false,
                        default: String::new()
                    }
                ),
                (
                    "Count",
                    None,
                    &Kind::Number {
                        integer: true,
                        min: None,
                        max: None,
                        default: Some(3.0)
                    }
                ),
                (
                    "Mode",
                    None,
                    &Kind::Select {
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
        use std::{
            env,
            os::unix::fs::symlink,
            process::Command as Process,
            sync::atomic::{AtomicBool, Ordering},
        };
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
            Some(resources),
            root.clone(),
            root.join("packages"),
            root.join("cache"),
            root.join("private"),
            Default::default(),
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
        let cancelled = AtomicBool::new(false);
        let (done, finished) = mpsc::channel();
        let (ready, joined) = mpsc::sync_channel(1);
        let reserve =
            || Arc::new(SkuaScripts::acquire(&root, &root.join("packages"), &entry).unwrap());
        let job = request(&entry, &|| false).unwrap();
        let other = request(&scripts.join("Waiting.cs"), &|| false).unwrap();
        let (queued, queue) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| {
                let _ = done.send(compile(&entry, Discovery::Explicit, &|| {
                    cancelled.load(Ordering::Acquire)
                }));
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while starts() == 0 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            scope.spawn(|| {
                let _ = queued.send(shared(&other, Discovery::Explicit, &reserve(), &|| {
                    cancelled.load(Ordering::Acquire)
                }));
            });
            let second = scope.spawn(|| {
                shared(&job, Discovery::Explicit, &reserve(), &|| {
                    let _ = ready.try_send(());
                    false
                })
            });
            joined.recv_timeout(Duration::from_secs(5)).unwrap();
            cancelled.store(true, Ordering::Release);
            let stopped = finished.recv_timeout(Duration::from_secs(2));
            let waiting = queue.recv_timeout(Duration::from_secs(2));
            fs::write(root.join("release"), "").unwrap();
            assert!(matches!(stopped, Ok(Err(Halt::Stopped))));
            assert!(matches!(waiting, Ok(Err(Halt::Stopped))));
            assert_eq!(second.join().unwrap().unwrap().class, "Probe");
        });
        let check = |expected: usize, count: i32| {
            let (runner, compiled, _files) =
                compile(&entry, Discovery::Explicit, &|| false).unwrap();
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
        let (_, _, reservation) = compile(&entry, Discovery::Explicit, &|| false).unwrap();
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
            matches!(compile(&entry, Discovery::Explicit, &|| false), Err(error) if error == Halt::changed())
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
            matches!(compile(&entry, Discovery::Explicit, &|| false), Err(error) if error == Halt::changed())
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
    fn excessive_compiler_output_stops_the_process_before_the_deadline() {
        for redirect in ["", ">&2"] {
            let mut child = std::process::Command::new("/bin/sh")
                .process_group(0)
                .args([
                    "-c",
                    &format!(
                        "/usr/bin/head -c {} /dev/zero {redirect}; exec /bin/sleep 30",
                        MAX_PIPE_BYTES + 1
                    ),
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let halt = finish(&mut child, &|| false, deadline);
            assert!(matches!(halt, Err(Halt::Failed(_))), "{halt:?}");
            assert!(Instant::now() < deadline);
            assert!(child.try_wait().unwrap().is_some());
        }
    }

    #[test]
    fn a_compiler_that_never_finishes_is_killed_at_the_deadline() {
        let mut child = std::process::Command::new("sleep")
            .process_group(0)
            .arg("30")
            .spawn()
            .unwrap();
        let started = Instant::now();
        let halt = finish(&mut child, &|| false, started + Duration::from_millis(100));
        assert!(matches!(halt, Err(Halt::Failed(_))), "{halt:?}");
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(child.try_wait().unwrap().is_some());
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
