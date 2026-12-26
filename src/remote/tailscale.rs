use std::{
    collections::HashMap,
    env, io,
    os::unix::{fs::PermissionsExt as _, process::CommandExt as _},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    thread,
    time::Duration,
};

use serde::Deserialize;
use tokio::{io::AsyncReadExt as _, time};

pub(super) const PORT: u16 = 8443;
const APP: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
#[cfg(not(test))]
const ASK_DEADLINE: Duration = Duration::from_secs(5);
#[cfg(test)]
const ASK_DEADLINE: Duration = Duration::from_secs(1);
#[cfg(not(test))]
const SETTLE_DEADLINE: Duration = Duration::from_secs(3);
#[cfg(test)]
const SETTLE_DEADLINE: Duration = Duration::from_secs(1);
// Tailscale holds the first TLS handshake for up to a minute while it fetches the certificate.
const PROBE_DEADLINE: Duration = Duration::from_secs(75);
const SERVE: &str = r#"exec 3<&0
"$@" </dev/null >/dev/null 3<&- &
pid=$!
(cat <&3; kill 0) >/dev/null 2>&1 &
exec 3<&-
wait "$pid""#;

#[derive(Clone, Debug)]
pub(super) struct Cli {
    program: PathBuf,
    app: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Problem {
    Missing,
    NotRunning,
    NoAnswer,
    NoHttps,
    PortTaken,
    Funnel,
    Stopped(String),
    Unreachable(String),
    Failed(String),
}

impl Problem {
    pub(super) fn message(&self) -> String {
        match self {
            Problem::Missing => "Mira couldn’t find Tailscale.".into(),
            Problem::NotRunning => "Tailscale isn’t running or is signed out.".into(),
            Problem::NoAnswer => "Tailscale didn’t answer.".into(),
            Problem::NoHttps => {
                "Turn on MagicDNS and HTTPS certificates at login.tailscale.com/admin/dns.".into()
            }
            Problem::PortTaken => format!("Another Tailscale Serve route uses port {PORT}."),
            Problem::Funnel => format!("Turn off Funnel for port {PORT}."),
            Problem::Stopped(said) if said.is_empty() => "Tailscale stopped serving Mira.".into(),
            Problem::Stopped(said) => format!("Tailscale stopped serving Mira: {said}"),
            Problem::Unreachable(why) => {
                format!("Mira couldn’t reach itself through Tailscale: {why}")
            }
            Problem::Failed(why) => why.clone(),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Port {
    Free,
    Ours,
    Taken,
    Funnel,
}

impl Cli {
    pub(super) fn find() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let path = env::var_os("PATH").unwrap_or_default();
        env::split_paths(&path)
            .chain([PathBuf::from("/usr/local/bin"), "/opt/homebrew/bin".into()])
            .map(|folder| folder.join("tailscale"))
            .find(|program| runnable(program))
            .map(|program| Cli {
                program,
                app: false,
            })
            .or_else(|| {
                runnable(Path::new(APP)).then(|| Cli {
                    program: APP.into(),
                    app: true,
                })
            })
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        if self.app {
            command.env("TAILSCALE_BE_CLI", "1");
        }
        command
    }

    async fn ask(&self, args: &[&str], deadline: time::Instant) -> Result<Vec<u8>, Problem> {
        let mut child = tokio::process::Command::from(self.command(&self.program))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| Problem::Failed(format!("Couldn’t run Tailscale: {error}")))?;
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let mut output = Vec::new();
        let finished = time::timeout_at(deadline, async {
            stdout.read_to_end(&mut output).await?;
            child.wait().await
        })
        .await;
        match finished {
            Ok(Ok(_)) => Ok(output),
            Ok(Err(error)) => Err(Problem::Failed(format!("Couldn’t run Tailscale: {error}"))),
            Err(_) => {
                let _ = child.kill().await;
                Err(Problem::NoAnswer)
            }
        }
    }

    pub(super) async fn check(&self, target: &str) -> Result<String, Problem> {
        let status = self
            .ask(&["status", "--json"], time::Instant::now() + ASK_DEADLINE)
            .await?;
        let name = node(&status)?;
        self.settle(&name, target, Port::Free).await?;
        Ok(name)
    }

    pub(super) async fn verify(
        &self,
        name: &str,
        target: &str,
        instance: &str,
    ) -> Result<(), Problem> {
        self.settle(name, target, Port::Ours).await?;
        probe(name, instance).await
    }

    async fn settle(&self, name: &str, target: &str, wanted: Port) -> Result<(), Problem> {
        let deadline = time::Instant::now() + SETTLE_DEADLINE;
        let mut answered = false;
        loop {
            let status = match self.ask(&["serve", "status", "--json"], deadline).await {
                Err(Problem::NoAnswer) if answered => break,
                other => other?,
            };
            match port(&status, name, target)? {
                Port::Funnel => return Err(Problem::Funnel),
                Port::Taken => return Err(Problem::PortTaken),
                found if found == wanted => return Ok(()),
                _ => answered = true,
            }
            time::sleep_until(deadline.min(time::Instant::now() + Duration::from_millis(200)))
                .await;
            if time::Instant::now() >= deadline {
                break;
            }
        }
        if wanted == Port::Free {
            Err(Problem::PortTaken)
        } else {
            Err(Problem::Unreachable(
                "Tailscale didn’t start serving Mira.".into(),
            ))
        }
    }

    fn route(&self, target: &str) -> Command {
        let mut command = self.command("/bin/sh");
        command
            .args(["-c", SERVE, "sh"])
            .arg(&self.program)
            .arg("serve")
            .arg(format!("--https={PORT}"))
            .arg(target)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0);
        command
    }

    pub(super) fn serve(
        &self,
        target: &str,
    ) -> io::Result<(Route, async_channel::Receiver<String>)> {
        let mut child = self.route(target).stdin(Stdio::piped()).spawn()?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let (exited, on_exit) = async_channel::bounded(1);
        thread::Builder::new()
            .name("mira-tailscale".into())
            .spawn(move || {
                let said = match child.wait_with_output() {
                    Ok(output) => String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                    Err(error) => error.to_string(),
                };
                let _ = exited.send_blocking(said);
            })?;
        Ok((Route { _stdin: stdin }, on_exit))
    }
}

pub(super) struct Route {
    _stdin: ChildStdin,
}

fn runnable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    node: Option<Node>,
    cert_domains: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "DNSName")]
    dns_name: String,
}

fn node(json: &[u8]) -> Result<String, Problem> {
    let status: Status = serde_json::from_slice(json).map_err(|error| {
        if !json.is_empty() {
            tracing::debug!(%error, "couldn't read Tailscale status");
        }
        Problem::NotRunning
    })?;
    if status.backend_state != "Running" {
        return Err(Problem::NotRunning);
    }
    let name = status
        .node
        .map(|node| node.dns_name.trim_end_matches('.').to_owned())
        .filter(|name| !name.is_empty())
        .ok_or(Problem::NoHttps)?;
    if !status.cert_domains.unwrap_or_default().contains(&name) {
        return Err(Problem::NoHttps);
    }
    Ok(name)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Config {
    #[serde(rename = "TCP")]
    tcp: HashMap<String, serde_json::Value>,
    web: HashMap<String, Web>,
    allow_funnel: HashMap<String, bool>,
    foreground: HashMap<String, Config>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Web {
    handlers: HashMap<String, Handler>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Handler {
    proxy: String,
}

fn port(json: &[u8], name: &str, target: &str) -> Result<Port, Problem> {
    let config: Option<Config> = serde_json::from_slice(json).map_err(|error| {
        tracing::debug!(%error, "couldn't read the Tailscale Serve settings");
        Problem::Failed("Couldn’t read the Tailscale Serve settings.".into())
    })?;
    let config = config.unwrap_or_default();
    let host = format!("{name}:{PORT}");
    let tcp = PORT.to_string();
    let configs: Vec<&Config> = std::iter::once(&config)
        .chain(config.foreground.values())
        .collect();
    if configs
        .iter()
        .any(|config| config.allow_funnel.get(&host) == Some(&true))
    {
        return Ok(Port::Funnel);
    }
    let using: Vec<&&Config> = configs
        .iter()
        .filter(|config| config.tcp.contains_key(&tcp) || config.web.contains_key(&host))
        .collect();
    Ok(match using.as_slice() {
        [] => Port::Free,
        [only]
            if only.web.get(&host).is_some_and(|web| {
                web.handlers.len() == 1
                    && web
                        .handlers
                        .get("/")
                        .is_some_and(|handler| handler.proxy == target)
            }) =>
        {
            Port::Ours
        }
        _ => Port::Taken,
    })
}

#[derive(Deserialize)]
struct Health {
    instance: String,
}

async fn probe(name: &str, instance: &str) -> Result<(), Problem> {
    let unreachable = |error: reqwest::Error| {
        let error = error.without_url();
        let message = if error.is_timeout() {
            "The connection timed out.".to_owned()
        } else {
            error.to_string()
        };
        tracing::debug!(cause = %format_args!("{:#}", anyhow::Error::new(error)), "Tailscale health check failed");
        Problem::Unreachable(message)
    };
    let response = reqwest::Client::builder()
        .timeout(PROBE_DEADLINE)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(unreachable)?
        .get(format!("https://{name}:{PORT}/api/v1/health"))
        .send()
        .await
        .map_err(unreachable)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Problem::Unreachable(format!(
            "Tailscale answered {}.",
            response.status()
        )));
    }
    let body = response.bytes().await.map_err(unreachable)?;
    let answered = serde_json::from_slice::<Health>(&body).ok();
    if answered.is_none_or(|health| health.instance != instance) {
        return Err(Problem::Unreachable(
            "Another app answered on Mira’s Tailscale address.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
