use std::time::Instant;

use gpui::{App, Context, EventEmitter, SharedString};

use super::{Loading, PlayerView, glance::Glance};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    automation::sign_in::ConnectionStatus,
    domain::{
        player::Identity,
        roster::{PlayerPlace, PlayerPresence},
    },
    tabs::{
        jobs::Queue,
        presence::{
            Character, Login, Place, PlayerIdentified, PresenceChanged, ScriptState, Summary,
            TabSummaryChanged,
        },
        registry::TabPlayer,
        script::ScriptHost,
        script_catalog,
    },
};

impl EventEmitter<TabSummaryChanged> for PlayerView {}

impl EventEmitter<PresenceChanged> for PlayerView {}

impl EventEmitter<PlayerIdentified> for PlayerView {}

pub(super) struct Link {
    server: Option<String>,
    name: String,
    username: String,
}

impl Link {
    fn new(account: &Account) -> Self {
        Self {
            server: account.server.clone(),
            name: account.name.clone(),
            username: account.username.clone(),
        }
    }

    fn id(&self) -> AccountId {
        AccountId::of(&self.username)
    }
}

impl PlayerView {
    pub(super) fn sign_in(
        &mut self,
        account: &Account,
        pending_jobs: Queue,
        cx: &mut Context<Self>,
    ) {
        if self.status.is_err() {
            return;
        }
        // The launch belongs to this tab even if player initialization failed.
        self.status = Ok(None);
        self.link(account);
        self.signing_in(account.id(), pending_jobs, cx);
        if !self.ensure_player(cx) {
            return;
        }
        self.use_account_settings(account.id(), cx);
        self.session
            .sign_in(account.credentials(), account.server.clone());
        self.changed(cx);
    }

    pub(super) fn reconnect(&mut self, account: &Account, server: Option<String>) {
        let Some(link) = &mut self.account else {
            return;
        };
        if server.is_some() {
            link.server = server;
        }
        self.session
            .sign_in(account.credentials(), link.server.clone());
    }

    fn link(&mut self, account: &Account) {
        if self.account_id() != Some(account.id()) {
            self.span
                .in_scope(|| tracing::trace!(account = %account.username, "linked an account"));
        }
        let mut link = Link::new(account);
        if let Ok(Some(ConnectionStatus::Online {
            server: Some(server),
            ..
        })) = self.login_status()
        {
            link.server = Some(server.clone());
        }
        self.account = Some(link);
    }

    pub(super) fn identified(
        &mut self,
        identity: Option<Identity>,
        cx: &mut Context<Self>,
    ) -> bool {
        let unlinked = match &identity {
            Some(identity) => {
                self.use_account_settings(AccountId::of(&identity.name), cx);
                self.identify(&identity.name, cx)
            }
            None => self.account.is_none(),
        };
        self.bar.identified(identity);
        unlinked
    }

    fn identify(&mut self, player: &str, cx: &mut Context<Self>) -> bool {
        self.bind_script(player, cx);
        let id = AccountId::of(player);
        if self.account.as_ref().is_some_and(|link| link.id() == id) {
            return false;
        }
        if let Some(link) = self.account.take() {
            self.span
                .in_scope(|| tracing::trace!(account = %link.username, "unlinked the account"));
        }
        cx.emit(PlayerIdentified(player.to_owned()));
        true
    }

    pub(super) fn signed_in(&mut self, status: ConnectionStatus, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        if let ConnectionStatus::Online { player, .. } = &status {
            self.identified(Some(player.clone()), cx);
        }
        if let Some(link) = &mut self.account {
            match &status {
                ConnectionStatus::Online {
                    server: Some(server),
                    ..
                }
                | ConnectionStatus::Joining {
                    server: Some(server),
                } => link.server = Some(server.clone()),
                ConnectionStatus::ChooseServer | ConnectionStatus::Failed(_) => link.server = None,
                _ => {}
            }
        }
        let lost = matches!(
            status,
            ConnectionStatus::Reconnecting(_) | ConnectionStatus::Disconnected(_)
        ) && matches!(
            self.status,
            Ok(Some(
                ConnectionStatus::LoggingIn { .. }
                    | ConnectionStatus::Joining { .. }
                    | ConnectionStatus::Online { .. }
            ))
        );
        self.status = Ok(Some(status));
        self.connection_changed(lost, cx);
        self.changed(cx);
    }

    pub(super) fn login_status(&self) -> Result<Option<&ConnectionStatus>, &str> {
        if let Some(error) = self.session.exit.failure() {
            return Err(error);
        }
        self.status
            .as_ref()
            .map(Option::as_ref)
            .map_err(String::as_str)
    }

    pub(super) fn online(&self) -> bool {
        matches!(
            self.login_status(),
            Ok(Some(ConnectionStatus::Online { .. }))
        )
    }

    pub(super) fn publish_status(&mut self, cx: &App) {
        if self.session.closing() {
            return;
        }
        let server = match self.login_status() {
            Err(_) => return self.seat.publish(None),
            Ok(Some(ConnectionStatus::Online { server, .. })) => server.clone(),
            _ => None,
        };
        let status = self.bar.identity().map(|identity| PlayerPresence {
            username: identity.name.clone(),
            place: server
                .zip(self.bar.location())
                .map(|(server, location)| PlayerPlace {
                    server,
                    map: location.map.clone(),
                    room: location.room,
                    house: location.house.clone(),
                    cell: location.cell.clone(),
                    pad: location.pad.clone(),
                }),
            script: self
                .script
                .status()
                .shown
                .as_ref()
                .filter(|_| self.script.status().live)
                .map(|shown| script_catalog::name(&shown.entry, cx).into()),
        });
        self.seat.publish(status);
    }

    pub(super) fn closed(&self, cx: &App) -> Option<ScriptState> {
        let left = self.script.status().left.clone()?;
        Some(ScriptState {
            name: script_catalog::name(&left.entry, cx),
            shown: left.ended_now(),
        })
    }

    pub(super) fn glance(&self, now: Instant, cx: &App) -> Glance {
        let asking = self.dialog_queue().read(cx).active();
        let question = asking.as_ref().map(|dialog| dialog.request.message());
        let summary = super::redacted::summary(self.summary(cx), cx);
        Glance::open(&summary, question, now)
    }

    pub(super) fn username(&self) -> Option<&str> {
        self.account.as_ref().map(|link| link.username.as_str())
    }

    pub(super) fn account_name(&self) -> Option<&str> {
        self.account.as_ref().map(|link| link.name.as_str())
    }
}

impl TabPlayer for PlayerView {
    fn adopt(&mut self, account: &Account, pending_jobs: Queue, cx: &mut Context<Self>) {
        self.link(account);
        self.signing_in(account.id(), pending_jobs, cx);
        self.changed(cx);
    }

    fn summary(&self, cx: &App) -> Summary {
        let status = self.login_status();
        let login = match status {
            Err(error) => Login::Broken(error.to_owned().into()),
            Ok(None) => match self.loading {
                Loading::Percent(percent) => Login::Loading(Some(percent)),
                Loading::Done if self.account.is_none() => Login::LoggedOut,
                Loading::Started | Loading::Done => Login::Loading(None),
            },
            Ok(Some(status)) => match status {
                ConnectionStatus::LoggedOut => Login::LoggedOut,
                ConnectionStatus::LoggingIn { attempt, of } => Login::LoggingIn {
                    attempt: *attempt,
                    of: *of,
                },
                ConnectionStatus::ChooseServer => Login::ChooseServer,
                ConnectionStatus::Joining { .. } => Login::Joining,
                ConnectionStatus::Online { .. } => Login::Online,
                ConnectionStatus::Reconnecting(_) => Login::Reconnecting,
                ConnectionStatus::Disconnected(relogin) => Login::Disconnected(relogin.clone()),
                ConnectionStatus::Failed(error) => Login::Failed(error.clone().into()),
            },
        };
        let online = login == Login::Online;
        let place = online.then(|| {
            let location = self.bar.location();
            Place {
                server: match status {
                    Ok(Some(ConnectionStatus::Online { server, .. })) => {
                        server.clone().map(Into::into)
                    }
                    _ => None,
                },
                area: location.map(|location| match location.room {
                    Some(room) => format!("{}-{room}", location.map).into(),
                    None => location.map.clone().into(),
                }),
                cell: location.map(|location| location.cell.clone().into()),
            }
        });
        let character = self
            .bar
            .identity()
            .filter(|_| online)
            .map(|identity| Character {
                level: identity.level,
                class: identity.class.clone().map(Into::into),
            });
        let script = self.script.status().clone();
        let name = script
            .shown
            .as_ref()
            .map(|shown| script_catalog::name(&shown.entry, cx));
        Summary {
            login: login.with_script(&script),
            place,
            character,
            script,
            name,
            activity: self.script_activity(),
        }
    }

    fn title(&self) -> SharedString {
        self.account_name()
            .or_else(|| self.bar.character())
            .map_or_else(|| "New tab".into(), |title| title.to_owned().into())
    }

    fn tab_id(&self) -> crate::ids::TabId {
        self.seat.tab()
    }

    fn control_revision(&self) -> u64 {
        self.control_revision
    }

    fn can_run(&self) -> bool {
        self.online() && self.script.status().can_run
    }

    fn can_stop(&self) -> bool {
        self.script.status().can_stop && self.player_running()
    }

    fn can_replace(&self) -> bool {
        self.online() && !self.script.status().can_run
    }

    fn account_id(&self) -> Option<AccountId> {
        self.account.as_ref().map(Link::id)
    }

    fn signed_out(&self) -> bool {
        self.account.is_some()
            && matches!(
                self.login_status(),
                Ok(Some(
                    ConnectionStatus::LoggedOut
                        | ConnectionStatus::Disconnected(_)
                        | ConnectionStatus::Failed(_)
                ))
            )
    }

    fn log_in(&mut self, server: Option<String>, cx: &App) -> bool {
        let Some(account) = self
            .account_id()
            .and_then(|id| AccountsStore::read(cx).account(&id))
        else {
            return false;
        };
        self.reconnect(account, server);
        true
    }

    fn sign_in_again(&mut self, account: &Account, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.sign_in(account, Queue::default(), cx);
        }
    }

    fn could_not_sign_in(&mut self, error: String, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.signed_in(ConnectionStatus::Failed(error), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        automation::auto_relogin::{Recovery, Relogin},
        script_inputs::Values,
        tabs::{
            access::Accepted,
            jobs::ScriptPhase,
            presence::{Presence, Standing},
            setup::Work,
        },
    };

    fn tab(cx: &mut TestAppContext) -> (Entity<PlayerView>, &mut VisualTestContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::accounts::account_settings::init(
                std::env::temp_dir().join("mira-no-characters"),
                cx,
            );
        });
        cx.add_window_view(PlayerView::detached)
    }

    fn account(username: &str) -> Account {
        Account {
            name: username.into(),
            username: username.into(),
            password: "hunter2".into(),
            server: None,
            launch_in_lite: false,
        }
    }

    fn online_as(name: &str) -> ConnectionStatus {
        ConnectionStatus::Online {
            server: None,
            player: Identity {
                name: name.into(),
                guild: None,
                level: Some(100),
                class: None,
            },
        }
    }

    fn phase(tab: &PlayerView, cx: &App) -> Option<ScriptPhase> {
        let script = tab.summary(cx).script;
        script.shown.as_ref().map(|shown| shown.phase.clone())
    }

    #[gpui::test]
    fn a_script_interrupted_as_one_character_does_not_restart_when_another_signs_in(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.restart_after_reconnect = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Held));
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Stopped));
        });
    }

    #[gpui::test]
    fn a_script_interrupted_by_a_disconnect_restarts_when_its_character_returns(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.restart_after_reconnect = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Held));
            tab.signed_in(online_as("main"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
        });
    }

    #[gpui::test]
    fn retrying_after_a_refused_server_returns_to_the_picker(cx: &mut TestAppContext) {
        use crate::ruffle::{Msg, Runtime};
        let (tab, cx) = tab(cx);
        let mut account = account("main");
        account.server = Some("Sir Ver".into());
        let (session, messages) = Runtime::observed();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.sign_in(&account, Queue::default(), cx);
            tab.signed_in(ConnectionStatus::Failed("Members only".into()), cx);
            tab.reconnect(&account, None);
            tab.signed_in(ConnectionStatus::ChooseServer, cx);
            tab.reconnect(&account, Some("Twig".into()));
            tab.signed_in(ConnectionStatus::Failed("Server full".into()), cx);
            tab.reconnect(&account, None);
        });
        let requests: Vec<_> = messages
            .try_iter()
            .filter_map(|msg| match msg {
                Msg::SignIn { server, .. } => Some(server),
                _ => None,
            })
            .collect();
        assert_eq!(
            requests,
            [Some("Sir Ver".into()), None, Some("Twig".into()), None]
        );
    }

    #[gpui::test]
    fn switching_modes_reconnects_on_the_current_server_and_restarts_the_same_job(
        cx: &mut TestAppContext,
    ) {
        use crate::{
            ruffle::{Msg, Runtime},
            windows::{NativeView, Started},
        };
        let (tab, cx) = tab(cx);
        let account = account("main");
        tab.update(cx, |tab, cx| {
            assert!(!tab.can_switch());
            tab.adopt(&account, Queue::default(), cx);
            let mut status = online_as("main");
            if let ConnectionStatus::Online { server, .. } = &mut status {
                *server = Some("Artix".into());
            }
            tab.signed_in(status, cx);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            assert!(tab.can_switch());
        });
        let mut lifetimes = Vec::new();
        for lite in [true, false] {
            let (mut session, messages) = Runtime::observed();
            session.lite = lite;
            let (output, outputs) = async_channel::unbounded();
            let (exit, exited) = tokio::sync::oneshot::channel();
            lifetimes.push(exit);
            let started = Started {
                session,
                span: tracing::Span::none(),
                native: NativeView::detached(),
                captured: crate::automation::packets::pending().1,
                outputs,
                stats: tokio::sync::watch::channel(None).1,
                exited,
            };
            cx.update(|window, cx| {
                tab.update(cx, |tab, cx| {
                    let old = tab.session.exit.clone();
                    tab.replace_player(started, &account, window, cx);
                    assert!(old.stopped());
                    assert_eq!(tab.session.lite, lite);
                    assert!(!tab.can_switch());
                    assert_eq!(phase(tab, cx), Some(ScriptPhase::Held));
                })
            });
            let Some(Msg::SignIn {
                credentials,
                server,
            }) = messages
                .try_iter()
                .find(|msg| matches!(msg, Msg::SignIn { .. }))
            else {
                panic!("expected login")
            };
            assert_eq!(server.as_deref(), Some("Artix"));
            assert_eq!(credentials.username, "main");
            output.try_send(crate::ruffle::Output::Loaded).unwrap();
            let status = if lite {
                ConnectionStatus::LoggingIn { attempt: 1, of: 1 }
            } else {
                online_as("main")
            };
            output
                .try_send(crate::ruffle::Output::Connection(status))
                .unwrap();
            cx.run_until_parked();
            assert!(tab.read_with(cx, |tab, _| tab.can_switch()));
        }
        tab.read_with(cx, |tab, cx| {
            assert!(tab.can_switch());
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
            assert_eq!(tab.account_id(), Some(account.id()));
        });
    }

    #[gpui::test]
    fn only_losing_a_connection_interrupts_a_script(cx: &mut TestAppContext) {
        let reconnecting =
            || ConnectionStatus::Reconnecting(Recovery::Attempt { attempt: 1, of: 3 });
        let joining = || ConnectionStatus::Joining { server: None };
        let cases = [
            (vec![reconnecting()], ScriptPhase::Held),
            (vec![reconnecting(), joining()], ScriptPhase::Held),
            (vec![joining(), reconnecting()], ScriptPhase::Held),
            (vec![joining()], ScriptPhase::Running),
            (
                vec![ConnectionStatus::LoggedOut, reconnecting(), joining()],
                ScriptPhase::Running,
            ),
        ];
        let (tab, cx) = tab(cx);
        for (statuses, expected) in cases {
            tab.update(cx, |tab, cx| {
                tab.adopt(&account("main"), Queue::default(), cx);
                tab.signed_in(online_as("main"), cx);
                tab.automation
                    .update_scripts(|scripts| scripts.restart_after_reconnect = true);
                tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
                assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
                let shown = format!("{statuses:?}");
                for status in statuses {
                    tab.signed_in(status, cx);
                }
                assert_eq!(phase(tab, cx), Some(expected), "{shown}");
                tab.halt_script(cx);
            });
        }
    }

    #[gpui::test]
    fn a_queued_script_does_not_start_for_another_character(cx: &mut TestAppContext) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), None);
        });
    }

    #[gpui::test]
    fn a_script_queued_on_a_tab_with_no_saved_account_does_not_start_for_another_character(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            tab.edit_queue(cx, |queue| {
                queue.add("hunt.ts".into(), Values::default());
                queue.play();
            });
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), None);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            tab.edit_queue(cx, |queue| queue.play());
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
        });
    }

    #[gpui::test]
    fn a_disconnected_tab_needs_you_only_while_its_script_is_unfinished_or_relogin_gave_up(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.automation
                .update_scripts(|scripts| scripts.restart_after_reconnect = true);
            let mut standing_after = |status: ConnectionStatus, runs: bool| {
                tab.signed_in(online_as("main"), cx);
                if runs {
                    tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
                }
                tab.signed_in(status, cx);
                tab.summary(cx).standing()
            };
            let gave_up = || ConnectionStatus::Disconnected(Relogin::GaveUp("no server".into()));
            for relogin in [Relogin::Off, Relogin::On] {
                let status = ConnectionStatus::Disconnected(relogin);
                assert_eq!(standing_after(status, false), Standing::Offline);
            }
            assert_eq!(standing_after(gave_up(), false), Standing::NeedsYou);
            let off = ConnectionStatus::Disconnected(Relogin::Off);
            assert_eq!(standing_after(off, true), Standing::NeedsYou);
        });
    }

    #[gpui::test]
    fn reconnect_steps_leave_a_held_script_as_it_was(cx: &mut TestAppContext) {
        let work = |tab: &PlayerView, cx: &App| {
            let presence = Presence::Open(tab.summary(cx));
            Work::of(&AccountId::of("main"), &presence, Accepted::default(), cx).unwrap()
        };
        let reconnecting =
            |attempt| ConnectionStatus::Reconnecting(Recovery::Attempt { attempt, of: 3 });
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.restart_after_reconnect = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            let running = work(tab, cx);
            tab.signed_in(reconnecting(1), cx);
            let held = work(tab, cx);
            assert!(!held.same(&running));
            for status in [
                reconnecting(2),
                ConnectionStatus::Disconnected(Relogin::GaveUp("no server".into())),
                ConnectionStatus::Disconnected(Relogin::Off),
                ConnectionStatus::Disconnected(Relogin::On),
                reconnecting(1),
                ConnectionStatus::Joining { server: None },
                reconnecting(2),
                ConnectionStatus::Joining { server: None },
                ConnectionStatus::Disconnected(Relogin::On),
            ] {
                tab.signed_in(status.clone(), cx);
                assert!(work(tab, cx).same(&held), "{status:?}");
            }
            tab.signed_in(online_as("main"), cx);
            assert!(!work(tab, cx).same(&held));
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
        });
    }

    #[gpui::test]
    fn launch_signs_a_logged_out_tab_back_in(cx: &mut TestAppContext) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            assert!(!tab.signed_out());
            let cases = [
                (ConnectionStatus::LoggedOut, true),
                (ConnectionStatus::Disconnected(Relogin::Off), true),
                (ConnectionStatus::Disconnected(Relogin::On), true),
                (
                    ConnectionStatus::Disconnected(Relogin::GaveUp("no server".into())),
                    true,
                ),
                (ConnectionStatus::Failed("Wrong password".into()), true),
                (ConnectionStatus::LoggingIn { attempt: 1, of: 3 }, false),
                (ConnectionStatus::ChooseServer, false),
                (ConnectionStatus::Joining { server: None }, false),
                (online_as("main"), false),
                (
                    ConnectionStatus::Reconnecting(Recovery::Attempt { attempt: 1, of: 3 }),
                    false,
                ),
            ];
            for (status, signed_out) in cases {
                tab.signed_in(status.clone(), cx);
                assert_eq!(tab.signed_out(), signed_out, "{status:?}");
            }
        });
    }
}
