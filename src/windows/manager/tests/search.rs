use super::*;

fn open_search<'a>(
    name: &str,
    setup: Option<&str>,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let (manager, cx, dir) = open_manager(name, setup, cx);
    cx.update(|window, cx| {
        crate::windows::manager::bind_keys(cx);
        window.focus(&manager.read(cx).focus.clone(), cx);
    });
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    cx.simulate_accessibility_activation();
    cx.simulate_keystrokes("cmd-k");
    (manager, cx, dir)
}

pub(super) fn options(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    let tree = accessibility_tree(cx);
    let list = tree["nodes"].as_object().unwrap().values();
    let Some(list) = list
        .into_iter()
        .find(|node| node["aria"]["label"] == "Results")
    else {
        return Vec::new();
    };
    let options = list["children"].as_array().into_iter().flatten();
    options
        .map(|id| &tree["nodes"][id.as_str().unwrap()]["aria"])
        .filter(|option| option["role"] == "ListBoxOption")
        .map(|option| {
            let label = option["label"].as_str().unwrap();
            match option["selected"] == true {
                true => format!("[{label}]"),
                false => label.to_owned(),
            }
        })
        .collect()
}

fn page(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Page {
    manager.read_with(cx, |manager, _| manager.page.clone())
}

fn searching(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> bool {
    manager.read_with(cx, |manager, _| {
        manager.search.as_ref().is_some_and(|search| search.open)
    })
}

fn click(label: &str, cx: &mut gpui::VisualTestContext) {
    let bounds = cx
        .debug_bounds(Box::leak(format!("search-{label}").into_boxed_str()))
        .unwrap_or_else(|| panic!("{label} is not on screen"));
    cx.simulate_click(bounds.center(), Default::default());
}

#[gpui::test]
fn enter_opens_the_first_account_that_has_every_word_typed(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_search("search-words", None, cx);
    cx.simulate_input("highlord TWIG");
    assert_eq!(options(cx), ["[alt2]"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(
        page(&manager, cx),
        Page::Account {
            id: id("alt2"),
            back: Scope::All
        }
    );
    assert!(!searching(&manager, cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_closed_account_is_found_by_its_login_server(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_search("search-login-server", None, cx);
    cx.update(|_, cx| {
        let who = AccountsStore::read(cx).account(&id("alt4")).unwrap();
        let mut draft = crate::accounts::Draft::of(who);
        draft.server = Some("Galanoth".into());
        AccountsStore::save_account(Some(&id("alt4")), draft, cx).unwrap();
    });
    cx.run_until_parked();
    cx.simulate_input("galanoth");
    assert_eq!(options(cx), ["[alt4]"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_is_found_by_why_it_stopped_logging_back_in(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_search("search-relogin", None, cx);
    cx.update(|_, cx| {
        let gave_up = Login::Disconnected(Relogin::GaveUp("no server".into()));
        set_presence(id("alt4"), signing_in(gave_up), cx);
    });
    cx.run_until_parked();
    cx.simulate_input("relogin gave up");
    assert_eq!(options(cx), ["[alt4]"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_that_need_you_lead_until_something_is_typed(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_search("search-needs-you", None, cx);
    assert_eq!(
        options(cx)[..6],
        ["[alt1]", "alt5", "alt6", "Daily", "Warlord farm", "main"]
    );
    cx.simulate_input("alt");
    assert_eq!(options(cx)[..3], ["[alt1]", "alt2", "alt3"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_found_by_name_says_what_its_script_asks(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_search("search-asks", None, cx);
    cx.update(|_, cx| {
        let request = DialogRequest::Confirm {
            title: None,
            message: "Which quest first?".into(),
            confirm: None,
            cancel: None,
        };
        let (presence, tab) = asking("alt1", request);
        account_page::supply_tab("alt1", presence, tab, cx);
    });
    cx.simulate_input("alt1");
    cx.run_until_parked();
    let tree = accessibility_tree(cx);
    let mut nodes = tree["nodes"].as_object().unwrap().values();
    let row = nodes
        .find(|node| node["aria"]["role"] == "ListBoxOption" && node["aria"]["label"] == "alt1");
    assert_eq!(
        row.unwrap()["aria"]["description"],
        "Needs you · daily.ts · Which quest first?"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_that_stops_needing_you_keeps_its_place_in_an_open_search(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_search("search-settled", None, cx);
    cx.update(|_, cx| {
        let running = ended("daily.ts", ScriptPhase::Running, Instant::now());
        let presence = online("alt1", "battleon", "Enter", Some(running));
        set_presence(id("alt1"), presence, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        options(cx)[..6],
        ["[alt1]", "alt5", "alt6", "Daily", "Warlord farm", "main"]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn actions_that_cannot_run_are_left_out(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_search("search-actions", None, cx);
    click("Actions", cx);
    assert_eq!(
        options(cx),
        ["[New setup]", "Run…", "Launch all", "Add account"]
    );
    cx.update(|_, cx| {
        let online = |account: &Account| (account.id(), signing_in(Login::Online));
        let accounts = AccountsStore::read(cx).accounts();
        supply(accounts.iter().map(online).collect(), cx);
    });
    cx.run_until_parked();
    assert_eq!(options(cx), ["[New setup]", "Run…", "Add account"]);
    cx.simulate_keystrokes("down down");
    assert_eq!(options(cx), ["New setup", "Run…", "[Add account]"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_appears_when_a_later_steps_name_loads(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_search("search-step-name", None, cx);
    let path = dir.join("hunt.ts");
    std::fs::write(&path, "export const meta = { name: 'Dragons' };").unwrap();
    cx.update(|_, cx| {
        cx.set_global(crate::tabs::script_catalog::ScriptCatalog::default());
        change_setup(id_of("Warlord farm", cx), cx, |setup| {
            setup.queue.push(Step::of(path));
        });
    });
    cx.run_until_parked();
    cx.simulate_input("war dragons");
    cx.run_until_parked();
    assert_eq!(options(cx), ["[Warlord farm]"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn choosing_a_kind_narrows_the_results_and_typing_carries_on(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_search("search-kinds", None, cx);
    cx.simulate_input("war");
    click("Setups", cx);
    assert_eq!(options(cx), ["[Warlord farm]"]);
    cx.simulate_input("p");
    assert_eq!(options(cx), Vec::<String>::new());
    cx.simulate_keystrokes("enter");
    assert!(searching(&manager, cx));
    cx.simulate_keystrokes("backspace enter");
    let farm = cx.read(|cx| page_of(Some("Warlord farm"), cx));
    assert_eq!(page(&manager, cx), farm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_held_enter_opens_nothing(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_search("search-held", None, cx);
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert!(searching(&manager, cx));
    assert_eq!(page(&manager, cx), Page::Overview(Scope::All));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn search_closes_by_its_own_shortcut_or_escape_and_opens_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_search("search-close", None, cx);
    for close in ["cmd-k", "escape"] {
        cx.simulate_input("alt");
        cx.simulate_keystrokes(close);
        assert!(!searching(&manager, cx), "{close}");
        cx.simulate_keystrokes("cmd-k");
        assert!(searching(&manager, cx), "{close}");
        assert_eq!(options(cx)[0], "[alt1]", "{close}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_dialog_opened_from_search_leaves_the_shortcuts_working(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_search("search-dialog", None, cx);
    cx.simulate_input("add acc");
    cx.simulate_keystrokes("enter");
    assert!(manager.read_with(cx, |manager, _| manager.form.as_ref().unwrap().open));
    cx.simulate_keystrokes("escape");
    assert!(!manager.read_with(cx, |manager, _| manager.dialog_open()));
    cx.simulate_keystrokes("cmd-k");
    assert!(searching(&manager, cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn every_page_offers_search_while_the_sidebar_is_hidden(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("search-no-sidebar", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| crate::settings::set_manager_sidebar(false, cx));
    let daily = Scope::Setup(cx.read(|cx| id_of("Daily", cx)));
    let look = |cx: &mut gpui::VisualTestContext| {
        press("Search", cx);
        assert!(searching(&manager, cx));
        keystroke("escape", cx);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(focused(cx), "Search");
    };
    look(cx);
    manager.update(cx, |manager, cx| manager.open_scope(daily, cx));
    look(cx);
    manager.update(cx, |manager, cx| manager.open_page(id("main"), cx));
    look(cx);
    press("Daily", cx);
    look(cx);
    press("Overview", cx);
    assert!(self::page(&manager, cx) == Page::Overview(Scope::All));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_the_search() {
    use super::snapshots::{opening, shoot, shoot_with};
    let blocked = |manager: &mut Manager, window: &mut Window, cx: &mut Context<Manager>| {
        let confirm = DialogRequest::Confirm {
            message: "The next fight needs a Scroll of Enrage. Buy ten?".into(),
            title: None,
            confirm: None,
            cancel: None,
        };
        let (presence, tab) = asking("alt1", confirm);
        set_presence(id("alt1"), presence, cx);
        TabRegistry::supply_tabs(vec![tab], cx);
        manager.open_search(window, cx);
    };
    shoot("manager-search", opening(), Scene::MidRun, None, blocked);
    shoot(
        "manager-search-min",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        None,
        blocked,
    );
    let typed = |text: &'static str| {
        move |cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle| {
            for key in text.split("").filter(|key| !key.is_empty()) {
                let key = if key == " " { "space" } else { key };
                let keystroke = gpui::Keystroke::parse(key).unwrap();
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_keystroke(keystroke, cx);
                })
                .unwrap();
                cx.run_until_parked();
            }
        }
    };
    for (name, text) in [
        ("manager-search-typed", "alt twig"),
        ("manager-search-nothing", "zzz"),
    ] {
        shoot_with(name, opening(), Scene::MidRun, None, typed(text), blocked);
    }
}
