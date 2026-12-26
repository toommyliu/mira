use std::{
    fs,
    time::{Duration, Instant},
};

use super::*;

const NAME: &str = "studio.example.ts.net";
const TARGET: &str = "http://127.0.0.1:47613";
const RUNNING: &str = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."},"CertDomains":["studio.example.ts.net"]}"#;

fn scratch(name: &str) -> PathBuf {
    let folder = crate::test_support::scratch(&format!("tailscale-{name}"));
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn stand_in(folder: &Path, body: &str) -> Cli {
    let program = folder.join("tailscale");
    fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    Cli {
        program,
        app: false,
    }
}

pub(in crate::remote) fn answering(folder: &Path, status: &str, serve: &str) -> Cli {
    fs::write(folder.join("status.json"), status).unwrap();
    fs::write(folder.join("serve.json"), serve).unwrap();
    stand_in(
        folder,
        &format!(
            r#"case "$1" in status) cat '{0}/status.json';; serve) cat '{0}/serve.json';; esac"#,
            folder.display()
        ),
    )
}

fn ours(extra: &str) -> String {
    format!(
        r#"{{"Foreground":{{"a1b2":{{"TCP":{{"8443":{{"HTTPS":true}}}},"Web":{{"{NAME}:8443":{{"Handlers":{{"/":{{"Proxy":"{TARGET}"}}{extra}}}}}}}}}}}}}"#
    )
}

#[tokio::test]
async fn each_tailscale_state_gets_its_own_answer() {
    let taken = format!(
        r#"{{"TCP":{{"8443":{{"HTTPS":true}}}},"Web":{{"{NAME}:8443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:3000"}}}}}}}}}}"#
    );
    let funnel = format!(r#"{{"AllowFunnel":{{"{NAME}:8443":true}}}}"#);
    let other_port = format!(
        r#"{{"TCP":{{"443":{{"HTTPS":true}}}},"Web":{{"{NAME}:443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:3000"}}}}}}}}}}"#
    );
    let cases = [
        (
            "signed-out",
            r#"{"BackendState":"NeedsLogin","Self":{"DNSName":""},"CertDomains":null}"#,
            "{}",
            Err(Problem::NotRunning),
        ),
        ("no-daemon", "", "", Err(Problem::NotRunning)),
        (
            "https-off",
            r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."},"CertDomains":null}"#,
            "{}",
            Err(Problem::NoHttps),
        ),
        ("empty", RUNNING, "{}", Ok(NAME.to_owned())),
        ("null", RUNNING, "null", Ok(NAME.to_owned())),
        ("other-port", RUNNING, &other_port, Ok(NAME.to_owned())),
        ("taken", RUNNING, &taken, Err(Problem::PortTaken)),
        ("funnel", RUNNING, &funnel, Err(Problem::Funnel)),
    ];
    for (name, status, serve, expected) in cases {
        assert_eq!(
            answering(&scratch(name), status, serve).check(TARGET).await,
            expected,
            "{name}"
        );
    }
}

#[tokio::test]
async fn mira_waits_for_its_last_route_to_clear_before_serving_again() {
    let folder = scratch("clearing");
    fs::write(folder.join("status.json"), RUNNING).unwrap();
    fs::write(folder.join("serve.json"), ours("")).unwrap();
    let cli = stand_in(
        &folder,
        &format!(
            r#"case "$1" in status) cat '{0}/status.json';; serve) cat '{0}/serve.json'; echo '{{}}' > '{0}/serve.json';; esac"#,
            folder.display()
        ),
    );
    assert_eq!(cli.check(TARGET).await, Ok(NAME.to_owned()));

    let stuck = answering(&scratch("stuck"), RUNNING, &ours(""));
    assert_eq!(stuck.check(TARGET).await, Err(Problem::PortTaken));
}

#[test]
fn only_mira_alone_on_the_port_with_funnel_off_counts_as_its_route() {
    let sibling = ours(r#","/files":{"Proxy":"http://127.0.0.1:8000"}"#);
    let doubled = ours("").replacen(
        r#""Foreground":{"#,
        &format!(
            r#""TCP":{{"8443":{{"HTTPS":true}}}},"Web":{{"{NAME}:8443":{{"Handlers":{{"/":{{"Proxy":"{TARGET}"}}}}}}}},"Foreground":{{"#
        ),
        1,
    );
    let funnel = ours("").replacen(
        r#""Foreground":{"#,
        &format!(r#""AllowFunnel":{{"{NAME}:8443":true}},"Foreground":{{"#),
        1,
    );
    let port = |json: &str| port(json.as_bytes(), NAME, TARGET).unwrap();
    assert_eq!(port(&ours("")), Port::Ours);
    assert_eq!(port("{}"), Port::Free);
    assert_eq!(port(&sibling), Port::Taken);
    assert_eq!(port(&doubled), Port::Taken);
    assert_eq!(port(&funnel), Port::Funnel);
    assert_eq!(
        port(&ours("").replace(TARGET, "http://127.0.0.1:47614")),
        Port::Taken
    );
}

#[tokio::test]
async fn a_cli_that_hangs_is_stopped() {
    for stage in ["status", "serve"] {
        let folder = scratch(stage);
        let cli = stand_in(
            &folder,
            &format!(
                r#"if [ "$1" = "{stage}" ]; then echo $$ > '{}/pid'; exec sleep 600; fi
echo '{RUNNING}'"#,
                folder.display()
            ),
        );
        assert_eq!(cli.check(TARGET).await, Err(Problem::NoAnswer), "{stage}");
        let pid: i32 = fs::read_to_string(folder.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "the hung CLI is still running"
        );
    }
}

fn eventually<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_route_lives_until_mira_lets_go_or_dies_and_reports_when_tailscale_quits() {
    let folder = scratch("route");
    let record = folder.join("record");
    let real = folder.join("real");
    fs::write(
        &real,
        format!(
            r#"#!/bin/sh
trap 'echo stopped >> "{0}"; exit 0' TERM
echo "started $*" >> "{0}"
while :; do sleep 0.05; done"#,
            record.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
    let cli = stand_in(&folder, &format!(r#"'{}' "$@""#, real.display()));
    let read = || fs::read_to_string(&record).unwrap_or_default();
    let (route, exited) = cli.serve(TARGET).unwrap();
    eventually("the route to start", || {
        read().contains("started").then_some(())
    });
    assert_eq!(read(), format!("started serve --https=8443 {TARGET}\n"));
    assert!(exited.try_recv().is_err());
    drop(route);
    eventually("the route to stop", || exited.try_recv().ok());
    assert!(read().ends_with("stopped\n"));

    let mut holder = Command::new("/bin/sleep")
        .arg("600")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    fs::remove_file(&record).unwrap();
    let mut orphaned = cli
        .route(TARGET)
        .stdin(holder.stdout.take().unwrap())
        .spawn()
        .unwrap();
    eventually("the route to start", || {
        read().contains("started").then_some(())
    });
    holder.kill().unwrap();
    holder.wait().unwrap();
    eventually("a killed Mira's route to stop", || {
        read().ends_with("stopped\n").then_some(())
    });
    orphaned.wait().unwrap();

    let refused = stand_in(
        &scratch("route-refused"),
        "echo 'listener already exists for port 8443' >&2\nexit 1",
    );
    let (_route, exited) = refused.serve(TARGET).unwrap();
    assert_eq!(
        eventually("the refused route to exit", || exited.try_recv().ok()),
        "listener already exists for port 8443"
    );
}
