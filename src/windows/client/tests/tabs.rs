use super::*;
use crate::tabs::presence::{Presence, ScriptState, Waits};

#[gpui::test]
fn manager_presences_use_the_first_window_holding_each_account(cx: &mut gpui::TestAppContext) {
    let (front, cx, folder) = launching("manager-presences", cx);
    let back = cx.update(|_, cx| Client::empty_for_tests(&folder, cx));
    let id = AccountId::of;
    signed_out_tab(&front, &account("Main"), cx);
    signed_out_tab(&back, &account("alt"), cx);
    signed_out_tab(&back, &account("login"), cx);
    signed_out_tab(&back, &account("other"), cx);
    let hunt = folder.join("hunt.ts");
    run(&front, &account("alt"), &hunt, false, cx);
    let last = ScriptState::test("last.ts", ScriptPhase::Finished, None);
    front.update(cx, |client, _| {
        for name in ["login", "broken", "closed"] {
            client.group.ended.insert(id(name), last.clone());
        }
    });
    back.update(cx, |client, _| {
        for name in ["main", "login", "pending"] {
            client
                .group
                .launches
                .queue
                .add(id(name), None, Attention::Background);
        }
        client.group.ended.insert(
            id("closed"),
            ScriptState::test("older.ts", ScriptPhase::Finished, None),
        );
    });
    let accounts = [
        "main", "alt", "login", "pending", "broken", "closed", "idle",
    ];
    let states = cx.update(|_, cx| {
        for name in ["main", "login", "broken"] {
            TabRegistry::failed(id(name), "failed".into(), cx);
        }
        Client::presences_across(&[front.read(cx), back.read(cx)], accounts.map(id), cx)
    });
    assert_eq!(states.len(), accounts.len());
    assert!(matches!(states[&id("main")], Presence::Open(_)));
    assert!(matches!(
        states[&id("alt")],
        Presence::Waiting(Waits::ToOpen(_))
    ));
    assert_eq!(states[&id("alt")].queued(), Some(hunt.as_path()));
    assert!(matches!(
        states[&id("login")],
        Presence::Waiting(Waits::ToLogIn(_))
    ));
    assert!(matches!(
        states[&id("pending")],
        Presence::Waiting(Waits::ToOpen(None))
    ));
    assert!(matches!(&states[&id("broken")], Presence::Unopened(error) if error == "failed"));
    assert!(matches!(&states[&id("closed")], Presence::Closed(Some(script)) if script == &last));
    assert!(matches!(states[&id("idle")], Presence::Closed(None)));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn cmd_shift_t_reopens_the_last_account_without_its_scripts(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("reopen-tab", cx);
    cx.update(|_, cx| bind_keys(cx));
    let main = account("main");
    let hunt = folder.join("hunt.ts");
    run(&client, &main, &hunt, false, cx);
    take_turn(&client, cx);
    assert_eq!(listed(&client, &main, cx), [(hunt, Some(Values::new()))]);

    cx.simulate_keystrokes("cmd-w cmd-t cmd-w");
    assert!(client.read_with(cx, |client, _| client.views().is_empty()));
    cx.simulate_keystrokes("cmd-shift-t");
    take_turn(&client, cx);
    let reopened = client.read_with(cx, |client, cx| client.active_view(cx).unwrap().0);
    reopened.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
    assert!(listed(&client, &main, cx).is_empty());
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn cmd_shift_t_follows_close_order_even_when_the_first_tab_stops_last(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("reopen-order", cx);
    cx.update(|_, cx| bind_keys(cx));
    let first = opened_by_hand(&client, cx);
    first.update(cx, |tab, cx| {
        tab.adopt(&account("main"), Queue::default(), cx);
        tab.signed_in(online_as("main"), cx);
    });
    let alt = account("alt");
    signed_out_tab(&client, &alt, cx);
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.close_account(&account("main").id(), window, cx);
            client.close_account(&alt.id(), window, cx);
        });
    });
    assert!(first.read_with(cx, |tab, _| tab.closing()));
    first.update(cx, |tab, cx| {
        tab.player_failed("Renderer failed".into(), cx)
    });
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.views().is_empty()));

    cx.simulate_keystrokes("cmd-t cmd-shift-t");
    take_turn(&client, cx);
    let active = client.read_with(cx, |client, cx| client.active_view(cx).unwrap().0);
    assert_eq!(
        active.read_with(cx, |tab, _| tab.account_id()),
        Some(alt.id())
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn cmd_shift_t_skips_an_account_launching_in_another_window(cx: &mut gpui::TestAppContext) {
    let mut app = cx.clone();
    let (client, cx, folder) = launching("reopen-elsewhere", cx);
    app.update(|cx| {
        bind_keys(cx);
        init(
            folder.clone(),
            reqwest::header::HeaderValue::from_static("test"),
            Armies::new(folder.join("armies")),
            cx,
        );
    });
    let main = account("main");
    signed_out_tab(&client, &main, cx);
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.close_account(&main.id(), window, cx)
        });
    });
    assert!(client.read_with(cx, |client, _| client.views().is_empty()));
    let other = app
        .update(|cx| Client::open(daily(), false, Attention::Background, cx))
        .await
        .unwrap();
    other
        .update(&mut app, |other, window, cx| {
            other.group.launches.pacing = Some(Task::ready(()));
            other.launch(&main, Attention::Background, window, cx);
        })
        .unwrap();
    cx.simulate_keystrokes("cmd-shift-t");
    assert!(!client.read_with(cx, |client, cx| client.holds(&main.id(), cx)));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_setup_rename_follows_the_opening_or_replacement_window(cx: &mut gpui::TestAppContext) {
    let folder = app_folder("rename-open", cx);
    let opening = cx.update(|cx| {
        let opening = Client::open(daily(), false, Attention::Front, cx);
        Client::rename_setup(SetupId::numbered(1), "Bosses", cx);
        opening
    });
    let window = opening.await.unwrap();
    let named: Vec<_> = cx.update(|cx| {
        Client::live(cx)
            .map(|game| (game.handle, game.home.title()))
            .collect()
    });
    assert_eq!(named, [(window, "Bosses".into())]);

    window
        .update(cx, |client, _, _| client.group.close())
        .unwrap();
    let replacement = cx
        .update(|cx| Client::open(daily(), false, Attention::Background, cx))
        .await
        .unwrap();
    cx.update(|cx| {
        Client::rename_setup(SetupId::numbered(1), "Raids", cx);
        let active = Client::live(cx)
            .find(|game| game.handle == replacement)
            .unwrap();
        assert_eq!(active.home.title(), "Raids");
    });
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn the_sidebar_shortcut_works_after_it_hides_the_open_tab_menu(
    cx: &mut gpui::TestAppContext,
) {
    let folder = app_folder("tab-menu", cx);
    cx.update(|cx| {
        bind_keys(cx);
        crate::windows::shortcuts::apply(cx);
        crate::settings::set_sidebar(false, cx);
    });
    let window = cx
        .update(|cx| Client::open(daily(), false, Attention::Front, cx))
        .await
        .unwrap();
    let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let trigger = cx.debug_bounds("tab-menu").unwrap().center();
    cx.simulate_click(trigger, Modifiers::none());
    assert!(cx.debug_bounds("menu-panel").is_some());
    let sidebar = |cx: &mut gpui::VisualTestContext| {
        window
            .read_with(cx, |client, _| client.sidebar.open)
            .unwrap()
    };
    for open in [true, false] {
        cx.simulate_keystrokes("ctrl-cmd-s");
        cx.run_until_parked();
        assert_eq!(sidebar(cx), open);
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn the_tab_menu_shortcut_switches_tabs_while_the_sidebar_is_hidden(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("tab-menu-shortcut", cx);
    cx.update(|_, cx| {
        bind_keys(cx);
        crate::windows::shortcuts::apply(cx);
    });
    for name in ["main", "alt"] {
        signed_out_tab(&client, &account(name), cx);
    }
    let press = |keys, cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        let active = client.read_with(cx, |client, _| client.active);
        (cx.debug_bounds("menu-panel").is_some(), active)
    };
    let show_sidebar = |open, cx: &mut gpui::VisualTestContext| {
        client.update(cx, |client, cx| {
            client.sidebar.open = open;
            cx.notify();
        });
        cx.run_until_parked();
    };

    show_sidebar(false, cx);
    cx.update(|window, cx| {
        window.activate_window();
        client.update(cx, |client, cx| client.select(0, window, cx));
    });
    assert_eq!(press("cmd-k", cx), (true, 0));
    assert_eq!(press("down enter", cx), (false, 1));
    assert_eq!(press("cmd-k", cx), (true, 1));
    assert_eq!(press("cmd-k", cx), (false, 1));

    show_sidebar(true, cx);
    assert_eq!(press("cmd-k", cx), (false, 1));
    show_sidebar(false, cx);
    assert!(
        cx.debug_bounds("menu-panel").is_none(),
        "a press with the sidebar open waits for nothing"
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn holding_command_shows_tab_numbers_while_the_tab_menu_is_open(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("tab-menu-numbers", cx);
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| bind_keys(cx));
    for name in ["main", "alt"] {
        signed_out_tab(&client, &account(name), cx);
    }
    client.update(cx, |client, cx| {
        client.sidebar.open = false;
        cx.notify();
    });
    cx.run_until_parked();
    let trigger = cx.debug_bounds("tab-menu").unwrap().center();
    cx.simulate_click(trigger, Modifiers::none());
    assert!(cx.debug_bounds("menu-panel").is_some());
    cx.simulate_keystrokes("down");
    let closable = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, _| window.debug_a11y_tree_json())
            .unwrap()
            .contains("Close tab")
    };
    assert!(closable(cx));
    cx.simulate_modifiers_change(Modifiers::command());
    assert!(closable(cx), "a quick shortcut shows no numbers");
    cx.executor().advance_clock(SHORTCUT_HINT_DELAY);
    assert!(!closable(cx), "a number takes the close button's place");
    assert!(cx.debug_bounds("menu-panel").is_some());
    cx.simulate_modifiers_change(Modifiers::none());
    assert!(closable(cx));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn tools_open_for_an_open_client_and_never_open_one(cx: &mut gpui::TestAppContext) {
    use crate::windows::{LoadScript, OpenTool, Tool, init_tools};
    let folder = app_folder("tools", cx);
    cx.update(|cx| init_tools(folder.join("scripts"), folder.join("types"), cx));
    for tool in Tool::ALL {
        cx.update(|cx| cx.dispatch_action(&OpenTool(tool)));
        cx.run_until_parked();
        assert!(cx.windows().is_empty(), "{tool:?} opened a window");
    }
    cx.update(|cx| cx.dispatch_action(&LoadScript));
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "Load script opened a window");
    let client = cx
        .update(|cx| Client::open(daily(), false, Attention::Front, cx))
        .await
        .unwrap();
    cx.update(|cx| cx.dispatch_action(&LoadScript));
    cx.run_until_parked();
    assert_eq!(cx.windows(), [client.into()], "Load script opened a window");
    cx.update(|cx| cx.dispatch_action(&OpenTool(Tool::Packets)));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    assert!(cx.windows().contains(&client.into()));
    std::fs::remove_dir_all(folder).unwrap();
}

pub(super) fn init_tool_windows(cx: &mut gpui::TestAppContext) -> PathBuf {
    use crate::windows::init_tools;
    let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("settings.json"),
        r#"{"shortcuts":{"scripts":"ctrl-alt-s","environment":"ctrl-alt-e","loaderGrabber":"ctrl-alt-l","packets":"ctrl-alt-p"}}"#,
    )
    .unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(folder.join("settings.json"), cx);
        crate::windows::shortcuts::apply(cx);
        crate::packages::init(
            folder.join("packages"),
            folder.join("skua"),
            folder.join("github-token"),
            cx,
        );
        crate::script_inputs::init(folder.join("inputs.json"), cx);
        init(
            folder.clone(),
            reqwest::header::HeaderValue::from_static("test"),
            Armies::new(folder.join("armies")),
            cx,
        );
        init_tools(folder.join("scripts"), folder.join("types"), cx);
    });
    folder
}

#[gpui::test]
async fn computer_use_open_scripts_and_filter_duplicates(cx: &mut gpui::TestAppContext) {
    use crate::windows::{scripts::ScriptsWindow, single_window::shown};
    let folder = init_tool_windows(cx);
    for source in ["Farming", "Testing"] {
        let dir = folder.join("scripts").join(source);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Daily.ts"),
            "export const meta = { name: 'Daily' };",
        )
        .unwrap();
    }
    let client = cx
        .update(|cx| Client::open(daily(), false, Attention::Front, cx))
        .await
        .unwrap();
    cx.simulate_keystrokes(client.into(), "ctrl-alt-s");
    cx.run_until_parked();
    let window = cx.update(|cx| shown::<ScriptsWindow>(cx).unwrap());
    let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_accessibility_activation();
    let search = |cx: &mut gpui::VisualTestContext, query: &str| {
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input(query);
        cx.run_until_parked();
        let dump = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        let tree: serde_json::Value = serde_json::from_str(&dump).unwrap();
        let nodes = &tree["nodes"];
        let focus = &nodes[tree["gpui_focus"].as_str().unwrap()]["aria"];
        assert_eq!(focus["label"], "Search scripts");
        assert_eq!(focus["value"], query);
        nodes
            .as_object()
            .unwrap()
            .values()
            .filter_map(|node| {
                let aria = &node["aria"];
                let name = aria["label"].as_str()?;
                (aria["role"] == "ListBoxOption" && name.contains("Daily")).then(|| {
                    (
                        name.to_owned(),
                        node["accesskit_id"].as_str().unwrap().to_owned(),
                        aria["selected"] == true,
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    let both = search(cx, "Daily");
    assert_eq!(both.len(), 2);
    assert_ne!(both[0].1, both[1].1);
    let qualified = ["Farming", "Testing"].iter().all(|folder| {
        both.iter()
            .filter(|(name, ..)| name.contains(folder))
            .count()
            == 1
    });
    let selected = |rows: Vec<(String, String, bool)>| {
        assert_eq!(rows.len(), 1);
        let (_, id, selected) = rows.into_iter().next().unwrap();
        assert!(selected);
        id
    };
    let farming = selected(search(cx, "Farming"));
    let testing = selected(search(cx, "Testing"));
    assert!(qualified);
    assert_ne!(farming, testing);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let dump = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    let tree: serde_json::Value = serde_json::from_str(&dump).unwrap();
    assert_eq!(
        tree["nodes"][tree["gpui_focus"].as_str().unwrap()]["aria"]["role"],
        "ListBox"
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn dotnet_retry_stays_in_the_client_after_scripts_reads_it(cx: &mut gpui::TestAppContext) {
    use crate::packages::dotnet::RuntimeState;
    use crate::windows::{dotnet::test_runtime, scripts::ScriptsWindow};
    let folder = init_tool_windows(cx);
    let progress = cx.update(|cx| {
        cx.set_reduce_motion(true);
        test_runtime(RuntimeState::Idle, cx)
    });
    let client = cx
        .update(|cx| Client::open(daily(), false, Attention::Front, cx))
        .await
        .unwrap();
    let mut owner = gpui::VisualTestContext::from_window(client.into(), cx);
    owner.simulate_accessibility_activation();
    owner.simulate_keystrokes("ctrl-alt-s");
    cx.run_until_parked();
    let scripts =
        cx.update(|cx| crate::windows::single_window::shown::<ScriptsWindow>(cx).unwrap());
    owner.update(|window, _| window.activate_window());
    cx.run_until_parked();
    scripts.update(cx, |_, window, _| window.refresh()).unwrap();
    cx.run_until_parked();

    progress.send_replace(RuntimeState::Failed("Offline".into()));
    cx.run_until_parked();
    let screen = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| window.debug_a11y_tree_json())
            .unwrap()
    };
    assert!(screen(&mut owner).contains("Try again"));
    owner.simulate_keystrokes("f6 escape");
    cx.run_until_parked();
    assert!(!screen(&mut owner).contains("Try again"));
    let mut scripts = gpui::VisualTestContext::from_window(scripts.into(), cx);
    scripts.update(|window, _| window.activate_window());
    scripts.simulate_accessibility_activation();
    assert!(screen(&mut scripts).contains("Try again"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn each_tool_window_opens_from_its_saved_shortcut_and_closes_with_its_client(
    cx: &mut gpui::TestAppContext,
) {
    use crate::windows::{
        environment::Environment, loader_grabber::LoaderGrabber, packets::Packets,
        scripts::ScriptsWindow, single_window::shown,
    };
    let folder = init_tool_windows(cx);
    let client = cx
        .update(|cx| Client::open(daily(), false, Attention::Front, cx))
        .await
        .unwrap();
    type Shows = fn(&App) -> bool;
    let tools: [(&str, Shows); 4] = [
        ("ctrl-alt-s", |cx| shown::<ScriptsWindow>(cx).is_some()),
        ("ctrl-alt-e", |cx| shown::<Environment>(cx).is_some()),
        ("ctrl-alt-l", |cx| shown::<LoaderGrabber>(cx).is_some()),
        ("ctrl-alt-p", |cx| shown::<Packets>(cx).is_some()),
    ];
    for (opened, (keys, shows)) in tools.into_iter().enumerate() {
        assert!(
            !cx.update(|cx| shows(cx)),
            "{keys} showed before it was pressed"
        );
        cx.simulate_keystrokes(client.into(), keys);
        cx.run_until_parked();
        assert_eq!(
            cx.windows().len(),
            opened + 2,
            "{keys} didn't open one window"
        );
        assert!(cx.update(|cx| shows(cx)), "{keys} opened another window");
    }
    client
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(cx.windows().is_empty());
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_new_client_focuses_its_first_game(cx: &mut gpui::TestAppContext) {
    let folder = init_tool_windows(cx);
    let game = cx
        .update(|cx| {
            cx.default_global::<TabRegistry>().detached = true;
            Client::open(Home::Shared, true, Attention::Front, cx)
        })
        .await
        .unwrap();
    game.update(cx, |client, window, cx| {
        let player = &client.sessions[client.active].view;
        assert!(player.focus_handle(cx).is_focused(window));
    })
    .unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn only_a_window_opened_in_front_appears_and_takes_focus(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(
            std::env::temp_dir().join("mira-front-window-settings.json"),
            cx,
        );
    });
    let opened = |attention| {
        cx.update(|cx| {
            let options = window_options(&daily(), attention, cx);
            (options.show, options.focus)
        })
    };
    assert_eq!(opened(Attention::Front), (true, true));
    assert_eq!(opened(Attention::Background), (false, false));
}

#[test]
fn a_status_fits_its_text_replaces_the_last_one_and_clears_itself() {
    let mut app = gpui::TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        std::sync::Arc::new(mira_platform::AppleTextSystem::new()),
    );
    app.update(|cx| cx.set_reduce_motion(true));
    let (client, cx) = client_window(&mut app);
    cx.update(|_, cx| cx.global_mut::<mira_ui::Theme>().font_family = "Menlo".into());
    let show = |option: &str, on: bool, cx: &mut gpui::VisualTestContext| {
        client.update(cx, |client, cx| client.show_status(option, on, cx));
        cx.run_until_parked();
        cx.debug_bounds("hotkey-status")
            .map(|bounds| bounds.size.width)
    };
    let short = show("Anti-AFK", true, cx);
    cx.executor().advance_clock(STATUS_LINGER / 2);
    let long = show("Skip cutscenes", false, cx);
    assert!(short.is_some());
    assert!(long > short);
    let off = cx.update(|window, cx| {
        crate::windows::text_width(
            &"Skip cutscenes: Off".into(),
            cx.theme().typography.body,
            gpui::FontWeight::MEDIUM,
            window,
            cx.theme(),
        )
    });
    assert!(long.unwrap() >= off + STATUS_PADDING * 2.0);
    assert_eq!(show("Skip cutscenes", true, cx), long);
    cx.executor().advance_clock(STATUS_LINGER * 3 / 4);
    cx.run_until_parked();
    assert!(cx.debug_bounds("hotkey-status").is_some());
    cx.executor().advance_clock(STATUS_LINGER / 2);
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("hotkey-status").is_none());
    app.quit();
}

#[gpui::test]
fn the_sidebar_offers_an_update_found_after_it_rendered(cx: &mut gpui::TestAppContext) {
    let (client, cx) = client_window(cx);
    client.update(cx, |client, cx| {
        client.sidebar.open = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("bar-update").is_none());
    cx.update(|_, cx| {
        cx.set_global(crate::updates::UpdateController::preview(
            crate::updates::UpdateState::available_preview(semver::Version::new(0, 2, 0), None),
        ))
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("bar-update").is_some());
}

#[test]
fn the_hidden_sidebar_counts_what_needs_you_then_what_finished() {
    use crate::tabs::presence::{
        Login, Presence,
        fixtures::{online, signing_in},
    };
    let (running, finished) = (
        online("/s/daily.ts", ScriptPhase::Running),
        online("/s/daily.ts", ScriptPhase::Finished),
    );
    let (failed, choosing) = (
        online("/s/daily.ts", ScriptPhase::Failed("bank is full".into())),
        signing_in(Login::ChooseServer),
    );
    let says = |tabs: &[(&Presence, bool)]| {
        let tabs = tabs.iter().map(|(tab, unseen)| (tab.standing(), *unseen));
        Tally::of(tabs).map(|tally| tally.says().to_string())
    };
    assert_eq!(says(&[]), None);
    assert_eq!(says(&[(&running, true), (&finished, false)]), None);
    for (tabs, expected) in [
        ([(&running, false), (&finished, true)], "1 done"),
        ([(&finished, true), (&failed, false)], "1 needs you"),
        ([(&choosing, false), (&failed, false)], "2 need you"),
    ] {
        assert_eq!(says(&tabs).as_deref(), Some(expected));
    }
}

#[test]
fn a_background_tab_takes_the_selection_only_in_a_window_without_tabs() {
    assert!(Attention::Background.selects_new_tab(0));
    assert!(!Attention::Background.selects_new_tab(1));
    assert!(!Attention::Background.selects_new_tab(3));
    assert!(Attention::Front.selects_new_tab(0));
    assert!(Attention::Front.selects_new_tab(3));
}
