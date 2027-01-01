use gpui::{Entity, KeyDownEvent, Modifiers, VisualTestContext};

use super::{
    snapshots::{click_at, hover_at, opening, shoot, shoot_with},
    *,
};
use crate::{
    fleet::servers::ServerDirectory, moment::Moment, net::Server, scripting::Level,
    tabs::dialogs::DialogReply, windows::manager::blocker::SERVER_STATUS,
};

fn running(minutes: u64) -> ScriptState {
    ended(
        "daily.ts",
        ScriptPhase::Running,
        Instant::now() - Duration::from_secs(minutes * 60),
    )
}

pub(super) fn supply_tab(username: &str, presence: Presence, tab: TabSummary, cx: &mut gpui::App) {
    set_presence(id(username), presence, cx);
    fake_tab(username, tab.id.number(), cx);
    TabRegistry::supply_tabs(vec![tab], cx);
}

fn with_jobs(tab: &mut TabSummary, jobs: Vec<QueuedJobSummary>) {
    let mut script = (*tab.status.script).clone();
    script.waiting = jobs.len();
    script.can_skip = true;
    tab.status.script = Arc::new(script);
    tab.waiting_jobs = jobs.into();
}

fn write_log(lines: usize, cx: &mut gpui::App) {
    let log = cx.global::<FakeTab>().log.clone();
    log.update(cx, |log, cx| {
        let now = chrono::Local::now();
        for line in 0..lines {
            let text = match line % 3 {
                0 => "Joining battleon",
                1 => "Killing a Staff of Inversion",
                _ => "Waiting for the party",
            };
            log.record(now, Level::Info, &format!("{text} {line}"), cx);
        }
    });
}

pub(super) fn servers() -> Vec<Server> {
    let mut safiria = Server::sample("Safiria", 320, 2000, 51);
    let mut twilly = Server::sample("Twilly", 0, 2000, 20);
    safiria.members = true;
    twilly.online = false;
    twilly.ping = None;
    vec![
        Server::sample("Artix", 1840, 2000, 42),
        Server::sample("Galanoth", 2000, 2000, 45),
        Server::sample("Yorumi", 610, 2000, 118),
        safiria,
        Server::sample("Yokai", 1210, 2000, 236),
        twilly,
    ]
}

fn show(manager: &mut Manager, username: &str, cx: &mut Context<Manager>) {
    manager.open_page(id(username), cx);
}

pub(super) fn minimum() -> gpui::Size<gpui::Pixels> {
    size(px(720.0), px(420.0))
}

fn at_both_sizes(
    name: &str,
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + Clone + 'static,
) {
    let small = format!("{name}-min");
    shoot(name, opening(), Scene::MidRun, None, act.clone());
    shoot(&small, minimum(), Scene::MidRun, None, act);
}

fn show_running(manager: &mut Manager, paused: bool, cx: &mut Context<Manager>) {
    let Presence::Open(mut summary) = online("main", "battleon", "Enter", Some(running(47))) else {
        unreachable!()
    };
    summary.name = Some("Hunt Ultra".into());
    summary.activity = Some("Waiting for the party".into());
    let mut script = (*summary.script).clone();
    script.can_stop = true;
    script.engaged = true;
    script.keeps = true;
    script.live = true;
    summary.script = Arc::new(script);
    let presence = Presence::Open(summary);
    let mut tab = tab_for("main", &presence);
    let job = |index, file: &str, name: &'static str| QueuedJobSummary {
        script_name: name.into(),
        ..waiting_job(index, file)
    };
    with_jobs(
        &mut tab,
        vec![
            job(1, "gold.ts", "Farm gold"),
            job(2, "rep.ts", "Farm every faction reputation to rank 10"),
            job(3, "bank.ts", "Tidy the bank"),
        ],
    );
    tab.queue_paused = paused;
    supply_tab("main", presence, tab, cx);
    write_log(40, cx);
    show(manager, "main", cx);
}

fn show_question(request: DialogRequest, manager: &mut Manager, cx: &mut Context<Manager>) {
    let (presence, tab) = asking("alt1", request);
    supply_tab("alt1", presence, tab, cx);
    write_log(1, cx);
    show(manager, "alt1", cx);
}

#[test]
fn snapshot_a_running_account_with_scripts_waiting() {
    at_both_sizes("manager-account-running", |manager, _, cx| {
        show_running(manager, false, cx)
    });
    shoot_with(
        "manager-account-queue-hover",
        opening(),
        Scene::MidRun,
        None,
        hover_at(600.0, 267.0),
        |manager, _, cx| show_running(manager, true, cx),
    );
    shoot_with(
        "manager-account-script-path",
        opening(),
        Scene::MidRun,
        None,
        click_at(300.0, 148.0),
        |manager, _, cx| show_running(manager, false, cx),
    );
    shoot_with(
        "manager-account-script-focus",
        opening(),
        Scene::MidRun,
        None,
        |cx, owner| mira_ui::press_keys(cx, owner, &["tab"; 10]),
        |manager, window, cx| {
            show_running(manager, false, cx);
            window.focus(&manager.focus, cx);
        },
    );
}

#[test]
fn snapshot_each_question_a_script_asks() {
    at_both_sizes("manager-account-confirm", |manager, _, cx| {
        let confirm = DialogRequest::Confirm {
            message: "The next fight needs a Scroll of Enrage. Buy ten?".into(),
            title: Some("Buy potions".into()),
            confirm: Some("Buy".into()),
            cancel: Some("Skip".into()),
        };
        show_question(confirm, manager, cx)
    });
    at_both_sizes("manager-account-choose", |manager, _, cx| {
        let choose = DialogRequest::Choose {
            message: "Which reward should this account take?".into(),
            title: None,
            choices: [
                "Hollowborn Reaper",
                "Exalted Apotheosis",
                "Keep both for later",
            ]
            .map(str::to_owned)
            .to_vec(),
        };
        show_question(choose, manager, cx)
    });
    at_both_sizes("manager-account-prompt", |manager, _, cx| {
        let prompt = DialogRequest::Prompt {
            message: "Enter the private room number.".into(),
            title: None,
            default: None,
            placeholder: Some("1234".into()),
        };
        show_question(prompt, manager, cx)
    });
}

const FORM: &str = r#"export const inputs = {
    boss: { type: "string", label: "Boss", required: true },
    kills: { type: "number", label: "Kills", description: "Stops after this many." },
    drops: { type: "string", multiple: true, required: true, label: "Items to keep" },
    rarity: { type: "select", label: "Rarity", options: ["Common", "Rare", "Legendary"] },
    solo: { type: "boolean", label: "Fight alone", default: true },
};
export default function* () {}"#;

fn missing_folder() -> PathBuf {
    let (process, test) = (std::process::id(), std::thread::current().id());
    std::env::temp_dir().join(format!("mira-missing-{process}-{test:?}"))
}

fn show_missing(source: &str, manager: &mut Manager, cx: &mut Context<Manager>) -> PathBuf {
    show_missing_in("ultra.ts", source, manager, cx)
}

fn show_missing_in(
    file: &str,
    source: &str,
    manager: &mut Manager,
    cx: &mut Context<Manager>,
) -> PathBuf {
    let folder = missing_folder();
    std::fs::create_dir_all(&folder).unwrap();
    let script = folder.join(file);
    std::fs::write(&script, source).unwrap();
    let asks = ScriptState::test(script.to_str().unwrap(), ScriptPhase::NeedsInput, None);
    let presence = online("alt1", "battleon", "Enter", Some(asks));
    let tab = tab_for("alt1", &presence);
    supply_tab("alt1", presence, tab, cx);
    show(manager, "alt1", cx);
    script
}

fn show_login(login: Login, manager: &mut Manager, cx: &mut Context<Manager>) {
    let presence = signing_in(login);
    let mut tab = tab_for("alt1", &presence);
    tab.controls.login = presence.signed_out();
    supply_tab("alt1", presence, tab, cx);
    show(manager, "alt1", cx);
}

fn show_error(error: &str, manager: &mut Manager, cx: &mut Context<Manager>) {
    let failed = ended(
        "daily.ts",
        ScriptPhase::Failed(error.to_owned().into()),
        Instant::now() - Duration::from_secs(120),
    );
    let presence = online("alt6", "battleon", "Enter", Some(failed));
    let tab = tab_for("alt6", &presence);
    supply_tab("alt6", presence, tab, cx);
    write_log(3, cx);
    show(manager, "alt6", cx);
}

#[test]
fn snapshot_missing_inputs() {
    at_both_sizes("manager-account-missing", |manager, _, cx| {
        show_missing(FORM, manager, cx);
    });
    std::fs::remove_dir_all(missing_folder()).unwrap();
}

#[test]
fn snapshot_an_account_logging_in() {
    at_both_sizes("manager-account-logging-in", |manager, _, cx| {
        show_login(Login::LoggingIn { attempt: 1, of: 3 }, manager, cx)
    });
}

#[test]
fn snapshot_choosing_a_server() {
    at_both_sizes("manager-account-server", |manager, _, cx| {
        cx.set_global(ServerDirectory::sample(servers()));
        show_login(Login::ChooseServer, manager, cx)
    });
    for (name, window) in [
        ("manager-account-server-menu", opening()),
        ("manager-account-server-menu-min", minimum()),
    ] {
        shoot_with(
            name,
            window,
            Scene::MidRun,
            None,
            click_at(284.0, 84.0),
            |manager, _, cx| {
                let mut list = servers();
                list[0].name = "Twig".into();
                list.extend(
                    ["Espada", "Sepulchure", "Alteon", "Gravelyn", "Yorumi (EU)"]
                        .map(|name| Server::sample(name, 412, 2000, 88)),
                );
                cx.set_global(ServerDirectory::sample(list));
                show_running(manager, false, cx);
            },
        );
    }
    shoot(
        "manager-account-server-none",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            cx.set_global(ServerDirectory::sample(Vec::new()));
            show_login(Login::ChooseServer, manager, cx)
        },
    );
}

#[test]
fn snapshot_login_and_script_failures() {
    at_both_sizes("manager-account-login-failed", |manager, _, cx| {
        let error = "login didn't reach server selection";
        show_login(Login::Failed(error.into()), manager, cx)
    });
    at_both_sizes("manager-account-error", |manager, _, cx| {
        show_error("Bank is full", manager, cx)
    });
    shoot(
        "manager-account-long-error",
        minimum(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            let line = "TypeError: cannot read properties of undefined (reading 'quantity')\n    at default (/Users/someone/scripts/a-folder-with-a-long-name/daily.ts:48:21)\n";
            show_error(&line.repeat(6), manager, cx)
        },
    );
    shoot(
        "manager-account-disconnected",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            show_login(
                Login::Disconnected(Relogin::GaveUp("no server".into())),
                manager,
                cx,
            )
        },
    );
    shoot(
        "manager-account-stopped-player",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| show_login(Login::Broken("the renderer stopped".into()), manager, cx),
    );
}

#[test]
fn snapshot_a_tab_that_closes_while_its_log_is_open() {
    shoot_with(
        "manager-account-tab-closed",
        opening(),
        Scene::MidRun,
        None,
        |cx, _| {
            cx.update(|cx| {
                let failed = ended(
                    "daily.ts",
                    ScriptPhase::Failed("Bank is full".into()),
                    Instant::now() - Duration::from_secs(120),
                );
                set_presence(id("main"), Presence::Closed(Some(failed)), cx);
                TabRegistry::supply_tabs(Vec::new(), cx);
            });
            cx.run_until_parked();
        },
        |manager, _, cx| {
            show_running(manager, false, cx);
            let log = cx.global::<FakeTab>().log.clone();
            log.update(cx, |log, cx| log.clear(cx));
            write_log(4, cx);
        },
    );
}

#[test]
fn snapshot_a_closed_account() {
    at_both_sizes("manager-account-closed", |manager, _, cx| {
        show(manager, "alt4", cx)
    });
    shoot(
        "manager-account-no-sidebar",
        minimum(),
        Scene::MidRun,
        Some("Daily"),
        |manager, _, cx| {
            crate::settings::set_manager_sidebar(false, cx);
            manager.refuse(
                "That tab closed. Open the account again, then try again.",
                cx,
            );
            show(manager, "alt4", cx)
        },
    );
}

#[test]
fn snapshot_long_names() {
    let long = "a script with a name long enough to run past the edge of a narrow window";
    at_both_sizes("manager-account-long", move |manager, _, cx| {
        let username = "accountwithalongname";
        AccountsStore::set_display_name(
            &id(username),
            "The account whose display name nobody ever thought to shorten",
            cx,
        )
        .unwrap();
        let choose = DialogRequest::Choose {
            message: "Which of these rewards should this account take when the quest hands them out?".into(),
            title: Some("Choose a reward for the long quest".into()),
            choices: vec![
                "Hollowborn Reaper".into(),
                "Take every reward that sells for more than ten thousand gold, then drop the rest on the floor of the bank".into(),
                "Neither".into(),
            ],
        };
        let (_, mut tab) = asking(username, choose);
        tab.status.name = Some(long.into());
        with_jobs(
            &mut tab,
            vec![QueuedJobSummary {
                script_name: long.into(),
                ..waiting_job(0, "long.ts")
            }],
        );
        let presence = Presence::Open(tab.status.clone());
        supply_tab(username, presence, tab, cx);
        write_log(2, cx);
        show(manager, username, cx);
    });
}

type Is<T> = fn(&T) -> bool;

fn open_page<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<Manager>, &'a mut VisualTestContext, PathBuf) {
    let (manager, cx, dir) = open_manager(name, None, cx);
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        crate::windows::manager::bind_keys(cx);
    });
    cx.simulate_resize(opening());
    cx.simulate_accessibility_activation();
    (manager, cx, dir)
}

fn label(node: &serde_json::Value) -> Option<&str> {
    node["aria"]["label"].as_str()
}

fn shows(wanted: &str, cx: &mut VisualTestContext) -> bool {
    let tree = accessibility_tree(cx);
    let mut nodes = tree["nodes"].as_object().unwrap().values();
    nodes.any(|node| label(node) == Some(wanted))
}

fn click(position: gpui::Point<gpui::Pixels>, click_count: usize, cx: &mut VisualTestContext) {
    cx.simulate_event(gpui::MouseDownEvent {
        position,
        click_count,
        ..Default::default()
    });
    cx.simulate_event(gpui::MouseUpEvent {
        position,
        click_count,
        ..Default::default()
    });
    cx.run_until_parked();
}

fn wait_for(wanted: &str, cx: &mut VisualTestContext) {
    while !shows(wanted, cx) {
        assert!(cx.executor().tick(), "{wanted} never showed");
        cx.run_until_parked();
    }
}

fn tab_to(wanted: &str, cx: &mut VisualTestContext) -> bool {
    (0..80).any(|_| {
        cx.simulate_keystrokes("tab");
        let tree = accessibility_tree(cx);
        let focus = tree["gpui_focus"].as_str().unwrap_or_default();
        label(&tree["nodes"][focus]) == Some(wanted)
    })
}

#[track_caller]
fn press(wanted: &str, cx: &mut VisualTestContext) {
    assert!(tab_to(wanted, cx), "{wanted} can't be reached");
    cx.simulate_keystrokes("space");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    cx.run_until_parked();
}

fn sent(cx: &mut VisualTestContext) -> Vec<TabCommand> {
    cx.update(|_, cx| std::mem::take(&mut cx.global_mut::<FakeTab>().commands))
}

#[track_caller]
fn only(commands: Vec<TabCommand>) -> TabCommand {
    let count = commands.len();
    let Ok([command]) = <[TabCommand; 1]>::try_from(commands) else {
        panic!("sent {count} commands");
    };
    command
}

fn ask(manager: &Entity<Manager>, dialog: u64, request: DialogRequest, cx: &mut VisualTestContext) {
    manager.update(cx, |manager, cx| {
        let (presence, mut tab) = asking("alt1", request);
        let asked = tab.active_dialog.as_mut().and_then(Arc::get_mut);
        asked.unwrap().reply_id = DialogId(dialog);
        supply_tab("alt1", presence, tab, cx);
        show(manager, "alt1", cx);
    });
    cx.run_until_parked();
}

fn menu_open(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds("popover-panel").is_some()
}

fn prompt() -> DialogRequest {
    DialogRequest::Prompt {
        message: "Room number".into(),
        title: None,
        default: None,
        placeholder: None,
    }
}

#[gpui::test]
fn the_script_name_lights_when_the_pointer_enters_by_its_edge(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-script-hover", cx);
    manager.update(cx, |manager, cx| show_running(manager, false, cx));
    cx.run_until_parked();
    let underline = |cx: &mut VisualTestContext| {
        let (scale, quads) = cx.update(|window, _| (window.scale_factor(), window.painted_quads()));
        let name = quads
            .into_iter()
            .find(|quad| quad.border_style == gpui::BorderStyle::Dashed)
            .expect("the script name is underlined");
        let left = px(name.bounds.origin.x.as_f32() / scale);
        let top = px(name.bounds.origin.y.as_f32() / scale);
        (gpui::point(left, top), name.border_color.a)
    };
    let (name, resting) = underline(cx);
    let mut ink_at = |y: f32| {
        let at = name + gpui::point(px(10.0), px(y));
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        cx.run_until_parked();
        underline(cx).1
    };
    assert_eq!(ink_at(-0.5), resting);
    assert_eq!(ink_at(8.0), 1.0);
    assert_eq!(ink_at(-0.5), resting);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn each_answer_reaches_the_script_once(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-answers", cx);
    let alert = || DialogRequest::Alert {
        message: "The boss is up.".into(),
        title: None,
    };
    let confirm = || DialogRequest::Confirm {
        message: "Buy ten?".into(),
        title: None,
        confirm: Some("Buy".into()),
        cancel: Some("Skip".into()),
    };
    let choose = || DialogRequest::Choose {
        message: "Which reward?".into(),
        title: None,
        choices: ["Reaper", "Apotheosis"].map(str::to_owned).to_vec(),
    };
    let accepts = |reply: &DialogReply| matches!(reply, DialogReply::Accept { text: None });
    let cancels = |reply: &DialogReply| matches!(reply, DialogReply::Cancel);
    let picks = |reply: &DialogReply| matches!(reply, DialogReply::Pick(1));
    let cases: [(_, _, Is<DialogReply>); 7] = [
        (alert(), "Continue", accepts),
        (confirm(), "Buy", accepts),
        (confirm(), "Skip", cancels),
        (choose(), "Apotheosis", picks),
        (choose(), "Cancel", cancels),
        (prompt(), "Cancel", cancels),
        (
            prompt(),
            "Send",
            |reply| matches!(reply, DialogReply::Accept { text: Some(text) } if text.is_empty()),
        ),
    ];
    for (dialog, (request, button, expected)) in (1..).zip(cases) {
        ask(&manager, dialog, request, cx);
        press(button, cx);
        press(button, cx);
        let TabCommand::ReplyDialog { reply_id, reply } = only(sent(cx)) else {
            panic!("{button} didn't answer the script");
        };
        assert_eq!(reply_id, DialogId(dialog));
        assert!(expected(&reply), "{button} sent the wrong answer");
        assert_eq!(notice(&manager, cx), None);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[track_caller]
fn answered(cx: &mut VisualTestContext) -> (u64, String) {
    match only(sent(cx)) {
        TabCommand::ReplyDialog {
            reply_id: DialogId(dialog),
            reply: DialogReply::Accept { text: Some(text) },
        } => (dialog, text),
        _ => panic!("the prompt wasn't answered"),
    }
}

#[gpui::test]
fn a_held_return_key_answers_one_prompt_and_typing_goes_on_in_the_next(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_page("account-prompts", cx);
    ask(&manager, 1, prompt(), cx);
    assert!(tab_to("Room number", cx));
    cx.simulate_input("1234");
    cx.simulate_keystrokes("enter");
    assert_eq!(answered(cx), (1, "1234".into()));

    ask(&manager, 2, prompt(), cx);
    for _ in 0..3 {
        cx.simulate_event(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
    }
    cx.run_until_parked();
    assert!(sent(cx).is_empty());
    cx.simulate_input("56");
    cx.simulate_keystrokes("enter");
    assert_eq!(answered(cx), (2, "56".into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_answer_to_a_question_that_closed_says_so(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-closed-question", cx);
    ask(&manager, 1, prompt(), cx);
    cx.update(|_, cx| {
        TabRegistry::supply_handles(
            |_, _| None,
            |_, cx| {
                let log = cx.global::<FakeTab>().log.clone();
                let controls = TabControls {
                    revision: 0,
                    run: true,
                    replace: true,
                    stop: true,
                    login: false,
                };
                Some(TabHandle::test(controls, log, |_, _| false))
            },
            cx,
        );
    });
    press("Send", cx);
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("The tab can't do that now. Check the current script and queue.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn leaving_the_page_drops_what_was_typed_in_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-leave", cx);
    ask(&manager, 1, prompt(), cx);
    assert!(tab_to("Room number", cx));
    cx.simulate_input("1234");
    manager.update(cx, |manager, cx| {
        manager.back(cx);
        show(manager, "alt1", cx);
    });
    cx.run_until_parked();
    press("Send", cx);
    let TabCommand::ReplyDialog {
        reply: DialogReply::Accept { text },
        ..
    } = only(sent(cx))
    else {
        panic!("the prompt wasn't answered");
    };
    assert_eq!(text.as_deref(), Some(""));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn escape_closes_what_is_open_on_the_page_before_it_leaves_the_page(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-escape", cx);
    manager.update(cx, |manager, cx| show(manager, "alt4", cx));
    cx.run_until_parked();
    let on_page = |cx: &mut VisualTestContext| {
        manager.read_with(cx, |manager, _| manager.page.account().is_some())
    };
    assert!(!shows("More", cx));
    for (action, dialog) in [
        ("Change display name", "Display name"),
        ("Edit login", "Save"),
        ("Remove account…", "Remove alt4?"),
    ] {
        press(action, cx);
        assert!(shows(dialog, cx));
        cx.simulate_keystrokes("escape");
        assert!(!shows(dialog, cx) && on_page(cx));
    }
    manager.update(cx, |manager, cx| show_running(manager, false, cx));
    cx.run_until_parked();
    for opens in ["Server: Twig", "Hunt Ultra"] {
        press(opens, cx);
        assert!(menu_open(cx), "{opens} didn't open");
        cx.simulate_keystrokes("escape");
        assert!(!menu_open(cx), "escape left {opens} open");
        assert!(on_page(cx), "escape in {opens} left the page");
    }
    press("Server: Twig", cx);
    cx.simulate_keystrokes("cmd-k");
    cx.run_until_parked();
    assert!(!menu_open(cx) && manager.read_with(cx, |manager, _| manager.dialog_open()));
    cx.simulate_keystrokes("escape");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(!menu_open(cx) && on_page(cx));
    cx.simulate_keystrokes("escape");
    assert!(!on_page(cx));

    ask(&manager, 1, prompt(), cx);
    assert!(tab_to("Room number", cx));
    cx.simulate_input("1234");
    cx.simulate_keystrokes("escape");
    assert!(on_page(cx));
    press("Send", cx);
    assert_eq!(answered(cx), (1, "1234".into()));
    std::fs::remove_dir_all(dir).unwrap();
}

fn show_queue(
    manager: &Entity<Manager>,
    paused: bool,
    cx: &mut VisualTestContext,
) -> [QueuedJobId; 2] {
    let jobs = [waiting_job(1, "gold.ts"), waiting_job(2, "bank.ts")];
    let waiting = jobs.each_ref().map(|job| job.id);
    manager.update(cx, |manager, cx| {
        let presence = online("main", "battleon", "Enter", Some(running(5)));
        let mut tab = tab_for("main", &presence);
        with_jobs(&mut tab, jobs.into());
        tab.queue_paused = paused;
        supply_tab("main", presence, tab, cx);
        show(manager, "main", cx);
    });
    cx.run_until_parked();
    waiting
}

#[gpui::test]
fn a_launch_cancellation_cannot_close_a_tab_that_has_since_opened(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-cancel", cx);
    manager.update(cx, |manager, cx| {
        set_presence(id("main"), Presence::Waiting(Waits::ToOpen(None)), cx);
        show(manager, "main", cx);
    });
    cx.run_until_parked();
    assert!(!shows("Stop", cx) && !shows("Close tab", cx) && !shows("Show tab", cx));
    press("Cancel launch", cx);
    cx.update(|_, cx| set_presence(id("main"), online("main", "battleon", "Enter", None), cx));
    manager.update(cx, |manager, cx| manager.confirm(cx));
    assert!(notice(&manager, cx).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_last_job_keeps_its_queue_controls(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-last-job", cx);
    let show_last = |paused: bool, cx: &mut VisualTestContext| {
        manager.update(cx, |manager, cx| {
            let presence = online("main", "battleon", "Enter", Some(running(5)));
            let mut tab = tab_for("main", &presence);
            let script = Arc::make_mut(&mut tab.status.script);
            script.can_stop_queue = true;
            script.can_skip = !paused;
            script.playing = !paused;
            tab.queue_paused = paused;
            supply_tab("main", presence, tab, cx);
            show(manager, "main", cx);
        });
        cx.run_until_parked();
    };
    show_last(false, cx);
    assert!(!shows("Clear", cx) && !shows("Up next", cx));
    press("Pause", cx);
    assert!(matches!(only(sent(cx)), TabCommand::PauseQueue));
    show_last(true, cx);
    press("Resume", cx);
    assert!(matches!(only(sent(cx)), TabCommand::ResumeQueue));
    show_last(false, cx);
    press("Skip", cx);
    press("Skip script", cx);
    assert!(matches!(only(sent(cx)), TabCommand::SkipCurrent));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_player_keeps_its_waiting_scripts_visible(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-failed-queue", cx);
    manager.update(cx, |manager, cx| {
        let presence = signing_in(Login::Broken("the renderer stopped".into()));
        let mut tab = tab_for("main", &presence);
        with_jobs(&mut tab, vec![waiting_job(0, "gold.ts")]);
        tab.queue_paused = true;
        supply_tab("main", presence, tab, cx);
        show(manager, "main", cx);
    });
    cx.run_until_parked();
    assert!(shows("gold.ts", cx));
    assert!(!shows("Remove gold.ts from the queue", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_queue_controls_change_the_scripts_that_wait(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-queue", cx);
    let [gold, bank] = show_queue(&manager, false, cx);

    press("Pause", cx);
    assert!(matches!(only(sent(cx)), TabCommand::PauseQueue));
    press("Move gold.ts down", cx);
    assert!(matches!(
        only(sent(cx)),
        TabCommand::MoveQueued { id, to_index: 2 } if id == gold
    ));
    press("Move bank.ts up", cx);
    assert!(matches!(
        only(sent(cx)),
        TabCommand::MoveQueued { id, to_index: 1 } if id == bank
    ));
    assert!(tab_to("Up next", cx));
    cx.simulate_keystrokes("down down alt-up");
    assert!(matches!(
        only(sent(cx)),
        TabCommand::MoveQueued { id, to_index: 1 } if id == bank
    ));
    cx.simulate_keystrokes("alt-down");
    assert!(sent(cx).is_empty());
    press("Remove gold.ts from the queue", cx);
    assert!(matches!(only(sent(cx)), TabCommand::RemoveQueued(id) if id == gold));

    show_queue(&manager, true, cx);
    press("Resume", cx);
    assert!(matches!(only(sent(cx)), TabCommand::ResumeQueue));
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn skip_and_clear_ask_first_and_refuse_when_the_queue_changed_since(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-stale-queue", cx);
    let cases: [(_, _, Is<TabCommand>); 2] = [
        ("Skip", "Skip script", |sent| {
            matches!(sent, TabCommand::SkipCurrent)
        }),
        ("Clear", "Clear queue", |sent| {
            matches!(sent, TabCommand::ClearQueue)
        }),
    ];
    for (button, confirm, expected) in cases {
        show_queue(&manager, false, cx);
        press(button, cx);
        assert!(sent(cx).is_empty(), "{button} didn't ask first");
        press(confirm, cx);
        assert!(expected(&only(sent(cx))), "{button}");
        assert_eq!(notice(&manager, cx), None);

        press(button, cx);
        cx.update(|_, cx| cx.global_mut::<FakeTab>().revision += 1);
        press(confirm, cx);
        assert!(sent(cx).is_empty(), "a stale {button} went through");
        assert_eq!(
            notice(&manager, cx).as_deref(),
            Some("The run changed. Check the latest status and try again.")
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn missing_inputs_keep_the_queue_playing_or_paused(cx: &mut gpui::TestAppContext) {
    use crate::{
        automation::sign_in::ConnectionStatus, domain::player::Identity, scripting::Outcome,
        tabs::queue::QueueState,
    };

    cx.executor().allow_parking();
    let (manager, cx, dir) = open_page("account-input-queue", cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    let next = dir.join("daily.ts");
    std::fs::write(&hunt, NEEDS_KILLS).unwrap();
    manager.update(cx, |manager, cx| {
        crate::packages::init_against(String::new(), dir.clone(), dir.clone(), cx);
        cx.global_mut::<TabRegistry>().detached = true;
        manager.launch(accounts(cx, &["main"]), cx);
    });
    cx.run_until_parked();
    let tab = cx.update(|window, cx| {
        window.activate_window();
        Client::clients(cx)[0].read(cx).views()[0].clone()
    });
    tab.update(cx, |tab, cx| {
        let player = Identity {
            name: "main".into(),
            guild: None,
            level: Some(100),
            class: None,
        };
        tab.signed_in(
            ConnectionStatus::Online {
                server: None,
                player,
            },
            cx,
        );
        tab.automation
            .update_scripts(|scripts| scripts.safe_start_stop = false);
    });
    manager.update(cx, |manager, cx| show(manager, "main", cx));
    for playing in [true, false] {
        tab.update(cx, |tab, cx| {
            tab.load_script(hunt.clone(), true, cx);
            tab.edit_queue(cx, |queue| {
                queue.clear();
                queue.add(next.clone(), Default::default());
                if playing {
                    queue.play();
                }
            });
        });
        wait_for("Run with these inputs", cx);
        assert!(tab_to("Kills", cx));
        cx.simulate_input("5");
        press("Run with these inputs", cx);
        until(|| {
            cx.run_until_parked();
            tab.read_with(cx, |tab, _| tab.script.status().can_run)
        });
        tab.read_with(cx, |tab, cx| {
            assert!(!tab.asking_inputs(cx));
            let shown = tab.script.status().shown.as_ref().unwrap();
            assert_eq!(shown.phase, ScriptPhase::Finished);
            assert_eq!(&shown.entry, if playing { &next } else { &hunt });
            assert_eq!(tab.script.status().waiting, usize::from(!playing));
        });
    }
    let first = tab.update(cx, |tab, cx| {
        tab.edit_queue(cx, |queue| {
            queue.clear();
            let first = queue.add(hunt.clone(), Default::default());
            queue.set_values(first, None);
            queue.add(next.clone(), Default::default());
            queue.play();
        });
        tab.script.entries()[0].id
    });
    wait_for("Run with these inputs", cx);
    assert!(tab_to("Kills", cx));
    cx.simulate_input("7");
    press("Run with these inputs", cx);
    until(|| {
        cx.run_until_parked();
        tab.read_with(cx, |tab, _| !tab.script.status().playing)
    });
    tab.read_with(cx, |tab, _| {
        let rows = tab.script.entries();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, first);
        assert_eq!(rows[0].script, hunt);
        assert_eq!(rows[0].values.as_deref(), Some(&kills(7)));
        assert_eq!(rows[1].script, next);
        for row in rows {
            assert!(matches!(
                row.state,
                QueueState::Ended {
                    outcome: Outcome::Completed,
                    ..
                }
            ));
        }
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn missing_inputs_start_the_script_once_with_saved_and_typed_values(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-missing", cx);
    let script = dir.join("ultra.ts");
    std::fs::write(
        &script,
        r#"export const inputs = {
            kills: { type: "number", label: "Kills" },
            room: { type: "number", label: "Room" },
            solo: { type: "boolean", label: "Fight alone", default: true },
        };
        export default function* () {}"#,
    )
    .unwrap();
    let mut saved = crate::script_inputs::Values::new();
    saved.insert("room".into(), 9.into());
    cx.update(|_, cx| crate::script_inputs::save(&script, saved.clone(), cx));
    manager.update(cx, |manager, cx| {
        let asks = ScriptState::test(script.to_str().unwrap(), ScriptPhase::NeedsInput, None);
        let presence = online("alt1", "battleon", "Enter", Some(asks));
        let tab = tab_for("alt1", &presence);
        supply_tab("alt1", presence, tab, cx);
        show(manager, "alt1", cx);
    });
    wait_for("Run with these inputs", cx);
    assert!(shows("Kills", cx) && !shows("Room", cx) && !shows("Fight alone", cx));
    assert!(tab_to("Kills", cx));
    cx.simulate_input("5");
    saved.insert("room".into(), 12.into());
    cx.update(|_, cx| crate::script_inputs::save(&script, saved.clone(), cx));
    press("Run with these inputs", cx);
    press("Run with these inputs", cx);
    while cx.update(|_, cx| cx.global::<FakeTab>().commands.is_empty()) {
        assert!(cx.executor().tick());
    }
    cx.run_until_parked();
    let TabCommand::AnswerInputs { launch, .. } = only(sent(cx)) else {
        panic!("the waiting script didn't get its inputs");
    };
    assert_eq!(launch.entry, script);
    let expected = serde_json::json!({ "kills": 5, "room": 12, "solo": true });
    let crate::script_inputs::Supplied::Values(values) = &launch.inputs else {
        panic!("the script started without inputs");
    };
    assert_eq!(serde_json::to_value(values).unwrap(), expected);
    let kept = cx.update(|_, cx| crate::script_inputs::values(&script, cx).unwrap());
    assert_eq!(kept, saved);
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn missing_inputs_the_script_refuses_are_read_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-refused", cx);
    let script = manager.update(cx, |manager, cx| {
        let source = r#"export const inputs = {
            boss: { type: "string", label: "Boss", required: true },
            kills: { type: "number", label: "Kills" },
        };
        export default function* () {}"#;
        show_missing_in("refused.ts", source, manager, cx)
    });
    wait_for("Run with these inputs", cx);
    assert!(tab_to("Boss", cx));
    cx.simulate_input("x");
    assert!(tab_to("Kills", cx));
    cx.simulate_input("5");
    std::fs::write(
        &script,
        r#"export const inputs = {
            boss: { type: "string", label: "Boss", required: true },
            count: { type: "number", label: "Count" },
        };
        export default function* () {}"#,
    )
    .unwrap();
    press("Run with these inputs", cx);
    wait_for("Count", cx);
    assert!(sent(cx).is_empty() && !shows("Kills", cx));
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Check the script inputs or choose another preset.")
    );
    assert!(tab_to("Count", cx));
    cx.simulate_input("3");
    press("Run with these inputs", cx);
    while cx.update(|_, cx| cx.global::<FakeTab>().commands.is_empty()) {
        assert!(cx.executor().tick());
    }
    let TabCommand::AnswerInputs { launch, .. } = only(sent(cx)) else {
        panic!("the waiting script didn't get its inputs");
    };
    let crate::script_inputs::Supplied::Values(values) = &launch.inputs else {
        panic!("the script started without inputs");
    };
    let expected = serde_json::json!({ "boss": "x", "count": 3 });
    assert_eq!(serde_json::to_value(values).unwrap(), expected);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn enter_on_the_open_page_in_the_sidebar_leaves_the_account(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-sidebar", cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    for (list, scope) in [("Overview", Scope::All), ("Setups", Scope::Setup(farm))] {
        manager.update(cx, |manager, cx| {
            manager.open_scope(scope, cx);
            show(manager, "main", cx);
        });
        cx.run_until_parked();
        let reached = (0..80).any(|_| {
            cx.simulate_keystrokes("tab");
            let tree = accessibility_tree(cx);
            let focus = &tree["nodes"][tree["gpui_focus"].as_str().unwrap_or_default()];
            focus["aria"]["role"] == "TabList" && label(focus) == Some(list)
        });
        assert!(reached, "{list}");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| {
            assert_eq!(manager.page, Page::Overview(scope))
        });
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn choosing_a_server_connects_this_tab_to_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-server", cx);
    manager.update(cx, |manager, cx| {
        cx.set_global(ServerDirectory::sample(servers()));
        show_login(Login::ChooseServer, manager, cx);
    });
    cx.run_until_parked();
    assert!(!tab_to("Twilly", cx));
    press("Galanoth", cx);
    assert!(matches!(only(sent(cx)), TabCommand::SelectServer(server) if server == "Galanoth"));

    manager.update(cx, |manager, cx| {
        let mut listed = servers();
        listed[2].name = "Twig".into();
        cx.set_global(ServerDirectory::sample(listed));
        show_running(manager, false, cx);
    });
    cx.run_until_parked();
    press("Server: Twig", cx);
    assert!(!tab_to("Twig", cx));
    press("Artix", cx);
    assert!(matches!(only(sent(cx)), TabCommand::SelectServer(server) if server == "Artix"));
    assert!(!menu_open(cx));

    press("Server: Twig", cx);
    for (key, reaches) in [
        ("down", "Galanoth"),
        ("down", "Safiria"),
        ("end", "Yokai"),
        ("down", "Artix"),
        ("up", "Yokai"),
    ] {
        cx.simulate_keystrokes(key);
        assert_eq!(focused(cx), reaches, "{key}");
    }
    cx.simulate_keystrokes("escape");

    cx.update(|_, cx| cx.set_global(ServerDirectory::sample(servers()[1..].to_vec())));
    manager.update(cx, |manager, cx| {
        let tab = cx.global::<FakeTab>().number;
        manager.connect(tab, "Artix".into(), cx);
    });
    cx.run_until_parked();
    assert!(sent(cx).is_empty());
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Couldn't change server on main. Choose a server from the latest list.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_server_menu_keeps_focus_while_it_checks_servers(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-server-check", cx);
    let unchecked = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| cx.set_global(ServerDirectory::sample_after_failure(servers())));
        cx.run_until_parked();
    };
    let list_arrives = |cx: &mut VisualTestContext| {
        assert!(menu_open(cx) && shows("Checking servers…", cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(focused(cx), "Artix");
        cx.simulate_keystrokes("down");
        assert_eq!(focused(cx), "Galanoth");
    };
    manager.update(cx, |manager, cx| show_running(manager, false, cx));
    unchecked(cx);
    press("Server: Twig", cx);
    list_arrives(cx);

    unchecked(cx);
    press("Check again", cx);
    list_arrives(cx);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn checking_servers_again_keeps_the_listed_servers_and_focus(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-server-recheck", cx);
    manager.update(cx, |manager, cx| {
        cx.set_global(ServerDirectory::sample_after_failure(servers()));
        show_running(manager, false, cx);
    });
    cx.run_until_parked();
    press("Server: Twig", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|_, cx| ServerDirectory::fail(cx));
    press("Check again", cx);
    for says in ["Checking servers…", "Checked just now"] {
        assert!(menu_open(cx) && shows(says, cx), "{says}");
        assert!(shows("Artix", cx));
        assert_eq!(focused(cx), "Check again");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("up");
    assert_eq!(focused(cx), "Yokai");
    cx.update(|_, cx| ServerDirectory::fail(cx));
    cx.run_until_parked();
    assert!(tab_to("Check again", cx));
    cx.simulate_keystrokes("down");
    assert_eq!(focused(cx), "Artix");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_empty_server_list_can_be_checked_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-server-none", cx);
    let checked = Moment::ago(Duration::from_secs(30));
    manager.update(cx, |manager, cx| {
        cx.set_global(ServerDirectory::sample_at(servers(), checked));
        show_running(manager, false, cx);
    });
    cx.run_until_parked();
    press("Server: Twig", cx);
    press("Check again", cx);
    assert!(menu_open(cx) && shows("No servers found", cx));
    assert_eq!(focused(cx), "Check again");

    cx.update(|_, cx| cx.set_global(ServerDirectory::sample_at(Vec::new(), checked)));
    press("Check again", cx);
    assert!(menu_open(cx) && shows("No servers found", cx));
    assert_eq!(focused(cx), "Check again");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_clock_runs_while_a_server_picker_shows_when_it_checked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-server-clock", cx);
    let ticks = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| manager.clock.is_some())
    };
    manager.update(cx, |manager, cx| {
        cx.set_global(ServerDirectory::sample(servers()));
        supply(HashMap::new(), cx);
        let presence = online("main", "battleon", "Enter", None);
        supply_tab("main", presence.clone(), tab_for("main", &presence), cx);
        show(manager, "main", cx);
    });
    assert!(!ticks(cx));
    press("Server: Twig", cx);
    assert!(ticks(cx), "the account page's menu");
    cx.simulate_keystrokes("escape");
    assert!(!ticks(cx));

    manager.update(cx, |manager, cx| manager.edit(None, cx));
    assert!(ticks(cx), "the account form");
    manager.update(cx, |manager, cx| manager.close_form(cx));
    assert!(!ticks(cx));

    manager.update(cx, |manager, cx| {
        manager.move_servers(vec![id("main")], HashSet::new(), cx)
    });
    assert!(ticks(cx), "the server mover");
    cx.simulate_keystrokes("escape");
    assert!(!ticks(cx));

    manager.update(cx, |manager, cx| {
        show_login(Login::ChooseServer, manager, cx)
    });
    assert!(ticks(cx), "the account page's list");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn arrow_keys_scroll_the_server_menu_to_the_focused_server(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-server-scroll", cx);
    cx.simulate_resize(minimum());
    manager.update(cx, |manager, cx| {
        let list = (0..20).map(|n| Server::sample(&format!("Server {n}"), 100, 2000, 50));
        cx.set_global(ServerDirectory::sample(list.collect()));
        show_running(manager, false, cx);
    });
    cx.run_until_parked();
    let menu = |cx: &mut VisualTestContext| cx.debug_bounds("popover-panel").unwrap();
    let chosen = |at: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext| {
        click(at, 1, cx);
        match only(sent(cx)) {
            TabCommand::SelectServer(server) => server,
            _ => panic!("the wrong command"),
        }
    };
    let row = px(20.0);
    press("Server: Twig", cx);
    let opened = menu(cx);
    cx.simulate_keystrokes("end");
    assert_eq!(focused(cx), "Server 19");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(menu(cx), opened);
    let list_bottom = opened.bottom() - SERVER_STATUS;
    let last = gpui::point(opened.center().x, list_bottom - row);
    assert_eq!(chosen(last, cx), "Server 19");

    press("Server: Twig", cx);
    assert_eq!(focused(cx), "Server 0");
    let first = gpui::point(opened.center().x, opened.top() + row);
    assert_eq!(chosen(first, cx), "Server 0");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_script_restarts_and_a_failed_login_tries_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-failures", cx);
    manager.update(cx, |manager, cx| show_error("Bank is full", manager, cx));
    cx.run_until_parked();
    let restart =
        cx.debug_bounds("blocker-fixes").unwrap().origin + gpui::point(px(12.0), px(12.0));
    for count in [1, 2] {
        click(restart, count, cx);
    }
    assert!(matches!(only(sent(cx)), TabCommand::RestartScript));

    manager.update(cx, |manager, cx| {
        show_login(Login::Failed("wrong password".into()), manager, cx)
    });
    cx.run_until_parked();
    assert!(shows("Log in", cx));
    press("Edit login", cx);
    assert!(manager.read_with(cx, |manager, _| {
        manager
            .form
            .as_ref()
            .is_some_and(|form| form.open && form.editing == Some(id("alt1")))
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_log_follows_the_tab_when_the_account_reopens(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-log", cx);
    let copied = |cx: &mut VisualTestContext| {
        press("Copy", cx);
        cx.read_from_clipboard().unwrap().text().unwrap()
    };
    let write = |line: &str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let log = cx.global::<FakeTab>().log.clone();
            log.update(cx, |log, cx| {
                log.record(chrono::Local::now(), Level::Info, line, cx)
            });
        });
        cx.run_until_parked();
    };
    let open = |cx: &mut VisualTestContext| {
        manager.update(cx, |manager, cx| {
            let presence = online("main", "battleon", "Enter", Some(running(5)));
            let tab = tab_for("main", &presence);
            supply_tab("main", presence, tab, cx);
            show(manager, "main", cx);
        });
        cx.run_until_parked();
    };
    open(cx);
    write("Joining battleon", cx);
    assert!(copied(cx).ends_with("Joining battleon"));

    let close = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            set_presence(id("main"), Presence::Closed(None), cx);
            TabRegistry::supply_tabs(Vec::new(), cx);
        });
        cx.run_until_parked();
    };
    close(cx);
    assert!(shows("This tab closed.", cx));
    write("Another account logged in", cx);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    press("Copied", cx);
    let kept = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(kept.ends_with("Joining battleon"));

    open(cx);
    assert!(!shows("This tab closed.", cx));
    assert!(!tab_to("Copy", cx));
    write("Joining yulgar", cx);
    let reopened = copied(cx);
    assert!(reopened.ends_with("Joining yulgar"));
    assert!(!reopened.contains("battleon"));

    close(cx);
    manager.update(cx, |manager, cx| {
        manager.back(cx);
        show(manager, "main", cx);
    });
    cx.run_until_parked();
    assert!(!shows("This tab closed.", cx));
    assert!(!tab_to("Copy", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_second_click_that_lands_on_the_queue_changes_nothing(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-second-click", cx);
    show_queue(&manager, false, cx);
    let row = cx.debug_bounds("queued-gold.ts").unwrap();
    let remove = gpui::point(row.right() - px(16.0), row.center().y);
    let pause = cx.debug_bounds("queue-tools").unwrap().center();
    for button in [remove, pause] {
        click(button, 2, cx);
        assert!(sent(cx).is_empty());
        click(button, 1, cx);
        assert_eq!(sent(cx).len(), 1);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn find_searches_the_log_on_an_account_and_every_account_elsewhere(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-find", cx);
    let searching = |cx: &mut VisualTestContext| {
        manager.read_with(cx, |manager, _| manager.search.active().is_some())
    };
    manager.update(cx, |manager, cx| show_running(manager, false, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-f");
    assert_eq!(focused(cx), "Search output");
    assert!(!searching(cx));
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("/");
    assert_eq!(focused(cx), "Search output");

    manager.update(cx, |manager, cx| manager.back(cx));
    cx.simulate_resize(minimum());
    manager.update(cx, |manager, cx| {
        let choices = (0..24).map(|n| format!("Choice {n}")).collect();
        let message = "Which quest first?".into();
        show_question(
            DialogRequest::Choose {
                message,
                title: None,
                choices,
            },
            manager,
            cx,
        );
    });
    cx.run_until_parked();
    let below = |cx: &mut VisualTestContext| {
        cx.debug_bounds("log-copy").unwrap().bottom() > minimum().height
    };
    assert!(below(cx));
    cx.simulate_keystrokes("cmd-f");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(!below(cx), "the search is still out of sight");

    manager.update(cx, |manager, cx| manager.back(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-f");
    assert!(searching(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn select_all_leaves_the_list_behind_an_account_alone(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-select-all", cx);
    let selected = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("cmd-a");
        manager.read_with(cx, |manager, _| manager.checked.len())
    };
    manager.update(cx, |manager, cx| show(manager, "main", cx));
    cx.run_until_parked();
    assert_eq!(selected(cx), 0);
    manager.update(cx, |manager, cx| manager.back(cx));
    cx.run_until_parked();
    assert!(selected(cx) > 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_missing_input_complains_only_after_focus_leaves_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-visited", cx);
    let script = manager.update(cx, |manager, cx| show_missing(FORM, manager, cx));
    wait_for("Run with these inputs", cx);
    let invalid = |cx: &mut VisualTestContext| {
        let tree = accessibility_tree(cx);
        let nodes = tree["nodes"].as_object().unwrap().values();
        let mut invalid: Vec<_> = nodes
            .filter(|node| node["aria"]["description"] == "Invalid value")
            .filter_map(|node| label(node).map(str::to_owned))
            .collect();
        invalid.sort();
        invalid
    };
    assert_eq!(invalid(cx), Vec::<String>::new());
    assert!(tab_to("Boss", cx));
    assert_eq!(invalid(cx), Vec::<String>::new());
    cx.simulate_keystrokes("tab");
    assert_eq!(invalid(cx), ["Boss"]);
    assert!(tab_to("Boss", cx));
    cx.simulate_input("Ultra Ezrajal");
    assert!(!invalid(cx).contains(&"Boss".to_owned()));
    std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn inputs_typed_before_the_connection_dropped_are_there_after_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-dropped", cx);
    let form = r#"export const inputs = {
        boss: { type: "string", label: "Boss", required: true },
    };
    export default function* () {}"#;
    let script = manager.update(cx, |manager, cx| show_missing(form, manager, cx));
    wait_for("Run with these inputs", cx);
    assert!(tab_to("Boss", cx));
    cx.simulate_input("Ultra Ezrajal");
    for login in [
        Login::Disconnected(Relogin::Off),
        Login::Disconnected(Relogin::On),
        Login::Joining,
        Login::Reconnecting,
        Login::Online,
    ] {
        cx.update(|_, cx| {
            let fleet = manager.read(cx).fleet.read(cx).snapshot().clone();
            let tab = crate::windows::manager::tab_of(&fleet, &id("alt1"));
            let mut tab = tab.unwrap().clone();
            tab.status.login = login;
            set_presence(id("alt1"), Presence::Open(tab.status.clone()), cx);
            TabRegistry::supply_tabs(vec![tab], cx);
        });
        cx.run_until_parked();
    }
    let tree = accessibility_tree(cx);
    let mut nodes = tree["nodes"].as_object().unwrap().values();
    let boss = nodes.find(|node| label(node) == Some("Boss")).unwrap();
    assert_eq!(boss["aria"]["value"], "Ultra Ezrajal");
    std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn looking_at_another_app_leaves_focus_in_the_field(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-app-switch", cx);
    let form = r#"export const inputs = {
        buy: { type: "select", label: "Buy", options: ["Sword", "Shield"], multiple: true },
    };
    export default function* () {}"#;
    let script = manager.update(cx, |manager, cx| show_missing(form, manager, cx));
    wait_for("Run with these inputs", cx);
    assert!(tab_to("Shield", cx));
    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(focused(cx), "Shield");
    std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_skua_script_asks_for_its_missing_inputs(cx: &mut gpui::TestAppContext) {
    if skua_home().is_none() {
        return;
    }
    cx.executor().allow_parking();
    let (manager, cx, dir) = open_page("account-skua", cx);
    let script = manager.update(cx, |manager, cx| {
        show_missing_in("Legion.cs", "public class Legion {}", manager, cx)
    });
    until(|| {
        cx.run_until_parked();
        shows("Run with these inputs", cx)
    });
    assert!(tab_to("Kills", cx));
    std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn inputs_that_could_not_be_read_can_be_read_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-read-again", cx);
    let script = manager.update(cx, |manager, cx| {
        show_missing("export const inputs = {", manager, cx)
    });
    wait_for("Try again", cx);
    std::fs::write(&script, FORM).unwrap();
    press("Try again", cx);
    wait_for("Run with these inputs", cx);
    std::fs::remove_dir_all(script.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_wheel_over_the_log_moves_the_page_only_after_the_log_ends(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_page("account-wheel", cx);
    cx.simulate_resize(minimum());
    manager.update(cx, |manager, cx| show_running(manager, false, cx));
    cx.run_until_parked();
    let top = |cx: &mut VisualTestContext| cx.debug_bounds("log-copy").unwrap().top();
    let wheel = |y: f32, by: f32, cx: &mut VisualTestContext| {
        cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(400.0), px(y)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(by))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
    };
    wheel(200.0, -2000.0, cx);
    let settled = top(cx);
    wheel(360.0, 60.0, cx);
    assert_eq!(top(cx), settled);
    for _ in 0..10 {
        wheel(360.0, 400.0, cx);
    }
    wheel(200.0, -2000.0, cx);
    assert_eq!(top(cx), settled);
    wheel(360.0, 60.0, cx);
    assert_eq!(top(cx), settled + px(60.0));
    std::fs::remove_dir_all(dir).unwrap();
}
