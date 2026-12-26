use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    AnyWindowHandle, App, Entity, KeyUpEvent, Keystroke, TestAppContext, TestDispatcher,
    VisualTestContext,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::{
    accounts::{
        self, AccountId,
        account_settings::AccountSettingsStore,
        setups::{Setup, SetupId, Step},
    },
    army::Armies,
    automation::{
        auto_relogin::tests::published_while_a_script_switches_servers, sign_in::ConnectionStatus,
    },
    domain::player::Identity,
    packages, script_inputs,
    script_inputs::{Supplied, Values},
    scripting::Launch,
    settings::Settings,
    tabs::{
        jobs::{JobRequest, ResolvedStep, ScriptPhase},
        presence::Home,
        queue::QueueState,
        registry::TabWindow as _,
        resume::RESUME_FILE,
        script::ScriptHost as _,
        script_catalog::ScriptCatalog,
        setup::{self, Conflicts},
    },
    windows::{
        PlayerView,
        driver::{self, ClientWindow},
        migrations,
    },
};

const FOREVER: &str = r#"import { Effect } from "effect";
import { Script } from "mira";
export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {
  console.log(`${Script.inputs(inputs).kills} kills to go`);
  yield* Effect.never;
}
"#;

const LOG_FRAME: Duration = Duration::from_millis(16);

fn id(name: &str) -> AccountId {
    AccountId::of(name)
}

fn kills(count: u32) -> Values {
    Values::from_iter([("kills".into(), count.into())])
}

fn daily() -> Home {
    Home::Setup {
        id: SetupId::numbered(1),
        name: "Daily".into(),
    }
}

struct Data(TempDir);

fn accounts_file(accounts: &[(&str, &str)]) -> String {
    let accounts: Vec<_> = accounts
        .iter()
        .map(|(name, password)| json!({ "name": name, "username": name, "password": password }))
        .collect();
    json!({ "accounts": accounts }).to_string()
}

impl Data {
    fn new(start: Start) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let names = ["main", "alt", "third", "idle"];
        let data = Self(folder);
        data.write(
            "accounts.json",
            &accounts_file(&names.map(|name| (name, "hunter2"))),
        );
        data.settings(start, true);
        for name in names.into_iter().chain(["guest"]) {
            data.write(
                &format!("characters/{name}/settings.json"),
                &json!({ "scripts": { "safeStartStop": false } }).to_string(),
            );
        }
        data.write("hunt.ts", FOREVER);
        data.write("farm.ts", FOREVER);
        data
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, name: &str, contents: &str) {
        let path = self.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn settings(&self, start: Start, restart: bool) {
        Settings {
            start,
            restart_scripts_at_launch: restart,
            ..Default::default()
        }
        .save(&self.path().join("settings.json"))
        .unwrap();
    }

    fn saved(&self) -> Option<Value> {
        let bytes = fs::read(self.path().join(RESUME_FILE)).ok()?;
        Some(serde_json::from_slice(&bytes).unwrap())
    }

    fn plan(&self, account: &str, current: Option<(&str, u32)>, waiting: &[(&str, u32)]) -> Value {
        let job = |(script, count): (&str, u32)| json!({ "script": self.path().join(script), "values": { "kills": count } });
        let current = current.map(|current| {
            let mut job = job(current);
            job["queued"] = json!(true);
            job
        });
        json!({
            "account": account,
            "current": current,
            "playing": true,
            "waiting": waiting.iter().map(|row| job(*row)).collect::<Vec<_>>(),
        })
    }

    fn save(&self, accounts: &[Value]) -> Value {
        let file = json!({ "version": 1, "accounts": accounts });
        self.write(RESUME_FILE, &file.to_string());
        file
    }

    fn start(&self, opened: impl FnOnce(&mut App) + 'static) -> Mira {
        self.start_seeded(0, opened)
    }

    fn start_seeded(&self, seed: u64, opened: impl FnOnce(&mut App) + 'static) -> Mira {
        let cx = TestAppContext::build(TestDispatcher::new(seed), None);
        cx.executor().allow_parking();
        let data = self.path().to_owned();
        cx.update(|cx| {
            TabRegistry::on_quit(cx, || {});
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
            settings::load(data.join("settings.json"), |_, _| {}, cx);
            windows::bind_keys(cx);
            migrations::start(
                data.clone(),
                data.join("inputs"),
                move |stores, cx| {
                    let opening = open(&data, stores, cx);
                    opened(cx);
                    opening
                },
                cx,
            );
        });
        Mira {
            cx,
            data: self.path().to_owned(),
        }
    }

    fn launch(&self) -> Mira {
        let mira = self.start(|_| {});
        mira.cx.run_until_parked();
        mira
    }
}

fn open(data: &Path, stores: migrations::Stores, cx: &mut App) -> Task<bool> {
    packages::init_against(String::new(), data.join("packages"), data.join("skua"), cx);
    AccountSettingsStore::open(data.join("characters")).install(cx);
    cx.set_global(ScriptCatalog::new(data.join("scripts")));
    script_inputs::install(stores.inputs, cx);
    stores.accounts.install(cx);
    let mut tabs = TabRegistry::new(
        data.to_owned(),
        reqwest::header::HeaderValue::from_static("test"),
        Armies::new(data.join("armies")),
        Default::default(),
        cx,
    );
    tabs.detached = true;
    windows::register_client(tabs, cx);
    Restart::prepare(data, stores.schedules, cx).open(cx)
}

struct Mira {
    cx: TestAppContext,
    data: PathBuf,
}

impl Mira {
    fn quit(self) {
        self.cx.quit();
    }

    fn clients(&self) -> Vec<ClientWindow> {
        self.cx.read(driver::clients)
    }

    fn opened(&self) -> Vec<Option<AccountId>> {
        let clients = self.clients().into_iter();
        clients.flat_map(|client| client.tabs).collect()
    }

    fn tab(&self, account: &str) -> Entity<PlayerView> {
        self.cx
            .read(|cx| driver::tab(Some(&id(account)), cx))
            .unwrap_or_else(|| panic!("{account} has no tab"))
    }

    fn online(&self, account: &str) {
        let tab = self.tab(account);
        self.connect(&tab, account);
    }

    fn connect(&self, tab: &Entity<PlayerView>, character: &str) {
        let player = Identity {
            name: character.into(),
            guild: None,
            level: Some(100),
            class: None,
        };
        let status = ConnectionStatus::Online {
            server: None,
            player,
        };
        self.cx.update(|cx| driver::connection(tab, status, cx));
    }

    fn sign_in(&mut self, home: &Home, account: &str) {
        driver::open(home.clone(), false, &mut self.cx);
        self.cx.update(|cx| {
            let account = AccountsStore::read(cx)
                .account(&id(account))
                .unwrap()
                .clone();
            driver::in_window(home, cx, |client, window, cx| {
                client.launch(&account, Attention::Background, window, cx);
            });
        });
        driver::next_login(&mut self.cx);
        self.online(account);
    }

    fn enqueue(&self, account: &str, script: &str, count: u32, replace: bool) {
        let tab = self.tab(account);
        let request = self.request(script, count, replace);
        self.cx
            .update(|cx| tab.update(cx, |tab, cx| tab.enqueue_script(request, cx)));
    }

    fn request(&self, script: &str, count: u32, replace: bool) -> JobRequest {
        JobRequest {
            preset: None,
            script: self.data.join(script),
            values: kills(count).into(),
            replace,
        }
    }

    fn until(&self, what: &str, done: impl Fn(&App) -> bool) {
        for turn in 0..1000 {
            self.cx.run_until_parked();
            if self.cx.read(&done) {
                return;
            }
            if turn % 10 == 9 {
                self.cx.executor().advance_clock(LOG_FRAME);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{what} never happened");
    }

    fn logged(&self, account: &str) -> Vec<String> {
        let tab = self.tab(account);
        self.cx.read(|cx| lines(&tab, cx))
    }

    fn until_logged(&self, account: &str, line: &str) {
        self.until(&format!("{account} logging {line:?}"), |cx| {
            let tab = driver::tab(Some(&id(account)), cx).unwrap();
            lines(&tab, cx).iter().any(|logged| logged.contains(line))
        });
    }

    fn rows(&self, account: &str) -> Vec<(String, Option<Values>, QueueState)> {
        let tab = self.tab(account);
        let entries = self.cx.read(|cx| tab.read(cx).script().entries());
        entries
            .into_iter()
            .map(|row| {
                let name = row.script.file_name().unwrap().to_string_lossy();
                (name.into_owned(), row.values.as_deref().cloned(), row.state)
            })
            .collect()
    }

    fn live(&self, account: &str) -> bool {
        let tab = self.tab(account);
        self.cx.read(|cx| tab.read(cx).script().status().live)
    }

    fn rewrite_accounts(&self, accounts: &[(&str, &str)]) {
        fs::write(self.data.join("accounts.json"), accounts_file(accounts)).unwrap();
        self.cx.update(AccountsStore::reload);
    }

    fn until_queued(&self, account: &str) {
        while !self.cx.read(|cx| driver::waiting(&id(account), cx)) {
            assert!(self.cx.executor().tick(), "{account} was never queued");
        }
    }

    fn front(&self) -> AnyWindowHandle {
        self.cx.windows()[0]
    }

    fn text(&self) -> String {
        driver::front_text(self.front(), &self.cx)
    }

    fn relaunch(self, data: &Data) -> Mira {
        self.quit();
        data.launch()
    }

    fn stop_from_the_notice(&self) {
        assert!(self.text().contains("Stop"));
        let mut cx = VisualTestContext::from_window(self.front(), &self.cx);
        for key in ["f6", "tab", "enter"] {
            cx.simulate_keystrokes(key);
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse(key).unwrap(),
            });
        }
        cx.run_until_parked();
        assert!(!self.text().contains("Restarting scripts"));
    }
}

fn lines(tab: &Entity<PlayerView>, cx: &App) -> Vec<String> {
    let page = tab.read(cx).script_log().read(cx).page(None);
    let lines = page.lines.into_iter();
    lines
        .map(|line| {
            let detail = line.detail.unwrap_or_default();
            format!("{} {detail}", line.text)
        })
        .collect()
}

fn underway(phase: ScriptPhase) -> QueueState {
    QueueState::Underway(phase)
}

#[test]
fn accounts_from_every_window_come_back_in_one_client_window() {
    for start in [Start::Client, Start::Manager] {
        let data = Data::new(start);
        let mut mira = data.launch();
        driver::open(Home::Shared, true, &mut mira.cx);
        let guest = mira.cx.read(|cx| driver::tab(None, cx));
        let guest = guest.unwrap_or_else(|| {
            driver::open(daily(), true, &mut mira.cx);
            mira.cx.read(|cx| driver::tab(None, cx)).unwrap()
        });
        mira.connect(&guest, "guest");
        let launch = Launch {
            entry: data.path().join("farm.ts"),
            inputs: Supplied::Values(kills(1)),
        };
        mira.cx
            .update(|cx| guest.update(cx, |tab, cx| tab.start_script(launch, cx)));
        mira.sign_in(&Home::Shared, "main");
        mira.sign_in(&daily(), "alt");
        mira.sign_in(&Home::Shared, "third");
        mira.sign_in(&Home::Shared, "idle");
        mira.enqueue("main", "hunt.ts", 20, false);
        mira.enqueue("main", "hunt.ts", 50, false);
        mira.enqueue("alt", "hunt.ts", 7, false);
        mira.enqueue("third", "farm.ts", 3, false);
        for (account, line) in [
            ("main", "20 kills to go"),
            ("alt", "7 kills to go"),
            ("third", "3 kills to go"),
        ] {
            mira.until_logged(account, line);
        }
        assert_eq!(mira.clients().len(), 2);
        mira.quit();
        let mut saved = data.saved().unwrap();
        let accounts = saved["accounts"].as_array_mut().unwrap();
        accounts.sort_by_key(|plan| plan["account"].as_str().unwrap().to_owned());
        assert_eq!(
            *accounts,
            [
                data.plan("alt", Some(("hunt.ts", 7)), &[]),
                data.plan("main", Some(("hunt.ts", 20)), &[("hunt.ts", 50)]),
                data.plan("third", Some(("farm.ts", 3)), &[]),
            ]
        );

        let mut mira = data.launch();
        assert_eq!(data.saved(), None);
        driver::next_login(&mut mira.cx);
        driver::next_login(&mut mira.cx);
        let clients = mira.clients();
        let [client] = clients.as_slice() else {
            panic!("{clients:?}")
        };
        assert_eq!(client.setup, None);
        assert_eq!(client.shown, start == Start::Client);
        assert_eq!(client.tabs.len(), 3);
        assert_eq!(client.selected, client.tabs[0]);
        for account in ["main", "alt", "third"] {
            assert!(client.tabs.contains(&Some(id(account))), "{account}");
        }
        let windows = if start == Start::Client { 1 } else { 2 };
        assert_eq!(mira.cx.windows().len(), windows);
        assert!(mira.text().contains("Restarting scripts on 3 accounts"));

        mira.online("main");
        let alt = mira.tab("alt");
        mira.cx.update(|cx| {
            let failed = ConnectionStatus::Failed("Wrong password".into());
            driver::connection(&alt, failed, cx)
        });
        let third = mira.tab("third");
        mira.cx
            .update(|cx| driver::connection(&third, ConnectionStatus::ChooseServer, cx));
        mira.until_logged("main", "20 kills to go");
        assert_eq!(
            mira.rows("main"),
            [
                (
                    "hunt.ts".into(),
                    Some(kills(20)),
                    underway(ScriptPhase::Running)
                ),
                ("hunt.ts".into(), Some(kills(50)), QueueState::Waiting),
            ]
        );
        assert!(!mira.live("alt") && !mira.live("third"));
        mira.online("third");
        mira.until_logged("third", "3 kills to go");
        assert!(!mira.live("alt"));
        mira.quit();
    }
}

#[test]
fn mira_opens_as_usual_with_nothing_to_restart() {
    for start in [Start::Client, Start::Manager] {
        for restart in [true, false] {
            let data = Data::new(start);
            data.settings(start, restart);
            if !restart {
                data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
            }
            let mut mira = data.launch();
            assert_eq!(data.saved(), None);
            let blank = ClientWindow {
                setup: None,
                shown: true,
                selected: None,
                tabs: vec![None],
            };
            let expected = match start {
                Start::Client => vec![blank],
                Start::Manager => vec![],
            };
            assert_eq!(mira.clients(), expected);
            assert_eq!(mira.cx.windows().len(), 1);
            assert!(!mira.text().contains("script restarted"));
            assert!(!mira.text().contains("Restarting"));

            mira.sign_in(&Home::Shared, "main");
            if !restart {
                mira.enqueue("main", "hunt.ts", 20, false);
                mira.until_logged("main", "20 kills to go");
            }
            mira.quit();
            assert_eq!(data.saved(), None);
        }
    }
}

#[test]
fn only_work_that_was_still_wanted_comes_back() {
    let data = Data::new(Start::Client);
    let mut mira = data.launch();
    for account in ["main", "alt", "third", "idle"] {
        mira.sign_in(&Home::Shared, account);
        if account != "idle" {
            mira.enqueue(account, "hunt.ts", 20, false);
            mira.enqueue(account, "farm.ts", 50, false);
            mira.until_logged(account, "20 kills to go");
        }
    }
    let [main, alt, third] = ["main", "alt", "third"].map(|account| mira.tab(account));
    mira.cx.update(|cx| {
        main.update(cx, |tab, cx| tab.stop_script(cx));
        driver::connection(&alt, ConnectionStatus::LoggedOut, cx);
        driver::player_failed(&third, cx);
    });
    mira.cx.run_until_parked();
    mira.quit();
    assert_eq!(data.saved(), None);

    let mut mira = data.launch();
    mira.sign_in(&Home::Shared, "main");
    mira.enqueue("main", "hunt.ts", 20, false);
    mira.until_logged("main", "20 kills to go");
    let request = mira.request("hunt.ts", 7, false);
    mira.cx.update(|cx| {
        let library = AccountsStore::read(cx);
        let [main, alt, third] =
            ["main", "alt", "third"].map(|name| library.account(&id(name)).unwrap().clone());
        driver::in_window(&Home::Shared, cx, |client, window, cx| {
            client.close_account(&main.id(), window, cx);
            client.run_script(&alt, request, Attention::Background, window, cx);
            client.launch(&third, Attention::Background, window, cx);
        });
    });
    mira.quit();
    let saved = data.saved().unwrap();
    assert_eq!(
        saved["accounts"],
        json!([data.plan("alt", None, &[("hunt.ts", 7)])])
    );
}

#[test]
fn a_finished_script_does_not_restart_while_its_last_microtask_still_runs() {
    let data = Data::new(Start::Client);
    data.write(
        "once.ts",
        r#"import { Script } from "mira";
export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {
  Script.signal.addEventListener("abort", () => {
    Promise.resolve().then(() => {
      console.log("microtask running");
      for (;;) {}
    });
  });
}
"#,
    );
    let mut mira = data.launch();
    mira.sign_in(&Home::Shared, "main");
    mira.enqueue("main", "once.ts", 20, false);
    mira.until_logged("main", "microtask running");
    assert!(mira.live("main"));
    let mira = mira.relaunch(&data);
    assert_eq!(mira.opened(), [None]);
    mira.quit();
}

#[test]
fn an_account_whose_script_is_switching_servers_comes_back() {
    let data = Data::new(Start::Client);
    let mut mira = data.launch();
    mira.sign_in(&Home::Shared, "main");
    mira.enqueue("main", "hunt.ts", 20, false);
    mira.enqueue("main", "farm.ts", 50, false);
    mira.until_logged("main", "20 kills to go");
    let main = mira.tab("main");
    mira.cx.update(|cx| {
        for status in published_while_a_script_switches_servers() {
            driver::connection(&main, status, cx);
        }
    });
    assert!(mira.live("main"));
    let mira = mira.relaunch(&data);
    assert_eq!(mira.opened(), [Some(id("main"))]);
    mira.online("main");
    mira.until_logged("main", "20 kills to go");
    mira.quit();
    assert_eq!(
        data.saved().unwrap()["accounts"],
        json!([data.plan("main", Some(("hunt.ts", 20)), &[("farm.ts", 50)])])
    );
}

#[test]
fn a_player_that_fails_as_mira_quits_does_not_come_back() {
    let data = Data::new(Start::Client);
    let mut mira = data.launch();
    mira.sign_in(&Home::Shared, "main");
    mira.enqueue("main", "hunt.ts", 20, false);
    mira.until_logged("main", "20 kills to go");
    let main = mira.tab("main");
    mira.cx
        .read(|cx| main.read(cx).runtime().exit.fail("Renderer failed"));
    let mira = mira.relaunch(&data);
    assert_eq!(mira.opened(), [None]);
    mira.quit();
}

#[test]
fn an_account_without_a_saved_password_does_not_come_back() {
    let account = |password| accounts_file(&[("main", password)]);
    let data = Data::new(Start::Client);
    data.write("accounts.json", &account(""));
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let mut mira = data.launch();
    assert_eq!(mira.opened(), [None]);
    let text = mira.text();
    assert!(text.contains("No scripts restarted"), "{text}");
    assert!(
        text.contains("1 account has no saved username or password."),
        "{text}"
    );

    mira.sign_in(&Home::Shared, "main");
    mira.enqueue("main", "hunt.ts", 20, false);
    mira.until_logged("main", "20 kills to go");
    mira.quit();
    assert_eq!(data.saved(), None);

    data.write("accounts.json", &account("hunter2"));
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let mira = data.launch();
    assert_eq!(mira.opened(), [Some(id("main"))]);
    mira.quit();
}

#[test]
fn the_first_of_two_entries_for_an_account_decides_whether_it_comes_back() {
    let data = Data::new(Start::Client);
    data.write(
        "accounts.json",
        &accounts_file(&[("main", "hunter2"), ("main", "")]),
    );
    let mut mira = data.launch();
    mira.sign_in(&Home::Shared, "main");
    mira.enqueue("main", "hunt.ts", 20, false);
    mira.until_logged("main", "20 kills to go");
    let mira = mira.relaunch(&data);
    assert_eq!(mira.opened(), [Some(id("main"))]);
    mira.quit();

    data.write(
        "accounts.json",
        &accounts_file(&[("main", ""), ("main", "hunter2")]),
    );
    let mira = data.launch();
    assert_eq!(mira.opened(), [None]);
    mira.quit();
}

#[test]
fn clearing_a_password_before_the_window_opens_cancels_the_restart() {
    let data = Data::new(Start::Client);
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let path = data.path().join("accounts.json");
    let mira = data.start(move |cx| {
        fs::write(path, accounts_file(&[("main", "")])).unwrap();
        AccountsStore::reload(cx);
    });
    mira.cx.run_until_parked();
    assert_eq!(mira.opened(), [None]);
    assert!(!mira.text().contains("Restarting scripts"));
    mira.quit();
}

#[test]
fn clearing_a_password_before_the_manager_restarts_scripts_takes_the_notice_down() {
    let data = Data::new(Start::Manager);
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let path = data.path().join("accounts.json");
    let mira = data.start(move |cx| {
        fs::write(path, accounts_file(&[("main", "")])).unwrap();
        AccountsStore::reload(cx);
    });
    mira.cx.run_until_parked();
    assert_eq!(mira.clients(), []);
    assert!(!mira.text().contains("Restarting scripts"));
    mira.quit();
}

#[test]
fn a_restart_dropped_at_its_turn_to_sign_in_leaves_no_empty_window() {
    let blank = || ClientWindow {
        setup: None,
        shown: true,
        selected: None,
        tabs: vec![None],
    };
    let cleared: &[_] = &[("main", "")];
    let deleted: &[_] = &[("alt", "hunter2")];
    for start in [Start::Client, Start::Manager] {
        for accounts in [cleared, deleted] {
            let data = Data::new(start);
            data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
            let mira = data.start(|_| {});
            mira.until_queued("main");
            mira.rewrite_accounts(accounts);
            mira.cx.run_until_parked();
            if start == Start::Manager {
                assert_eq!(mira.clients(), []);
                assert_eq!(mira.cx.windows().len(), 1);
                mira.cx.update(windows::show_client);
                mira.cx.run_until_parked();
            }
            assert_eq!(mira.clients(), [blank()]);
            mira.quit();
        }
    }
}

#[test]
fn a_dropped_restart_keeps_the_hidden_window_a_later_run_waits_for() {
    for seed in 0..32 {
        let data = Data::new(Start::Manager);
        data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
        let script = data.path().join("farm.ts");
        let mut mira = data.start_seeded(seed, move |cx| {
            let members = vec![id("main"), id("alt")];
            let setup = Setup::new("Daily".into(), members, vec![Step::of(script.clone())]);
            let step = ResolvedStep {
                script,
                values: kills(5).into(),
                preset: None,
            };
            let accepted = PendingRuns::edit(cx).accept();
            setup::dispatch(
                &setup,
                vec![step],
                Conflicts::Enqueue,
                Attention::Background,
                accepted,
                cx,
            )
            .ok()
            .unwrap()
            .detach();
        });
        mira.until_queued("main");
        mira.cx
            .update(|cx| AccountsStore::remove_account(&id("main"), cx).ok().unwrap());
        mira.cx.run_until_parked();
        driver::next_login(&mut mira.cx);
        assert_eq!(mira.opened(), [Some(id("alt"))], "seed {seed}");
        mira.quit();
    }
}

#[test]
fn signing_in_by_hand_restores_waiting_work_only_with_a_saved_password() {
    for (password, expected) in [
        ("hunter2", &["hunt.ts", "farm.ts"][..]),
        ("", &["farm.ts"][..]),
    ] {
        let data = Data::new(Start::Client);
        data.save(&[
            data.plan("main", Some(("hunt.ts", 20)), &[]),
            data.plan("alt", Some(("hunt.ts", 7)), &[]),
        ]);
        let mut mira = data.launch();
        assert_eq!(mira.opened(), [Some(id("main"))]);
        let request = mira.request("farm.ts", 5, false);
        mira.cx.update(|cx| {
            let alt = AccountsStore::read(cx).account(&id("alt")).unwrap().clone();
            driver::in_window(&Home::Shared, cx, |client, window, cx| {
                client.run_script(&alt, request, Attention::Background, window, cx);
                client.new_tab(window, cx);
            });
        });
        mira.rewrite_accounts(&[("main", "hunter2"), ("alt", password)]);
        let blank = mira.cx.read(|cx| driver::tab(None, cx)).unwrap();
        mira.connect(&blank, "alt");
        let scripts: Vec<_> = mira.rows("alt").into_iter().map(|row| row.0).collect();
        assert_eq!(scripts, expected);
        driver::next_login(&mut mira.cx);
        assert_eq!(mira.opened(), ["main", "alt"].map(|name| Some(id(name))));
        mira.quit();
    }
}

#[test]
fn clearing_a_password_before_its_turn_to_sign_in_leaves_only_newer_work() {
    let data = Data::new(Start::Client);
    data.save(&[
        data.plan("main", Some(("hunt.ts", 20)), &[]),
        data.plan("alt", Some(("hunt.ts", 7)), &[]),
        data.plan("third", Some(("hunt.ts", 3)), &[]),
    ]);
    let mut mira = data.launch();
    assert_eq!(mira.opened(), [Some(id("main"))]);
    let request = mira.request("farm.ts", 5, false);
    mira.cx.update(|cx| {
        let third = AccountsStore::read(cx)
            .account(&id("third"))
            .unwrap()
            .clone();
        driver::in_window(&Home::Shared, cx, |client, window, cx| {
            client.run_script(&third, request, Attention::Background, window, cx);
        });
    });
    data.write(
        "accounts.json",
        &accounts_file(&[("main", "hunter2"), ("alt", ""), ("third", "")]),
    );
    mira.cx
        .update(|cx| cx.spawn(async |cx| AccountsStore::sync(cx).await.unwrap()))
        .detach();
    mira.cx.run_until_parked();
    driver::next_login(&mut mira.cx);
    assert_eq!(mira.opened(), [Some(id("main"))]);
    driver::next_login(&mut mira.cx);
    assert_eq!(mira.opened(), ["main", "third"].map(|name| Some(id(name))));
    let scripts: Vec<_> = mira.rows("third").into_iter().map(|row| row.0).collect();
    assert_eq!(scripts, ["farm.ts"]);
    mira.quit();
}

#[test]
fn a_notice_that_left_by_itself_stays_gone_in_the_next_window() {
    let data = Data::new(Start::Client);
    data.save(&[data.plan("removed", Some(("hunt.ts", 20)), &[])]);
    let mut mira = data.launch();
    assert!(mira.text().contains("No scripts restarted"));
    mira.cx.executor().advance_clock(Duration::from_secs(6));
    mira.cx.run_until_parked();
    let first = mira.front();
    mira.cx
        .update(|cx| first.update(cx, |_, window, _| window.remove_window()))
        .unwrap();
    mira.cx.run_until_parked();
    assert!(mira.cx.windows().is_empty());
    driver::open(Home::Shared, true, &mut mira.cx);
    assert!(!mira.text().contains("No scripts restarted"));
    mira.quit();
}

#[test]
fn quitting_while_the_restart_signs_in_saves_each_plan_once() {
    let data = Data::new(Start::Client);
    let saved = data.save(&[
        data.plan("main", Some(("hunt.ts", 20)), &[("hunt.ts", 50)]),
        data.plan("alt", Some(("hunt.ts", 7)), &[]),
        data.plan("third", None, &[("farm.ts", 3), ("farm.ts", 4)]),
    ]);
    let by_account = |file: Value| {
        let mut accounts = file["accounts"].as_array().unwrap().clone();
        accounts.sort_by_key(|plan| plan["account"].as_str().unwrap().to_owned());
        accounts
    };
    let saved = by_account(saved);

    for logins in 0..3 {
        let mut mira = data.launch();
        for _ in 0..logins {
            driver::next_login(&mut mira.cx);
        }
        assert_eq!(mira.opened().len(), logins + 1);
        assert_eq!(data.saved(), None);
        mira.quit();
        assert_eq!(by_account(data.saved().unwrap()), saved, "{logins} logins");
    }
}

#[test]
fn quitting_before_the_window_opens_keeps_every_plan() {
    let data = Data::new(Start::Client);
    let saved = data.save(&[
        data.plan("main", Some(("hunt.ts", 20)), &[("hunt.ts", 50)]),
        data.plan("alt", Some(("hunt.ts", 7)), &[]),
    ]);
    let mira = data.start(|_| {});
    while data.saved().is_some() {
        assert!(mira.cx.executor().tick());
    }
    assert!(mira.clients().is_empty());
    mira.quit();
    assert_eq!(data.saved(), Some(saved));
}

#[test]
fn stop_on_the_notice_ends_restored_work_and_leaves_newer_work_alone() {
    let data = Data::new(Start::Client);
    data.save(&[
        data.plan("main", Some(("hunt.ts", 20)), &[("hunt.ts", 50)]),
        data.plan("alt", Some(("hunt.ts", 7)), &[]),
        data.plan("third", Some(("hunt.ts", 3)), &[]),
        data.plan("idle", Some(("hunt.ts", 4)), &[]),
    ]);
    let mut mira = data.launch();
    driver::next_login(&mut mira.cx);
    mira.online("main");
    mira.until_logged("main", "20 kills to go");
    mira.online("alt");
    mira.until_logged("alt", "7 kills to go");
    mira.enqueue("alt", "farm.ts", 9, true);
    mira.until_logged("alt", "9 kills to go");
    assert_eq!(mira.opened().len(), 2);

    let request = mira.request("farm.ts", 5, true);
    mira.cx.update(|cx| {
        let third = AccountsStore::read(cx)
            .account(&id("third"))
            .unwrap()
            .clone();
        driver::in_window(&Home::Shared, cx, |client, window, cx| {
            client.run_script(&third, request, Attention::Background, window, cx);
        });
    });
    mira.stop_from_the_notice();
    let main = mira.tab("main");
    mira.until("main stopping", |cx| !main.read(cx).script().status().live);
    for _ in 0..2 {
        driver::next_login(&mut mira.cx);
    }
    assert_eq!(
        mira.opened(),
        ["main", "alt", "third"].map(|name| Some(id(name)))
    );
    mira.online("third");
    mira.until_logged("third", "5 kills to go");
    assert!(
        !mira
            .logged("third")
            .iter()
            .any(|line| line.contains("3 kills"))
    );
    assert!(mira.live("alt"));
    mira.quit();
    assert_eq!(
        data.saved().unwrap()["accounts"],
        json!([
            data.plan("alt", Some(("farm.ts", 9)), &[]),
            data.plan("third", Some(("farm.ts", 5)), &[]),
        ])
    );
}

#[test]
fn a_newer_request_outranks_a_restart_that_has_not_reached_its_window() {
    let data = Data::new(Start::Client);
    data.save(&[
        data.plan("main", Some(("hunt.ts", 20)), &[]),
        data.plan("alt", Some(("hunt.ts", 7)), &[]),
    ]);
    let mira = data.start(|cx| PendingRuns::edit(cx).cancel(&id("main")));
    mira.cx.run_until_parked();
    assert_eq!(mira.opened(), [Some(id("alt"))]);
    mira.quit();
    assert_eq!(
        data.saved().unwrap()["accounts"],
        json!([data.plan("alt", Some(("hunt.ts", 7)), &[])])
    );
}

#[test]
fn a_restart_cancelled_before_its_window_opens_leaves_a_blank_tab() {
    let data = Data::new(Start::Client);
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let mira = data.start(|cx| PendingRuns::edit(cx).cancel(&id("main")));
    mira.cx.run_until_parked();
    assert_eq!(mira.opened(), [None]);
    mira.quit();
}

#[test]
fn a_due_schedule_outranks_a_restart_even_when_its_script_is_gone() {
    let data = Data::new(Start::Client);
    let setup = Setup::new(
        "Daily".into(),
        vec![id("main")],
        vec![Step::of(data.path().join("gone.ts"))],
    )
    .with_id(SetupId::numbered(1));
    accounts::write_setups(data.path(), vec![setup]);
    let key = json!(SetupId::numbered(1));
    let days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let through = chrono::Utc::now() - chrono::TimeDelta::days(2);
    let schedule = json!({ "trigger": { "at": "03:00:00", "days": days }, "through": through });
    data.write(
        "schedules.json",
        &json!({ "setups": { key.as_str().unwrap(): schedule } }).to_string(),
    );
    data.save(&[
        data.plan("main", Some(("hunt.ts", 20)), &[]),
        data.plan("alt", Some(("hunt.ts", 7)), &[]),
        json!({
            "account": "removed",
            "current": { "script": "/hunt.ts", "values": {}, "queued": false },
            "playing": false,
            "waiting": [],
        }),
    ]);
    let mira = data.launch();
    let text = mira.text();
    assert!(text.contains("Restarting scripts on 1 account"), "{text}");
    assert!(
        text.contains("A scheduled run took priority on 1 account. 1 account is no longer saved.")
    );
    mira.cx.read(|cx| {
        let planned = crate::schedules::planned(SetupId::numbered(1), cx).unwrap();
        assert_ne!(
            planned.last.unwrap().result,
            crate::schedules::RunResult::Started
        );
    });
    assert_eq!(mira.opened(), [Some(id("alt"))]);
    mira.quit();
}

#[test]
fn one_file_restarts_scripts_in_one_launch_only() {
    let data = Data::new(Start::Client);
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let first = data.launch();
    let second = data.launch();
    assert_eq!(first.opened(), [Some(id("main"))]);
    assert_eq!(second.opened(), [None]);
    second.quit();
    drop(first);
    let third = data.launch();
    assert_eq!(third.opened(), [None]);
    third.quit();
}

#[test]
fn quitting_during_a_migration_leaves_the_file_alone() {
    let data = Data::new(Start::Client);
    let saved = data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    data.start(|_| panic!("launched after quitting")).quit();
    assert_eq!(data.saved(), Some(saved));
}

#[test]
fn an_unreadable_file_is_reported_and_deleted() {
    for contents in ["{ not json", r#"{ "version": 9, "accounts": [] }"#] {
        let data = Data::new(Start::Client);
        data.write(RESUME_FILE, contents);
        let mira = data.launch();
        let text = mira.text();
        assert!(
            text.contains("Mira couldn't read the list of scripts to restart."),
            "{text}"
        );
        assert_eq!(mira.opened(), [None]);
        assert!(!data.path().join(RESUME_FILE).exists());
        mira.quit();
    }
}

#[test]
fn nothing_restarts_while_the_accounts_cannot_be_read() {
    let data = Data::new(Start::Client);
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    fs::remove_file(data.path().join("accounts.json")).unwrap();
    fs::create_dir(data.path().join("accounts.json")).unwrap();
    let mira = data.launch();
    let text = mira.text();
    assert!(text.contains("Mira didn't restart your scripts"), "{text}");
    assert_eq!(mira.opened(), [None]);
    assert_eq!(data.saved(), None);
    mira.quit();
}

#[test]
fn nothing_restarts_when_a_converted_schedules_file_left_out_an_entry() {
    let data = Data::new(Start::Client);
    let [damaged, legacy] =
        [1, 2].map(|setup| json!(SetupId::numbered(setup)).as_str().unwrap().to_owned());
    let through = chrono::Utc::now();
    let schedules = json!({ "setups": {
        damaged: { "trigger": { "at": "invalid", "days": ["Mon"] }, "through": through },
        legacy: { "trigger": { "kind": "reset" }, "through": through },
    } });
    data.write("schedules.json", &schedules.to_string());
    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let mira = data.launch();
    let text = mira.text();
    assert!(text.contains("Mira didn't restart your scripts"), "{text}");
    assert_eq!(mira.opened(), [None]);
    let converted = fs::read_to_string(data.path().join("schedules.json")).unwrap();
    assert!(!converted.contains("reset"), "{converted}");
    mira.quit();

    data.save(&[data.plan("main", Some(("hunt.ts", 20)), &[])]);
    let mira = data.launch();
    assert_eq!(mira.opened(), [Some(id("main"))]);
    mira.quit();
}

#[test]
fn scripts_restart_from_their_current_files_one_step_at_a_time() {
    let data = Data::new(Start::Client);
    data.save(&[data.plan(
        "main",
        Some(("hunt.ts", 20)),
        &[
            ("broken.ts", 1),
            ("gone.ts", 2),
            ("strict.ts", 50),
            ("farm.ts", 60),
        ],
    )]);
    data.write(
        "hunt.ts",
        r#"import { Script } from "mira";
export const inputs = {
  kills: { type: "number", label: "Kills" },
  room: { type: "number", label: "Room", default: 9 },
};
export default function* () {
  const { kills, room } = Script.inputs(inputs);
  console.log(`updated ${kills} in room ${room}`);
}
"#,
    );
    data.write("broken.ts", "export default function* () {");
    data.write(
        "strict.ts",
        r#"export const inputs = { kills: { type: "number", label: "Kills", max: 10 } };
export default function* () { console.log("strict ran"); }
"#,
    );
    let mira = data.launch();
    assert!(
        mira.logged("main")
            .iter()
            .all(|line| !line.contains("broken"))
    );
    mira.online("main");
    mira.until_logged("main", "60 kills to go");
    let logged = mira.logged("main").join("\n");
    assert!(logged.contains("updated 20 in room 9"), "{logged}");
    for script in ["broken.ts", "gone.ts", "strict.ts"] {
        assert!(logged.contains(&format!("{script} failed")), "{logged}");
    }
    assert!(!logged.contains("strict ran"), "{logged}");
    mira.quit();
    assert_eq!(
        data.saved().unwrap()["accounts"],
        json!([data.plan("main", Some(("farm.ts", 60)), &[])])
    );
}
