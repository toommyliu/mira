mod accounts;
mod conflicts;
mod launch;
mod schedules;
mod setup_editor;
mod snapshots;

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use futures::FutureExt as _;
use gpui::{AppContext as _, Context, Window, px, size};
use reqwest::header::HeaderValue;

use super::{
    AddAccount, Ask, INPUTS_UNREADABLE, Manager, Page, SCRIPT_BROKEN, ScheduleForm, Scope, Stop,
    Topic, UNAVAILABLE, games, prepare_saved_setup,
    schedule::{self, Kind},
    setup_at_work, start_saved_setup,
};
use crate::{
    accounts::{
        Account, AccountId, Accounts, AccountsStore, account_settings,
        setups::{Assignment, Setup, SetupId},
    },
    data_file::block_replacement,
    fleet::commands::RunInputs,
    tabs::{
        jobs::ScriptPhase,
        launches::Attention,
        presence::{Character, Home, Login, Place, Presence, ScriptState, Summary, Waits},
        queue::QueuedJobId,
        registry::{TabRegistry, TabWindow},
        script::ScriptHost,
        setup::{
            Conflicts, DispatchOutcome, SetupCoordinator, StartMode, Unstarted, join_saved_setup,
            setup_done, setup_started,
        },
    },
    windows::{Client, client, single_window::refocus_when_lost},
};

const ROSTER: [(&str, &str, u32, &str); 10] = [
    ("main", "Twig", 100, "ArchPaladin"),
    ("alt1", "Twig", 100, "Legion Revenant"),
    ("alt2", "Twig", 100, "Void Highlord"),
    ("alt3", "Twig", 97, "Verus DoomKnight"),
    ("alt4", "Twig", 100, "Lord Of Order"),
    ("alt5", "Twig", 88, "Chaos Avenger"),
    ("alt6", "Twig", 100, "Dragon of Time"),
    (
        "account with a long name",
        "Twig",
        64,
        "Chrono ShadowHunter",
    ),
    ("alt7", "", 100, "Blaze Binder"),
    ("alt8", "Twig", 12, "Rogue"),
];
const DAILY: [&str; 8] = [
    "main",
    "alt2",
    "alt5",
    "alt6",
    "alt1",
    "alt4",
    "alt3",
    "accountwithalongname",
];

fn shown_scripts() -> PathBuf {
    std::env::temp_dir().join("aqw/scripts")
}

fn script(name: &str) -> PathBuf {
    shown_scripts().join(name)
}

struct SceneState {
    presences: HashMap<AccountId, Presence>,
    finished: HashMap<(AccountId, PathBuf), Instant>,
}

fn supply(presences: HashMap<AccountId, Presence>, cx: &mut gpui::App) {
    Client::bind(cx);
    TabRegistry::supply_presences(
        move |id| presences.get(id).cloned().unwrap_or(Presence::Closed(None)),
        cx,
    );
}

fn set_presence(id: AccountId, presence: Presence, cx: &mut gpui::App) {
    let mut presences = TabRegistry::presences(
        AccountsStore::read(cx).accounts().iter().map(Account::id),
        cx,
    );
    presences.insert(id, presence);
    supply(presences, cx);
}

fn start_run(
    setup: &str,
    at: Instant,
    finished: &HashMap<(AccountId, PathBuf), Instant>,
    cx: &mut gpui::App,
) {
    let id = id_of(setup, cx);
    let script = AccountsStore::read(cx)
        .setup(id)
        .unwrap()
        .script
        .clone()
        .unwrap();
    use crate::tabs::requests::MemberProgress;
    let presences = TabRegistry::presences(
        AccountsStore::read(cx).accounts().iter().map(Account::id),
        cx,
    );
    let states: Vec<_> = AccountsStore::read(cx)
        .setup(id)
        .unwrap()
        .members
        .iter()
        .filter_map(|member| {
            let account = member.id();
            let progress = if let Some(time) = finished
                .get(&(account.clone(), script.clone()))
                .filter(|time| **time >= at)
            {
                MemberProgress::Finished(*time)
            } else {
                let presence = presences.get(&account)?;
                if presence.running() == Some(&script) {
                    MemberProgress::Running(QueuedJobId::next())
                } else if presence.queued() == Some(&script) {
                    MemberProgress::Waiting(QueuedJobId::next())
                } else {
                    return None;
                }
            };
            Some((account, progress))
        })
        .collect();
    let (run, _) = cx
        .global_mut::<SetupCoordinator>()
        .begin(id, &script, true, at);
    for (account, progress) in states {
        run.fixture(account, progress);
    }
}

fn id(username: &str) -> AccountId {
    AccountId::of(username)
}

fn ended(name: &str, phase: ScriptPhase, at: Instant) -> ScriptState {
    ScriptState::test(script(name).to_str().unwrap(), phase, Some(at))
}

fn online(username: &str, area: &str, cell: &str, script: Option<ScriptState>) -> Presence {
    let (_, server, level, class) = ROSTER
        .iter()
        .find(|(name, ..)| name.replace(' ', "") == username)
        .copied()
        .unwrap();
    Presence::Open(Summary {
        place: Some(Place {
            server: Some(server.into()),
            area: Some(area.to_owned().into()),
            cell: Some(cell.to_owned().into()),
        }),
        character: Some(Character {
            level: Some(level),
            class: Some(class.into()),
        }),
        ..Summary::test(Login::Online, script)
    })
}

fn signing_in(login: Login) -> Presence {
    Presence::Open(Summary::test(login, None))
}

#[derive(Clone, Copy)]
enum Scene {
    NotStarted,
    MidRun,
    Done,
}

fn scene_state(
    scene: Scene,
    now: Instant,
    scripts: &std::path::Path,
) -> (SceneState, Option<Instant>) {
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let state =
        |name: &str, phase, at| ScriptState::test(scripts.join(name).to_str().unwrap(), phase, at);
    let ended = |name: &str, phase, at| state(name, phase, Some(at));
    let waiting = |name: &str| state(name, ScriptPhase::Queued, None);
    let mut presences = HashMap::new();
    let mut finished = HashMap::new();
    let started = match scene {
        Scene::NotStarted => {
            for username in DAILY {
                presences.insert(
                    id(username),
                    Presence::Closed(Some(ended(
                        "daily.ts",
                        ScriptPhase::Finished,
                        minutes(20 * 60),
                    ))),
                );
            }
            None
        }
        Scene::MidRun => {
            let running =
                |minutes_ago| ended("daily.ts", ScriptPhase::Running, minutes(minutes_ago));
            presences.extend([
                (
                    id("main"),
                    online("main", "yulgar", "Enter", Some(running(14))),
                ),
                (
                    id("alt2"),
                    online("alt2", "darkoviaforest", "r1", Some(running(9))),
                ),
                (
                    id("alt6"),
                    online(
                        "alt6",
                        "battleon",
                        "Enter",
                        Some(ended(
                            "daily.ts",
                            ScriptPhase::Failed("Bank is full".into()),
                            minutes(1),
                        )),
                    ),
                ),
                (
                    id("alt1"),
                    online(
                        "alt1",
                        "tercessuinotlim",
                        "m2",
                        Some(ended("daily.ts", ScriptPhase::NeedsInput, minutes(11))),
                    ),
                ),
                (id("alt8"), online("alt8", "battleon", "Enter", None)),
                (
                    id("alt5"),
                    signing_in(Login::Failed("login didn't reach server selection".into())),
                ),
                (id("alt3"), signing_in(Login::Loading(Some(46)))),
                (
                    id("accountwithalongname"),
                    Presence::Waiting(Waits::ToOpen(Some(waiting("daily.ts")))),
                ),
                (
                    id("alt4"),
                    Presence::Closed(Some(ended("daily.ts", ScriptPhase::Finished, minutes(20)))),
                ),
            ]);
            finished.insert((id("alt4"), scripts.join("daily.ts")), minutes(20));
            Some(minutes(32))
        }
        Scene::Done => {
            for (index, username) in DAILY.into_iter().enumerate() {
                let at = minutes(3 + index as u64 * 5);
                finished.insert((id(username), scripts.join("daily.ts")), at);
                let state = ended("daily.ts", ScriptPhase::Finished, at);
                presences.insert(
                    id(username),
                    if index % 2 == 0 {
                        online(username, "battleon", "Enter", Some(state))
                    } else {
                        Presence::Closed(Some(state))
                    },
                );
            }
            Some(minutes(50))
        }
    };
    (
        SceneState {
            presences,
            finished,
        },
        started,
    )
}

const NOW: &str = "2026-12-10T12:00:00Z";

fn init_schedules(
    dir: &std::path::Path,
    now: impl Fn() -> chrono::DateTime<chrono::Utc> + 'static,
    cx: &mut gpui::App,
) {
    crate::schedules::ScheduleDriver::open(dir.join("schedules.json"), now)
        .start(crate::fleet::commands::start_scheduled, cx);
}

fn fixed_now() -> chrono::DateTime<chrono::Utc> {
    NOW.parse().unwrap()
}

fn id_of(name: &str, cx: &gpui::App) -> SetupId {
    AccountsStore::read(cx)
        .setups()
        .iter()
        .find(|setup| setup.name == name)
        .unwrap_or_else(|| panic!("no setup is called {name}"))
        .id()
}

impl Manager {
    fn run(&mut self, targets: Vec<Account>, script: PathBuf, cx: &mut Context<Self>) {
        let ids = targets.iter().map(Account::id).collect();
        self.run_checked(ids, script, RunInputs::Current, HashMap::new(), cx);
    }

    fn edit_and_save(
        &mut self,
        id: SetupId,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.edit_setup(id, cx);
        edit(self, cx);
        self.save_setup_form(cx);
    }

    fn rename(&mut self, id: SetupId, name: &str, cx: &mut Context<Self>) {
        self.edit_and_save(id, cx, |manager, cx| {
            let input = manager.setup_form.as_ref().unwrap().name.clone();
            set_text(&input, name, cx);
        });
    }

    fn choose_setup_script(&mut self, id: SetupId, script: PathBuf, cx: &mut Context<Self>) {
        self.edit_and_save(id, cx, |manager, _| {
            manager.setup_form.as_mut().unwrap().script = Some(script);
        });
    }

    fn include(&mut self, id: SetupId, account: &Account, on: bool, cx: &mut Context<Self>) {
        self.edit_and_save(id, cx, |manager, cx| {
            manager.include_member(account.id(), on, cx)
        });
    }
}

fn supply_library(dir: &std::path::Path, source: Option<&str>, cx: &mut gpui::App) {
    use crate::{
        scripting::catalog::{CatalogEntry, ScriptSource, SourceKind},
        tabs::script_catalog::ScriptCatalog,
    };
    let entries = [
        ("daily.ts", "Daily"),
        ("hunt.ts", "Hunt"),
        ("warlord.ts", "Warlord"),
    ]
    .map(|(file, name)| CatalogEntry {
        path: dir.join(file),
        name: name.to_owned(),
        description: None,
        tags: Vec::new(),
        folder: None,
        source: source.map(|_| 0),
    });
    let sources = source.map(|name| ScriptSource {
        root: dir.to_path_buf(),
        name: name.into(),
        kind: SourceKind::Folder,
        problem: None,
    });
    ScriptCatalog::supply(sources.into_iter().collect(), entries.into(), cx);
}

fn write_scripts(dir: &std::path::Path) {
    for name in ["daily.ts", "warlord.ts", "hunt.ts"] {
        std::fs::write(dir.join(name), "export default function* () {}").unwrap();
    }
}

fn write_accounts(dir: &std::path::Path, scripts: &std::path::Path) -> PathBuf {
    let accounts: Vec<_> = ROSTER
        .iter()
        .map(|(name, server, ..)| {
            let mut account = serde_json::json!({
                "name": name,
                "username": name.replace(' ', ""),
                "password": "saved",
            });
            if !server.is_empty() {
                account["server"] = (*server).into();
            }
            account
        })
        .collect();
    let members: Vec<_> = DAILY
        .iter()
        .map(|username| serde_json::json!({ "username": username }))
        .collect();
    let path = dir.join("accounts.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "accounts": accounts,
            "setups": [
                { "name": "Daily", "script": scripts.join("daily.ts"), "members": members },
                {
                    "name": "Warlord farm",
                    "script": scripts.join("warlord.ts"),
                    "members": [{ "username": "main" }, { "username": "alt2" }],
                    "launch": { "newWindow": true, "grid": true },
                },
            ],
        }))
        .unwrap(),
    )
    .unwrap();
    path
}

const BROKEN: &str = "Army.\nexport default function* () {}";
const NEEDS_KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#;

fn accounts(cx: &gpui::App, usernames: &[&str]) -> Vec<Account> {
    AccountsStore::read(cx).named(
        &usernames
            .iter()
            .map(|username| id(username))
            .collect::<Vec<_>>(),
    )
}

fn open_manager<'a>(
    name: &str,
    view: Option<&str>,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_scripts(&dir);
    let path = write_accounts(&dir, &dir);
    cx.update(|cx| {
        mira_ui::init(cx);
        super::bind_keys(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        let executor = cx.background_executor().clone();
        let since = executor.now();
        AccountsStore::open(path).install(cx);
        account_settings::init(dir.join("characters"), cx);
        cx.set_global(crate::tabs::script_catalog::ScriptCatalog::default());
        init_schedules(&dir, move || fixed_now() + (executor.now() - since), cx);
        supply(
            scene_state(Scene::MidRun, Instant::now(), &dir).0.presences,
            cx,
        );
    });
    cx.run_until_parked();
    let (manager, cx) = cx.add_window_view(|window, cx| {
        let mut manager = Manager::new(cx);
        refocus_when_lost(manager.focus.clone(), window, cx);
        manager.page =
            Page::Overview(view.map_or(Scope::All, |name| Scope::Setup(id_of(name, cx))));
        manager
    });
    (manager, cx, dir)
}

fn init_client(dir: &std::path::Path, cx: &mut gpui::VisualTestContext) {
    cx.update(|_, cx| {
        client::init(
            dir.to_path_buf(),
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        )
    });
}

fn listed_in(
    client: &gpui::Entity<crate::windows::Client>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<(PathBuf, Option<crate::script_inputs::Values>)> {
    client.read_with(cx, |client, cx| {
        let [tab] = client.views().try_into().expect("one tab opened");
        let entries = tab.read(cx).script.entries();
        entries
            .into_iter()
            .map(|entry| (entry.script, entry.values))
            .collect()
    })
}

fn kills(count: u32) -> crate::script_inputs::Values {
    let mut values = crate::script_inputs::Values::new();
    values.insert("kills".into(), count.into());
    values
}

fn farm_home(dir: &std::path::Path) -> Home {
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    Home::Setup {
        id: saved.setup_named("Warlord farm").unwrap().id(),
        name: "Warlord farm".into(),
    }
}

fn start_one(setup: &Setup, cx: &mut gpui::App) {
    let started = super::start_saved_setup(
        setup,
        StartMode::Fresh,
        Conflicts::Ask,
        Attention::Background,
        cx,
    );
    assert!(started.is_ok());
}

fn queued(
    username: &str,
    cx: &mut gpui::TestAppContext,
) -> Option<(gpui::WindowHandle<client::Client>, PathBuf)> {
    cx.read(|cx| {
        let account = id(username);
        let window = Client::holding(&account, cx)?;
        let states = Client::presences_across(&games(cx), [account.clone()], cx);
        Some((window, states[&account].queued()?.to_path_buf()))
    })
}

fn bounds(
    selector: String,
    cx: &mut gpui::VisualTestContext,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    cx.debug_bounds(selector.leak())
}

fn set_text(input: &gpui::Entity<mira_ui::primitives::Input>, text: &str, cx: &mut gpui::App) {
    input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
}

fn accessibility_tree(cx: &mut gpui::VisualTestContext) -> serde_json::Value {
    serde_json::from_str(
        &cx.update(|window, _| window.debug_a11y_tree_json())
            .unwrap(),
    )
    .unwrap()
}

fn press_button(button: &str, cx: &mut gpui::VisualTestContext) {
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    for _ in 0..100 {
        let tree = accessibility_tree(cx);
        let focused = tree["gpui_focus"].as_str().unwrap_or_default();
        if tree["nodes"][focused]["element_id"]
            .as_str()
            .is_some_and(|id| id.contains(button))
        {
            cx.simulate_keystrokes("space");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("space").unwrap(),
            });
            cx.run_until_parked();
            return;
        }
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
    }
    panic!("Tab never reaches {button}");
}

struct FakeTab {
    account: AccountId,
    number: u64,
    revision: u64,
    job: Option<QueuedJobId>,
    log: gpui::Entity<crate::tabs::script_log::ScriptLog>,
    commands: Vec<crate::tabs::access::TabCommand>,
}

impl gpui::Global for FakeTab {}

fn fake_tab(username: &str, number: u64, cx: &mut gpui::App) {
    use crate::tabs::access::{TabControls, TabHandle};
    let log = cx.new(crate::tabs::script_log::ScriptLog::new);
    cx.set_global(FakeTab {
        account: id(username),
        number,
        revision: 0,
        job: Some(QueuedJobId::next()),
        log,
        commands: Vec::new(),
    });
    TabRegistry::supply_handles(
        |account, cx| {
            let tab = cx.try_global::<FakeTab>()?;
            (tab.account == *account).then_some(tab.number)
        },
        |number, cx| {
            let tab = cx
                .try_global::<FakeTab>()
                .filter(|tab| tab.number == number)?;
            let controls = TabControls {
                revision: tab.revision,
                run: true,
                replace: true,
                stop: true,
                login: true,
            };
            let mut handle = TabHandle::test(controls, tab.log.clone(), |command, cx| {
                cx.global_mut::<FakeTab>().commands.push(command);
                true
            });
            handle.latest_request = tab.job;
            Some(handle)
        },
        cx,
    );
}

fn notice(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Option<String> {
    manager.read_with(cx, |manager, _| {
        manager
            .notice
            .as_ref()
            .map(|notice| notice.text.to_string())
    })
}

struct Scheduled {
    dir: PathBuf,
    schedules: PathBuf,
    warlord: PathBuf,
    farm: SetupId,
}

impl Scheduled {
    fn saved(&self, setup: SetupId, field: &str) -> serde_json::Value {
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&self.schedules).unwrap()).unwrap();
        saved["setups"][schedule_key(setup)][field].clone()
    }

    fn tick_until_taken(&self, cx: &mut gpui::TestAppContext) {
        while self.saved(self.farm, "through") != "2026-12-10T05:02:00Z" {
            assert!(cx.executor().tick());
        }
    }

    fn script(&self, name: &str) -> PathBuf {
        let script = self.dir.join(name);
        std::fs::write(&script, "export default function* () {}").unwrap();
        script
    }

    fn save_setups(&self, setups: &[(SetupId, &str, &std::path::Path, &[&str])]) {
        let account = |username: &str| serde_json::json!({ "name": username, "username": username, "password": "saved" });
        let setups: Vec<_> = setups
            .iter()
            .map(|(id, name, script, members)| {
                let members: Vec<_> = members
                    .iter()
                    .map(|username| serde_json::json!({ "username": username }))
                    .collect();
                serde_json::json!({
                    "id": id,
                    "name": name,
                    "script": script,
                    "members": members,
                    "launch": { "newWindow": true },
                })
            })
            .collect();
        std::fs::write(
            self.dir.join("accounts.json"),
            serde_json::json!({
                "accounts": [account("main"), account("alt2"), account("alt3")],
                "setups": setups,
            })
            .to_string(),
        )
        .unwrap();
    }
}

fn assert_warlord_farm_never_starts(scheduled: &Scheduled, cx: &mut gpui::TestAppContext) {
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(setup_started(scheduled.farm, cx), None);
        assert_eq!(Client::holding(&id("main"), cx), None);
        assert_eq!(Client::holding(&id("alt2"), cx), None);
    });
}

fn schedule_key(setup: SetupId) -> String {
    serde_json::to_string(&setup).unwrap()
}

fn after_reset() -> serde_json::Value {
    serde_json::json!({
        "trigger": { "kind": "reset" },
        "through": "2026-12-09T06:00:00Z",
    })
}

fn open_with_schedules(
    name: &str,
    setups: serde_json::Value,
    cx: &mut gpui::TestAppContext,
) -> Scheduled {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let warlord = dir.join("warlord.ts");
    std::fs::write(&warlord, "export default function* () {}").unwrap();
    let path = dir.join("accounts.json");
    let account = |username: &str| serde_json::json!({ "name": username, "username": username, "password": "saved" });
    std::fs::write(
        &path,
        serde_json::json!({
            "accounts": [account("main"), account("alt2")],
            "setups": [{
                "id": 1,
                "name": "Warlord farm",
                "script": warlord,
                "members": [{ "username": "main" }, { "username": "alt2" }],
                "launch": { "newWindow": true },
            }],
        })
        .to_string(),
    )
    .unwrap();
    let schedules = dir.join("schedules.json");
    std::fs::write(
        &schedules,
        serde_json::json!({ "setups": setups }).to_string(),
    )
    .unwrap();
    let opened: chrono::DateTime<chrono::Utc> = "2026-12-10T05:03:00Z".parse().unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        client::init(
            dir.clone(),
            path.clone(),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        );
        let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
        supply(
            HashMap::from([(id("main"), online("main", "yulgar", "Enter", Some(hunting)))]),
            cx,
        );
        let executor = cx.background_executor().clone();
        let since = executor.now();
        init_schedules(&dir, move || opened + (executor.now() - since), cx);
    });
    let farm = Accounts::open(path)
        .unwrap()
        .setup_named("Warlord farm")
        .unwrap()
        .id();
    Scheduled {
        dir,
        schedules,
        warlord,
        farm,
    }
}
