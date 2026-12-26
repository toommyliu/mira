mod carry;
mod dialogs;
mod grid;
mod login;
mod replacement;
mod shutdown;
mod sidebar;
mod snapshots;
mod tabs;

use super::*;
use crate::{
    accounts::setups::{self, Setup, SetupId, Step},
    automation::{auto_relogin::Relogin, sign_in::ConnectionStatus},
    script_inputs::{self, Values},
    tabs::jobs::{JobRequest, ScriptPhase, ScriptStatus},
};
use std::path::Path;

struct Shown(Entity<Client>);

impl Render for Shown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn client_window(cx: &mut gpui::TestAppContext) -> (Entity<Client>, &mut gpui::VisualTestContext) {
    let folder = crate::test_support::scratch("client");
    cx.update(mira_ui::init);
    let client = cx.update(|cx| {
        crate::settings::init(folder.join("settings.json"), cx);
        Client::empty_for_tests(&folder, cx)
    });
    let (_, cx) = cx.add_window_view(|_, _| Shown(client.clone()));
    cx.run_until_parked();
    (client, cx)
}

fn app_folder(name: &str, cx: &mut gpui::TestAppContext) -> PathBuf {
    let folder = crate::test_support::scratch(name);
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(folder.join("settings.json"), cx);
        init(
            folder.clone(),
            reqwest::header::HeaderValue::from_static("test"),
            Armies::new(folder.join("armies")),
            cx,
        );
    });
    folder
}

fn daily() -> Home {
    Home::Setup {
        id: SetupId::numbered(1),
        name: "Daily".into(),
    }
}

fn session(view: Entity<PlayerView>) -> GameTab<PlayerView> {
    let quiet = || Subscription::new(|| {});
    GameTab {
        number: 1,
        view,
        unseen: false,
        _subscriptions: std::array::from_fn(|_| quiet()),
    }
}

fn account(name: &str) -> Account {
    Account {
        name: name.into(),
        username: name.into(),
        password: "hunter2".into(),
        server: None,
    }
}

fn launching<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<Client>, &'a mut gpui::VisualTestContext, PathBuf) {
    let (client, cx) = client_window(cx);
    let folder = std::env::temp_dir().join(format!("mira-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let accounts = ["main", "alt"]
        .map(|name| serde_json::json!({ "name": name, "username": name, "password": "hunter2" }));
    let saved = serde_json::json!({ "accounts": accounts });
    std::fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        crate::accounts::install_from(&folder, cx);
        account_settings::init(folder.join("characters"), cx);
        script_inputs::init(folder.join("inputs.json"), cx);
    });
    client.update(cx, |client, _| {
        client.data = folder.clone();
        client.group.launches.pacing = Some(Task::ready(()));
    });
    (client, cx, folder)
}

fn take_turn(client: &Entity<Client>, cx: &mut gpui::VisualTestContext) {
    cx.update(|window, cx| client.update(cx, |client, cx| client.take_turn(window, cx)));
    cx.run_until_parked();
}

fn listed(
    client: &Entity<Client>,
    account: &Account,
    cx: &mut gpui::VisualTestContext,
) -> Vec<(PathBuf, Option<Values>)> {
    client.read_with(cx, |client, cx| {
        let tab = client.session_of(&account.id(), cx).unwrap_or_else(|| {
            panic!(
                "no tab opened: {:?}",
                TabRegistry::unopened(&account.id(), cx)
            )
        });
        let entries = client.sessions[tab].view.read(cx).script.entries();
        entries
            .into_iter()
            .map(|entry| (entry.script, entry.values.as_deref().cloned()))
            .collect()
    })
}

fn run(
    client: &Entity<Client>,
    account: &Account,
    script: &Path,
    replace: bool,
    cx: &mut gpui::VisualTestContext,
) {
    cx.update(|window, cx| {
        let request = JobRequest {
            preset: None,
            script: script.to_path_buf(),
            values: script_inputs::values(script, cx).unwrap().into(),
            replace,
        };
        client.update(cx, |client, cx| {
            client.run_script(account, request, Attention::Background, window, cx);
        })
    });
}

fn signed_out_tab(
    client: &Entity<Client>,
    account: &Account,
    cx: &mut gpui::VisualTestContext,
) -> Entity<PlayerView> {
    let tab = cx.update(|window, cx| cx.new(|cx| PlayerView::detached(window, cx)));
    tab.update(cx, |tab, cx| {
        tab.adopt(account, Queue::default(), cx);
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
    });
    cx.update(|_, cx| {
        client.update(cx, |client, _| client.sessions.push(session(tab.clone())));
    });
    assert!(tab.read_with(cx, |tab, _| tab.signed_out()));
    tab
}

fn kills(count: u32) -> Values {
    let mut values = Values::new();
    values.insert("kills".into(), count.into());
    values
}

fn opened_by_hand(client: &Entity<Client>, cx: &mut gpui::VisualTestContext) -> Entity<PlayerView> {
    cx.update(|window, cx| {
        let tab = cx.new(|cx| PlayerView::detached(window, cx));
        client.update(cx, |client, cx| client.hold(tab.clone(), window, cx));
        tab
    })
}

fn online_as(name: &str) -> ConnectionStatus {
    ConnectionStatus::Online {
        server: None,
        player: crate::domain::player::Identity {
            name: name.into(),
            guild: None,
            level: Some(100),
            class: None,
        },
    }
}

fn drops_while_signing_in(tab: &Entity<PlayerView>, name: &str, cx: &mut gpui::VisualTestContext) {
    tab.update(cx, |tab, cx| {
        tab.signed_in(online_as(name), cx);
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
    });
}

fn movie_stage() -> crate::ruffle::view::StageFit {
    crate::ruffle::view::StageFit {
        width: 958.try_into().unwrap(),
        height: 550.try_into().unwrap(),
        align: Default::default(),
    }
}

fn hold_player(
    client: &mut Client,
    runtime: crate::ruffle::Runtime,
    window: &mut Window,
    cx: &mut Context<Client>,
) -> Entity<PlayerView> {
    let tab = cx.new(|cx| {
        let mut view = PlayerView::detached(window, cx);
        view.session = runtime;
        view
    });
    client.hold(tab.clone(), window, cx);
    tab
}

fn assert_sidebar_color_outside_the_corner(
    cx: &mut gpui::HeadlessAppContext,
    window: gpui::AnyWindowHandle,
) {
    let image = cx.capture_screenshot(window).unwrap();
    let stage_left = cx
        .update_window(window, |_, window, cx| {
            f32::from(cx.theme().layout.sidebar) * window.scale_factor()
        })
        .unwrap()
        .round() as u32;
    let bottom = image.height() - 1;
    assert_eq!(
        image.get_pixel(stage_left, bottom),
        image.get_pixel(stage_left - 1, bottom),
        "the sidebar color shows outside the stage's rounded corner"
    );
}

fn next_frame_request(
    messages: &std::sync::mpsc::Receiver<crate::ruffle::Msg>,
) -> (
    crate::ruffle::view::Viewport,
    async_channel::Sender<crate::ruffle::Surface>,
) {
    messages
        .try_iter()
        .find_map(|message| match message {
            crate::ruffle::Msg::Resize(viewport, Some(reply)) => Some((viewport, reply)),
            _ => None,
        })
        .expect("the player was asked for a frame")
}
