use std::{path::Path, sync::Arc, time::Instant};

use gpui::{
    App, Context, ParentElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _,
    primitives::{
        Button, DropdownMenu, MenuItem,
        button::{Size, Variant},
    },
    v_flex,
};
use tokio::sync::{oneshot, watch};

use super::{
    Display, Loading, Msg, NativeView, Output, PlayerLaunch, PlayerStorage, PlayerView, Runtime,
    account_settings, combat_profiles, input, packet_log,
};
use crate::{
    accounts::{AccountId, AccountsStore},
    army::Armies,
    automation::{
        auto_relogin::Relogin,
        packets::{self, PacketInbox},
        settings::Automation,
        sign_in::ConnectionStatus,
    },
    domain::{auth::LastLogin, roster::Seat},
    net::PlayerNetwork,
    ruffle::{self, extras::ExtrasStore, shared_objects, view::ViewEvent},
    settings,
    tabs::{jobs::JobEvent, registry::TabRegistry, script::ScriptHost},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchScript {
    Idle,
    Restart(Instant),
    Stop(Instant),
}

pub(super) fn switch_label(lite: bool) -> &'static str {
    if lite {
        "Switch to regular Mira…"
    } else {
        "Switch to Lite…"
    }
}

pub(super) fn storage(
    lite: bool,
    data: &Path,
    account: Option<&AccountId>,
    cx: &mut App,
) -> anyhow::Result<Option<PlayerStorage>> {
    if lite {
        return Ok(None);
    }
    let character = account
        .filter(|_| settings::separate_aqw_settings(cx))
        .map(|id| account_settings::folder(id, cx))
        .transpose()?;
    Ok(Some(TabRegistry::storage(
        shared_objects::seed(data),
        character,
        cx,
    )))
}

pub(super) struct Start<'a> {
    pub storage: Option<PlayerStorage>,
    pub network: Arc<PlayerNetwork>,
    pub armies: Armies,
    pub seat: &'a Seat,
    pub extras: &'a ExtrasStore,
    pub automation: &'a Automation,
    pub span: &'a tracing::Span,
}

pub(super) struct Started {
    pub native: Option<NativeView>,
    pub session: Runtime,
    pub outputs: async_channel::Receiver<Output>,
    pub stats: watch::Receiver<Option<ruffle::stats::Report>>,
    pub captured: PacketInbox,
    pub exited: oneshot::Receiver<anyhow::Result<ruffle::Shutdown>>,
}

impl Start<'_> {
    pub fn spawn(
        self,
        previous: Option<watch::Receiver<()>>,
        window: &Window,
        cx: &mut App,
    ) -> anyhow::Result<Started> {
        let attach = self.storage.is_some();
        // A GPUI test window has no AppKit display link. Only start a worker
        // there when the test has supplied its own game server.
        #[cfg(test)]
        let attach = if matches!(
            raw_window_handle::HasWindowHandle::window_handle(window),
            Err(raw_window_handle::HandleError::NotSupported)
        ) {
            anyhow::ensure!(
                self.network.is_offline(),
                "test players need a local server"
            );
            false
        } else {
            attach
        };
        let mut native = attach.then(|| NativeView::attach(window)).transpose()?;
        let (exit, exited) = oneshot::channel();
        let (outputs_tx, outputs) = async_channel::unbounded();
        let (captured_tx, captured) = packets::pending();
        let (stats_tx, stats) = watch::channel(None);
        let folder = self.storage.as_ref().map(|s| s.folder.clone());
        let launch = PlayerLaunch {
            previous,
            preferences: settings::player(cx),
            storage: self.storage,
            network: self.network,
            outputs: outputs_tx,
            captured: captured_tx,
            stats: stats_tx,
            automation: self.automation.clone(),
            extras: self.extras.watch(),
            profiles: combat_profiles::watch(cx),
            armies: self.armies,
            roster: self.seat.viewer(),
            span: self.span.clone(),
        };
        let (session, worker) = Runtime::spawn(launch, exit)?;
        TabRegistry::track(worker, (), folder.zip(session.until_stop()), cx);
        if let Some(view) = &mut native {
            connect_view(view, &session, self.automation);
        } else {
            self.automation.set_occluded(false);
        }
        Ok(Started {
            native,
            session,
            outputs,
            stats,
            captured,
            exited,
        })
    }
}

fn connect_view(native: &mut NativeView, session: &Runtime, automation: &Automation) {
    let inbox = session.inbox();
    let watched = session.inbox();
    let occlusion = automation.clone();
    native.connect(
        move |shown_at| inbox.request_frame(shown_at),
        move |visible| {
            occlusion.set_occluded(!visible);
            watched.post(Msg::View(ViewEvent::Visible(visible)));
        },
    );
}

impl PlayerView {
    pub(super) fn switch_script(&self) -> SwitchScript {
        let Some(run) = self.script.jobs.running_since() else {
            return SwitchScript::Idle;
        };
        if self.automation.scripts().restart_after_reconnect {
            SwitchScript::Restart(run)
        } else {
            SwitchScript::Stop(run)
        }
    }

    pub(super) fn switch_character(&self, cx: &App) -> Option<&AccountId> {
        if self.closing()
            || !self.player_running()
            || self.open_dialog(cx).is_some()
            || self.script.loading_options.is_some()
            || !self.script.jobs.can_switch_mode()
        {
            return None;
        }
        let id = self.settings_account.as_ref()?;
        if !self.online()
            && !matches!(
                self.login_status(),
                Ok(Some(
                    ConnectionStatus::Failed(_)
                        | ConnectionStatus::Disconnected(_)
                        | ConnectionStatus::ChooseServer
                        | ConnectionStatus::LoggedOut
                ))
            )
        {
            return None;
        }
        (self.captured_login.as_ref() == Some(id)
            || cx
                .try_global::<AccountsStore>()?
                .account(id)
                .is_some_and(|account| account.has_credentials()))
        .then_some(id)
    }

    pub(super) fn switch_mode(
        &mut self,
        id: &AccountId,
        lite: bool,
        last: Option<LastLogin>,
        script: SwitchScript,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let login = self
            .login_for(id, last, cx)
            .ok_or_else(|| anyhow::anyhow!("missing login for mode switch"))?;
        let resources = TabRegistry::resources(cx)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no tab resources"))?;
        let Started {
            native,
            session,
            outputs,
            stats,
            captured,
            exited,
        } = Start {
            storage: storage(lite, &resources.data, Some(id), cx)?,
            network: resources.network,
            armies: resources.armies,
            seat: &self.seat,
            extras: &self.extras,
            automation: &self.automation,
            span: &self.span,
        }
        .spawn(Some(self.session.finished()), window, cx)?;

        // Keep the tab and its jobs. A running job can restart only for this same character.
        self.status = Ok(None);
        match script {
            SwitchScript::Stop(_) => self.halt_script(cx),
            SwitchScript::Restart(_) | SwitchScript::Idle => {
                self.script_event(JobEvent::Offline { lost: true }, cx);
            }
        }
        self.outputs.take();
        self.session.stop();
        self.session = session;
        self.automation.set_online(false);
        self.native = native;
        self.stats = None;
        self.display = Display::default();
        self.hovered = false;
        self.mouse = input::Mouse::default();
        self.text_field_focused = false;
        self.marked = None;
        self.cursor = ruffle_core::backend::ui::MouseCursor::Arrow;
        self.bar.located(None);
        self.bar.identified(None);
        self.loading = Loading::Started;
        self.captured_login = matches!(login, Msg::Resume(_)).then(|| id.clone());
        self.servers.clear();
        self.packets
            .update(cx, |log: &mut packet_log::PacketLog, cx| {
                log.listen(captured, self.session.exit.clone(), cx)
            });
        self.outputs = Some(Self::watch_player(
            self.session.exit.clone(),
            exited,
            outputs,
            stats,
            Self::present_menu,
            cx,
        ));
        self.covering_minimal = lite || self.automation.minimal_rendering();
        if !lite {
            self.session.set_full_screen(self.full_screen);
            self.seed_layout(self.player_bounds, window);
            self.throttle(window);
        }
        self.session.inbox().post(login);
        account_settings::set_launch_in_lite(id, lite, cx);
        self.changed(cx);
        Ok(())
    }

    fn login_for(&self, id: &AccountId, last: Option<LastLogin>, cx: &App) -> Option<Msg> {
        if let Some(last) = last.filter(|last| AccountId::of(&last.credentials.username) == *id) {
            return Some(Msg::Resume(last));
        }
        let account = cx
            .try_global::<AccountsStore>()?
            .account(id)
            .filter(|account| account.has_credentials())?;
        let server = match self.login_status() {
            Ok(Some(ConnectionStatus::Online {
                server: Some(server),
                ..
            })) => Some(server.clone()),
            _ => account.server.clone(),
        };
        Some(Msg::SignIn {
            credentials: account.credentials(),
            server,
        })
    }
}

impl PlayerView {
    pub(super) fn can_choose_server(&self) -> bool {
        match self.login_status() {
            Ok(Some(ConnectionStatus::ChooseServer)) => true,
            Ok(Some(ConnectionStatus::Failed(_))) => !self.servers.is_empty(),
            _ => false,
        }
    }

    pub(super) fn can_retry_login(&self) -> bool {
        self.session.is_lite()
            && !self.can_choose_server()
            && matches!(
                self.login_status(),
                Ok(Some(
                    ConnectionStatus::Failed(_)
                        | ConnectionStatus::LoggedOut
                        | ConnectionStatus::Disconnected(Relogin::Off | Relogin::GaveUp(_))
                ))
            )
    }

    pub(super) fn retry_login(&self, id: &AccountId, cx: &App) {
        if self.captured_login.as_ref() == Some(id) {
            self.session.relog();
        } else if let Some(login) = self.login_for(id, None, cx) {
            self.session.inbox().post(login);
        }
    }

    pub(super) fn lite_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let glance = self.glance(std::time::Instant::now(), cx);
        let title = super::redacted::tab(self, cx);
        let choosing = self.can_choose_server();
        let retry = self.switch_character(cx).filter(|_| self.can_retry_login());
        let server = glance.server.clone().filter(|_| !super::redacted::on(cx));
        let place = server.map(|server| match self.bar.location() {
            Some(here) => format!("{server} · {} · {}", here.map, here.cell),
            None => server.to_string(),
        });
        let caption = |text: gpui::SharedString| {
            div()
                .max_w_full()
                .truncate()
                .text_caption(theme.typography)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let details = self.game_size.height >= px(150.) && self.game_size.width >= px(185.);
        let controls = self.game_size.height >= px(80.) && self.game_size.width >= px(124.);
        v_flex()
            .size_full()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .px(theme.space(2.0))
            .gap(theme.space(1.0))
            .bg(theme.background)
            .when(details, |panel| panel.child(caption("Mira Lite".into())))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_title(theme.typography)
                    .text_color(theme.foreground)
                    .child(title),
            )
            .child(super::glance::state(theme, glance.standing))
            .when(details, |panel| {
                panel
                    .children(place.map(|s| caption(s.into())))
                    .children(glance.script.clone().map(caption))
                    .children(
                        glance
                            .first_detail_line()
                            .filter(|_| {
                                !matches!(
                                    self.login_status(),
                                    Ok(Some(ConnectionStatus::ChooseServer))
                                )
                            })
                            .map(caption),
                    )
            })
            .when(controls && choosing, |panel| {
                panel.child(div().mt(theme.space(2.0)).child(self.server_picker()))
            })
            .when_some(retry.filter(|_| controls).cloned(), |panel, account| {
                panel.child(
                    div().mt(theme.space(2.0)).child(
                        Button::new("lite-retry", "Sign in again")
                            .size(Size::Small)
                            .variant(Variant::Primary)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(super::TabRequest::RetryLogin(account.clone()));
                            })),
                    ),
                )
            })
    }

    fn server_picker(&self) -> DropdownMenu {
        let inbox = self.session.inbox();
        let servers = self.servers.clone();
        DropdownMenu::new("lite-server")
            .trigger(
                Button::new("lite-pick", "Choose server")
                    .size(Size::Small)
                    .variant(Variant::Primary),
            )
            .items(move |_, _| {
                servers
                    .iter()
                    .map(|server| {
                        let server = server.clone();
                        let inbox = inbox.clone();
                        MenuItem::action(server.clone(), move |_, _| {
                            inbox.post(Msg::ChooseServer(server.clone()));
                        })
                    })
                    .collect()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        player::Identity,
        world::{Arrival, Location},
    };
    use gpui::AppContext as _;

    struct Shown(gpui::Entity<PlayerView>);

    impl gpui::Render for Shown {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            div()
                .size_full()
                .window_surface(cx.theme())
                .child(self.0.clone())
        }
    }

    #[test]
    fn snapshot_lite() {
        for (name, width, height, status) in [
            ("lite-online", 820., 240., None),
            (
                "lite-choose",
                300.,
                210.,
                Some(ConnectionStatus::ChooseServer),
            ),
            (
                "lite-failed",
                340.,
                240.,
                Some(ConnectionStatus::Failed("The server is full".into())),
            ),
            (
                "lite-refused",
                340.,
                240.,
                Some(ConnectionStatus::Failed(
                    "This server requires membership".into(),
                )),
            ),
            ("lite-tile", 125., 91., None),
            (
                "lite-tile-choose",
                125.,
                91.,
                Some(ConnectionStatus::ChooseServer),
            ),
        ] {
            let size = gpui::size(px(width), px(height));
            mira_ui::snapshot(name, size, move |window, cx| {
                let view = cx.new(|cx| {
                    let mut tab = PlayerView::detached(window, cx);
                    tab.session = Runtime::detached_lite();
                    tab.game_size = size;
                    tab.tiled = width < 800.;
                    tab.selected = true;
                    tab.settings_account = Some(AccountId::of("Artix"));
                    tab.captured_login = tab.settings_account.clone();
                    let player = Identity {
                        name: "Artix".into(),
                        guild: None,
                        class: Some("Warrior".into()),
                        level: Some(100),
                    };
                    tab.bar.identified(Some(player.clone()));
                    if name != "lite-failed" {
                        tab.servers = vec!["Twilly".into(), "Yorumi".into()];
                    }
                    tab.status = Ok(Some(status.clone().unwrap_or_else(|| {
                        tab.bar.located(Some(Arrival {
                            joined: true,
                            location: Location {
                                map: "battleunderb".into(),
                                room: Some(1),
                                house: None,
                                cell: "r2".into(),
                                pad: "Left".into(),
                            },
                            identity: None,
                        }));
                        ConnectionStatus::Online {
                            server: Some("Twilly".into()),
                            player,
                        }
                    })));
                    tab
                });
                cx.new(|_| Shown(view))
            });
        }
    }
}
