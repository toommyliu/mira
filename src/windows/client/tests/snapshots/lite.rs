use futures::FutureExt as _;

use super::*;
use crate::{lite::Runtime, tabs, test_support, windows::tests::TILE_SIZES};

fn player(
    name: &str,
    status: ConnectionStatus,
    window: &mut Window,
    cx: &mut App,
) -> Entity<PlayerView> {
    cx.new(|cx| {
        let mut view = PlayerView::detached(window, cx);
        view.session = tabs::Runtime::Lite(Runtime::observed().0);
        view.native = None;
        view.adopt(&account(name), Queue::default(), cx);
        view.servers.write(
            cx,
            ["Artix", "Twilly", "Twig", "Yorumi"]
                .map(String::from)
                .into(),
        );
        if matches!(status, ConnectionStatus::Online { .. }) {
            view.login_captured = true;
            view.bar.located(Some(crate::domain::world::Arrival {
                location: test_support::located("battleon"),
                identity: None,
                joined: true,
            }));
        }
        view.status = Ok(Some(status));
        view
    })
}

struct Tiles(Vec<Entity<PlayerView>>);

impl Render for Tiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .window_text(cx.theme())
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .bg(cx.theme().border)
            .children(self.0.iter().map(|view| {
                let area = view.read(cx).game_size;
                div().w(area.width).h(area.height).child(view.clone())
            }))
    }
}

#[test]
fn snapshot_lite_tiles() {
    mira_ui::snapshot("lite-tiles", size(px(840.0), px(500.0)), |window, cx| {
        let mut tiles = Vec::new();
        for (width, height) in TILE_SIZES {
            for (name, status) in [
                ("Artix", online_as("Artix")),
                (
                    "Legion Revenant Farmer 02",
                    ConnectionStatus::Disconnected(Relogin::Off),
                ),
            ] {
                let view = player(name, status, window, cx);
                view.update(cx, |view, _| {
                    view.tiled = true;
                    view.selected = true;
                    view.game_size = size(px(width), px(height));
                });
                tiles.push(view);
            }
        }
        cx.new(|_| Tiles(tiles))
    });
}

fn client(status: ConnectionStatus, window: &mut Window, cx: &mut App) -> Entity<Client> {
    let folder = test_support::scratch("lite-client");
    crate::accounts::write_accounts(&folder, &["Artix", "Twilly", "Twig"]);
    crate::accounts::install_from(&folder, cx);
    settings::init(folder.join("settings.json"), cx);
    settings::enable_lite_tabs(cx);
    bind_keys(cx);
    crate::windows::shortcuts::apply(cx);
    let client = Client::empty_for_tests(&folder, cx);
    let view = player("Artix", status, window, cx);
    client.update(cx, |client, cx| {
        client.sidebar.open = true;
        client.hold(view, window, cx);
    });
    client
}

fn online(window: &mut Window, cx: &mut App) -> Entity<Client> {
    client(online_as("Artix"), window, cx)
}

const AREA: gpui::Size<Pixels> = size(px(920.0), px(480.0));

#[test]
fn snapshot_lite_choose_server() {
    mira_ui::snapshot_with(
        "lite-choose-server",
        AREA,
        |window, cx| client(ConnectionStatus::ChooseServer, window, cx),
        |cx, owner| mira_ui::mouse_down(cx, owner, MouseButton::Left, 564.0, 285.0),
    );
}

#[test]
fn snapshot_lite_login_failed() {
    mira_ui::snapshot("lite-login-failed", AREA, |window, cx| {
        client(
            ConnectionStatus::Failed("Check your username and password".into()),
            window,
            cx,
        )
    });
}

#[test]
fn snapshot_lite_switching() {
    mira_ui::snapshot("lite-switching", AREA, |window, cx| {
        let client = online(window, cx);
        let view = client.read(cx).sessions[0].view.clone();
        view.update(cx, |view, cx| {
            view.worker = cx.spawn(async |_, _| std::future::pending().await).shared();
            view.switch_mode(ClientMode::Standard, AccountId::of("Artix"), None, cx)
        });
        client
    });
}

#[test]
fn snapshot_switching_tiles() {
    mira_ui::snapshot(
        "switching-tiles",
        size(px(840.0), px(500.0)),
        |window, cx| {
            let mut tiles = Vec::new();
            for (width, height) in TILE_SIZES {
                for (name, to) in [
                    ("Artix", ClientMode::Lite),
                    ("Legion Revenant Farmer 02", ClientMode::Standard),
                ] {
                    let view = player(name, online_as(name), window, cx);
                    view.update(cx, |view, cx| {
                        view.game_size = size(px(width), px(height));
                        view.tiled = true;
                        view.selected = true;
                        view.switch_mode(to, AccountId::of(name), None, cx);
                    });
                    tiles.push(view);
                }
            }
            cx.new(|_| Tiles(tiles))
        },
    );
}

#[test]
fn snapshot_lite_bar() {
    mira_ui::snapshot("lite-bar", size(px(920.0), px(174.0)), online);
}

#[test]
fn snapshot_lite_options() {
    mira_ui::snapshot_with(
        "lite-options",
        size(px(920.0), px(566.0)),
        online,
        |cx, owner| {
            mira_ui::mouse_down(cx, owner, MouseButton::Left, 326.0, 19.0);
        },
    );
}

#[test]
fn snapshot_client_tab_mode_menu() {
    mira_ui::snapshot_with("client-tab-mode-menu", AREA, online, |cx, owner| {
        mira_ui::mouse_down(cx, owner, MouseButton::Right, 75.0, 58.0);
        mira_ui::press_keys(cx, owner, &["t", "a", "b", "right"]);
    });
}

fn picked(window: &mut Window, cx: &mut App) -> Entity<Client> {
    let client = online(window, cx);
    client.update(cx, |client, cx| {
        let lite = player("Twilly", online_as("Twilly"), window, cx);
        let standard = cx.new(|cx| {
            let mut view = PlayerView::detached(window, cx);
            view.adopt(&account("Twig"), Queue::default(), cx);
            view
        });
        for view in [lite, standard] {
            client.picked.insert(view.entity_id());
            client.hold(view, window, cx);
        }
    });
    client
}

#[test]
fn snapshot_client_picked_tab_modes() {
    mira_ui::snapshot_with("client-picked-tab-modes", AREA, picked, |cx, owner| {
        mira_ui::mouse_down(cx, owner, MouseButton::Right, 75.0, 108.0);
    });
    mira_ui::snapshot("client-switch-running-scripts", AREA, |window, cx| {
        let client = picked(window, cx);
        client.update(cx, |client, cx| {
            let mut views = Vec::new();
            for tab in &client.sessions[..2] {
                tab.view.update(cx, |view, _| {
                    view.script.jobs.publish_as(ScriptStatus::showing(
                        "hunt.ts",
                        ScriptPhase::Running,
                        Some(Instant::now()),
                    ));
                });
                views.push(tab.view.entity_id());
            }
            client.request_switch(&views, ClientMode::Standard, false, cx);
        });
        client
    });
}

#[test]
fn snapshot_client_switch_running_script() {
    mira_ui::snapshot("client-switch-running-script", AREA, |window, cx| {
        let client = online(window, cx);
        client.update(cx, |client, _| {
            client.sidebar.open = false;
            client.closing = Some(Closing {
                open: true,
                target: CloseTarget::Switch {
                    views: vec![client.sessions[0].view.entity_id()],
                    running: 1,
                    to: ClientMode::Standard,
                },
            });
        });
        client
    });
}
