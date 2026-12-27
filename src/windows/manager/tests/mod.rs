mod account_page;
mod accounts;
mod conflicts;
mod launch;
mod overview;
mod redact;
mod run_dialog;
mod schedules;
mod search;
mod setup_form;
mod setup_menu;
mod snapshots;
mod window_drag;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{AppContext as _, Context, Task, Window, px, size};
use reqwest::header::HeaderValue;

use super::{
    Ask, INPUTS_UNREADABLE, Manager, Page, Says, ScheduleForm, Scope, Topic, UNAVAILABLE, games,
    schedule,
};
use crate::{
    accounts::{
        Account, AccountId, Accounts, AccountsStore, account_settings,
        setups::{Launch, Setup, SetupId, Step},
    },
    automation::auto_relogin::Relogin,
    data_file::block_replacement,
    ids::TabId,
    scripting::{DialogId, DialogRequest},
    tabs::{
        access::{PendingRuns, TabCommand, TabControls, TabHandle, TabSummary},
        dialogs::ActiveDialog,
        jobs::{ResolvedStep, ScriptPhase},
        launches::Attention,
        presence::{
            Character, Home, Login, Place, Presence, ScriptState, Standing, Summary, Waits,
        },
        queue::QueuedJobId,
        registry::{TabRegistry, TabWindow},
        script::{QueuedJobSummary, ScriptHost},
        script_log::ScriptLog,
        setup::{BusyMembers, Conflicts, DispatchOutcome, dispatch, stoppable},
    },
    windows::{Client, client, single_window::keep_focus},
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

fn supply(presences: HashMap<AccountId, Presence>, cx: &mut gpui::App) {
    Client::bind(cx);
    TabRegistry::supply_presences(
        move |id| presences.get(id).cloned().unwrap_or(Presence::Closed(None)),
        cx,
    );
}

fn block_dotnet(dir: &std::path::Path) -> (PathBuf, PathBuf) {
    let resources = dir.join("Resources");
    crate::scripting::fake_skua_runner(&resources, "#!/bin/sh\nexit 150\n");
    crate::scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            dir.join("private"),
            Default::default(),
            Default::default(),
        ),
        dir.to_owned(),
        dir.join("packages"),
        dir.join("cache"),
    );
    let runtime = dir.join("private");
    let saved = dir.join("saved-runtime");
    std::fs::rename(&runtime, &saved).unwrap();
    std::fs::write(&runtime, "blocked").unwrap();
    (runtime, saved)
}

fn set_presence(id: AccountId, presence: Presence, cx: &mut gpui::App) {
    let mut presences = TabRegistry::presences(
        AccountsStore::read(cx).accounts().iter().map(Account::id),
        cx,
    );
    presences.insert(id, presence);
    supply(presences, cx);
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

fn scene_presences(
    scene: Scene,
    now: Instant,
    scripts: &std::path::Path,
) -> HashMap<AccountId, Presence> {
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let state =
        |name: &str, phase, at| ScriptState::test(scripts.join(name).to_str().unwrap(), phase, at);
    let ended = |name: &str, phase, at| state(name, phase, Some(at));
    let waiting = |name: &str| state(name, ScriptPhase::Queued, None);
    let mut presences = HashMap::new();
    match scene {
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
                    Presence::Waiting(Waits::to_open(waiting("daily.ts"))),
                ),
                (
                    id("alt4"),
                    Presence::Closed(Some(ended("daily.ts", ScriptPhase::Finished, minutes(20)))),
                ),
            ]);
        }
        Scene::Done => {
            for (index, username) in DAILY.into_iter().enumerate() {
                let at = minutes(3 + index as u64 * 5);
                let state = ended("daily.ts", ScriptPhase::Finished, at);
                presences.insert(
                    id(username),
                    online(username, "battleon", "Enter", Some(state)),
                );
            }
        }
    }
    presences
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
    setup_named(name, cx).id()
}

fn setup_named(name: &str, cx: &gpui::App) -> Setup {
    AccountsStore::read(cx)
        .setups()
        .iter()
        .find(|setup| setup.name == name)
        .unwrap_or_else(|| panic!("no setup is called {name}"))
        .clone()
}

fn change_setup(id: SetupId, cx: &mut gpui::App, change: impl FnOnce(&mut Setup)) {
    AccountsStore::edit_setup(id, change, cx).unwrap();
}

fn rename(id: SetupId, name: &str, cx: &mut gpui::App) {
    change_setup(id, cx, |setup| setup.name = name.into());
}

fn set_script(id: SetupId, script: Option<PathBuf>, cx: &mut gpui::App) {
    change_setup(id, cx, |setup| {
        setup.queue = script.into_iter().map(Step::of).collect();
    });
}

fn page_of(setup: Option<&str>, cx: &gpui::App) -> Page {
    Page::Overview(setup.map_or(Scope::All, |name| Scope::Setup(id_of(name, cx))))
}

fn write_scripts(dir: &std::path::Path) {
    for name in ["daily.ts", "warlord.ts", "hunt.ts"] {
        std::fs::write(dir.join(name), "export default function* () {}").unwrap();
    }
}

fn write_accounts(dir: &std::path::Path, scripts: &std::path::Path) {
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
    std::fs::write(
        dir.join("accounts.json"),
        serde_json::json!({ "version": 2, "accounts": accounts, "setups": [] }).to_string(),
    )
    .unwrap();
    let daily = Setup::new(
        "Daily".into(),
        DAILY.map(id).into(),
        vec![Step::of(scripts.join("daily.ts"))],
    );
    let mut farm = Setup::new(
        "Warlord farm".into(),
        ["main", "alt2"].map(id).into(),
        vec![Step::of(scripts.join("warlord.ts"))],
    );
    farm.launch = Launch {
        new_window: true,
        grid: true,
    };
    let setups = vec![
        daily.with_id(SetupId::numbered(1)),
        farm.with_id(SetupId::numbered(2)),
    ];
    crate::accounts::write_setups(dir, setups);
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
    setup: Option<&str>,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_scripts(&dir);
    write_accounts(&dir, &dir);
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("inputs"), cx);
        let executor = cx.background_executor().clone();
        let since = executor.now();
        crate::accounts::install_from(&dir, cx);
        account_settings::init(dir.join("characters"), cx);
        init_schedules(&dir, move || fixed_now() + (executor.now() - since), cx);
        supply(scene_presences(Scene::MidRun, Instant::now(), &dir), cx);
    });
    cx.run_until_parked();
    let (manager, cx) = cx.add_window_view(|window, cx| {
        let mut manager = Manager::new(cx);
        manager.page = page_of(setup, cx);
        keep_focus(manager.focus.clone(), window, cx);
        manager
    });
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&manager.read(cx).focus.clone(), cx);
    });
    (manager, cx, dir)
}

const SKUA_COMPILER: &str = r#"#!/bin/sh
[ -e "$MIRA_SKUA_DIR/no-dotnet" ] && exit 150
script="${7##*/}"
echo "$script" >> "$MIRA_SKUA_DIR/compiled"
case "$script" in
    Legion.cs) options='"fields":[
        {"key":"kills","label":"Kills","kind":"integer","default":1},
        {"key":"Boost","label":"Use boosts","kind":"boolean","default":true},
        {"key":"Mode","label":"Mode","kind":"select","default":"Solo","options":["Solo","Army"]}
    ]' ;;
    Nulgath.cs) options='"fields":[],"unread":"Inventory unavailable"' ;;
    *) options='"fields":[]' ;;
esac
[ -e "$MIRA_SKUA_DIR/unread" ] && options='"fields":[],"unread":"Inventory unavailable"'
echo "{\"ok\":{\"assembly\":\"Script.dll\",\"class\":\"Script\",\"options\":{$options}}}" | /usr/bin/tr -d '\n'
"#;

// Skua's runtime and home are process-wide.
fn skua_home() -> Option<PathBuf> {
    use std::{env, process::Command, thread};

    const HOME: &str = "MIRA_TEST_MANAGER_SKUA";
    let Some(home) = env::var_os(HOME).map(PathBuf::from) else {
        let home = crate::test_support::scratch("manager-skua");
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(HOME, &home)
            .status()
            .unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert!(status.success());
        return None;
    };
    let resources = home.join("Resources");
    crate::scripting::fake_skua_runner(&resources, SKUA_COMPILER);
    crate::scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            home.join("private"),
            Default::default(),
            Default::default(),
        ),
        home.clone(),
        home.join("packages"),
        home.join("cache"),
    );
    Some(home)
}

fn until(mut done: impl FnMut() -> bool) {
    let asked = Instant::now();
    while !done() {
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "it never happened"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn init_client(dir: &std::path::Path, cx: &mut gpui::VisualTestContext) {
    cx.update(|_, cx| {
        client::init(
            dir.to_path_buf(),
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
            .map(|entry| (entry.script, entry.values.as_deref().cloned()))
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
    let mut setups = saved.setups().list().iter();
    let farm = setups.find(|setup| setup.name == "Warlord farm").unwrap();
    Home::Setup {
        id: farm.id(),
        name: "Warlord farm".into(),
    }
}

fn start_now(
    setup: &Setup,
    conflicts: Conflicts,
    attention: Attention,
    cx: &mut gpui::App,
) -> Task<DispatchOutcome> {
    let steps = setup.queue.iter().map(|step| ResolvedStep {
        script: step.script.clone(),
        values: Default::default(),
        preset: step.preset,
    });
    let accepted = PendingRuns::edit(cx).accept();
    let Ok(started) = dispatch(setup, steps.collect(), conflicts, attention, accepted, cx) else {
        panic!("the setup should start");
    };
    started
}

fn start_one(setup: &Setup, cx: &mut gpui::App) {
    start_now(setup, Conflicts::Ask, Attention::Background, cx).detach();
}

fn dispatched(username: &str, cx: &gpui::App) -> bool {
    let account = id(username);
    PendingRuns::dispatched_script(&account, cx).is_some()
        || Client::holding(&account, cx).is_some()
}

fn at_work(setup: &Setup, cx: &gpui::App) -> (usize, usize) {
    let presences = TabRegistry::presences(setup.members.iter().cloned(), cx);
    let found = stoppable(
        presences
            .iter()
            .map(|(id, presence)| (id.clone(), presence)),
        cx,
    );
    (found.running.len(), found.waiting.len())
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

fn click(selector: &'static str, cx: &mut gpui::VisualTestContext) {
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
}

fn focused(cx: &mut gpui::VisualTestContext) -> String {
    let tree = accessibility_tree(cx);
    let node = tree["gpui_focus"].as_str().unwrap_or_default();
    let label = &tree["nodes"][node]["aria"]["label"];
    label.as_str().unwrap_or_default().to_owned()
}

fn tab_to(label: &str, cx: &mut gpui::VisualTestContext) {
    for _ in 0..80 {
        if focused(cx) == label {
            return;
        }
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
    }
    panic!("tab never reaches {label}");
}

fn press(label: &str, cx: &mut gpui::VisualTestContext) {
    tab_to(label, cx);
    keystroke("enter", cx);
}

fn keystroke(key: &'static str, cx: &mut gpui::VisualTestContext) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
    });
    cx.run_until_parked();
}

fn supply_catalog(cx: &mut gpui::App) {
    use crate::{
        scripting::catalog::{CatalogEntry, ScriptSource, SourceKind},
        tabs::script_catalog::ScriptCatalog,
    };
    cx.set_global(ScriptCatalog::default());
    let source = |name: &str| ScriptSource {
        root: shown_scripts(),
        name: name.into(),
        kind: SourceKind::Folder,
        problem: None,
    };
    let entry =
        |file: &str, name: &str, folder: Option<&str>, about: &str, tags: &[&str]| CatalogEntry {
            path: script(file),
            name: name.into(),
            description: (!about.is_empty()).then(|| about.into()),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            folder: folder.map(str::to_owned),
            source: Some(usize::from(file.ends_with(".cs"))),
        };
    ScriptCatalog::supply(
        vec![source("My scripts"), source("Skua")],
        vec![
            entry(
                "daily.ts",
                "Daily quests",
                Some("dailies"),
                "Turns in every daily quest the account has unlocked.",
                &["daily", "quests"],
            ),
            entry(
                "warlord.ts",
                "Warlord farm",
                Some("farming"),
                "Farms Warlord medals until the bank holds the target.",
                &["farm"],
            ),
            entry(
                "hunt.ts",
                "Hunt",
                Some("farming"),
                "Hunts one monster for a drop.",
                &[],
            ),
            entry(
                "Legion.cs",
                "Legion Revenant",
                None,
                "Runs the full Legion Revenant questline.",
                &["skua", "class"],
            ),
        ],
        cx,
    );
}

fn tab_for(username: &str, presence: &Presence) -> TabSummary {
    let Presence::Open(status) = presence else {
        panic!("{username} has no tab");
    };
    TabSummary {
        account: Some(id(username)),
        active_dialog: None,
        input_job: status.asking().then(QueuedJobId::next),
        queue: Arc::from([]),
        queue_paused: false,
        id: TabId::next(),
        setup: None,
        title: username.to_owned().into(),
        status: status.clone(),
        controls: TabControls {
            revision: 0,
            run: true,
            replace: true,
            stop: true,
            login: false,
        },
    }
}

fn asking(username: &str, request: DialogRequest) -> (Presence, TabSummary) {
    let waiting = ended(
        "daily.ts",
        ScriptPhase::NeedsInput,
        Instant::now() - Duration::from_secs(8 * 60),
    );
    let presence = online(username, "battleon", "Enter", Some(waiting));
    let mut tab = tab_for(username, &presence);
    tab.active_dialog = Some(Arc::new(ActiveDialog {
        reply_id: DialogId(1),
        script: script("daily.ts"),
        request,
    }));
    (presence, tab)
}

fn waiting_job(name: &str) -> QueuedJobSummary {
    QueuedJobSummary {
        id: QueuedJobId::next(),
        script: script(name),
        script_name: name.to_owned().into(),
        phase: ScriptPhase::Queued,
        took: None,
    }
}

struct FakeTab {
    account: AccountId,
    number: u64,
    revision: u64,
    log: gpui::Entity<ScriptLog>,
    commands: Vec<TabCommand>,
}

impl gpui::Global for FakeTab {}

fn fake_tab(username: &str, number: u64, cx: &mut gpui::App) {
    let log = cx.new(ScriptLog::new);
    cx.set_global(FakeTab {
        account: id(username),
        number,
        revision: 0,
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
            handle.account = Some(tab.account.clone());
            Some(handle)
        },
        cx,
    );
}

fn notice(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Option<String> {
    manager.read_with(cx, |manager, cx| {
        let notice = manager.notice.as_ref()?;
        Some(notice.says(cx).to_string())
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
        let setups = setups.iter().map(|(setup, name, script, members)| {
            let members = members.iter().map(|username| id(username)).collect();
            let mut saved = Setup::new((*name).into(), members, vec![Step::of(*script)]);
            saved.launch.new_window = true;
            saved.with_id(*setup)
        });
        crate::accounts::write_setups(&self.dir, setups.collect());
    }
}

fn assert_warlord_farm_never_starts(_: &Scheduled, cx: &mut gpui::TestAppContext) {
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(!dispatched("main", cx));
        assert!(!dispatched("alt2", cx));
    });
}

fn schedule_key(setup: SetupId) -> String {
    let key = serde_json::to_value(setup).unwrap();
    key.as_str().unwrap().to_owned()
}

fn due_trigger() -> crate::schedules::ScheduleTrigger {
    let due = "2026-12-10T05:02:00Z".parse().unwrap();
    crate::schedules::ScheduleTrigger::every_day(crate::schedules::local(due).time())
}

fn due_schedule() -> serde_json::Value {
    serde_json::json!({
        "trigger": due_trigger(),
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
    crate::accounts::write_accounts(&dir, &["main", "alt2", "alt3"]);
    let scheduled = Scheduled {
        schedules: dir.join("schedules.json"),
        dir: dir.clone(),
        warlord,
        farm: SetupId::numbered(1),
    };
    let members: &[&str] = &["main", "alt2"];
    scheduled.save_setups(&[(scheduled.farm, "Warlord farm", &scheduled.warlord, members)]);
    std::fs::write(
        &scheduled.schedules,
        serde_json::json!({ "setups": setups }).to_string(),
    )
    .unwrap();
    let opened: chrono::DateTime<chrono::Utc> = "2026-12-10T05:03:00Z".parse().unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("inputs"), cx);
        client::init(
            dir.clone(),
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
    scheduled
}
