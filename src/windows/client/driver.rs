use gpui::{TestAppContext, VisualTestContext};

use super::*;
use crate::{accounts::setups::SetupId, automation::sign_in::ConnectionStatus};

#[derive(Debug, PartialEq)]
pub(crate) struct ClientWindow {
    pub(crate) setup: Option<SetupId>,
    pub(crate) shown: bool,
    pub(crate) selected: Option<AccountId>,
    pub(crate) tabs: Vec<Option<AccountId>>,
}

pub(crate) fn open(home: Home, blank_tab: bool, cx: &mut TestAppContext) {
    cx.update(|cx| Client::open(home, blank_tab, Attention::Background, cx).detach());
    cx.run_until_parked();
}

pub(crate) fn clients(cx: &App) -> Vec<ClientWindow> {
    Client::live(cx)
        .map(|game| {
            let client = game.client.read(cx);
            let tabs: Vec<_> = client.sessions.iter().map(|tab| tab.account(cx)).collect();
            ClientWindow {
                setup: game.home.setup(),
                shown: game.shown,
                selected: tabs.get(client.active).cloned().flatten(),
                tabs,
            }
        })
        .collect()
}

pub(crate) fn tab(account: Option<&AccountId>, cx: &App) -> Option<Entity<PlayerView>> {
    Client::clients(cx).iter().find_map(|client| {
        let sessions = &client.read(cx).sessions;
        let tab = sessions
            .iter()
            .find(|tab| tab.account(cx).as_ref() == account)?;
        Some(tab.view.clone())
    })
}

pub(crate) fn waiting(account: &AccountId, cx: &App) -> bool {
    Client::live(cx).any(|game| game.client.read(cx).waiting(account).is_some())
}

pub(crate) fn in_window(
    home: &Home,
    cx: &mut App,
    act: impl FnOnce(&mut Client, &mut Window, &mut Context<Client>),
) {
    let window = Client::home_window(home, cx).unwrap();
    window.update(cx, act).unwrap();
}

pub(crate) fn next_login(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for window in Client::live(cx).map(|game| game.handle).collect::<Vec<_>>() {
            window
                .update(cx, |client, window, cx| client.take_turn(window, cx))
                .unwrap();
        }
    });
    cx.run_until_parked();
}

pub(crate) fn connection(view: &Entity<PlayerView>, status: ConnectionStatus, cx: &mut App) {
    view.update(cx, |view, cx| view.signed_in(status, cx));
}

pub(crate) fn player_failed(view: &Entity<PlayerView>, cx: &mut App) {
    view.update(cx, |view, cx| {
        view.player_failed("Renderer failed".into(), cx)
    });
}

pub(crate) fn front_text(window: gpui::AnyWindowHandle, cx: &TestAppContext) -> String {
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    cx.update(|window, _| window.debug_a11y_tree_json())
        .unwrap_or_default()
}
