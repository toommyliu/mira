use std::collections::HashSet;

use gpui::{AnyWindowHandle, HeadlessAppContext, PlatformInput};
use semver::Version;

use super::*;
use crate::{
    accounts::account_settings,
    automation::sign_in::ConnectionStatus,
    ruffle::Runtime,
    settings::SidebarWidth,
    updates::{UpdateController, UpdateState},
};

const SCRIPT: &str = "/s/larvae.ts";
const QUESTION: &str = "Which quest first?";
const ACTIVITY: &str = "18/50 Bone Dust";
const RAN: u64 = 20;
const FIRST_ROW: f32 = 70.0;
const ROW: f32 = 50.0;
const WINDOW: Pixels = px(960.0);

type Act = dyn Fn(&mut HeadlessAppContext, AnyWindowHandle);
type Update = fn() -> UpdateState;

#[derive(Clone)]
struct Look {
    name: &'static str,
    title: &'static str,
    summary: Summary,
    question: Option<&'static str>,
    waits_to_log_in: bool,
    unseen: bool,
}

impl Look {
    fn new(name: &'static str, title: &'static str, summary: Summary) -> Self {
        Self {
            name,
            title,
            summary,
            question: Some(QUESTION),
            waits_to_log_in: false,
            unseen: false,
        }
    }

    fn row(&self, number: usize, view: EntityId) -> TabRow {
        let presence = self.summary.clone().into_presence(self.waits_to_log_in);
        TabRow {
            number,
            view,
            title: self.title.into(),
            glance: Glance::of(&presence, self.question, Instant::now()),
            unseen: self.unseen,
            hint: None,
        }
    }
}

fn rows(looks: &[Look], view: EntityId) -> Vec<TabRow> {
    looks
        .iter()
        .enumerate()
        .map(|(index, look)| look.row(index + 1, view))
        .collect()
}

fn in_game(phase: ScriptPhase, minutes: u64) -> Summary {
    playing(SCRIPT, phase, minutes)
}

fn at_login(login: Login, phase: Option<ScriptPhase>) -> Summary {
    let since = Instant::now() - Duration::from_secs(RAN * 60);
    let script = phase.map(|phase| ScriptState::test(SCRIPT, phase, Some(since)));
    Summary::test(login, script)
}

fn wrong_password() -> Login {
    Login::Failed("wrong password".into())
}

fn crashed() -> Login {
    Login::Broken(crate::session::UNEXPECTED_EXIT.into())
}

fn bank_is_full() -> ScriptPhase {
    failed("bank is full")
}

fn needs_you() -> Vec<Look> {
    use ScriptPhase::{NeedsInput, Queued};
    let gave_up = Login::Disconnected(Relogin::GaveUp("no server".into()));
    let off = Login::Disconnected(Relogin::Off);
    let dropped = Login::Disconnected(Relogin::On);
    vec![
        Look::new("asking", "Drakath", in_game(NeedsInput, RAN)),
        Look {
            question: None,
            ..Look::new("missing-input", "Vordred", in_game(NeedsInput, RAN))
        },
        Look {
            question: None,
            ..Look::new(
                "missing-input-logged-out",
                "Vordred",
                at_login(Login::LoggedOut, Some(NeedsInput)),
            )
        },
        Look::new("script-failed", "Nulgath", in_game(bank_is_full(), RAN)),
        Look::new(
            "choose-server",
            "Yulgar",
            at_login(Login::ChooseServer, None),
        ),
        Look::new(
            "choose-server-script",
            "Yulgar",
            at_login(Login::ChooseServer, Some(Queued)),
        ),
        Look::new("relogin-off-script", "Beleen", at_login(off, Some(Queued))),
        Look::new(
            "relogin-gave-up",
            "Gravelyn",
            at_login(gave_up.clone(), None),
        ),
        Look::new(
            "relogin-gave-up-script",
            "Gravelyn",
            at_login(gave_up, Some(Queued)),
        ),
        Look::new(
            "disconnected-script",
            "Lim",
            at_login(dropped, Some(Queued)),
        ),
        Look::new("login-failed", "Robina", at_login(wrong_password(), None)),
        Look::new(
            "login-failed-script",
            "Robina",
            at_login(wrong_password(), Some(Queued)),
        ),
        Look::new("player-broken", "Sepulchure", at_login(crashed(), None)),
        Look::new(
            "player-broken-script",
            "Sepulchure",
            at_login(crashed(), Some(Queued)),
        ),
    ]
}

fn working() -> Vec<Look> {
    use ScriptPhase::{Held, Queued, Running, Stopping};
    let first = Login::LoggingIn { attempt: 1, of: 4 };
    let retry = Login::LoggingIn { attempt: 2, of: 4 };
    let waiting = |look: Look| Look {
        waits_to_log_in: true,
        ..look
    };
    vec![
        Look::new("loading", "Nythera", at_login(Login::Loading(None), None)),
        Look::new(
            "loading-script",
            "Nythera",
            at_login(Login::Loading(None), Some(Queued)),
        ),
        waiting(Look::new(
            "waiting-to-log-in",
            "Celestia",
            at_login(Login::LoggedOut, None),
        )),
        Look::new("logging-in", "Twilly", at_login(first.clone(), None)),
        Look::new("logging-in-script", "Twilly", at_login(first, Some(Queued))),
        Look::new("retrying", "Zorbak", at_login(retry.clone(), None)),
        Look::new("retrying-script", "Zorbak", at_login(retry, Some(Queued))),
        Look::new(
            "reconnecting",
            "Kimberly",
            at_login(Login::Reconnecting, None),
        ),
        Look::new(
            "reconnecting-script",
            "Kimberly",
            at_login(Login::Reconnecting, Some(Held)),
        ),
        Look::new("queued", "Memet", in_game(Queued, RAN)),
        Look::new("restarting", "Aranx", in_game(Held, RAN)),
        Look::new("running", "Artix", in_game(Running, RAN)),
        Look::new(
            "running-activity",
            "Zhoom",
            doing(ACTIVITY, in_game(Running, RAN)),
        ),
        Look::new("stopping", "Lynaria", in_game(Stopping, RAN)),
    ]
}

fn idle() -> Vec<Look> {
    use ScriptPhase::{Finished, Loaded, Stopped};
    let unseen = |look: Look| Look {
        unseen: true,
        ..look
    };
    vec![
        unseen(Look::new("done-unseen", "Galanoth", in_game(Finished, RAN))),
        Look::new("done", "Valencia", in_game(Finished, RAN)),
        unseen(Look::new(
            "logged-out-done-unseen",
            "Safiria",
            at_login(Login::LoggedOut, Some(Finished)),
        )),
        Look::new(
            "logged-out-done",
            "Safiria",
            at_login(Login::LoggedOut, Some(Finished)),
        ),
        Look::new("stopped", "Cysero", in_game(Stopped, RAN)),
        Look::new("online", "Warlic", in_game(Loaded, RAN)),
        Look::new("online-no-script", "reens", at_login(Login::Online, None)),
        Look::new(
            "logged-out-script",
            "Tomix",
            at_login(Login::LoggedOut, Some(Loaded)),
        ),
        Look::new(
            "logged-out",
            "New tab",
            Summary::test(Login::LoggedOut, None),
        ),
    ]
}

fn ages() -> Vec<Look> {
    use ScriptPhase::{Finished, Running};
    [Running, Finished]
        .into_iter()
        .flat_map(|phase| [0, 59, 11 * 60 + 59].map(|minutes| in_game(phase.clone(), minutes)))
        .map(|summary| Look::new("", "Artix", summary))
        .collect()
}

fn every_tab_state() -> Vec<Look> {
    let logins = [
        Login::Switching,
        Login::Loading(None),
        Login::Loading(Some(46)),
        Login::LoggingIn { attempt: 1, of: 4 },
        Login::LoggingIn { attempt: 2, of: 4 },
        Login::Joining,
        Login::ChooseServer,
        Login::Online,
        Login::Reconnecting,
        Login::Disconnected(Relogin::GaveUp("no server".into())),
        Login::Disconnected(Relogin::Off),
        Login::Disconnected(Relogin::On),
        Login::LoggedOut,
        wrong_password(),
        crashed(),
    ];
    let phases = [
        ScriptPhase::Loaded,
        ScriptPhase::Queued,
        ScriptPhase::Held,
        ScriptPhase::Running,
        ScriptPhase::NeedsInput,
        ScriptPhase::Stopping,
        ScriptPhase::Finished,
        ScriptPhase::Stopped,
        bank_is_full(),
    ];
    let mut looks = Vec::new();
    for login in logins {
        for phase in std::iter::once(None).chain(phases.clone().map(Some)) {
            for flags in 0..16 {
                let flag = |bit: u8| flags & (1 << bit) != 0;
                let summary = Summary {
                    activity: flag(0).then(|| ACTIVITY.into()),
                    ..at_login(login.clone(), phase.clone())
                };
                looks.push(Look {
                    question: flag(1).then_some(QUESTION),
                    unseen: flag(2),
                    waits_to_log_in: flag(3) && !summary.asking(),
                    ..Look::new("", "", summary)
                });
            }
        }
    }
    looks
}

#[gpui::test]
fn the_sheets_hold_every_way_a_tab_can_read(cx: &mut gpui::TestAppContext) {
    let view = cx.new(|_| ()).entity_id();
    let seen = |looks: Vec<Look>| -> HashSet<_> {
        looks
            .iter()
            .map(|look| {
                let TabRow { glance, unseen, .. } = look.row(1, view);
                let news = unseen && glance.standing == Standing::Done;
                let words = [
                    Some(glance.label()),
                    glance.script.clone(),
                    glance.line_detail(),
                ];
                (words, glance.full_detail(), news)
            })
            .collect()
    };
    let shown = seen(every_look());
    let possible = seen(every_tab_state());
    let missing: Vec<_> = possible.difference(&shown).collect();
    assert!(missing.is_empty(), "no sheet shows {missing:#?}");
    let invented: Vec<_> = shown.difference(&possible).collect();
    assert!(invented.is_empty(), "no tab can read {invented:#?}");
}

struct Pane {
    client: Entity<Client>,
    rows: Box<dyn Fn(EntityId) -> Vec<TabRow>>,
}

impl Render for Pane {
    #[expect(
        clippy::disallowed_methods,
        reason = "black stands in for the game beside the sidebar"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = (self.rows)(cx.entity_id()).into();
        let (sidebar, start) = self.client.update(cx, |client, cx| {
            (
                client.sidebar(rows, window, cx).into_any_element(),
                client.bar_start(None, window, cx).into_any_element(),
            )
        });
        div()
            .window_text(cx.theme())
            .relative()
            .flex()
            .size_full()
            .bg(gpui::black())
            .child(mira_ui::nav::pointer_probe())
            .child(sidebar)
            .child(start)
    }
}

struct Shot {
    name: String,
    height: f32,
    width: Pixels,
    looks: Vec<Look>,
    current: Option<usize>,
    update: Option<Update>,
    scrolled: f32,
    hints: bool,
    text_size: f32,
}

impl Shot {
    fn new(name: impl Into<String>, height: f32, looks: Vec<Look>) -> Self {
        Self {
            name: name.into(),
            height,
            width: SidebarWidth::default().pixels(),
            looks,
            current: Some(0),
            update: None,
            scrolled: 0.0,
            hints: false,
            text_size: 13.0,
        }
    }

    fn take(self) {
        self.after(|_, _| {});
    }

    fn after(self, act: impl Fn(&mut HeadlessAppContext, AnyWindowHandle)) {
        let folder = crate::test_support::scratch(&self.name);
        mira_ui::snapshot_with(
            &self.name,
            size(WINDOW, px(self.height)),
            |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                bind_keys(cx);
                crate::windows::shortcuts::apply(cx);
                if let Some(update) = self.update {
                    cx.set_global(UpdateController::preview(update()));
                }
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, _| {
                    client.sidebar = Sidebar {
                        open: true,
                        width: SidebarWidth::new(self.width),
                    };
                    client.active = self.current.unwrap_or(self.looks.len());
                    client
                        .tab_scroll
                        .set_offset(point(px(0.0), px(-self.scrolled)));
                });
                let (looks, hints) = (self.looks.clone(), self.hints);
                let rows = move |view| {
                    let mut rows = rows(&looks, view);
                    if hints {
                        for (index, row) in rows.iter_mut().enumerate().take(9) {
                            row.hint = Some(format!("⌘{}", index + 1).into());
                        }
                    }
                    rows
                };
                cx.new(|_| Pane {
                    client,
                    rows: Box::new(rows),
                })
            },
            |cx, owner| {
                sized(self.text_size)(cx, owner);
                cx.run_until_parked();
                act(cx, owner);
                cx.advance_clock(Duration::from_secs(1));
            },
        );
    }
}

fn send(cx: &mut HeadlessAppContext, owner: AnyWindowHandle, event: PlatformInput) {
    cx.update_window(owner, |_, window, cx| {
        window.dispatch_event(event, cx);
        window.refresh();
    })
    .unwrap();
    cx.run_until_parked();
}

fn moved(x: f32, y: f32, pressed_button: Option<MouseButton>) -> PlatformInput {
    PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position: point(px(x), px(y)),
        pressed_button,
        ..Default::default()
    })
}

fn pressed(x: f32, y: f32, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        button,
        position: point(px(x), px(y)),
        click_count: 1,
        ..Default::default()
    })
}

pub(super) fn hover(x: f32, y: f32) -> impl Fn(&mut HeadlessAppContext, AnyWindowHandle) {
    move |cx, owner| {
        for nudge in [0.0, 1.0] {
            send(cx, owner, moved(x + nudge, y, None));
        }
    }
}

fn click(x: f32, y: f32) -> impl Fn(&mut HeadlessAppContext, AnyWindowHandle) {
    move |cx, owner| {
        hover(x, y)(cx, owner);
        send(cx, owner, pressed(x, y, MouseButton::Left));
        let released = PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(x), px(y)),
            click_count: 1,
            ..Default::default()
        });
        send(cx, owner, released);
    }
}

fn focus(stop: usize) -> impl Fn(&mut HeadlessAppContext, AnyWindowHandle) {
    move |cx, owner| {
        cx.update_window(owner, |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("tab").unwrap(), cx);
            for _ in 0..stop {
                window.focus_next(cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn every_look() -> Vec<Look> {
    [needs_you(), working(), idle()].concat()
}

fn named(name: &str) -> Look {
    let mut looks = every_look().into_iter();
    looks.find(|look| look.name == name).unwrap()
}

fn several() -> Vec<Look> {
    ["running-activity", "asking", "done-unseen", "logged-out"]
        .map(named)
        .to_vec()
}

fn many(needy: &[usize]) -> Vec<Look> {
    let (running, failed) = (named("running"), named("script-failed"));
    (0..14)
        .map(|index| {
            if needy.contains(&index) {
                failed.clone()
            } else {
                running.clone()
            }
        })
        .collect()
}

fn next() -> Version {
    Version::new(0, 9, 0)
}

const UPDATES: [(&str, Update); 6] = [
    ("available", || UpdateState::available_preview(next(), None)),
    ("download-failed", || {
        UpdateState::available_preview(next(), Some("Couldn’t download Mira 0.9.0".into()))
    }),
    ("downloading", || {
        UpdateState::downloading_preview(next(), 0.4)
    }),
    ("ready", || UpdateState::ready_preview(next())),
    ("install-failed", || {
        let mut state = UpdateState::ready_preview(next());
        if let UpdateState::Ready { error, .. } = &mut state {
            *error = Some("Couldn’t install Mira 0.9.0".into());
        }
        state
    }),
    ("restarting", || UpdateState::Restarting(next())),
];

#[test]
fn snapshot_sidebar_tab_states() {
    for (name, looks) in [
        ("sidebar-needs-you", needs_you()),
        ("sidebar-working", working()),
        ("sidebar-idle", idle()),
        ("sidebar-ages", ages()),
    ] {
        let height = FIRST_ROW - ROW / 2.0 + looks.len() as f32 * ROW + 8.0;
        Shot {
            current: None,
            ..Shot::new(name, height, looks)
        }
        .take();
    }
}

#[test]
fn snapshot_sidebar_tab_cards() {
    let behind = |waiting: usize| {
        let mut look = named("running-activity");
        look.summary.script = std::sync::Arc::new(ScriptStatus {
            waiting,
            ..(*look.summary.script).clone()
        });
        look
    };
    let mut looks = every_look();
    looks.retain(|look| !look.unseen);
    looks.push(Look {
        name: "one-behind",
        ..behind(1)
    });
    looks.push(Look {
        name: "three-behind",
        ..behind(3)
    });
    for look in looks {
        let name = format!("sidebar-card-{}", look.name);
        Shot::new(name, 220.0, vec![look]).after(hover(60.0, FIRST_ROW));
    }
}

#[test]
fn snapshot_sidebar_contents() {
    Shot::new("sidebar-empty", 300.0, Vec::new()).take();
    Shot::new("sidebar-one-tab", 300.0, vec![named("running-activity")]).take();
    Shot::new("sidebar-several-tabs", 300.0, several()).take();
    Shot {
        hints: true,
        ..Shot::new("sidebar-shortcut-hints", 300.0, several())
    }
    .take();
    for (name, needy, scrolled) in [
        ("sidebar-scrolls", &[][..], 0.0),
        ("sidebar-pill-below", &[9, 12], 0.0),
        ("sidebar-pill-above", &[0], 400.0),
        ("sidebar-pills-both", &[0, 1, 12], 200.0),
    ] {
        Shot {
            current: Some(6),
            scrolled,
            ..Shot::new(name, 300.0, many(needy))
        }
        .take();
    }
    for (name, width) in [
        ("sidebar-narrowest", SidebarWidth::MIN),
        ("sidebar-widest", SidebarWidth::MAX),
    ] {
        Shot {
            width,
            ..Shot::new(name, 300.0, several())
        }
        .take();
    }
    for (name, text_size) in [
        ("sidebar-smallest-text", 11.0),
        ("sidebar-largest-text", 16.0),
    ] {
        Shot {
            text_size,
            ..Shot::new(name, 300.0, several())
        }
        .take();
    }
}

#[test]
fn snapshot_sidebar_interactions() {
    let second = FIRST_ROW + ROW;
    let shoot = |name: &str, act: Box<Act>| {
        Shot::new(name, 300.0, several()).after(act);
    };
    shoot("sidebar-hover-current", Box::new(hover(60.0, FIRST_ROW)));
    shoot("sidebar-hover-other", Box::new(hover(60.0, second)));
    shoot("sidebar-hover-close", Box::new(hover(188.0, second - 8.0)));
    shoot("sidebar-hover-new-tab", Box::new(hover(162.0, 19.0)));
    shoot("sidebar-hover-grid", Box::new(hover(188.0, 19.0)));
    shoot("sidebar-hover-toggle", Box::new(hover(90.0, 19.0)));
    shoot("sidebar-focus-button", Box::new(focus(1)));
    shoot("sidebar-focus-tabs", Box::new(focus(3)));
    shoot(
        "sidebar-tab-menu",
        Box::new(move |cx, owner| {
            send(cx, owner, pressed(60.0, second, MouseButton::Right));
        }),
    );
    shoot(
        "sidebar-drag",
        Box::new(move |cx, owner| {
            send(cx, owner, pressed(60.0, FIRST_ROW, MouseButton::Left));
            for step in 1..=8 {
                let y = FIRST_ROW + step as f32 * 10.0;
                send(cx, owner, moved(66.0, y, Some(MouseButton::Left)));
            }
        }),
    );
}

#[test]
fn snapshot_sidebar_updates() {
    for (state, update) in UPDATES {
        Shot {
            update: Some(update),
            ..Shot::new(format!("sidebar-update-{state}"), 320.0, several())
        }
        .after(hover(188.0, 300.0));
    }
}

#[test]
fn snapshot_hidden_sidebar() {
    let shoot =
        |name: &str, height: f32, update: Option<Update>, set: fn(&mut Client), act: Box<Act>| {
            let folder = crate::test_support::scratch(name);
            mira_ui::snapshot_with(
                name,
                size(px(520.0), px(height)),
                |_, cx| {
                    crate::settings::init(folder.join("settings.json"), cx);
                    bind_keys(cx);
                    crate::windows::shortcuts::apply(cx);
                    if let Some(update) = update {
                        cx.set_global(UpdateController::preview(update()));
                    }
                    let client = Client::empty_for_tests(&folder, cx);
                    client.update(cx, |client, _| set(client));
                    cx.new(|_| CollapsedBar(client, None))
                },
                |cx, owner| {
                    act(cx, owner);
                    cx.advance_clock(Duration::from_secs(1));
                },
            );
        };
    shoot(
        "sidebar-hidden-hover-toggle",
        90.0,
        None,
        |_| {},
        Box::new(hover(90.0, 19.0)),
    );
    shoot(
        "sidebar-hidden-hover-tabs",
        90.0,
        None,
        |_| {},
        Box::new(hover(116.0, 19.0)),
    );
    shoot(
        "sidebar-hidden-hover-toggle-update",
        90.0,
        Some(UPDATES[0].1),
        |_| {},
        Box::new(hover(90.0, 19.0)),
    );
    shoot(
        "sidebar-hidden-disabled",
        38.0,
        None,
        |client| client.closing = Some(Closing::window(2)),
        Box::new(|_, _| {}),
    );
    shoot(
        "sidebar-hidden-menu-empty",
        130.0,
        None,
        |_| {},
        Box::new(click(115.0, 19.0)),
    );
}

#[test]
fn snapshot_sidebar_in_a_window() {
    let shoot = |name: &str, open: bool, full_screen: bool, act: Box<Act>| {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot_with(
            name,
            size(px(960.0), px(588.0)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                crate::accounts::install_from(&folder, cx);
                account_settings::init(folder.join("characters"), cx);
                script_inputs::init(folder.join("inputs"), cx);
                bind_keys(cx);
                crate::windows::shortcuts::apply(cx);
                if full_screen {
                    window.toggle_fullscreen();
                }
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.sidebar.open = open;
                    let tabs = [
                        ("Artix", ScriptPhase::Running),
                        ("Drakath", ScriptPhase::NeedsInput),
                        ("Galanoth", ScriptPhase::Finished),
                        ("Lynaria", ScriptPhase::Stopping),
                    ];
                    for (name, phase) in tabs {
                        let tab = hold_player(client, Runtime::observed().0, window, cx);
                        let since = Instant::now() - Duration::from_secs(RAN * 60);
                        tab.update(cx, |tab, cx| {
                            tab.adopt(&account(name), Queue::default(), cx);
                            tab.signed_in(online_as(name), cx);
                            tab.script.jobs.publish_as(ScriptStatus::showing(
                                SCRIPT,
                                phase,
                                Some(since),
                            ));
                        });
                    }
                    let offline = hold_player(client, Runtime::observed().0, window, cx);
                    offline.update(cx, |tab, cx| {
                        tab.adopt(&account("Beleen"), Queue::default(), cx);
                        tab.signed_in(ConnectionStatus::LoggedOut, cx);
                    });
                    client.show(window, cx);
                });
                client
            },
            |cx, owner| {
                act(cx, owner);
                cx.advance_clock(Duration::from_secs(1));
            },
        );
    };
    let still = || -> Box<Act> { Box::new(|_, _| {}) };
    shoot("sidebar-window", true, false, still());
    shoot(
        "sidebar-window-grid",
        true,
        false,
        Box::new(click(188.0, 19.0)),
    );
    shoot("sidebar-window-full-screen", true, true, still());
    shoot("sidebar-window-hidden", false, false, still());
    shoot("sidebar-window-hidden-full-screen", false, true, still());
    let menu = Box::new(click(115.0, 19.0));
    shoot("sidebar-window-hidden-menu", false, false, menu);
}
