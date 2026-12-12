mod cache;
pub(super) use cache::{Stamp, developer_id};

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt as _,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::{Child, ExitStatus, Stdio},
    sync::{Arc, Mutex, Weak, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use serde::Deserialize;
use serde_json::Value as Json;

use super::{
    super::inputs::{Definition, Field, Kind},
    POLL, Runner,
};
use crate::packages::{SKUA_FOLDER, SkuaScripts};

const TIMEOUT: Duration = Duration::from_secs(120);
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
    Failed(String),
}

impl Halt {
    pub(crate) fn changed() -> Self {
        Self::Failed("The script changed. Load its options again.".into())
    }
}

struct Pending {
    request: cache::Request,
    callers: Weak<()>,
    replies: Vec<mpsc::Sender<Result<Compiled, Halt>>>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

pub(super) fn compile(
    entry: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<(Runner, Compiled, Arc<SkuaScripts>), Halt> {
    if stopped() {
        return Err(Halt::Stopped);
    }
    let setup = super::setup().map_err(Halt::Failed)?;
    // Even an external entry can read managed data through ClientFileSources at run time.
    let files = SkuaScripts::acquire(&setup.home, &setup.packages, entry)
        .map_err(|error| Halt::Failed(format!("Couldn’t open Skua scripts: {error}")))?;
    let files = Arc::new(files);
    let request = request(entry, stopped)?;
    let compiled = match request.load() {
        Some(compiled) => compiled,
        None => shared(&request, &files, stopped)?,
    };
    if stopped() {
        return Err(Halt::Stopped);
    }
    Ok((request.runner, compiled, files))
}

fn request(entry: &Path, stopped: &dyn Fn() -> bool) -> Result<cache::Request, Halt> {
    let setup = super::setup().map_err(Halt::Failed)?;
    let scripts = setup.home.join(SKUA_FOLDER);
    let (root, _) = locate(entry, &scripts);
    let runner = setup.select(stopped)?;
    cache::Request::new(entry, root, runner.cache(&setup.cache), runner)
}

fn shared(
    job: &cache::Request,
    files: &Arc<SkuaScripts>,
    stopped: &dyn Fn() -> bool,
) -> Result<Compiled, Halt> {
    let (send, receive) = mpsc::channel();
    let mut pending = PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _caller = if let Some((caller, flight)) = pending
        .iter_mut()
        .filter(|flight| flight.request == *job)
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
                    build(&request, &|| callers.strong_count() == 0)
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

fn build(job: &cache::Request, stopped: &dyn Fn() -> bool) -> Result<Compiled, Halt> {
    let _turn = super::lock_while_running(&COMPILING, stopped).ok_or(Halt::Stopped)?;
    if let Some(compiled) = job.load() {
        return Ok(compiled);
    }
    let started = SystemTime::now();
    let runner = &job.runner;
    let entry = job.entry.strip_prefix(&job.root).unwrap_or(&job.entry);
    let mut process = runner.command();
    process
        .env(
            "MIRA_SKUA_COMPILER_ID",
            runner
                .compiler_id()
                .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned),
        )
        .arg("compile")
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
    let mut child = process
        .spawn()
        .map_err(|error| Halt::Failed(runner.not_started(&error)))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = finish(&mut child, stopped, Instant::now() + TIMEOUT)?;
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    if !status.success() {
        return Err(Halt::Failed(runner.quit(status, &stderr)));
    }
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
    stopped: &dyn Fn() -> bool,
) -> Result<(Described, Sources), Halt> {
    if stopped() {
        return Err(Halt::Stopped);
    }
    let started = SystemTime::now();
    let selected = SourceStamp::read(entry)?.ok_or_else(Halt::changed)?;
    let (_, mut compiled, _reservation) = compile(entry, stopped)?;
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
) -> Result<ExitStatus, Halt> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if stopped() || Instant::now() >= deadline => {
                let halt = if stopped() {
                    Halt::Stopped
                } else {
                    Halt::Failed(format!(
                        "The Skua compiler didn't finish within {} seconds.",
                        TIMEOUT.as_secs()
                    ))
                };
                let _ = child.kill();
                let _ = child.wait();
                return Err(halt);
            }
            Ok(None) => thread::sleep(POLL),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Halt::Failed(format!(
                    "Lost track of the Skua compiler: {error}."
                )));
            }
        }
    }
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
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
        .ok_or("The Skua compiler didn't say what happened.")?;
    let printed: Printed = serde_json::from_str(line)
        .map_err(|error| format!("The Skua compiler said something Mira can't read: {error}."))?;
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
        use crate::{
            packages::runner::Source,
            scripting::{
                calls::RunId,
                limits::Clock,
                skua::{Startup, worker},
            },
        };
        use std::{
            env,
            os::unix::fs::{PermissionsExt as _, symlink},
            process::Command as Process,
            sync::atomic::{AtomicBool, Ordering},
        };
        const CHILD: &str = "MIRA_TEST_COMPILE_CACHE";
        let Some(root) = env::var_os(CHILD) else {
            let root = fs::canonicalize(env::temp_dir())
                .unwrap()
                .join(format!("mira-compile-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(root.join("Resources/skua")).unwrap();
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
        let dotnet = root.join("dotnet");
        fs::write(&dotnet, r#"#!/bin/sh
set -eu
if [ "$1" = --list-runtimes ]; then
    echo probe >> "$MIRA_TEST_COMPILE_CACHE/probes"
    echo "Microsoft.NETCore.App 10.0.16 [${0%/*}/shared/Microsoft.NETCore.App]"
    exit
fi
if [ "$2" = worker ]; then
    echo "$0" >> "$MIRA_SKUA_DIR/workers"
    printf '\000\000\000\035{"type":"ready","protocol":1}' >&3
    exec /bin/cat <&3 >&3
fi
echo "$MIRA_SKUA_COMPILER_ID" >> "$MIRA_SKUA_DIR/starts"
while [ ! -f "$MIRA_SKUA_DIR/release" ]; do /bin/sleep .01; done
/bin/mkdir -p "$6/entry" "$6/core"
outputs=
digest=dc51b8c96c2d745df3bd5590d990230a482fd247123599548e0632fdbf97fc22
for file in entry/Entry.dll entry/Entry.pdb entry/class.txt entry/options.json entry/options.json.sha256 core/SkuaCore.dll core/SkuaCore.pdb entry/build.sha256 core/build.sha256; do
    echo ok > "$6/$file"
    outputs="${outputs:+$outputs,}\"$6/$file\":\"$digest\""
done
if [ -f "$MIRA_SKUA_DIR/replace" ]; then
    echo replaced > "$6/entry/Entry.dll"
fi
hash() {
    digest=$(/usr/bin/openssl dgst -sha256 < "$1")
    echo "${digest##* }"
}
helper=$(/bin/realpath "$4/Sub/Helper.cs")
farms=null
hashes="\"$4/$8\":\"$(hash "$4/$8")\",\"$4/Sub/Helper.cs\":\"$(hash "$helper")\""
if [ -f "$4/CoreFarms.cs" ]; then
    farms=\"$(/bin/realpath "$4/CoreFarms.cs")\"
    hashes="$hashes,\"$4/CoreFarms.cs\":\"$(hash "$4/CoreFarms.cs")\""
fi
read -r count < "$helper"
if [ -f "${0%/*}/count" ]; then read -r count < "${0%/*}/count"; fi
if [ -d "$4/Next" ]; then
    /bin/mv "$4/Sub" "$4/Old"
    /bin/mv "$4/Next" "$4/Sub"
fi
/bin/cat <<JSON
{"ok":{"assembly":"$6/entry/Entry.dll","core":"$6/core/SkuaCore.dll","class":"Probe","outputs":{$outputs},"sources":{"$4/$8":"$(/bin/realpath "$4/$8")","$4/Sub/Helper.cs":"$helper","$4/CoreFarms.cs":$farms},"sourceHashes":{$hashes},"options":{"fields":[{"key":"N","kind":"integer","label":"Count","default":$count}]}}}
JSON
"#).unwrap();
        fs::set_permissions(&dotnet, fs::Permissions::from_mode(0o755)).unwrap();
        let runtime = root.join("shared/Microsoft.NETCore.App/10.0.16");
        fs::create_dir_all(&runtime).unwrap();
        let dll = root.join("Resources/skua/Mira.Skua.dll");
        fs::write(&dll, "runner").unwrap();
        super::super::init(
            Source::new(Some(root.join("Resources")), root.clone()),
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
                let _ = done.send(compile(&entry, &|| cancelled.load(Ordering::Acquire)));
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while starts() == 0 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            scope.spawn(|| {
                let _ = queued.send(shared(&other, &reserve(), &|| {
                    cancelled.load(Ordering::Acquire)
                }));
            });
            let second = scope.spawn(|| {
                shared(&job, &reserve(), &|| {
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
            let (runner, compiled, _files) = compile(&entry, &|| false).unwrap();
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
        let (_, _, reservation) = compile(&entry, &|| false).unwrap();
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
        for finder in [dll.with_file_name(".DS_Store"), runtime.join(".DS_Store")] {
            fs::write(&finder, "created").unwrap();
            check(7, 3);
            fs::remove_file(finder).unwrap();
            check(7, 3);
        }
        fs::write(&dll, "new runner").unwrap();
        check(8, 3);
        check(8, 3);
        fs::write(dll.with_file_name("Mira.Skua.Api.dll"), "api").unwrap();
        check(9, 3);
        fs::write(runtime.join("System.Private.CoreLib.dll"), "runtime").unwrap();
        check(10, 3);
        fs::write(runtime.join("System.Private.CoreLib.dll"), "changed").unwrap();
        check(11, 3);
        check(11, 3);
        let library = runtime.join("System.IO.Compression.Brotli.dll");
        fs::write(&library, "one").unwrap();
        check(12, 3);
        fs::write(&library, "two").unwrap();
        check(13, 3);
        check(13, 3);

        let replace = root.join("replace");
        fs::write(&replace, "").unwrap();
        fs::write(&target, "7\n").unwrap();
        assert!(matches!(compile(&entry, &|| false), Err(error) if error == Halt::changed()));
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
        assert!(matches!(compile(&entry, &|| false), Err(error) if error == Halt::changed()));
        check(20, 8);
        check(20, 8);
        assert_eq!(fs::read_to_string(root.join("probes")).unwrap(), "probe\n");

        let (inbox, _events) = mpsc::channel();
        let launch = |id, expected, count| {
            let (runner, _) = check(expected, count);
            let run = RunId(id);
            let worker =
                worker::attach(runner, run, &inbox, &Clock::new(), &Startup::default()).unwrap();
            worker.leave(run);
        };
        let host = fs::read_to_string(&dotnet).unwrap();
        let unknown = host.replace(" [${0%/*}/shared/Microsoft.NETCore.App]", "");
        fs::write(&dotnet, unknown).unwrap();
        launch(1, 21, 8);
        launch(2, 22, 8);
        let starts = fs::read_to_string(root.join("starts")).unwrap();
        let mut compilers = starts.lines().rev();
        assert_ne!(compilers.next(), compilers.next());

        for count in [7, 11] {
            let install = root.join(format!("dotnet {count}"));
            let framework = install.join("shared/Microsoft.NETCore.App/10.0.16");
            fs::create_dir_all(&framework).unwrap();
            fs::write(framework.join("System.Private.CoreLib.dll"), "runtime").unwrap();
            fs::write(install.join("count"), format!("{count}\n")).unwrap();
            let exe = install.join("dotnet");
            fs::write(&exe, &host).unwrap();
            fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(
            &dotnet,
            r#"#!/bin/sh
read -r selected < "$MIRA_TEST_COMPILE_CACHE/selected"
exec "$MIRA_TEST_COMPILE_CACHE/dotnet $selected/dotnet" "$@"
"#,
        )
        .unwrap();
        fs::write(root.join("selected"), "7\n").unwrap();
        launch(3, 23, 7);
        launch(4, 23, 7);
        fs::write(root.join("selected"), "11\n").unwrap();
        launch(5, 24, 11);
        let workers = fs::read_to_string(root.join("workers")).unwrap();
        assert_eq!(
            workers.lines().map(PathBuf::from).collect::<Vec<_>>(),
            [
                dotnet.clone(),
                dotnet,
                root.join("dotnet 7/dotnet"),
                root.join("dotnet 11/dotnet")
            ]
        );
    }

    #[test]
    fn a_compiler_that_never_finishes_is_killed_at_the_deadline() {
        let mut child = std::process::Command::new("sleep")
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
