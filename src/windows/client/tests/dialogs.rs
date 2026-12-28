use serde_json::{Value as Json, json};

use super::*;
use crate::{
    scripting::{Dialog as Asked, DialogRequest, ToDialogs},
    test_support::press,
};

fn prompt(message: &str) -> DialogRequest {
    DialogRequest::Prompt {
        message: message.into(),
        title: None,
        default: None,
        placeholder: None,
    }
}

fn ask(
    tab: &Entity<PlayerView>,
    request: DialogRequest,
    cx: &mut App,
) -> impl Fn() -> Option<Json> + use<> {
    let (send, messages) = async_channel::unbounded();
    let (dialog, answer) = Asked::test(1, request);
    send.try_send(ToDialogs::Open(dialog)).unwrap();
    tab.update(cx, |tab, cx| {
        tab.start_dialogs("daily.ts".into(), messages, cx)
    });
    answer
}

fn showing(tab: &Entity<PlayerView>, script: &str, phase: ScriptPhase, cx: &mut App) {
    tab.update(cx, |tab, cx| {
        tab.script.jobs.ask(phase == ScriptPhase::NeedsInput);
        let status = ScriptStatus::showing(script, phase, None);
        tab.script.jobs.publish_as(status);
        tab.changed(cx);
    });
}

fn ask_to_replace(client: &Entity<Client>, cx: &mut gpui::VisualTestContext) {
    cx.update(|window, cx| client.update(cx, |client, cx| client.load_script(window, cx)));
    cx.run_until_parked();
}

fn asking(tab: &Entity<PlayerView>, cx: &gpui::VisualTestContext) -> bool {
    tab.read_with(cx, |tab, cx| tab.open_dialog(cx).is_some())
}

fn two_tabs(
    cx: &mut gpui::TestAppContext,
) -> (
    Entity<Client>,
    [Entity<PlayerView>; 2],
    &mut gpui::VisualTestContext,
) {
    let (client, cx) = client_window(cx);
    cx.update(|_, cx| bind_keys(cx));
    cx.simulate_resize(size(px(960.0), px(588.0)));
    cx.update(|window, _| window.activate_window());
    let tabs = [(); 2].map(|()| opened_by_hand(&client, cx));
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.sidebar.open = true;
            client.select(0, window, cx);
        })
    });
    cx.run_until_parked();
    (client, tabs, cx)
}

fn shows(client: &Entity<Client>, tab: &Entity<PlayerView>, cx: &gpui::VisualTestContext) -> bool {
    client.read_with(cx, |client, _| client.sessions[client.active].view == *tab)
}

fn game_focused(tab: &Entity<PlayerView>, cx: &mut gpui::VisualTestContext) -> bool {
    cx.update(|window, cx| tab.read(cx).focus.is_focused(window))
}

fn current_login(
    messages: &std::sync::mpsc::Receiver<crate::ruffle::Msg>,
) -> tokio::sync::oneshot::Sender<Option<crate::domain::auth::LastLogin>> {
    messages
        .try_iter()
        .find_map(|message| match message {
            crate::ruffle::Msg::CurrentLogin(reply) => Some(reply),
            _ => None,
        })
        .expect("the confirmed switch requested the current login")
}

#[gpui::test]
async fn switching_modes_rechecks_other_windows_before_resuming_a_manual_login(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        accounts::{AccountsStore, Draft, combat_profiles},
        domain::auth::LastLogin,
        ruffle::{Runtime, lite_tests::switching_server},
        test_support::until,
    };

    cx.executor().allow_parking();
    let mut app = cx.clone();
    let (client, cx, folder) = launching("switch-pending", cx);
    let (network, server) = switching_server(&[]);
    let other = app
        .update(|cx| {
            init(folder.clone(), Armies::new(folder.join("armies")), cx);
            combat_profiles::init(folder.join("profiles"), cx);
            cx.global_mut::<TabRegistry>().use_test_network(network);
            Client::open(daily(), false, Attention::Background, cx)
        })
        .await
        .unwrap();
    let tab = opened_by_hand(&client, cx);
    let mut hero = account("Hero");
    hero.password = "fixture".into();
    let (runtime, messages) = Runtime::observed();
    tab.update(cx, |tab, cx| {
        tab.session = runtime;
        tab.captured_login = Some(hero.id());
        tab.signed_in(online_as("Hero"), cx);
    });
    assert!(tab.read_with(cx, |tab, _| tab.account_id().is_none()));
    let confirm = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.request_switch(tab.entity_id(), window, cx);
                client.confirm_close(window, cx);
            });
        });
        current_login(&messages)
    };
    let login = || {
        Some(LastLogin {
            credentials: hero.credentials(),
            server: "Twilly".into(),
        })
    };
    let reply = confirm(cx);
    other
        .update(&mut app, |other, window, cx| {
            AccountsStore::save_account(None, Draft::of(&hero), cx).unwrap();
            other.group.launches.pacing = Some(Task::ready(()));
            other.launch(&hero, Attention::Background, window, cx);
        })
        .unwrap();
    assert!(reply.send(login()).is_ok());
    cx.run_until_parked();
    assert!(!tab.read_with(cx, |tab, _| tab.session.is_lite()));
    other
        .update(&mut app, |other, _, cx| {
            assert!(other.waiting(&hero.id()).is_some());
            other.cancel_launch(&hero.id(), cx);
        })
        .unwrap();

    assert!(confirm(cx).send(login()).is_ok());
    cx.run_until_parked();
    assert!(
        client.read_with(cx, |client, cx| client.session_of(&hero.id(), cx)
            == Some(0)),
        "another launch must find this tab while it reconnects"
    );
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| tab.session.is_lite() && tab.online())
    });
    tab.update(cx, |tab, _| tab.session.stop());
    server.await.unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn switching_modes_checks_again_if_a_job_started_during_confirmation(
    cx: &mut gpui::TestAppContext,
) {
    switch_before_next_run(false, cx);
}

#[gpui::test]
fn switching_modes_asks_again_when_the_next_run_of_the_same_script_starts(
    cx: &mut gpui::TestAppContext,
) {
    switch_before_next_run(true, cx);
}

fn switch_before_next_run(already_running: bool, cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Runtime;

    cx.executor().allow_parking();
    let (client, cx, folder) = launching("switch-next-run", cx);
    cx.update(|_, cx| {
        crate::packages::init_against(String::new(), folder.clone(), folder.clone(), cx)
    });
    let hunt = folder.join("hunt.ts");
    std::fs::write(
        &hunt,
        r#"import { Effect } from "effect";
import { Script } from "mira";
export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {
    if (Script.inputs(inputs).kills === 2) yield* Effect.never;
}"#,
    )
    .unwrap();
    let tab = opened_by_hand(&client, cx);
    let (runtime, messages) = Runtime::observed();
    tab.update(cx, |tab, cx| {
        tab.session = runtime;
        tab.signed_in(online_as("main"), cx);
        tab.automation.update_scripts(|scripts| {
            scripts.safe_start_stop = false;
            scripts.restart_after_reconnect = false;
        });
    });
    cx.update(|window, cx| {
        if already_running {
            tab.update(cx, |tab, cx| {
                tab.queue_script(hunt.clone(), kills(1), false, cx);
                tab.queue_script(hunt.clone(), kills(2), false, cx);
            });
        }
        client.update(cx, |client, cx| {
            client.request_switch(tab.entity_id(), window, cx);
            client.confirm_close(window, cx);
        });
        if !already_running {
            tab.update(cx, |tab, cx| {
                tab.queue_script(hunt.clone(), kills(2), false, cx)
            });
        }
    });
    let reply = current_login(&messages);
    crate::test_support::until(cx, |cx| {
        tab.read_with(cx, |tab, _| {
            tab.script.status().effective_inputs.as_deref() == Some(&kills(2))
                && tab.script.jobs.run().is_some()
        })
    });
    assert!(reply.send(None).is_ok());
    cx.run_until_parked();
    client.read_with(cx, |client, cx| {
        let tab = tab.read(cx);
        assert!(matches!(
            &client.closing,
            Some(Closing {
                open: true,
                target: CloseTarget::Switch {
                    script: SwitchScript::Stop(run),
                    ..
                },
            }) if Some(*run) == tab.watched_run()
        ));
        assert!(!tab.session.is_lite());
        assert!(tab.script.status().playing);
    });
    tab.update(cx, |tab, cx| tab.stop_script(cx));
    crate::test_support::until(cx, |cx| {
        tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
    });
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_prompt_waits_with_what_was_typed_while_another_tab_is_used(cx: &mut gpui::TestAppContext) {
    let (client, [first, second], cx) = two_tabs(cx);
    let monster = cx.update(|_, cx| ask(&first, prompt("Monster?"), cx));
    cx.run_until_parked();
    let area = cx.update(|window, cx| client.read(cx).games_area(window, cx));
    assert_eq!(cx.debug_bounds("dialog-backdrop"), Some(area));
    cx.simulate_input("Frog");

    press(cx, "cmd-2");
    assert!(shows(&client, &second, cx));
    assert_eq!(cx.debug_bounds("dialog-backdrop"), None);
    assert!(game_focused(&second, cx));
    let kills = cx.update(|_, cx| ask(&second, prompt("Kills?"), cx));
    cx.run_until_parked();
    cx.simulate_input("50");

    press(cx, "cmd-1");
    assert!(shows(&client, &first, cx));
    cx.simulate_input("zard");
    press(cx, "enter");
    assert_eq!(monster(), Some(json!("Frogzard")));
    assert!(game_focused(&first, cx));

    press(cx, "cmd-2");
    press(cx, "enter");
    assert_eq!(kills(), Some(json!("50")));
    assert!(game_focused(&second, cx));
}

#[gpui::test]
fn selecting_the_tab_already_shown_leaves_the_keyboard_in_its_prompt(
    cx: &mut gpui::TestAppContext,
) {
    let (client, [first, _], cx) = two_tabs(cx);
    let monster = cx.update(|_, cx| ask(&first, prompt("Monster?"), cx));
    cx.run_until_parked();
    cx.simulate_input("Frog");
    cx.update(|window, cx| client.update(cx, |client, cx| client.select(0, window, cx)));
    cx.run_until_parked();
    assert!(!game_focused(&first, cx));
    cx.simulate_input("zard");
    press(cx, "enter");
    assert_eq!(monster(), Some(json!("Frogzard")));
}

#[gpui::test]
fn a_button_focused_in_a_dialog_is_still_focused_after_using_another_tab(
    cx: &mut gpui::TestAppContext,
) {
    let (_, [first, _], cx) = two_tabs(cx);
    let confirm = DialogRequest::Confirm {
        message: "Sell everything?".into(),
        title: None,
        confirm: None,
        cancel: None,
    };
    let sell = cx.update(|_, cx| ask(&first, confirm, cx));
    cx.run_until_parked();
    press(cx, "tab");
    press(cx, "tab");
    press(cx, "cmd-2");
    press(cx, "cmd-1");
    press(cx, "enter");
    assert_eq!(sell(), Some(json!(false)));
    assert!(game_focused(&first, cx));
}

#[gpui::test]
fn using_another_tab_leaves_the_choices_in_script_inputs_alone(cx: &mut gpui::TestAppContext) {
    let (_, [first, _], cx) = two_tabs(cx);
    let folder = crate::test_support::scratch("tab-choices");
    let shop = folder.join("shop.ts");
    let buy = r#"export const inputs = {
        buy: { type: "select", label: "Buy", options: ["Sword", "Helm"], multiple: true },
    };"#;
    std::fs::write(&shop, buy).unwrap();
    cx.update(|_, cx| script_inputs::init(folder.join("inputs"), cx));
    first.update(cx, |tab, cx| tab.load_script(shop.clone(), false, cx));
    cx.run_until_parked();
    first.update(cx, |tab, cx| tab.edit_inputs(cx));
    cx.run_until_parked();
    let bought = |cx: &mut gpui::VisualTestContext| {
        let values = cx.update(|_, cx| script_inputs::values(&shop, cx).unwrap());
        values.get("buy").cloned()
    };
    press(cx, "tab");
    press(cx, "space");
    assert_eq!(bought(cx), Some(json!(["Helm"])));
    press(cx, "cmd-2");
    press(cx, "cmd-1");
    press(cx, "space");
    assert_eq!(bought(cx), Some(json!(["Helm"])));
    press(cx, "cmd-1");
    press(cx, "escape");
    assert!(!asking(&first, cx));
    assert!(game_focused(&first, cx));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_prompt_behind_another_dialog_gets_the_keyboard_once_it_shows(cx: &mut gpui::TestAppContext) {
    let (client, [first, _], cx) = two_tabs(cx);
    cx.update(|_, cx| showing(&first, "hunt.ts", ScriptPhase::NeedsInput, cx));
    ask_to_replace(&client, cx);
    let monster = cx.update(|_, cx| ask(&first, prompt("Monster?"), cx));
    cx.run_until_parked();
    let game_focus = std::rc::Rc::new(std::cell::Cell::new(0));
    let _game_focus = cx.update(|window, cx| {
        let game_focus = game_focus.clone();
        first.update(cx, |tab, cx| {
            cx.on_focus(&tab.focus.clone(), window, move |_, _, _| {
                game_focus.set(game_focus.get() + 1)
            })
        })
    });
    cx.simulate_input("Frog");
    press(cx, "escape");
    assert_eq!(game_focus.get(), 0);
    assert_eq!(monster(), None);
    cx.simulate_input("zard");
    press(cx, "enter");
    assert_eq!(monster(), Some(json!("zard")));
    assert!(game_focused(&first, cx));
}

#[gpui::test]
fn closing_a_bar_menu_leaves_the_keyboard_in_the_open_prompt(cx: &mut gpui::TestAppContext) {
    let (_, [first, _], cx) = two_tabs(cx);
    let monster = cx.update(|_, cx| ask(&first, prompt("Monster?"), cx));
    cx.run_until_parked();
    cx.simulate_input("Frog");
    cx.simulate_click(gpui::point(px(320.0), px(19.0)), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_some());
    let game = first.read_with(cx, |tab, _| tab.player_bounds);
    let corner = game.bottom_right() - gpui::point(px(8.0), px(8.0));
    cx.simulate_click(corner, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_none());
    press(cx, "enter");
    assert_eq!(monster(), Some(json!("Frog")));
}

#[gpui::test]
fn a_replacement_is_dropped_once_its_script_is_no_longer_running(cx: &mut gpui::TestAppContext) {
    let (client, [first, _], cx) = two_tabs(cx);
    cx.update(|_, cx| showing(&first, "hunt.ts", ScriptPhase::Running, cx));
    ask_to_replace(&client, cx);
    cx.update(|_, cx| showing(&first, "hunt.ts", ScriptPhase::NeedsInput, cx));
    assert!(asking(&first, cx));
    cx.update(|_, cx| showing(&first, "farm.ts", ScriptPhase::Running, cx));
    assert!(!asking(&first, cx));

    ask_to_replace(&client, cx);
    assert!(asking(&first, cx));
    cx.update(|_, cx| showing(&first, "farm.ts", ScriptPhase::Finished, cx));
    assert!(!asking(&first, cx));
}

#[gpui::test]
fn script_inputs_and_a_replacement_stay_with_their_tabs(cx: &mut gpui::TestAppContext) {
    let (client, [first, second], cx) = two_tabs(cx);
    let folder = crate::test_support::scratch("tab-dialogs");
    let hunt = folder.join("hunt.ts");
    let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
    std::fs::write(&hunt, kills).unwrap();
    cx.update(|_, cx| script_inputs::init(folder.join("inputs"), cx));
    first.update(cx, |tab, cx| tab.load_script(hunt, true, cx));
    cx.run_until_parked();
    let asks_inputs =
        |cx: &gpui::VisualTestContext| first.read_with(cx, |tab, cx| tab.asking_inputs(cx));
    assert!(asks_inputs(cx));
    assert!(cx.debug_bounds("dialog-backdrop").is_some());

    press(cx, "cmd-2");
    assert!(shows(&client, &second, cx) && asks_inputs(cx));
    cx.update(|_, cx| showing(&second, "farm.ts", ScriptPhase::Running, cx));
    ask_to_replace(&client, cx);
    assert!(cx.debug_bounds("dialog-backdrop").is_some());
    let can_load = |tab: &Entity<PlayerView>, cx: &gpui::VisualTestContext| {
        tab.read_with(cx, |tab, cx| tab.can_load(cx))
    };
    assert!(!can_load(&first, cx) && !can_load(&second, cx));

    press(cx, "cmd-1");
    assert!(shows(&client, &first, cx) && asking(&second, cx));
    cx.simulate_input("7");
    press(cx, "escape");
    assert!(!asks_inputs(cx) && asking(&second, cx));
    assert!(game_focused(&first, cx));

    press(cx, "cmd-2");
    press(cx, "escape");
    assert!(!asking(&second, cx));
    assert!(can_load(&first, cx) && can_load(&second, cx));
    assert!(game_focused(&second, cx));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_grid_prompt_stays_in_a_tile_that_holds_it_and_covers_the_grid_otherwise(
    cx: &mut gpui::TestAppContext,
) {
    let (client, [first, second], cx) = two_tabs(cx);
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.set_layout(Layout::Grid, window, cx);
            client.select(0, window, cx);
        })
    });
    let _answer = cx.update(|_, cx| ask(&first, prompt("Monster?"), cx));
    cx.run_until_parked();
    let grid = cx.update(|window, cx| client.read(cx).games_area(window, cx));
    let covered = cx.debug_bounds("dialog-backdrop").unwrap();
    assert_eq!(covered.origin, grid.origin);
    assert!(covered.size.width <= grid.size.width / 2.0, "{covered:?}");
    for part in ["script-dialog-body", "script-dialog-accept"] {
        let part = cx.debug_bounds(part).unwrap();
        assert_eq!(part.intersect(&covered), part);
    }

    let other = second.read_with(cx, |tab, _| tab.player_bounds.center());
    cx.simulate_click(other, Modifiers::none());
    cx.run_until_parked();
    assert!(shows(&client, &second, cx));
    assert_eq!(cx.debug_bounds("dialog-backdrop"), None);

    for _ in 0..7 {
        opened_by_hand(&client, cx);
    }
    cx.update(|window, cx| client.update(cx, |client, cx| client.select(0, window, cx)));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("dialog-backdrop"), Some(grid));
}

#[gpui::test]
fn inputs_and_long_choices_cover_the_grid_when_a_tile_only_holds_a_question(
    cx: &mut gpui::TestAppContext,
) {
    let (client, [first, _], cx) = two_tabs(cx);
    for _ in 0..2 {
        opened_by_hand(&client, cx);
    }
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.set_layout(Layout::Grid, window, cx);
            client.select(0, window, cx);
        })
    });
    let folder = crate::test_support::scratch("grid-inputs");
    let hunt = folder.join("hunt.ts");
    let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
    std::fs::write(&hunt, kills).unwrap();
    cx.update(|_, cx| script_inputs::init(folder.join("inputs"), cx));
    first.update(cx, |tab, cx| tab.load_script(hunt, true, cx));
    cx.run_until_parked();
    let grid = cx.update(|window, cx| client.read(cx).games_area(window, cx));
    assert_eq!(cx.debug_bounds("dialog-backdrop"), Some(grid));

    cx.simulate_click(gpui::point(px(320.0), px(19.0)), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_some());
    let corner = grid.bottom_right() - gpui::point(px(8.0), px(8.0));
    cx.simulate_click(corner, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_none());
    assert!(asking(&first, cx));

    for (key, choices, in_tile) in [("cmd-2", 2, true), ("cmd-3", 5, false)] {
        press(cx, key);
        let tab = client.read_with(cx, |client, _| client.sessions[client.active].view.clone());
        let choose = DialogRequest::Choose {
            message: "Which farm?".into(),
            title: None,
            choices: (1..=choices).map(|n| format!("Farm {n}")).collect(),
        };
        let _ = cx.update(|_, cx| ask(&tab, choose, cx));
        cx.run_until_parked();
        let covered = cx.debug_bounds("dialog-backdrop").unwrap();
        assert_eq!(covered.size.height < grid.size.height, in_tile);
        press(cx, "escape");
        assert!(!asking(&tab, cx));
        assert_eq!(cx.debug_bounds("dialog-backdrop"), Some(covered));
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn snapshot_tab_dialogs() {
    use crate::ruffle::{Runtime, Surface};
    let confirm = || DialogRequest::Confirm {
        message: "Your bank is full. Deposit AC items?".into(),
        title: Some("Bank".into()),
        confirm: Some("Deposit".into()),
        cancel: Some("Skip".into()),
    };
    enum Shows {
        Prompt,
        Replace,
        Inputs,
    }
    for (name, tabs, asking, shows) in [
        ("client-tab-prompt", 2, 0, Shows::Prompt),
        ("client-tab-replace", 2, 0, Shows::Replace),
        ("client-tab-inputs", 2, 0, Shows::Inputs),
        ("client-grid-prompt-two", 2, 1, Shows::Prompt),
        ("client-grid-prompt-four", 4, 1, Shows::Prompt),
        ("client-grid-replace-four", 4, 2, Shows::Replace),
        ("client-grid-inputs-two", 2, 0, Shows::Inputs),
        ("client-grid-inputs-four", 4, 3, Shows::Inputs),
        ("client-grid-prompt-nine", 9, 0, Shows::Prompt),
    ] {
        let folder = crate::test_support::scratch(name);
        let hunt = folder.join("hunt.ts");
        let inputs = r#"export const inputs = {
            monster: { type: "string", label: "Monster", required: true },
            kills: { type: "number", label: "Kills" },
        };"#;
        std::fs::write(&hunt, inputs).unwrap();
        let players = std::cell::RefCell::new(Vec::new());
        mira_ui::snapshot_with(
            name,
            gpui::size(px(960.0), px(588.0)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                script_inputs::init(folder.join("inputs"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.sidebar.open = true;
                    let views: Vec<_> = (0..tabs)
                        .map(|_| {
                            let (runtime, messages) = Runtime::observed();
                            players.borrow_mut().push(messages);
                            hold_player(client, runtime, window, cx)
                        })
                        .collect();
                    if name.contains("grid") {
                        client.layout = Layout::Grid;
                    }
                    client.select(asking, window, cx);
                    match shows {
                        Shows::Prompt => {
                            let _ = ask(&views[asking], confirm(), cx);
                        }
                        Shows::Replace => {
                            let mut status =
                                ScriptStatus::showing("hunt.ts", ScriptPhase::Running, None);
                            status.playing = true;
                            views[asking].update(cx, |view, _| view.script.jobs.publish_as(status));
                            client.load_script(window, cx);
                        }
                        Shows::Inputs => views[asking]
                            .update(cx, |view, cx| view.load_script(hunt.clone(), true, cx)),
                    }
                });
                client
            },
            |cx, window| {
                for messages in players.take() {
                    let sizes = messages.try_iter().filter_map(|message| match message {
                        crate::ruffle::Msg::Resize(size, Some(reply)) => Some((size, reply)),
                        _ => None,
                    });
                    for (size, frames) in sizes {
                        let green = ruffle_core::Color::from_rgb(0x3f8f5a, 255);
                        frames.try_send(Surface::rendered(size, green)).unwrap();
                        cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
                    }
                }
                cx.run_until_parked();
                assert_sidebar_color_outside_the_corner(cx, window);
            },
        );
    }
}
