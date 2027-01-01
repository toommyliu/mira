use std::{path::Path, rc::Rc};

use super::{
    super::{
        Noted, Same,
        picker::About,
        run::{COMPILE_DELAY, RunRequest},
    },
    snapshots::{hover_at, opening, shoot_with},
    *,
};
use crate::{
    script_inputs,
    scripting::catalog::{CatalogEntry, ScriptSource, SourceKind},
    tabs::{jobs::ScriptStatus, script_catalog::ScriptCatalog},
};

const FARM: &str = r#"export const inputs = {
    monster: { type: "string", label: "Monster", default: "Frogzard" },
    kills: { type: "number", label: "Kills", integer: true, min: 1 },
    bank: { type: "boolean", label: "Bank drops first", default: false },
    class: { type: "select", label: "Class", options: ["Farm", "Solo"], default: "Farm" }
};
export default function* () {}"#;
const EVERYONE: RunRequest = RunRequest::All { shown: Vec::new() };
const PLAIN: &str = "export default function* () {}";

struct Script {
    file: &'static str,
    name: &'static str,
    folder: Option<&'static str>,
    about: &'static str,
    tags: &'static [&'static str],
    text: &'static str,
}

const SCRIPTS: [Script; 9] = [
    Script {
        file: "tidy.ts",
        name: "Tidy the bank",
        folder: None,
        about: "",
        tags: &[],
        text: PLAIN,
    },
    Script {
        file: "hunt.ts",
        name: "Hunt Ultra",
        folder: Some("bosses"),
        about: "Joins the room, waits for the party and fights until the drop lands.",
        tags: &["boss", "party"],
        text: PLAIN,
    },
    Script {
        file: "broken.ts",
        name: "Boss dailies",
        folder: Some("bosses"),
        about: "",
        tags: &["daily"],
        text: BROKEN,
    },
    Script {
        file: "daily.ts",
        name: "Daily quests",
        folder: Some("dailies"),
        about: "Turns in every daily quest the account has unlocked.",
        tags: &["daily", "quests"],
        text: PLAIN,
    },
    Script {
        file: "warlord.ts",
        name: "Warlord farm",
        folder: Some("farming"),
        about: "Farms Warlord medals until the bank holds the target.",
        tags: &["farm"],
        text: FARM,
    },
    Script {
        file: "rep.ts",
        name: "Farm every faction reputation to rank 10 on all unlocked maps",
        folder: Some("farming"),
        about: "",
        tags: &[],
        text: PLAIN,
    },
    Script {
        file: "Legion.cs",
        name: "Legion Revenant",
        folder: Some("class"),
        about: "Runs the full Legion Revenant questline.",
        tags: &["class"],
        text: "",
    },
    Script {
        file: "Void.cs",
        name: "Void Highlord",
        folder: Some("class"),
        about: "Runs the full Void Highlord questline.",
        tags: &["class"],
        text: "",
    },
    Script {
        file: "Nulgath.cs",
        name: "Nulgath materials",
        folder: Some("farming"),
        about: "Farms every Nulgath material.",
        tags: &[],
        text: "",
    },
];

fn library(dir: &Path, cx: &mut gpui::App) {
    supply_library(dir, cataloged(dir), cx);
}

fn cataloged(dir: &Path) -> Vec<CatalogEntry> {
    SCRIPTS
        .iter()
        .map(|script| {
            std::fs::write(dir.join(script.file), script.text).unwrap();
            CatalogEntry {
                path: dir.join(script.file),
                name: script.name.into(),
                description: (!script.about.is_empty()).then(|| script.about.into()),
                tags: script.tags.iter().map(|tag| (*tag).to_owned()).collect(),
                folder: script.folder.map(str::to_owned),
                source: script.file.ends_with(".cs").then_some(0),
            }
        })
        .collect()
}

fn supply_library(dir: &Path, entries: Vec<CatalogEntry>, cx: &mut gpui::App) {
    let skua = ScriptSource {
        root: dir.to_path_buf(),
        name: "Skua".into(),
        kind: SourceKind::Folder,
        problem: None,
    };
    if !cx.has_global::<ScriptCatalog>() {
        cx.set_global(ScriptCatalog::default());
    }
    ScriptCatalog::supply(vec![skua], entries, cx);
}

fn install(name: &str, dir: &Path, cx: &mut TestWindow) {
    let path = dir.join("installed.ts");
    std::fs::write(&path, PLAIN).unwrap();
    let mut entries = cataloged(dir);
    entries.push(CatalogEntry {
        path,
        name: name.into(),
        description: None,
        tags: Vec::new(),
        folder: None,
        source: None,
    });
    cx.update(|_, cx| supply_library(dir, entries, cx));
    cx.run_until_parked();
}

fn search(text: &str, manager: &gpui::Entity<Manager>, cx: &mut TestWindow) {
    manager.update(cx, |manager, cx| {
        let search = manager.run.active().unwrap().picker.search.clone();
        search.update(cx, |search, cx| search.set_text(text.to_owned(), cx));
    });
    cx.run_until_parked();
}

fn supply_twin(dir: &Path, cx: &mut gpui::App) -> PathBuf {
    let twin = dir.join("twin.ts");
    std::fs::write(&twin, PLAIN).unwrap();
    let mut entries = cataloged(dir);
    let [_, hunt, ..] = SCRIPTS;
    entries.push(CatalogEntry {
        path: twin.clone(),
        name: hunt.name.into(),
        description: None,
        tags: Vec::new(),
        folder: hunt.folder.map(str::to_owned),
        source: Some(0),
    });
    supply_library(dir, entries, cx);
    twin
}

fn shoot_run(
    name: &str,
    window: gpui::Size<gpui::Pixels>,
    request: impl Fn() -> RunRequest + 'static,
    chosen: &'static str,
    interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
) {
    let dir = std::env::temp_dir().join(format!("mira-run-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scripts = dir.clone();
    shoot_with(
        name,
        window,
        Scene::MidRun,
        None,
        interact,
        move |manager, window, cx| {
            library(&scripts, cx);
            manager.open_run(request(), window, cx);
            manager.choose_script(scripts.join(chosen), cx);
        },
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn smallest() -> gpui::Size<gpui::Pixels> {
    size(px(720.0), px(420.0))
}

fn roomy() -> gpui::Size<gpui::Pixels> {
    size(px(1200.0), px(800.0))
}

#[test]
fn snapshot_a_run_on_several_accounts() {
    for (name, window) in [
        ("manager-run", roomy()),
        ("manager-run-opening", opening()),
        ("manager-run-min", smallest()),
    ] {
        shoot_run(name, window, || EVERYONE, "hunt.ts", |_, _| {});
    }
}

#[test]
fn snapshot_a_run_on_one_account() {
    shoot_run(
        "manager-run-one",
        opening(),
        || RunRequest::Account(id("main")),
        "hunt.ts",
        |_, _| {},
    );
    shoot_run(
        "manager-run-broken",
        opening(),
        || RunRequest::Account(id("accountwithalongname")),
        "broken.ts",
        |_, _| {},
    );
}

fn typed(keys: &'static str) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    let keys: Vec<gpui::Keystroke> = keys
        .split_whitespace()
        .map(|key| gpui::Keystroke::parse(key).unwrap())
        .collect();
    move |cx, owner| {
        for key in &keys {
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_keystroke(key.clone(), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }
}

#[test]
fn snapshot_inputs_for_one_run() {
    shoot_run(
        "manager-run-inputs",
        opening(),
        || RunRequest::Account(id("main")),
        "warlord.ts",
        |_, _| {},
    );
    for (name, window) in [
        ("manager-run-preset", roomy()),
        ("manager-run-preset-min", smallest()),
    ] {
        shoot_run(
            name,
            window,
            || EVERYONE,
            "warlord.ts",
            |cx, owner| {
                let manager = cx
                    .update_window(owner, |_, window, _| window.root::<Manager>().flatten())
                    .unwrap()
                    .unwrap();
                cx.update(|cx| {
                    let run = manager.read(cx).run.active().unwrap();
                    let warlord = run.script().unwrap().to_owned();
                    script_inputs::edit(&warlord, cx, |saved| {
                        saved.create("Short", kills(9));
                    });
                    let short = script_inputs::for_launch(&warlord, cx).unwrap().presets[0].id;
                    manager.update(cx, |manager, cx| manager.pick_run_preset(Some(short), cx));
                });
                cx.run_until_parked();
            },
        );
    }
}

#[test]
fn snapshot_a_search_that_finds_nothing() {
    shoot_run(
        "manager-run-no-results",
        opening(),
        || EVERYONE,
        "warlord.ts",
        typed("z z z"),
    );
}

#[test]
fn snapshot_scripts_that_share_a_name_and_folder() {
    shoot_run(
        "manager-run-twins",
        opening(),
        || RunRequest::Account(id("alt8")),
        "hunt.ts",
        |cx, owner| {
            let manager = cx
                .update_window(owner, |_, window, _| window.root::<Manager>().flatten())
                .unwrap()
                .unwrap();
            cx.update(|cx| {
                let hunt = manager.read(cx).run.active().unwrap().script().unwrap();
                let dir = hunt.parent().unwrap().to_owned();
                let twin = supply_twin(&dir, cx);
                manager.update(cx, |manager, cx| manager.choose_script(twin, cx));
            });
            cx.run_until_parked();
        },
    );
}

#[test]
fn snapshot_a_script_under_the_pointer() {
    shoot_run(
        "manager-run-hover",
        opening(),
        || RunRequest::Account(id("alt4")),
        "rep.ts",
        hover_at(240.0, 300.0),
    );
}

#[test]
fn snapshot_a_skua_script() {
    if skua_home().is_none() {
        return;
    }
    for (name, script) in [
        ("manager-run-skua", "Legion.cs"),
        ("manager-run-skua-unread", "Nulgath.cs"),
    ] {
        shoot_run(
            name,
            opening(),
            || RunRequest::Account(id("main")),
            script,
            |cx, owner| {
                let manager = cx
                    .update_window(owner, |_, window, _| window.root::<Manager>().flatten())
                    .unwrap()
                    .unwrap();
                cx.allow_parking();
                cx.advance_clock(COMPILE_DELAY);
                until(|| {
                    cx.run_until_parked();
                    cx.update(|cx| {
                        let run = manager.read(cx).run.active().unwrap();
                        run.chosen().is_some_and(|chosen| !chosen.reading())
                    })
                });
            },
        );
    }
}

#[test]
fn snapshot_accounts_that_refused_a_script() {
    for (name, window) in [
        ("manager-run-failures", roomy()),
        ("manager-run-failures-min", smallest()),
    ] {
        shoot_run(
            name,
            window,
            || {
                let accounts = [
                    "main",
                    "alt1",
                    "alt2",
                    "alt6",
                    "alt8",
                    "accountwithalongname",
                ];
                RunRequest::Accounts(accounts.into_iter().map(id).collect())
            },
            "hunt.ts",
            |cx, owner| {
                let manager = cx
                    .update_window(owner, |_, window, _| window.root::<Manager>().flatten())
                    .unwrap()
                    .unwrap();
                cx.update(|cx| {
                    busy_tabs(cx);
                    manager.update(cx, |manager, cx| manager.queue_run(cx));
                });
                cx.run_until_parked();
            },
        );
    }
}

type TestWindow = gpui::VisualTestContext;
type Dialog<'a> = (gpui::Entity<Manager>, &'a mut TestWindow, PathBuf);

fn open_run<'a>(
    name: &str,
    request: RunRequest,
    chosen: &str,
    cx: &'a mut gpui::TestAppContext,
) -> Dialog<'a> {
    let (manager, cx, dir) = open_manager(name, None, cx);
    cx.update(|window, cx| {
        crate::windows::manager::bind_keys(cx);
        library(&dir, cx);
        manager.update(cx, |manager, cx| {
            manager.open_run(request, window, cx);
            manager.choose_script(dir.join(chosen), cx);
        });
    });
    cx.simulate_resize(roomy());
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    (manager, cx, dir)
}

fn nodes(cx: &mut TestWindow) -> Vec<serde_json::Value> {
    let tree = accessibility_tree(cx);
    tree["nodes"]
        .as_object()
        .unwrap()
        .values()
        .cloned()
        .collect()
}

fn shown(name: &str, cx: &mut TestWindow) -> Option<serde_json::Value> {
    let name = format!("Name(\"{name}\")");
    let node = nodes(cx)
        .into_iter()
        .find(|node| node["element_id"] == *name)?;
    Some(node["aria"].clone())
}

fn options(prefix: &str, cx: &mut TestWindow) -> Vec<String> {
    let mut labels: Vec<String> = nodes(cx)
        .iter()
        .filter(|node| {
            let id = node["element_id"].as_str().unwrap_or_default();
            id.contains(prefix) && node["aria"]["selected"] == true
        })
        .map(|node| node["aria"]["label"].as_str().unwrap().to_owned())
        .collect();
    labels.sort();
    labels
}

fn picked(cx: &mut TestWindow) -> Vec<String> {
    options("target-", cx)
}

fn lit(cx: &mut TestWindow) -> Vec<String> {
    options("script\"", cx)
}

fn text(name: &str, cx: &mut TestWindow) -> String {
    let node = shown(name, cx).unwrap_or_else(|| panic!("{name} is not shown"));
    node["label"].as_str().unwrap_or_default().to_owned()
}

fn row_note(username: &str, cx: &mut TestWindow) -> String {
    let row = shown(&format!("target-{username}"), cx);
    let row = row.unwrap_or_else(|| panic!("{username} is not listed"));
    row["description"].as_str().unwrap_or_default().to_owned()
}

fn can_press(name: &str, cx: &mut TestWindow) -> bool {
    let node = shown(name, cx).unwrap_or_else(|| panic!("{name} is not shown"));
    let actions = node["on_action"].as_array();
    actions.is_some_and(|actions| actions.contains(&"Click".into()))
}

fn footer(cx: &mut TestWindow) -> (String, String) {
    (text("run-now", cx), text("footer-note", cx))
}

fn tab_to(name: &str, found: impl Fn(&serde_json::Value) -> bool, cx: &mut TestWindow) {
    for _ in 0..60 {
        let tree = accessibility_tree(cx);
        let focused = tree["gpui_focus"].as_str().unwrap_or_default();
        if found(&tree["nodes"][focused]) {
            return;
        }
        keys("tab", cx);
    }
    panic!("Tab never reaches {name}");
}

fn focus_on(name: &str, cx: &mut TestWindow) {
    let id = format!("Name(\"{name}\")");
    tab_to(name, |node| node["element_id"] == *id, cx);
}

fn keys(keys: &str, cx: &mut TestWindow) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn at_once(keys: &'static str, cx: &mut TestWindow) {
    for key in keys.split_whitespace() {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        cx.update(|window, cx| {
            window.dispatch_keystroke(keystroke.clone(), cx);
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
    }
}

fn press(name: &str, cx: &mut TestWindow) {
    focus_on(name, cx);
    keystroke("space", cx);
}

fn choose(manager: &gpui::Entity<Manager>, script: PathBuf, cx: &mut TestWindow) {
    manager.update(cx, |manager, cx| manager.choose_script(script, cx));
}

fn is_open(manager: &gpui::Entity<Manager>, cx: &mut TestWindow) -> bool {
    manager.read_with(cx, |manager, _| manager.run.active().is_some())
}

#[gpui::test]
fn the_request_decides_which_accounts_start_picked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_run("starts", EVERYONE, "hunt.ts", cx);
    assert_eq!(picked(cx), ["alt6", "alt8"]);
    assert_eq!(text("all-accounts", cx), "Accounts · 2 of 10");

    cx.update(|window, cx| {
        let lost = signing_in(Login::Broken("the player stopped".into()));
        set_presence(id("alt8"), lost, cx);
        manager.update(cx, |manager, cx| {
            let given = vec![id("alt4"), id("alt8"), id("main")];
            manager.open_run(RunRequest::Accounts(given), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(picked(cx), ["alt4", "main"]);
    assert!(shown("target-alt8", cx).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_dialog_always_opens_on_the_first_script_in_the_list(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("first-script", None, cx);
    cx.update(|_, cx| {
        crate::windows::manager::bind_keys(cx);
        library(&dir, cx);
    });
    cx.simulate_resize(roomy());
    cx.simulate_accessibility_activation();
    let open = |cx: &mut TestWindow| {
        cx.update(|window, cx| {
            manager.update(cx, |manager, cx| {
                manager.open_run(RunRequest::Account(id("alt8")), window, cx);
            });
        });
        cx.run_until_parked();
    };
    open(cx);
    assert_eq!(lit(cx), ["Tidy the bank"]);
    choose(&manager, dir.join("hunt.ts"), cx);
    cx.run_until_parked();
    press("run-now", cx);
    assert!(!is_open(&manager, cx));
    open(cx);
    assert_eq!(lit(cx), ["Tidy the bank"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_head_of_the_account_list_picks_many_at_once(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_run("quick", EVERYONE, "hunt.ts", cx);
    press("all-accounts", cx);
    assert_eq!(picked(cx).len(), ROSTER.len());
    press("clear-accounts", cx);
    assert!(picked(cx).is_empty());
    let mut select = |moves: &'static str| {
        focus_on("run-select-trigger", cx);
        keys("enter", cx);
        keys(moves, cx);
        keys("enter", cx);
        picked(cx)
    };
    assert_eq!(select("home"), ["alt6", "alt8"]);
    assert_eq!(
        select("home down"),
        ["alt1", "alt2", "alt6", "alt8", "main"]
    );
    assert_eq!(select("end"), ["alt2", "main"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_run_for_any_account_offers_all_of_them_from_a_setup(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_run("any", EVERYONE, "hunt.ts", cx);
    let members = cx.read(|cx| setup_named("Warlord farm", cx).members.len());
    for (request, offered) in [
        (RunRequest::Accounts(Vec::new()), members),
        (EVERYONE, ROSTER.len()),
    ] {
        cx.update(|window, cx| {
            manager.update(cx, |manager, cx| {
                manager.page = page_of(Some("Warlord farm"), cx);
                manager.open_run(request, window, cx);
            });
        });
        cx.run_until_parked();
        press("all-accounts", cx);
        assert_eq!(picked(cx).len(), offered);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn running_from_the_header_picks_free_accounts_that_are_shown(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_run("shown", EVERYONE, "hunt.ts", cx);
    let cases: [(&[&str], &[&str]); 4] = [
        (&["main", "alt4", "alt8"], &["alt8"]),
        (&["main", "alt4"], &["alt4"]),
        (&["main"], &["alt6", "alt8"]),
        (&[], &["alt6", "alt8"]),
    ];
    for (shown, expected) in cases {
        let shown = shown.iter().map(|name| id(name)).collect();
        cx.update(|window, cx| {
            manager.update(cx, |manager, cx| {
                manager.open_run(RunRequest::All { shown }, window, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(picked(cx), expected);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_footer_says_what_the_run_does_to_the_picked_accounts() {
    let long = "accountwithalongname";
    let stops = "Running now stops the current script.";
    let cases: [(&str, &[&str], &str, &str, bool); 8] = [
        ("hunt.ts", &["alt8"], "Run script", "", false),
        ("hunt.ts", &["main"], "Run script", stops, true),
        ("daily.ts", &["main"], "Run script", stops, true),
        (
            "daily.ts",
            &["main", "alt2"],
            "Run on 2 accounts",
            "Both accounts are already running this script.",
            true,
        ),
        (
            "hunt.ts",
            &[long],
            "Run script",
            "Running now clears its queue.",
            true,
        ),
        (
            "hunt.ts",
            &["alt4"],
            "Run script",
            "Opens the account first.",
            false,
        ),
        (
            "hunt.ts",
            &["alt5"],
            "Run script",
            "Logs the account in first.",
            false,
        ),
        (
            "hunt.ts",
            &["main", "alt2", "alt4", "alt7", "alt8"],
            "Run on 5 accounts",
            "Running now stops 2 scripts and opens 2 accounts first.",
            true,
        ),
    ];
    for (script, accounts, label, note, queues) in cases {
        let mut app = gpui::TestAppContext::single();
        let request = match accounts {
            [account] => RunRequest::Account(id(account)),
            accounts => RunRequest::Accounts(accounts.iter().map(|name| id(name)).collect()),
        };
        let (_, cx, dir) = open_run("footer", request, script, &mut app);
        let case = format!("{script} on {accounts:?}");
        assert_eq!(footer(cx), (label.into(), note.into()), "{case}");
        assert_eq!(shown("run-queue", cx).is_some(), queues, "{case}");
        let repeats = note == "Both accounts are already running this script.";
        assert_eq!(can_press("run-now", cx), !repeats, "{case}");
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn each_picked_account_says_what_the_run_does_to_it(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_run("notes", EVERYONE, "daily.ts", cx);
    assert_eq!(row_note("main", cx), "daily.ts");
    assert_eq!(row_note("alt4", cx), "Offline");
    press("all-accounts", cx);
    for (account, note) in [
        ("main", "Already running"),
        ("alt4", "Opens first"),
        ("alt5", "Logs in first"),
        ("accountwithalongname", "Clears its queue"),
        ("alt8", "Idle"),
    ] {
        assert_eq!(row_note(account, cx), note, "{account}");
    }
    press("all-accounts", cx);
    cx.update(|_, cx| {
        let stopped = ended("daily.ts", ScriptPhase::Stopped, Instant::now());
        let stopped = online("main", "battleon", "Enter", Some(stopped));
        let paused = crate::windows::glance::tests::with_queue(stopped, 2, false);
        set_presence(id("main"), paused, cx);
    });
    cx.run_until_parked();
    assert_eq!(row_note("main", cx), "2 queued");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_script_waiting_for_its_inputs_can_be_run_with_some(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt1")]);
    let (_, cx, dir) = open_run("unstarted", request, "daily.ts", cx);
    cx.update(|_, cx| {
        let daily = dir.join("daily.ts");
        let asks = ScriptState::test(daily.to_str().unwrap(), ScriptPhase::NeedsInput, None);
        let mut summary = Summary::test(Login::Online, Some(asks));
        summary.script = Arc::new(ScriptStatus {
            live: false,
            ..(*summary.script).clone()
        });
        set_presence(id("alt1"), Presence::Open(summary), cx);
    });
    cx.run_until_parked();
    let note = "Running now stops 1 script. 1 account is already running this script.";
    assert_eq!(footer(cx), ("Run on 2 accounts".into(), note.into()));
    assert!(can_press("run-now", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_run_releases_the_search_and_input_form(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("release", request, "warlord.ts", cx);
    let (search, form) = manager.read_with(cx, |manager, _| {
        let run = manager.run.active().unwrap();
        let form = run.chosen().unwrap().input_form();
        (run.picker.search.downgrade(), form.downgrade())
    });
    keys("escape", cx);
    assert!(search.upgrade().is_none());
    assert!(form.upgrade().is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn escape_still_closes_the_dialog_after_the_focused_control_disappears(
    cx: &mut gpui::TestAppContext,
) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("vanished", request, "Legion.cs", cx);
    let legion = dir.join("Legion.cs");
    cx.update(|_, cx| script_inputs::edit(&legion, cx, |saved| saved.create("Short", kills(9))));
    cx.run_until_parked();
    focus_on("run-inputs-trigger", cx);
    choose(&manager, dir.join("hunt.ts"), cx);
    cx.run_until_parked();
    assert!(shown("run-inputs-trigger", cx).is_none());
    keys("escape", cx);
    assert!(!is_open(&manager, cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_run_that_cannot_start_says_why(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt8")]);
    let (manager, cx, dir) = open_run("reasons", request, "broken.ts", cx);
    let warlord = dir.join("warlord.ts");
    let blocked = |reason: &str, cx: &mut TestWindow| {
        assert_eq!(text("footer-note", cx), reason);
        for button in ["run-now", "run-queue"] {
            if shown(button, cx).is_some() {
                assert!(!can_press(button, cx), "{button} works while {reason:?}");
            }
        }
        run_key(false, cx);
        assert!(is_open(&manager, cx), "⌘⏎ ran while {reason:?}");
    };
    blocked("Mira couldn't read this script", cx);

    choose(&manager, warlord.clone(), cx);
    cx.run_until_parked();
    blocked("Kills needs a whole number", cx);

    cx.update(|_, cx| script_inputs::edit(&warlord, cx, |saved| saved.create("Short", kills(9))));
    cx.run_until_parked();
    press("run-inputs-trigger", cx);
    keys("down enter", cx);
    assert!(can_press("run-now", cx) && can_press("run-queue", cx));
    cx.update(|_, cx| {
        script_inputs::edit(&warlord, cx, |saved| {
            let short = saved.presets[0].id;
            saved.delete(short);
        });
    });
    cx.run_until_parked();
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Missing preset");
    blocked("Choose another preset", cx);

    choose(&manager, dir.join("hunt.ts"), cx);
    cx.run_until_parked();
    assert!(can_press("run-now", cx));
    press("clear-accounts", cx);
    blocked("Choose at least one account", cx);

    std::fs::remove_file(dir.join("hunt.ts")).unwrap();
    cx.update(|_, cx| ScriptCatalog::supply(Vec::new(), Vec::new(), cx));
    cx.run_until_parked();
    blocked("Choose a script", cx);
    assert!(lit(cx).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

fn farming(monster: &str, count: u32) -> script_inputs::Values {
    let mut values = kills(count);
    values.insert("monster".into(), monster.into());
    values.insert("bank".into(), false.into());
    values.insert("class".into(), "Farm".into());
    values
}

fn connect(dir: &Path, cx: &mut TestWindow) {
    init_client(dir, cx);
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        library(dir, cx);
    });
    cx.run_until_parked();
}

fn started(cx: &mut TestWindow) -> Vec<(PathBuf, Option<script_inputs::Values>)> {
    let clients = cx.update(|_, cx| Client::clients(cx));
    clients
        .iter()
        .flat_map(|client| listed_in(client, cx))
        .collect()
}

fn type_kills(count: &str, cx: &mut TestWindow) {
    tab_to("Kills", |node| node["aria"]["label"] == "Kills", cx);
    keys(&format!("cmd-a {count}"), cx);
}

#[test]
fn running_sends_the_inputs_on_screen_and_saves_nothing() {
    for (name, preset, typed, count) in [
        ("saved", false, "", 5),
        ("preset", true, "", 9),
        ("edited", false, "7", 7),
        ("edited-preset", true, "8", 8),
    ] {
        let mut app = gpui::TestAppContext::single();
        let request = RunRequest::Account(id("alt7"));
        let (manager, cx, dir) = open_run(name, request, "warlord.ts", &mut app);
        connect(&dir, cx);
        let warlord = dir.join("warlord.ts");
        cx.update(|_, cx| {
            script_inputs::edit(&warlord, cx, |saved| saved.create("Short", kills(9)));
            script_inputs::save(&warlord, kills(5), cx);
        });
        cx.run_until_parked();
        if preset {
            press("run-inputs-trigger", cx);
            keys("down enter", cx);
        }
        if !typed.is_empty() {
            type_kills(typed, cx);
        }
        press("run-now", cx);
        assert!(!is_open(&manager, cx), "{name}");
        assert_eq!(
            started(cx),
            [(warlord.clone(), Some(farming("Frogzard", count)))],
            "{name}"
        );
        cx.read(|cx| {
            let saved = script_inputs::for_launch(&warlord, cx).unwrap();
            assert_eq!(saved.current, kills(5), "{name}");
            assert_eq!(saved.presets[0].values, kills(9), "{name}");
        });
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_saved_value_the_script_no_longer_takes_is_replaced_for_the_run(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt7"));
    let (_, cx, dir) = open_run("replaced", request, "warlord.ts", cx);
    connect(&dir, cx);
    let warlord = dir.join("warlord.ts");
    cx.update(|_, cx| {
        let mut saved = kills(5);
        saved.insert("class".into(), "Healer".into());
        script_inputs::save(&warlord, saved, cx);
    });
    cx.run_until_parked();
    press("run-now", cx);
    assert_eq!(started(cx), [(warlord, Some(farming("Frogzard", 5)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn choosing_a_preset_replaces_what_was_typed(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("preset-edits", request, "warlord.ts", cx);
    let warlord = dir.join("warlord.ts");
    let sent = |cx: &mut TestWindow| {
        manager.read_with(cx, |manager, _| {
            let chosen = manager.run.active().unwrap().chosen().unwrap();
            chosen.values().cloned()
        })
    };
    let pick = |moves: &str, cx: &mut TestWindow| {
        press("run-inputs-trigger", cx);
        keys(moves, cx);
        keys("enter", cx);
    };
    assert!(shown("run-inputs-trigger", cx).is_none());
    cx.update(|_, cx| {
        script_inputs::edit(&warlord, cx, |saved| saved.create("Short", kills(9)));
        script_inputs::save(&warlord, kills(5), cx);
    });
    cx.run_until_parked();
    assert_eq!(text("run-inputs-trigger", cx), "Presets: No preset");

    type_kills("7", cx);
    assert_eq!(sent(cx), Some(farming("Frogzard", 7)));
    pick("end", cx);
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Short");
    assert_eq!(sent(cx), Some(farming("Frogzard", 9)));
    type_kills("3", cx);
    assert_eq!(sent(cx), Some(farming("Frogzard", 3)));
    pick("end", cx);
    assert_eq!(sent(cx), Some(farming("Frogzard", 9)));
    pick("home", cx);
    assert_eq!(sent(cx), Some(farming("Frogzard", 5)));
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_preset<'a>(name: &str, cx: &'a mut gpui::TestAppContext) -> Dialog<'a> {
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run(name, request, "warlord.ts", cx);
    connect(&dir, cx);
    let warlord = dir.join("warlord.ts");
    cx.update(|_, cx| {
        script_inputs::edit(&warlord, cx, |saved| {
            saved.create("Big", farming("Tibbles", 9))
        });
        script_inputs::save(&warlord, farming("Sneevil", 5), cx);
    });
    cx.run_until_parked();
    press("run-inputs-trigger", cx);
    keys("end enter", cx);
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Big");
    (manager, cx, dir)
}

fn delete_preset(dir: &Path, cx: &mut TestWindow) {
    cx.update(|_, cx| {
        script_inputs::edit(&dir.join("warlord.ts"), cx, |saved| {
            let preset = saved.presets[0].id;
            saved.delete(preset);
        });
    });
    cx.run_until_parked();
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Missing preset");
}

#[test]
fn edits_to_a_deleted_preset_still_run() {
    for (name, typed, choose_none, kills) in [
        ("still-missing", &["7"][..], false, 7),
        ("then-no-preset", &["7"], true, 7),
        ("undone", &["7", "9"], false, 9),
        ("undone-then-no-preset", &["7", "9"], true, 9),
    ] {
        let mut app = gpui::TestAppContext::single();
        let (_, cx, dir) = open_preset(name, &mut app);
        let warlord = dir.join("warlord.ts");
        for count in typed {
            type_kills(count, cx);
        }
        delete_preset(&dir, cx);
        rewrite(&warlord, FARM, cx);
        if choose_none {
            press("run-inputs-trigger", cx);
            keys("home enter", cx);
            assert!(shown("run-inputs-trigger", cx).is_none(), "{name}");
        }
        press("run-now", cx);
        let values = Some(farming("Tibbles", kills));
        assert_eq!(started(cx), [(warlord, values)], "{name}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn undoing_an_edit_after_its_preset_is_deleted_keeps_the_inputs(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_preset("undone-late", cx);
    type_kills("7", cx);
    delete_preset(&dir, cx);
    type_kills("9", cx);
    press("run-now", cx);
    let values = Some(farming("Tibbles", 9));
    assert_eq!(started(cx), [(dir.join("warlord.ts"), values)]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_presets_new_values_fill_in_around_what_was_typed() {
    for (name, typed, saved) in [
        ("around", &["7"][..], &[15][..]),
        ("around-undone", &["9"], &[15]),
        ("around-matching", &["7"], &[7, 75]),
    ] {
        let mut app = gpui::TestAppContext::single();
        let (_, cx, dir) = open_preset(name, &mut app);
        let warlord = dir.join("warlord.ts");
        type_kills("3", cx);
        for count in typed {
            type_kills(count, cx);
        }
        for count in saved {
            cx.update(|_, cx| {
                script_inputs::edit(&warlord, cx, |saved| {
                    saved.presets[0].values = farming("Zard", *count);
                });
            });
            cx.run_until_parked();
        }
        press("run-now", cx);
        let values = Some(farming("Zard", typed[0].parse().unwrap()));
        assert_eq!(started(cx), [(warlord, values)], "{name}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_kept_presets_values_stay_when_the_saved_inputs_change(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_preset("kept-values", cx);
    let warlord = dir.join("warlord.ts");
    type_kills("7", cx);
    delete_preset(&dir, cx);
    press("run-inputs-trigger", cx);
    keys("home enter", cx);
    for monster in ["Tibbles", "Zard"] {
        cx.update(|_, cx| script_inputs::save(&warlord, farming(monster, 5), cx));
        cx.run_until_parked();
    }
    press("run-now", cx);
    assert_eq!(started(cx), [(warlord, Some(farming("Tibbles", 7)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_preset_stays_chosen_while_its_script_briefly_takes_no_inputs(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_preset("briefly", cx);
    let warlord = dir.join("warlord.ts");
    type_kills("7", cx);
    rewrite(&warlord, PLAIN, cx);
    assert_eq!(text("run-inputs-note", cx), "This script has no inputs.");
    assert!(can_press("run-now", cx));
    rewrite(&warlord, FARM, cx);
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Big");
    press("run-now", cx);
    assert_eq!(started(cx), [(warlord, Some(farming("Tibbles", 7)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_empty<'a>(name: &str, cx: &'a mut gpui::TestAppContext) -> (&'a mut TestWindow, PathBuf) {
    let request = RunRequest::Account(id("alt7"));
    let (_, cx, dir) = open_run(name, request, "warlord.ts", cx);
    cx.update(|window, _| window.activate_window());
    tab_to("Kills", |node| node["aria"]["label"] == "Kills", cx);
    (cx, dir)
}

fn height(field: &'static str, cx: &mut TestWindow) -> gpui::Pixels {
    cx.debug_bounds(field).unwrap().size.height
}

#[gpui::test]
fn a_click_that_leaves_an_empty_input_still_lands(cx: &mut gpui::TestAppContext) {
    let (cx, dir) = open_empty("click-away", cx);
    let quiet = height("input-1", cx);
    let bank = cx.debug_bounds("input-2").unwrap();
    let bank = gpui::point(bank.left() + px(8.0), bank.center().y);
    let button = gpui::MouseButton::Left;
    cx.simulate_mouse_move(bank, None, gpui::Modifiers::default());
    cx.simulate_mouse_down(bank, button, gpui::Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(bank, button, gpui::Modifiers::default());
    cx.run_until_parked();
    let ticked = nodes(cx).iter().any(|node| {
        node["aria"]["label"] == "Bank drops first" && node["aria"]["toggled"] == "True"
    });
    assert!(ticked, "the click was lost");
    assert!(height("input-1", cx) > quiet, "the error isn't shown");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_right_click_that_leaves_an_empty_input_shows_its_error(cx: &mut gpui::TestAppContext) {
    let (cx, dir) = open_empty("right-click-away", cx);
    let quiet = height("input-1", cx);
    let monster = cx.debug_bounds("input-0").unwrap().center();
    let button = gpui::MouseButton::Right;
    cx.simulate_mouse_move(monster, None, gpui::Modifiers::default());
    cx.simulate_mouse_down(monster, button, gpui::Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(monster, button, gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(height("input-1", cx) > quiet, "the error isn't shown");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn running_the_script_an_account_already_runs_starts_it_over_without_asking(
    cx: &mut gpui::TestAppContext,
) {
    start_over("start-over", Login::Online, cx);
}

#[gpui::test]
fn a_run_that_outlived_its_login_starts_over_too(cx: &mut gpui::TestAppContext) {
    start_over("start-over-signed-out", Login::LoggedOut, cx);
}

fn start_over(name: &str, login: Login, cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run(name, request, "hunt.ts", cx);
    connect(&dir, cx);
    let hunt = dir.join("hunt.ts");
    cx.update(|_, cx| {
        let running = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Running, None);
        let presence = Presence::Open(Summary::test(login, Some(running)));
        set_presence(id("alt7"), presence, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        text("footer-note", cx),
        "Running now stops the current script."
    );
    press("run-now", cx);
    assert!(!is_open(&manager, cx));
    assert!(manager.read_with(cx, |manager, _| manager.confirm.active().is_none()));
    assert_eq!(started(cx), [(hunt, Some(Default::default()))]);
    std::fs::remove_dir_all(dir).unwrap();
}

fn running_warlord(
    dir: &Path,
    values: script_inputs::Values,
    accounts: &[&str],
    cx: &mut TestWindow,
) {
    let warlord = dir.join("warlord.ts");
    cx.update(|_, cx| {
        for account in accounts {
            let running = ScriptState::test(warlord.to_str().unwrap(), ScriptPhase::Running, None);
            let mut summary = Summary::test(Login::Online, Some(running));
            summary.script = Arc::new(ScriptStatus {
                effective_inputs: Some(Arc::new(values.clone())),
                ..(*summary.script).clone()
            });
            set_presence(id(account), Presence::Open(summary), cx);
        }
        script_inputs::save(&warlord, kills(5), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_run_the_footer_explained_does_not_ask_again(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("explained", request, "warlord.ts", cx);
    connect(&dir, cx);
    running_warlord(&dir, kills(5), &["main", "alt2"], cx);
    assert_eq!(text("footer-note", cx), "Running now stops 2 scripts.");
    press("run-now", cx);
    assert!(!is_open(&manager, cx));
    assert!(manager.read_with(cx, |manager, _| manager.confirm.active().is_none()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_run_that_promised_to_stop_a_script_starts_it_over(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("promised", None, cx);
    connect(&dir, cx);
    running_warlord(&dir, farming("Frogzard", 5), &["main"], cx);
    let warlord = dir.join("warlord.ts");
    manager.update(cx, |manager, cx| {
        let main = AccountsStore::read(cx)
            .account(&id("main"))
            .unwrap()
            .clone();
        let noted = Noted {
            same: Same::Leave,
            values: Some(kills(5)),
            typed: false,
        };
        manager.run_with(vec![main], warlord.clone(), None, Some(noted), cx);
    });
    cx.run_until_parked();
    assert_eq!(started(cx), [(warlord, Some(farming("Frogzard", 5)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

fn run_key(is_held: bool, cx: &mut TestWindow) {
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("cmd-enter").unwrap(),
        is_held,
        prefer_character_input: false,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_run_shortcut_runs_once_however_long_it_is_held(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run("held", request, "hunt.ts", cx);
    connect(&dir, cx);
    run_key(true, cx);
    assert!(is_open(&manager, cx));
    run_key(false, cx);
    assert!(!is_open(&manager, cx));
    for _ in 0..5 {
        run_key(true, cx);
    }
    assert!(!is_open(&manager, cx));
    let hunt = dir.join("hunt.ts");
    assert_eq!(started(cx), [(hunt, Some(Default::default()))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_run_shortcut_runs_even_from_the_queue_button(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("shortcut-queue", request, "hunt.ts", cx);
    cx.update(|_, cx| {
        busy_tabs(cx);
        cx.global_mut::<Queues>().full = false;
    });
    focus_on("run-queue", cx);
    run_key(false, cx);
    assert!(!is_open(&manager, cx));
    assert!(cx.read(|cx| cx.global::<Queues>().added.is_empty()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn typing_chooses_the_first_match_and_the_arrows_move_on_from_it(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("typing", request, "hunt.ts", cx);
    let rep = "Farm every faction reputation to rank 10 on all unlocked maps";
    assert_eq!(lit(cx), ["Hunt Ultra"]);
    keys("f a r m", cx);
    assert_eq!(lit(cx), ["Warlord farm"]);
    keys("enter", cx);
    assert!(is_open(&manager, cx));
    keys("down", cx);
    assert_eq!(lit(cx), [rep]);
    keys("down down down", cx);
    assert_eq!(lit(cx), ["Nulgath materials"]);
    keys("up up up up", cx);
    assert_eq!(lit(cx), ["Warlord farm"]);
    keys("z z", cx);
    assert!(lit(cx).is_empty());
    assert_eq!(text("scripts-empty", cx), "No scripts match.");
    keys("backspace backspace", cx);
    assert_eq!(lit(cx), ["Warlord farm"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_script_from_outside_the_library_stays_until_a_search_finds_another(
    cx: &mut gpui::TestAppContext,
) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("outside", request, "hunt.ts", cx);
    let outside = dir.join("outside.ts");
    std::fs::write(&outside, PLAIN).unwrap();
    let chosen = |cx: &mut TestWindow| {
        manager.read_with(cx, |manager, _| {
            let run = manager.run.active().unwrap();
            run.script().map(Path::to_owned)
        })
    };
    keys("/ z z z", cx);
    assert_eq!(text("footer-note", cx), "No scripts match");
    assert!(!can_press("run-now", cx));
    manager.update(cx, |manager, cx| {
        manager.choose_script_file(outside.clone(), cx);
    });
    cx.run_until_parked();
    assert!(can_press("run-now", cx));
    keys("z z z", cx);
    assert!(!can_press("run-now", cx));
    keys("cmd-a backspace", cx);
    assert_eq!(chosen(cx), Some(outside));
    assert!(can_press("run-now", cx));
    keys("d a i l y", cx);
    assert_eq!(lit(cx), ["Boss dailies"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_library_that_changes_during_a_search_keeps_the_choice_among_its_matches(
    cx: &mut gpui::TestAppContext,
) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("changed", request, "warlord.ts", cx);
    let supply = |renamed: &str, cx: &mut TestWindow| {
        let mut entries = cataloged(&dir);
        let warlord = entries
            .iter_mut()
            .find(|entry| entry.path.ends_with("warlord.ts"));
        *warlord.unwrap() = CatalogEntry {
            path: dir.join("warlord.ts"),
            name: renamed.into(),
            description: None,
            tags: Vec::new(),
            folder: None,
            source: None,
        };
        cx.update(|_, cx| supply_library(&dir, entries, cx));
        cx.run_until_parked();
    };
    let chosen = |cx: &mut TestWindow| {
        manager.read_with(cx, |manager, _| {
            let run = manager.run.active().unwrap();
            run.script().map(Path::to_owned)
        })
    };
    let (warlord, rep) = (dir.join("warlord.ts"), dir.join("rep.ts"));
    keys("f a r m", cx);
    supply("Medal farm", cx);
    assert_eq!(chosen(cx), Some(warlord));
    supply("Medal run", cx);
    assert_eq!(chosen(cx), Some(rep));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn a_script_installed_during_a_search_never_replaces_typed_inputs(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run("installed", request, "warlord.ts", cx);
    connect(&dir, cx);
    let warlord = dir.join("warlord.ts");
    type_kills("7", cx);
    search("boost", &manager, cx);
    assert_eq!(text("footer-note", cx), "No scripts match");
    install("Daily boost", &dir, cx);
    assert_eq!(text("footer-note", cx), "Choose a script");
    assert!(!can_press("run-now", cx));
    search("warlord", &manager, cx);
    press("run-now", cx);
    assert_eq!(started(cx), [(warlord, Some(farming("Frogzard", 7)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_first_scripts_installed_are_chosen_but_a_removed_one_is_not_replaced(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("first-installed", None, cx);
    cx.update(|window, cx| {
        supply_library(&dir, Vec::new(), cx);
        manager.update(cx, |manager, cx| {
            manager.open_run(RunRequest::Account(id("alt8")), window, cx);
        });
    });
    cx.simulate_resize(roomy());
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    assert_eq!(text("footer-note", cx), "Choose a script");
    cx.update(|_, cx| library(&dir, cx));
    cx.run_until_parked();
    assert_eq!(lit(cx), ["Tidy the bank"]);
    assert!(can_press("run-now", cx));

    let mut left = cataloged(&dir);
    left.remove(0);
    std::fs::remove_file(dir.join("tidy.ts")).unwrap();
    cx.update(|_, cx| supply_library(&dir, left, cx));
    cx.run_until_parked();
    install("Daily boost", &dir, cx);
    assert_eq!(text("footer-note", cx), "Choose a script");
    assert!(lit(cx).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_search_typed_while_the_library_loads_decides_the_script(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("typed-early", None, cx);
    cx.update(|window, cx| {
        crate::windows::manager::bind_keys(cx);
        ScriptCatalog::keep_loading(cx);
        manager.update(cx, |manager, cx| {
            manager.open_run(RunRequest::Account(id("alt8")), window, cx);
            let search = manager.run.active().unwrap().picker.search.clone();
            search.update(cx, |search, cx| search.set_text("hunt".to_owned(), cx));
        });
    });
    cx.simulate_resize(roomy());
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| library(&dir, cx));
    cx.run_until_parked();
    assert_eq!(lit(cx), ["Hunt Ultra"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_fixed_script_can_be_read_again(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (_, cx, dir) = open_run("retry", request, "broken.ts", cx);
    assert!(!can_press("run-now", cx));
    std::fs::write(dir.join("broken.ts"), PLAIN).unwrap();
    press("run-unread-retry", cx);
    assert!(can_press("run-now", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

const COUNTED: &str = r#"export const inputs = {
    monster: { type: "string", label: "Monster", default: "Frogzard" },
    count: { type: "number", label: "Count", integer: true, default: 1 }
};
export default function* () {}"#;

fn sent(manager: &gpui::Entity<Manager>, cx: &mut TestWindow) -> Option<serde_json::Value> {
    manager.read_with(cx, |manager, _| {
        let chosen = manager.run.active().unwrap().chosen().unwrap();
        let values = chosen.values()?;
        Some(serde_json::to_value(values).unwrap())
    })
}

fn type_monster(name: &str, cx: &mut TestWindow) {
    tab_to("Monster", |node| node["aria"]["label"] == "Monster", cx);
    keys(&format!("cmd-a {name}"), cx);
}

fn rewrite(script: &Path, text: &str, cx: &mut TestWindow) {
    std::fs::write(script, text).unwrap();
    cx.update(|_, cx| {
        cx.global_mut::<ScriptCatalog>();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn typed_inputs_outlast_a_script_that_breaks_and_is_fixed(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("kept", request, "warlord.ts", cx);
    let warlord = dir.join("warlord.ts");
    type_monster("x", cx);
    type_kills("7", cx);
    rewrite(&warlord, BROKEN, cx);
    assert_eq!(text("footer-note", cx), "Mira couldn't read this script");
    std::fs::write(&warlord, FARM).unwrap();
    focus_on("run-unread-retry", cx);
    at_once("space cmd-enter", cx);
    assert!(is_open(&manager, cx));
    cx.run_until_parked();
    assert!(can_press("run-now", cx));
    let typed = serde_json::to_value(farming("x", 7)).unwrap();
    assert_eq!(sent(&manager, cx), Some(typed));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_changed_script_keeps_what_was_typed_beside_an_unfinished_input(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("beside", request, "warlord.ts", cx);
    type_monster("x", cx);
    assert!(!can_press("run-now", cx));
    rewrite(&dir.join("warlord.ts"), COUNTED, cx);
    assert!(can_press("run-now", cx));
    let kept = serde_json::json!({ "monster": "x", "count": 1 });
    assert_eq!(sent(&manager, cx), Some(kept));
    let mut saved = script_inputs::Values::new();
    saved.insert("count".into(), 5.into());
    for monster in ["x", "Zard"] {
        saved.insert("monster".into(), monster.into());
        cx.update(|_, cx| script_inputs::save(&dir.join("warlord.ts"), saved.clone(), cx));
        cx.run_until_parked();
    }
    let kept = serde_json::json!({ "monster": "x", "count": 5 });
    assert_eq!(sent(&manager, cx), Some(kept));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn inputs_typed_after_a_linked_script_points_elsewhere_still_run(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run("linked", request, "hunt.ts", cx);
    connect(&dir, cx);
    for version in ["v1", "v2"] {
        std::fs::create_dir_all(dir.join(version)).unwrap();
        std::fs::write(dir.join(version).join("farm.ts"), FARM).unwrap();
    }
    let link = dir.join("current");
    let farm = link.join("farm.ts");
    std::os::unix::fs::symlink(dir.join("v1"), &link).unwrap();
    cx.update(|_, cx| script_inputs::save(&farm, kills(5), cx));
    choose(&manager, farm.clone(), cx);
    cx.run_until_parked();
    assert_eq!(
        sent(&manager, cx),
        Some(serde_json::to_value(farming("Frogzard", 5)).unwrap())
    );

    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(dir.join("v2"), &link).unwrap();
    cx.update(|_, cx| script_inputs::save(&farm, kills(6), cx));
    rewrite(&farm, FARM, cx);
    type_kills("7", cx);
    keys("cmd-enter", cx);
    assert_eq!(started(cx), [(farm, Some(farming("Frogzard", 7)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_queue_that_refuses_the_inputs_shows_the_ones_the_script_takes_now(
    cx: &mut gpui::TestAppContext,
) {
    let request = RunRequest::Account(id("main"));
    let (manager, cx, dir) = open_run("renamed", request, "warlord.ts", cx);
    cx.update(|_, cx| busy_tabs(cx));
    let warlord = dir.join("warlord.ts");
    type_kills("7", cx);
    std::fs::write(&warlord, COUNTED).unwrap();
    press("run-queue", cx);
    assert_eq!(
        text("footer-note", cx),
        "Check the script inputs or choose another preset. Running now stops the current script."
    );
    let shown = serde_json::json!({ "monster": "Frogzard", "count": 1 });
    assert_eq!(sent(&manager, cx), Some(shown.clone()));
    press("run-queue", cx);
    assert!(!is_open(&manager, cx));
    cx.read(|cx| {
        let [(0, script, values)] = cx.global::<Queues>().added.as_slice() else {
            panic!("the script wasn't queued once");
        };
        assert_eq!(*script, warlord);
        assert!(values.is_empty() || serde_json::to_value(values).unwrap() == shown);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_run_never_drops_a_typed_input_the_script_stopped_taking(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run("dropped", request, "warlord.ts", cx);
    connect(&dir, cx);
    type_kills("7", cx);
    std::fs::write(dir.join("warlord.ts"), COUNTED).unwrap();
    press("run-now", cx);
    assert_eq!(started(cx), []);
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Check the script inputs or choose another preset.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_script_broken_since_it_was_read_leaves_the_running_one_alone(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("main"));
    let (manager, cx, dir) = open_run("broke", request, "hunt.ts", cx);
    connect(&dir, cx);
    std::fs::write(dir.join("hunt.ts"), "export default function* ( {").unwrap();
    press("run-now", cx);
    assert_eq!(started(cx), []);
    assert!(manager.read_with(cx, |manager, _| manager.confirm.active().is_none()));
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Mira couldn't read the script. Check it in Scripts.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_file_chosen_while_the_library_loads_stays_chosen(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("early-file", None, cx);
    let outside = dir.join("outside.ts");
    std::fs::write(&outside, PLAIN).unwrap();
    cx.update(|window, cx| {
        crate::windows::manager::bind_keys(cx);
        ScriptCatalog::keep_loading(cx);
        manager.update(cx, |manager, cx| {
            manager.open_run(RunRequest::Account(id("alt8")), window, cx);
            manager.choose_script_file(outside.clone(), cx);
        });
    });
    cx.simulate_resize(roomy());
    cx.simulate_accessibility_activation();
    let chosen = |cx: &mut TestWindow| {
        manager.read_with(cx, |manager, _| {
            let run = manager.run.active().unwrap();
            run.script().map(Path::to_owned)
        })
    };
    assert_eq!(chosen(cx), Some(outside.clone()));
    cx.update(|_, cx| library(&dir, cx));
    cx.run_until_parked();
    assert_eq!(chosen(cx), Some(outside));
    assert!(can_press("run-now", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn scripts_that_share_a_name_and_folder_show_where_they_come_from(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("twins", request, "hunt.ts", cx);
    let twin = cx.update(|_, cx| supply_twin(&dir, cx));
    cx.run_until_parked();
    let sources = |cx: &mut TestWindow| {
        let mut sources: Vec<_> = nodes(cx)
            .iter()
            .filter(|node| node["aria"]["label"] == "Hunt Ultra")
            .filter(|node| node["aria"]["role"] == "ListBoxOption")
            .map(|node| node["aria"]["description"].as_str().map(str::to_owned))
            .collect();
        sources.sort();
        sources
    };
    assert_eq!(sources(cx), [None, Some("Skua".to_owned())]);
    let place = |script: &Path, cx: &mut TestWindow| {
        manager.read_with(cx, |manager, cx| {
            let listing = manager.run.active().unwrap().picker.listing(cx);
            About::of(script, &listing, cx).unwrap().place
        })
    };
    let hunt = place(&dir.join("hunt.ts"), cx);
    assert_eq!(hunt.as_deref(), Some("bosses"));
    assert_eq!(place(&twin, cx).as_deref(), Some("bosses · Skua"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn slash_goes_to_the_script_search(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_run("slash", EVERYONE, "hunt.ts", cx);
    focus_on("accounts-list", cx);
    keys("/ d a i l y", cx);
    let query = manager.read_with(cx, |manager, cx| {
        let search = &manager.run.active().unwrap().picker.search;
        search.read(cx).text().to_owned()
    });
    assert_eq!(query, "daily");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_slow_read_never_reaches_a_script_chosen_after_it(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("slow", request, "daily.ts", cx);
    for reads in 0.. {
        choose(&manager, dir.join("broken.ts"), cx);
        let more = (0..reads).all(|_| cx.executor().tick());
        if text("footer-note", cx) == "Mira couldn't read this script" {
            assert!(reads > 0);
            break;
        }
        assert!(more, "the read never finished");
        choose(&manager, dir.join("daily.ts"), cx);
        cx.run_until_parked();
        assert_eq!(lit(cx), ["Daily quests"]);
        assert_eq!(
            footer(cx),
            ("Run script".into(), String::new()),
            "after {reads}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn at_row(username: &str, cx: &mut TestWindow) -> gpui::Point<gpui::Pixels> {
    let selector: &'static str = format!("target-{username}").leak();
    let row = cx.debug_bounds(selector);
    row.unwrap_or_else(|| panic!("{username} is not listed"))
        .center()
}

fn hold(at: gpui::Point<gpui::Pixels>, modifiers: gpui::Modifiers, cx: &mut TestWindow) {
    cx.simulate_mouse_move(at, None, modifiers);
    cx.simulate_mouse_down(at, gpui::MouseButton::Left, modifiers);
}

fn drag(to: gpui::Point<gpui::Pixels>, cx: &mut TestWindow) {
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, gpui::Modifiers::none());
}

fn release(at: gpui::Point<gpui::Pixels>, modifiers: gpui::Modifiers, cx: &mut TestWindow) {
    cx.simulate_mouse_up(at, gpui::MouseButton::Left, modifiers);
    cx.run_until_parked();
}

#[gpui::test]
fn dragging_down_the_accounts_picks_or_drops_what_it_passes(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("alt8")]);
    let (manager, cx, dir) = open_run("drag", request, "hunt.ts", cx);
    let none = gpui::Modifiers::none();
    let (main, alt1, alt2, alt3) = (
        at_row("main", cx),
        at_row("alt1", cx),
        at_row("alt2", cx),
        at_row("alt3", cx),
    );
    hold(main, none, cx);
    drag(alt3, cx);
    assert_eq!(picked(cx), ["alt1", "alt2", "alt3", "alt8", "main"]);
    drag(alt1, cx);
    assert_eq!(picked(cx), ["alt1", "alt8", "main"]);
    release(alt1, none, cx);
    assert_eq!(picked(cx), ["alt1", "alt8", "main"]);

    hold(alt1, none, cx);
    drag(alt2, cx);
    release(alt2, none, cx);
    assert_eq!(picked(cx), ["alt8", "main"]);

    hold(alt2, none, cx);
    drag(main, cx);
    assert_eq!(picked(cx), ["alt1", "alt2", "alt8", "main"]);
    keys("escape", cx);
    assert!(is_open(&manager, cx));
    assert_eq!(picked(cx), ["alt8", "main"]);
    drag(alt3, cx);
    release(alt3, none, cx);
    assert_eq!(picked(cx), ["alt8", "main"]);
    keys("escape", cx);
    assert!(!is_open(&manager, cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn clicking_an_account_toggles_it_and_shift_reaches_from_the_last_one(
    cx: &mut gpui::TestAppContext,
) {
    let request = RunRequest::Accounts(vec![id("alt8")]);
    let (_, cx, dir) = open_run("shift", request, "hunt.ts", cx);
    let none = gpui::Modifiers::none();
    let (main, alt3) = (at_row("main", cx), at_row("alt3", cx));
    hold(main, none, cx);
    release(main, none, cx);
    assert_eq!(picked(cx), ["alt8", "main"]);
    let shift = gpui::Modifiers::shift();
    hold(alt3, shift, cx);
    release(alt3, shift, cx);
    assert_eq!(picked(cx), ["alt1", "alt2", "alt3", "alt8", "main"]);
    hold(main, none, cx);
    release(main, none, cx);
    assert_eq!(picked(cx), ["alt1", "alt2", "alt3", "alt8"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_keyboard_picks_accounts(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(Vec::new());
    let (_, cx, dir) = open_run("keyboard", request, "hunt.ts", cx);
    focus_on("accounts-list", cx);
    keys("space", cx);
    assert_eq!(picked(cx), ["main"]);
    keys("down down", cx);
    assert_eq!(picked(cx), ["main"]);
    keys("shift-down", cx);
    assert_eq!(picked(cx), ["alt2", "alt3", "main"]);
    keys("cmd-a", cx);
    assert_eq!(picked(cx).len(), ROSTER.len());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_keyboard_goes_on_from_where_a_drag_started(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(Vec::new());
    let (_, cx, dir) = open_run("drag-then-keys", request, "hunt.ts", cx);
    let (from, to) = (at_row("alt3", cx), at_row("alt5", cx));
    hold(from, gpui::Modifiers::none(), cx);
    drag(to, cx);
    release(to, gpui::Modifiers::none(), cx);
    assert_eq!(picked(cx), ["alt3", "alt4", "alt5"]);
    keys("space", cx);
    assert_eq!(picked(cx), ["alt4", "alt5"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn holding_a_drag_at_the_edge_scrolls_to_more_accounts(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(Vec::new());
    let (_, cx, dir) = open_run("edge", request, "hunt.ts", cx);
    cx.simulate_resize(smallest());
    cx.run_until_parked();
    let none = gpui::Modifiers::none();
    let main = at_row("main", cx);
    let below = gpui::point(main.x, px(420.0));
    hold(main, none, cx);
    drag(below, cx);
    let reached = picked(cx).len();
    assert!(reached < ROSTER.len(), "every account already fits");
    for _ in 0..50 {
        cx.executor().advance_clock(Duration::from_millis(17));
        cx.update(|window, cx| window.simulate_next_frame(cx));
    }
    assert_eq!(picked(cx).len(), ROSTER.len());
    release(below, none, cx);
    assert_eq!(picked(cx).len(), ROSTER.len());
    std::fs::remove_dir_all(dir).unwrap();
}

struct Queues {
    log: gpui::Entity<ScriptLog>,
    full: bool,
    added: Vec<(u64, PathBuf, script_inputs::Values)>,
}

impl gpui::Global for Queues {}

fn busy_tabs(cx: &mut gpui::App) {
    let log = cx.new(ScriptLog::new);
    cx.set_global(Queues {
        log,
        full: true,
        added: Vec::new(),
    });
    TabRegistry::supply_handles(
        |account, _| {
            let running = [
                "main",
                "alt2",
                "alt1",
                "alt6",
                "alt8",
                "accountwithalongname",
            ]
            .map(id);
            let at = running.iter().position(|id| id == account)?;
            Some(at as u64)
        },
        |number, cx| {
            let queue = move |command, cx: &mut gpui::App| {
                let queues = cx.global_mut::<Queues>();
                let accepts = number == 0 || !queues.full;
                if let (TabCommand::Enqueue(script, values), true) = (command, accepts) {
                    queues.added.push((number, script, values));
                }
                accepts
            };
            let controls = TabControls {
                revision: 0,
                run: true,
                replace: true,
                stop: true,
                login: false,
            };
            let log = cx.global::<Queues>().log.clone();
            Some(TabHandle::test(controls, log, queue))
        },
        cx,
    );
}

#[gpui::test]
fn queueing_keeps_only_the_accounts_that_refused(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("queue", request, "hunt.ts", cx);
    let hunt = dir.join("hunt.ts");
    cx.update(|_, cx| busy_tabs(cx));
    let added = |cx: &mut TestWindow| {
        cx.read(|cx| {
            let added = cx.global::<Queues>().added.iter();
            added
                .map(|(tab, script, _)| (*tab, script.clone()))
                .collect::<Vec<_>>()
        })
    };

    press("run-queue", cx);
    assert!(is_open(&manager, cx));
    assert_eq!(picked(cx), ["alt2"]);
    assert_eq!(
        row_note("alt2", cx),
        "The tab can't do that now. Check the current script and queue."
    );
    assert_eq!(
        text("footer-note", cx),
        "Couldn't add the script to 1 queue. See why in the list. \
         Running now stops the current script."
    );
    assert_eq!(added(cx), [(0, hunt.clone())]);

    cx.update(|_, cx| cx.global_mut::<Queues>().full = false);
    press("run-queue", cx);
    assert!(!is_open(&manager, cx));
    assert_eq!(added(cx), [(0, hunt.clone()), (1, hunt)]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_manager_says_who_refused_a_script_after_the_dialog_closes(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("late", request, "hunt.ts", cx);
    cx.update(|_, cx| busy_tabs(cx));
    focus_on("run-queue", cx);
    at_once("space", cx);
    assert!(!can_press("run-now", cx) && !can_press("run-queue", cx));
    at_once("escape", cx);
    assert!(!is_open(&manager, cx));
    assert_eq!(notice(&manager, cx), None);
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(
            "Couldn't add the script to the queue on alt2. \
             The tab can't do that now. Check the current script and queue."
        )
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_script_chosen_while_another_is_queued_stays_open(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("switched", request, "hunt.ts", cx);
    cx.update(|_, cx| busy_tabs(cx));
    focus_on("run-queue", cx);
    at_once("space", cx);
    choose(&manager, dir.join("daily.ts"), cx);
    cx.run_until_parked();
    assert!(is_open(&manager, cx) && can_press("run-queue", cx));
    assert_eq!(lit(cx), ["Daily quests"]);
    assert_eq!(picked(cx), ["alt2", "main"]);
    assert!(notice(&manager, cx).unwrap().contains(" on alt2. "));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_chosen_while_a_script_is_queued_stay_chosen(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("repicked", request, "hunt.ts", cx);
    cx.update(|_, cx| busy_tabs(cx));
    focus_on("run-queue", cx);
    at_once("space", cx);
    manager.update(cx, |manager, cx| {
        manager.pick_targets([id("main")].into(), cx)
    });
    cx.run_until_parked();
    assert!(is_open(&manager, cx) && can_press("run-queue", cx));
    assert_eq!(picked(cx), ["main"]);
    assert!(notice(&manager, cx).unwrap().contains(" on alt2. "));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_that_fails_while_a_script_is_queued_still_says_why(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("main"), id("alt2")]);
    let (manager, cx, dir) = open_run("lost", request, "hunt.ts", cx);
    cx.update(|_, cx| busy_tabs(cx));
    focus_on("run-queue", cx);
    at_once("space", cx);
    cx.update(|_, cx| {
        let broken = signing_in(Login::Broken("the renderer stopped".into()));
        set_presence(id("alt2"), broken, cx);
    });
    cx.run_until_parked();
    assert!(!is_open(&manager, cx));
    assert!(notice(&manager, cx).unwrap().contains("main and alt2. "));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_removed_account_drops_out(cx: &mut gpui::TestAppContext) {
    let request = RunRequest::Accounts(vec![id("alt4"), id("alt7")]);
    let (manager, cx, dir) = open_run("removed", request, "hunt.ts", cx);
    let remove = |name: &str, cx: &mut TestWindow| {
        cx.update(|_, cx| AccountsStore::remove_account(&id(name), cx).unwrap());
        cx.run_until_parked();
    };
    assert_eq!(footer(cx).0, "Run on 2 accounts");
    remove("alt7", cx);
    assert!(shown("target-alt7", cx).is_none());
    assert_eq!(picked(cx), ["alt4"]);
    assert_eq!(
        footer(cx),
        ("Run on 1 account".into(), "Opens the account first.".into())
    );

    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.open_run(RunRequest::Account(id("alt4")), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(can_press("run-now", cx));
    remove("alt4", cx);
    assert_eq!(text("footer-note", cx), "This account was removed");
    assert!(!can_press("run-now", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

fn compile(cx: &mut TestWindow) {
    assert_eq!(text("footer-note", cx), "Inputs haven't loaded");
    assert!(!can_press("run-now", cx));
    cx.executor().advance_clock(COMPILE_DELAY);
    until(|| {
        cx.run_until_parked();
        text("footer-note", cx) != "Inputs haven't loaded"
    });
}

#[gpui::test]
fn a_skua_script_runs_with_the_inputs_on_screen(cx: &mut gpui::TestAppContext) {
    if skua_home().is_none() {
        return;
    }
    cx.executor().allow_parking();
    let request = RunRequest::Account(id("alt7"));
    let (manager, cx, dir) = open_run("skua", request, "Legion.cs", cx);
    connect(&dir, cx);
    let legion = dir.join("Legion.cs");
    cx.update(|_, cx| {
        script_inputs::edit(&legion, cx, |saved| saved.create("Short", kills(9)));
    });
    cx.run_until_parked();
    compile(cx);
    press("run-inputs-trigger", cx);
    keys("down enter", cx);
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Short");
    type_kills("7", cx);
    press("run-now", cx);
    assert!(!is_open(&manager, cx));
    let mut sent = kills(7);
    sent.insert("Boost".into(), true.into());
    sent.insert("Mode".into(), "Solo".into());
    until(|| {
        cx.run_until_parked();
        !started(cx).is_empty()
    });
    assert_eq!(started(cx), [(legion, Some(sent))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_skua_script_whose_inputs_stop_loading_waits_for_what_was_typed(cx: &mut gpui::TestAppContext) {
    let Some(home) = skua_home() else {
        return;
    };
    cx.executor().allow_parking();
    let request = RunRequest::Account(id("alt7"));
    let (_, cx, dir) = open_run("skua-stopped", request, "Legion.cs", cx);
    connect(&dir, cx);
    let legion = dir.join("Legion.cs");
    compile(cx);
    type_kills("7", cx);
    std::fs::write(home.join("unread"), "").unwrap();
    rewrite(&legion, "// changed", cx);
    cx.executor().advance_clock(COMPILE_DELAY);
    until(|| {
        cx.run_until_parked();
        text("footer-note", cx) == "Inputs haven't loaded"
    });
    assert!(!can_press("run-now", cx));
    std::fs::remove_file(home.join("unread")).unwrap();
    press("run-unread-retry", cx);
    compile(cx);
    press("run-now", cx);
    until(|| {
        cx.run_until_parked();
        !started(cx).is_empty()
    });
    let mut sent = kills(7);
    sent.insert("Boost".into(), true.into());
    sent.insert("Mode".into(), "Solo".into());
    assert_eq!(started(cx), [(legion, Some(sent))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_skua_script_compiles_only_once_the_choice_rests_on_it(cx: &mut gpui::TestAppContext) {
    let Some(home) = skua_home() else {
        return;
    };
    cx.executor().allow_parking();
    let request = RunRequest::Account(id("alt8"));
    let (manager, cx, dir) = open_run("skua-passing", request, "Legion.cs", cx);
    let [void, nulgath] = ["Void.cs", "Nulgath.cs"].map(|file| dir.join(file));
    cx.update(|_, cx| {
        for script in [&void, &nulgath] {
            script_inputs::edit(script, cx, |saved| saved.create("Short", kills(9)));
        }
    });
    choose(&manager, nulgath, cx);
    compile(cx);
    assert_eq!(
        text("run-inputs-note", cx),
        "Mira couldn't read this script's inputs, so it runs with its saved ones."
    );
    assert!(shown("run-inputs-trigger", cx).is_some());
    assert!(can_press("run-now", cx));
    choose(&manager, void.clone(), cx);
    assert!(shown("run-inputs-trigger", cx).is_some());
    compile(cx);
    assert_eq!(text("run-inputs-note", cx), "This script has no inputs.");
    assert!(shown("run-inputs-trigger", cx).is_none());
    assert!(can_press("run-now", cx));
    choose(&manager, dir.join("Legion.cs"), cx);
    keys("escape", cx);
    assert!(!is_open(&manager, cx));
    cx.executor().advance_clock(COMPILE_DELAY * 2);
    cx.run_until_parked();
    let compiled = std::fs::read_to_string(home.join("compiled")).unwrap();
    assert_eq!(compiled, "Nulgath.cs\nVoid.cs\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_another_scripts_inputs_leaves_a_skua_read_alone(cx: &mut gpui::TestAppContext) {
    let Some(home) = skua_home() else {
        return;
    };
    cx.executor().allow_parking();
    let request = RunRequest::Account(id("alt8"));
    let (_, cx, dir) = open_run("skua-elsewhere", request, "Legion.cs", cx);
    for count in [5, 6, 7] {
        cx.executor().advance_clock(COMPILE_DELAY / 3);
        cx.update(|_, cx| script_inputs::save(&dir.join("warlord.ts"), kills(count), cx));
        cx.run_until_parked();
    }
    until(|| {
        cx.run_until_parked();
        text("footer-note", cx) != "Inputs haven't loaded"
    });
    let compiled = std::fs::read_to_string(home.join("compiled")).unwrap();
    assert_eq!(compiled, "Legion.cs\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_skua_script_with_unreadable_inputs_queues_with_its_preset(cx: &mut gpui::TestAppContext) {
    if skua_home().is_none() {
        return;
    }
    cx.executor().allow_parking();
    let request = RunRequest::Account(id("main"));
    let (manager, cx, dir) = open_run("skua-queue", request, "Legion.cs", cx);
    let nulgath = dir.join("Nulgath.cs");
    cx.update(|_, cx| {
        busy_tabs(cx);
        script_inputs::edit(&nulgath, cx, |saved| saved.create("Short", kills(9)));
    });
    choose(&manager, nulgath.clone(), cx);
    compile(cx);
    press("run-inputs-trigger", cx);
    keys("down enter", cx);
    assert_eq!(text("run-inputs-trigger", cx), "Presets: Short");
    press("run-queue", cx);
    until(|| {
        cx.run_until_parked();
        !is_open(&manager, cx)
    });
    let added = cx.read(|cx| cx.global::<Queues>().added.clone());
    assert_eq!(added, [(0, nulgath, kills(9))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_skua_script_that_needs_dotnet_can_be_read_again(cx: &mut gpui::TestAppContext) {
    let Some(home) = skua_home() else {
        return;
    };
    cx.executor().allow_parking();
    std::fs::write(home.join("no-dotnet"), "").unwrap();
    let request = RunRequest::Account(id("alt8"));
    let (_, cx, dir) = open_run("skua-dotnet", request, "Legion.cs", cx);
    compile(cx);
    assert_eq!(text("footer-note", cx), "Mira couldn't read this script");
    assert!(!can_press("run-now", cx));
    let alert = shown("run-unread", cx).unwrap();
    let steps = alert["description"].as_str().unwrap();
    assert!(
        steps.starts_with("Mira couldn't load .NET. Quit Mira, move"),
        "{steps}"
    );
    std::fs::remove_file(home.join("no-dotnet")).unwrap();
    press("run-unread-retry", cx);
    compile(cx);
    assert!(can_press("run-now", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_script_list_is_rebuilt_only_when_it_would_change(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_run("listing", EVERYONE, "hunt.ts", cx);
    let listing = |cx: &mut TestWindow| {
        manager.read_with(cx, |manager, cx| {
            manager.run.active().unwrap().picker.listing(cx)
        })
    };
    let first = listing(cx);
    keys("down", cx);
    press("all-accounts", cx);
    assert!(Rc::ptr_eq(&first, &listing(cx)));
    cx.update(|_, cx| library(&dir, cx));
    cx.run_until_parked();
    let refreshed = listing(cx);
    assert!(!Rc::ptr_eq(&first, &refreshed));
    keys("/ d", cx);
    assert!(!Rc::ptr_eq(&refreshed, &listing(cx)));
    std::fs::remove_dir_all(dir).unwrap();
}
