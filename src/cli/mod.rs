mod install;

use std::{
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use http_body_util::{BodyExt as _, Full};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    client::conn::http1,
    header,
};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::net::UnixStream;

use crate::remote::socket;

pub(crate) use install::{Link, Tool};

const USAGE: &str = "\
Usage: mira <command>

  tabs [--json]                       List open tabs
  scripts [--json]                    List the scripts Mira can run
  run <path|name> --tab <tab> [--replace] [--follow]
                                      Run a script on a tab
  stop --tab <tab>                    Stop a tab's script
  login --tab <tab>                   Log a tab in
  logs --tab <tab> [--follow]         Print a tab's script log as NDJSON
  setups [--json]                     List saved setups
  setup start <name> [--fresh] [--replace-conflicts | --skip-conflicts]
  setup stop <name>

<tab> is a number from mira tabs or a tab's full ID. --follow prints the
log as NDJSON until the run ends.

Exit codes: 0 done, 1 the run failed, 2 refused, 3 Mira didn't answer.
Turn on Settings → Remote access → Command line in Mira first.
";

const OFF: &str =
    "Mira isn’t open, or its command line is off. Turn it on in Settings → Remote access.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Exit {
    Done = 0,
    Failed = 1,
    Refused = 2,
    Unreachable = 3,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Stop {
    pub(crate) exit: Exit,
    pub(crate) message: String,
}

fn refused(message: impl Into<String>) -> Stop {
    Stop {
        exit: Exit::Refused,
        message: message.into(),
    }
}

fn unreachable(message: impl Into<String>) -> Stop {
    Stop {
        exit: Exit::Unreachable,
        message: message.into(),
    }
}

fn lost(error: impl std::fmt::Display) -> Stop {
    unreachable(format!("Mira stopped answering: {error}"))
}

pub(crate) fn arguments() -> Option<Vec<OsString>> {
    let args: Vec<OsString> = std::env::args_os()
        .skip(1)
        .filter(|arg| !arg.as_encoded_bytes().starts_with(b"-psn_"))
        .collect();
    (!args.is_empty()).then_some(args)
}

pub(crate) fn main(args: Vec<OsString>) -> i32 {
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| unreachable(format!("Couldn’t start: {error}")))
        .and_then(|runtime| runtime.block_on(run(args, socket::path(), &mut io::stdout().lock())));
    match ran {
        Ok(exit) => exit as i32,
        Err(stop) => {
            if !stop.message.is_empty() {
                eprintln!("{}", stop.message);
            }
            stop.exit as i32
        }
    }
}

pub(crate) async fn run(
    args: Vec<OsString>,
    socket: io::Result<PathBuf>,
    out: &mut impl Write,
) -> Result<Exit, Stop> {
    let args = Args::parse(args)?;
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    if args.has("--help") || args.has("-h") || words == ["help"] {
        emit(out, USAGE.as_bytes())?;
        return Ok(Exit::Done);
    }
    let mira = Mira {
        socket: socket.map_err(|error| unreachable(format!("Couldn’t find Mira: {error}")))?,
    };
    match words[..] {
        ["tabs"] => {
            args.allow(&["--json"], false)?;
            mira.tabs(args.has("--json"), out).await
        }
        ["scripts"] => {
            args.allow(&["--json"], false)?;
            mira.scripts(args.has("--json"), out).await
        }
        ["run", script] => {
            args.allow(&["--replace", "--follow"], true)?;
            mira.start(&args, script, out).await
        }
        ["stop"] => {
            args.allow(&[], true)?;
            mira.order(args.tab()?, "stop", out).await
        }
        ["login"] => {
            args.allow(&[], true)?;
            mira.order(args.tab()?, "login", out).await
        }
        ["logs"] => {
            args.allow(&["--follow"], true)?;
            mira.logs(args.tab()?, args.has("--follow"), out).await
        }
        ["setups"] => {
            args.allow(&["--json"], false)?;
            mira.setups(args.has("--json"), out).await
        }
        ["setup", "start", name] => {
            args.allow(
                &["--fresh", "--replace-conflicts", "--skip-conflicts"],
                false,
            )?;
            let conflicts = match (
                args.has("--replace-conflicts"),
                args.has("--skip-conflicts"),
            ) {
                (true, true) => {
                    return Err(refused(
                        "Pass --replace-conflicts or --skip-conflicts, not both.",
                    ));
                }
                (true, false) => Some("replace"),
                (false, true) => Some("skip"),
                (false, false) => None,
            };
            let mode = if args.has("--fresh") {
                "fresh"
            } else {
                "continue"
            };
            let order = json!({ "setup": name, "mode": mode, "conflicts": conflicts });
            mira.setup(name, "start", order, out).await
        }
        ["setup", "stop", name] => {
            args.allow(&[], false)?;
            mira.setup(name, "stop", json!({ "setup": name }), out)
                .await
        }
        _ => Err(refused("Mira doesn’t know that command. Run mira --help.")),
    }
}

#[derive(Default)]
struct Args {
    words: Vec<String>,
    flags: Vec<String>,
    tab: Option<String>,
}

impl Args {
    fn parse(args: Vec<OsString>) -> Result<Self, Stop> {
        let mut parsed = Self::default();
        let mut args = args.into_iter().map(|arg| {
            arg.into_string()
                .map_err(|arg| refused(format!("{} isn’t valid UTF-8.", arg.display())))
        });
        while let Some(arg) = args.next() {
            let arg = arg?;
            if arg == "--tab" {
                let tab = args.next().transpose()?;
                parsed.tab = Some(tab.ok_or_else(|| refused("--tab needs a tab."))?);
            } else if let Some(tab) = arg.strip_prefix("--tab=") {
                parsed.tab = Some(tab.to_owned());
            } else if arg.starts_with('-') {
                parsed.flags.push(arg);
            } else {
                parsed.words.push(arg);
            }
        }
        Ok(parsed)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|given| given == flag)
    }

    fn allow(&self, flags: &[&str], tab: bool) -> Result<(), Stop> {
        if let Some(flag) = self
            .flags
            .iter()
            .find(|flag| !flags.contains(&flag.as_str()))
        {
            return Err(refused(format!("Unknown option {flag}. Run mira --help.")));
        }
        if !tab && self.tab.is_some() {
            return Err(refused("That command doesn’t take --tab."));
        }
        Ok(())
    }

    fn tab(&self) -> Result<&str, Stop> {
        self.tab
            .as_deref()
            .ok_or_else(|| refused("Pass --tab with a number from mira tabs."))
    }
}

#[derive(Deserialize)]
struct Snapshot {
    tabs: Vec<Tab>,
    #[serde(default)]
    setups: Vec<Setup>,
}

#[derive(Deserialize)]
struct Tab {
    id: String,
    title: String,
    login: String,
    percent: Option<u8>,
    script: Option<TabScript>,
    revision: u64,
}

impl Tab {
    fn number(&self) -> &str {
        self.id
            .split_once('-')
            .map_or(self.id.as_str(), |(_, number)| number)
    }
}

#[derive(Deserialize)]
struct TabScript {
    name: String,
    phase: String,
}

#[derive(Deserialize)]
struct Setup {
    name: String,
    script: Option<String>,
    members: usize,
    running: usize,
    #[serde(default)]
    waiting: usize,
    done: usize,
}

#[derive(Deserialize)]
struct Scripts {
    scripts: Vec<Script>,
}

#[derive(Deserialize)]
struct Script {
    name: String,
    folder: Option<String>,
    source: Option<String>,
    path: PathBuf,
}

#[derive(Deserialize)]
struct Started {
    run: u64,
}

#[derive(Deserialize)]
struct Problem {
    error: String,
    #[serde(default)]
    names: Vec<String>,
}

#[derive(Deserialize)]
struct Ending {
    end: Option<String>,
    #[serde(default)]
    closed: bool,
}

struct Mira {
    socket: PathBuf,
}

impl Mira {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Response<Incoming>, Stop> {
        let stream =
            UnixStream::connect(&self.socket)
                .await
                .map_err(|error| match error.kind() {
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => unreachable(OFF),
                    _ => unreachable(format!("Couldn’t reach Mira: {error}")),
                })?;
        if !socket::mine(stream.peer_cred().map_err(lost)?.uid()) {
            return Err(unreachable(
                "Another user’s program is listening where Mira should be.",
            ));
        }
        let (mut sender, connection) =
            http1::handshake(TokioIo::new(stream)).await.map_err(lost)?;
        tokio::spawn(connection);
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "mira");
        let request = match body {
            Some(body) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Full::new(Bytes::from(body.to_string()))),
            None => request.body(Full::new(Bytes::new())),
        }
        .map_err(|error| refused(format!("Couldn’t send that: {error}")))?;
        sender.send_request(request).await.map_err(lost)
    }

    async fn get(&self, path: &str) -> Result<Bytes, Stop> {
        let response = self.send(Method::GET, path, None).await?;
        match response.status() {
            StatusCode::OK => body(response).await,
            status => Err(fallback(status)),
        }
    }

    async fn post(&self, path: &str, body_json: Value) -> Result<(StatusCode, Bytes), Stop> {
        let response = self.send(Method::POST, path, Some(body_json)).await?;
        let status = response.status();
        Ok((status, body(response).await?))
    }

    async fn tab(&self, wanted: &str) -> Result<Tab, Stop> {
        let snapshot: Snapshot = parse(&self.get("/api/v1/tabs").await?)?;
        snapshot
            .tabs
            .into_iter()
            .find(|tab| tab.id == wanted || tab.number() == wanted)
            .ok_or_else(|| {
                refused(format!(
                    "No tab {wanted} is open. Run mira tabs to list them."
                ))
            })
    }

    async fn tabs(&self, json: bool, out: &mut impl Write) -> Result<Exit, Stop> {
        let bytes = self.get("/api/v1/tabs").await?;
        if json {
            let value: Value = parse(&bytes)?;
            emit_json(out, &value["tabs"])?;
            return Ok(Exit::Done);
        }
        let snapshot: Snapshot = parse(&bytes)?;
        emit(out, tab_lines(&snapshot.tabs).as_bytes())?;
        Ok(Exit::Done)
    }

    async fn scripts(&self, json: bool, out: &mut impl Write) -> Result<Exit, Stop> {
        let bytes = self.get("/api/v1/scripts").await?;
        if json {
            let value: Value = parse(&bytes)?;
            emit_json(out, &value["scripts"])?;
            return Ok(Exit::Done);
        }
        let listed: Scripts = parse(&bytes)?;
        emit(out, script_lines(&listed.scripts).as_bytes())?;
        Ok(Exit::Done)
    }

    async fn setups(&self, json: bool, out: &mut impl Write) -> Result<Exit, Stop> {
        let bytes = self.get("/api/v1/tabs").await?;
        if json {
            let value: Value = parse(&bytes)?;
            emit_json(out, value.get("setups").unwrap_or(&json!([])))?;
            return Ok(Exit::Done);
        }
        let snapshot: Snapshot = parse(&bytes)?;
        emit(out, setup_lines(&snapshot.setups).as_bytes())?;
        Ok(Exit::Done)
    }

    async fn resolve(&self, script: &str) -> Result<PathBuf, Stop> {
        let path = Path::new(script);
        if path.exists() {
            return fs::canonicalize(path)
                .map_err(|error| refused(format!("Couldn’t open {script}: {error}")));
        }
        if script.contains('/') {
            return Err(refused(format!("There’s no file at {script}.")));
        }
        let listed: Scripts = parse(&self.get("/api/v1/scripts").await?)?;
        let found: Vec<Script> = listed
            .scripts
            .into_iter()
            .filter(|listed| {
                listed.name.eq_ignore_ascii_case(script)
                    || listed.path.file_name() == Some(OsStr::new(script))
            })
            .collect();
        match &found[..] {
            [] => Err(refused(format!(
                "No script is named {script}. Run mira scripts to list them."
            ))),
            [one] => Ok(one.path.clone()),
            several => {
                let mut message = format!("Several scripts are named {script}. Pass a path:");
                for listed in several {
                    let _ = write!(message, "\n  {}", listed.path.display());
                }
                Err(refused(message))
            }
        }
    }

    async fn start(&self, args: &Args, script: &str, out: &mut impl Write) -> Result<Exit, Stop> {
        let path = self.resolve(script).await?;
        let tab = self.tab(args.tab()?).await?;
        let action = if args.has("--replace") {
            "replace"
        } else {
            "run"
        };
        let (status, body) = self
            .post(
                &format!("/api/v1/tabs/{}/{action}", tab.id),
                json!({ "revision": tab.revision, "path": path }),
            )
            .await?;
        if status != StatusCode::ACCEPTED {
            return Err(command_refusal(status, &body, &tab));
        }
        let started: Started = parse(&body)?;
        if !args.has("--follow") {
            emit(
                out,
                format!("Started run {} on {}.\n", started.run, tab.title).as_bytes(),
            )?;
            return Ok(Exit::Done);
        }
        self.follow(
            &format!("/api/v1/tabs/{}/runs/{}", tab.id, started.run),
            true,
            out,
        )
        .await
    }

    async fn order(&self, wanted: &str, action: &str, out: &mut impl Write) -> Result<Exit, Stop> {
        let tab = self.tab(wanted).await?;
        let (status, body) = self
            .post(
                &format!("/api/v1/tabs/{}/{action}", tab.id),
                json!({ "revision": tab.revision }),
            )
            .await?;
        if status != StatusCode::ACCEPTED {
            return Err(command_refusal(status, &body, &tab));
        }
        let said = match action {
            "stop" => format!("Stopping the script on {}.\n", tab.title),
            _ => format!("Login queued on {}.\n", tab.title),
        };
        emit(out, said.as_bytes())?;
        Ok(Exit::Done)
    }

    async fn logs(&self, wanted: &str, follows: bool, out: &mut impl Write) -> Result<Exit, Stop> {
        let tab = self.tab(wanted).await?;
        let query = if follows { "?follow" } else { "" };
        self.follow(&format!("/api/v1/tabs/{}/log{query}", tab.id), follows, out)
            .await
    }

    async fn follow(&self, path: &str, ends: bool, out: &mut impl Write) -> Result<Exit, Stop> {
        let response = self.send(Method::GET, path, None).await?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(refused("That tab closed.")),
            status => return Err(fallback(status)),
        }
        let mut body = response.into_body();
        let mut pending = Vec::new();
        let mut last = Vec::new();
        while let Some(frame) = body.frame().await {
            let Ok(data) = frame.map_err(lost)?.into_data() else {
                continue;
            };
            pending.extend_from_slice(&data);
            let Some(end) = pending.iter().rposition(|byte| *byte == b'\n') else {
                continue;
            };
            let complete: Vec<u8> = pending.drain(..=end).collect();
            emit(out, &complete)?;
            let mut lines = complete[..complete.len() - 1].rsplit(|byte| *byte == b'\n');
            last = lines.next().unwrap_or_default().to_vec();
        }
        if !ends {
            return Ok(Exit::Done);
        }
        match serde_json::from_slice::<Ending>(&last) {
            Ok(Ending { end: Some(end), .. }) if end == "failed" => Ok(Exit::Failed),
            Ok(Ending { end: Some(_), .. } | Ending { closed: true, .. }) => Ok(Exit::Done),
            _ => Err(unreachable("Mira stopped answering before the run ended.")),
        }
    }

    async fn setup(
        &self,
        name: &str,
        action: &str,
        order: Value,
        out: &mut impl Write,
    ) -> Result<Exit, Stop> {
        let (status, body) = self
            .post(&format!("/api/v1/setups/{action}"), order)
            .await?;
        if status != StatusCode::ACCEPTED {
            return Err(setup_refusal(status, &body, name));
        }
        let said = match action {
            "start" => format!("Started {name}.\n"),
            _ => format!("Stopping {name}.\n"),
        };
        emit(out, said.as_bytes())?;
        Ok(Exit::Done)
    }
}

async fn body(response: Response<Incoming>) -> Result<Bytes, Stop> {
    Ok(response
        .into_body()
        .collect()
        .await
        .map_err(lost)?
        .to_bytes())
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Stop> {
    serde_json::from_slice(bytes)
        .map_err(|_| unreachable("Mira answered with something this command can’t read."))
}

fn fallback(status: StatusCode) -> Stop {
    match status {
        StatusCode::UNAUTHORIZED => unreachable(OFF),
        StatusCode::SERVICE_UNAVAILABLE => unreachable("Mira didn’t answer in time."),
        status => refused(format!("Mira refused that ({status}).")),
    }
}

fn command_refusal(status: StatusCode, body: &[u8], tab: &Tab) -> Stop {
    let error = serde_json::from_slice::<Problem>(body).map(|problem| problem.error);
    match (status, error.as_deref()) {
        (StatusCode::NOT_FOUND, _) => refused(format!("{} closed.", tab.title)),
        (StatusCode::CONFLICT, _) => {
            refused(format!("Mira can’t do that on {} right now.", tab.title))
        }
        (StatusCode::PRECONDITION_FAILED, _) => refused(format!(
            "{} changed before Mira got that. Check it and try again.",
            tab.title
        )),
        (_, Ok("script")) => refused(
            "Mira can’t run that file. Pass a .ts, .mts, .js or .mjs script, or a .cs Skua script.",
        ),
        (_, Ok("broken")) => refused(
            "That script has an error, so it can’t start. Open it in Mira’s Scripts window to see it.",
        ),
        (_, Ok("inputs")) => {
            refused("That script needs inputs. Set them in Mira’s Scripts window first.")
        }
        (_, Ok("skua")) => {
            refused("Skua isn’t set up. Install it from Windows → Scripts → Packages → +.")
        }
        (status, _) => fallback(status),
    }
}

fn setup_refusal(status: StatusCode, body: &[u8], name: &str) -> Stop {
    let problem = serde_json::from_slice::<Problem>(body).ok();
    let message = match (status, problem) {
        (StatusCode::NOT_FOUND, _) => {
            format!("No setup is named {name}. Run mira setups to list them.")
        }
        (_, Some(Problem { error, names })) if error == "conflicts" => format!(
            "{} already run another script. Pass --replace-conflicts or --skip-conflicts.",
            names.join(", ")
        ),
        (_, Some(Problem { error, .. })) => match error.as_str() {
            "script" => "This setup has no script. Choose one in Mira’s Manager.".to_owned(),
            "inputs" => {
                "Saved script inputs couldn’t be read. Open Scripts in Mira to recover them."
                    .to_owned()
            }
            "window" => "Mira couldn’t open a game window for some accounts.".to_owned(),
            "accounts" => "Mira couldn’t read its saved setups.".to_owned(),
            _ => return fallback(status),
        },
        (status, None) => return fallback(status),
    };
    refused(message)
}

fn emit(out: &mut impl Write, bytes: &[u8]) -> Result<(), Stop> {
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map_err(|_| Stop {
            exit: Exit::Done,
            message: String::new(),
        })
}

fn emit_json(out: &mut impl Write, value: &Value) -> Result<(), Stop> {
    let mut line = value.to_string();
    line.push('\n');
    emit(out, line.as_bytes())
}

fn tab_lines(tabs: &[Tab]) -> String {
    if tabs.is_empty() {
        return "No tabs are open.\n".to_owned();
    }
    let width = tabs
        .iter()
        .map(|tab| tab.title.chars().count())
        .max()
        .unwrap_or_default();
    let mut lines = String::new();
    for tab in tabs {
        let login = match (tab.login.as_str(), tab.percent) {
            ("loading", Some(percent)) => format!("loading {percent}%"),
            ("loggingIn", _) => "logging in".to_owned(),
            ("chooseServer", _) => "choosing a server".to_owned(),
            (login, _) => login.to_owned(),
        };
        let script = tab.script.as_ref().map_or(String::new(), |script| {
            let phase = match script.phase.as_str() {
                "needsInput" => "needs input",
                phase => phase,
            };
            format!("{} · {phase}", script.name)
        });
        let _ = writeln!(
            lines,
            "{:>3}  {:<width$}  {login:<17}  {script}",
            tab.number(),
            tab.title
        );
    }
    lines
}

fn script_lines(scripts: &[Script]) -> String {
    if scripts.is_empty() {
        return "No scripts found.\n".to_owned();
    }
    let labels: Vec<String> = scripts
        .iter()
        .map(|script| {
            [&script.source, &script.folder, &Some(script.name.clone())]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .collect();
    let width = labels
        .iter()
        .map(|label| label.chars().count())
        .max()
        .unwrap_or_default();
    let mut lines = String::new();
    for (label, script) in labels.iter().zip(scripts) {
        let _ = writeln!(lines, "{label:<width$}  {}", script.path.display());
    }
    lines
}

fn setup_lines(setups: &[Setup]) -> String {
    if setups.is_empty() {
        return "No setups are saved.\n".to_owned();
    }
    let width = setups
        .iter()
        .map(|setup| setup.name.chars().count())
        .max()
        .unwrap_or_default();
    let mut lines = String::new();
    for setup in setups {
        let script = setup.script.as_deref().unwrap_or("No script");
        let mut counts = format!("{} of {} running", setup.running, setup.members);
        if setup.waiting > 0 {
            let _ = write!(counts, ", {} waiting", setup.waiting);
        }
        let _ = write!(counts, ", {} done", setup.done);
        let _ = writeln!(lines, "{:<width$}  {script}  {counts}", setup.name);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &str) -> Vec<OsString> {
        words.split(' ').map(OsString::from).collect()
    }

    async fn ran(words: &str, socket: &Path) -> (Result<Exit, Stop>, String) {
        let mut out = Vec::new();
        let exit = run(args(words), Ok(socket.to_owned()), &mut out).await;
        (exit, String::from_utf8(out).unwrap())
    }

    #[tokio::test]
    async fn without_a_listening_mira_every_command_says_so_with_exit_3() {
        let missing = std::env::temp_dir().join(format!("mira-cli-{}.sock", std::process::id()));
        for words in ["tabs", "run hunt.ts --tab 1 --follow", "setup stop Daily"] {
            let (exit, out) = ran(words, &missing).await;
            assert_eq!(exit, Err(unreachable(OFF)), "{words}");
            assert!(out.is_empty());
        }
    }

    #[tokio::test]
    async fn a_mistyped_command_is_refused_before_it_reaches_mira() {
        let missing = Path::new("/nonexistent/mira.sock");
        for words in [
            "tab",
            "tabs --tab 1",
            "run",
            "run hunt.ts --tab",
            "stop",
            "logs --tab 1 --json",
            "setup start Daily --replace-conflicts --skip-conflicts",
        ] {
            let (exit, _) = ran(words, missing).await;
            assert_eq!(exit.unwrap_err().exit, Exit::Refused, "{words}");
        }
        let (exit, out) = ran("--help", missing).await;
        assert_eq!(exit, Ok(Exit::Done));
        assert!(out.starts_with("Usage: mira"));
    }
}
