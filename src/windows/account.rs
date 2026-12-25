use std::time::Instant;

use gpui::{App, Context, EventEmitter, SharedString};

use super::{
    Loading, PlayerView,
    account_card::{self, Glance},
};
use crate::{
    accounts::{Account, AccountId},
    automation::{auto_relogin::ReloginPhase, sign_in::SignInStatus},
    domain::{
        player::Identity,
        roster::{PlayerPlace, PlayerPresence},
    },
    tabs::{
        jobs::{Queue, ScriptSummary},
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
    name: String,
    username: String,
}

impl Link {
    fn new(account: &Account) -> Self {
        Self {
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
        self.link(account);
        self.status = Ok(None);
        self.signing_in(account.id(), pending_jobs, cx);
        if !self.ensure_player(cx) {
            return;
        }
        self.use_account_settings(account.id(), cx);
        self.session
            .sign_in(account.credentials(), account.server.clone());
        self.changed(cx);
    }

    fn link(&mut self, account: &Account) {
        if self.linked_account() != Some(account.id()) {
            self.span
                .in_scope(|| tracing::trace!(account = %account.username, "linked an account"));
        }
        self.account = Some(Link::new(account));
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

    pub(super) fn signed_in(&mut self, status: SignInStatus, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        if let SignInStatus::Online { player, .. } = &status {
            self.identified(Some(player.clone()), cx);
        }
        self.dropped = matches!(status, SignInStatus::Offline) && (self.dropped || self.online());
        self.status = Ok(Some(status));
        self.connection_changed(cx);
        self.changed(cx);
    }

    pub(super) fn linked_account(&self) -> Option<AccountId> {
        self.account.as_ref().map(Link::id)
    }

    fn login_status(&self) -> Result<Option<&SignInStatus>, &str> {
        if let Some(error) = self.session.exit.failure() {
            return Err(error);
        }
        self.status
            .as_ref()
            .map(Option::as_ref)
            .map_err(String::as_str)
    }

    pub(super) fn online(&self) -> bool {
        matches!(self.login_status(), Ok(Some(SignInStatus::Online { .. })))
    }

    pub(super) fn publish_status(&mut self, cx: &App) {
        if self.session.closing() {
            return;
        }
        let server = match self.login_status() {
            Err(_) => return self.seat.publish(None),
            Ok(Some(SignInStatus::Online { server, .. })) => server.clone(),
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
            shown: ScriptSummary {
                since: left.since.or_else(|| Some(Instant::now())),
                ..left
            },
        })
    }

    pub(super) fn glance(&self, now: Instant, cx: &App) -> Glance {
        let asking = self.dialog_queue().read(cx).active();
        let question = asking.as_ref().map(|dialog| dialog.request.message());
        account_card::glance(
            &super::redacted::summary(self.summary(cx), cx),
            question,
            now,
        )
    }

    pub(super) fn character(&self) -> Option<&str> {
        self.bar.character()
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
            Ok(Some(SignInStatus::LoggingIn { attempt, of })) => Login::LoggingIn {
                attempt: *attempt,
                of: *of,
            },
            Ok(Some(SignInStatus::Retrying { attempt, of })) => Login::LoggingIn {
                attempt: attempt + 1,
                of: *of,
            },
            Ok(Some(SignInStatus::ChooseServer)) => Login::ChooseServer,
            Ok(Some(SignInStatus::Online { .. })) => Login::Online,
            Ok(Some(SignInStatus::Offline | SignInStatus::LoggedOut))
                if relogging(&self.auto_relogin) =>
            {
                Login::Reconnecting
            }
            Ok(Some(SignInStatus::LoggedOut)) => Login::LoggedOut,
            Ok(Some(SignInStatus::Offline)) if self.account.is_none() && !self.dropped => {
                Login::LoggedOut
            }
            Ok(Some(SignInStatus::Offline)) => Login::Disconnected {
                gave_up: matches!(self.auto_relogin, ReloginPhase::Failed(_)),
            },
            Ok(Some(SignInStatus::Failed(error))) => Login::Failed(error.clone().into()),
        };
        let online = login == Login::Online;
        let place = online.then(|| {
            let location = self.bar.location();
            Place {
                server: match status {
                    Ok(Some(SignInStatus::Online { server, .. })) => server.clone().map(Into::into),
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
            login,
            place,
            character,
            script,
            name,
            activity: self.script_activity(),
        }
    }

    fn title(&self) -> SharedString {
        self.account_name()
            .or_else(|| self.character())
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
            && self
                .login_status()
                .is_ok_and(|status| signed_out(status, &self.auto_relogin))
    }

    fn sign_in_again(&mut self, account: &Account, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.sign_in(account, Queue::default(), cx);
        }
    }

    fn could_not_sign_in(&mut self, error: String, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.signed_in(SignInStatus::Failed(error), cx);
        }
    }
}

fn signed_out(status: Option<&SignInStatus>, relogin: &ReloginPhase) -> bool {
    matches!(
        status,
        Some(SignInStatus::Offline | SignInStatus::LoggedOut | SignInStatus::Failed(_))
    ) && !relogging(relogin)
}

fn relogging(relogin: &ReloginPhase) -> bool {
    matches!(
        relogin,
        ReloginPhase::Waiting(_) | ReloginPhase::Attempt { .. } | ReloginPhase::Backoff { .. }
    )
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        automation::auto_relogin::Countdown, script_inputs::Values, tabs::jobs::ScriptPhase,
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
        }
    }

    fn online_as(name: &str) -> SignInStatus {
        SignInStatus::Online {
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
            tab.signed_in(SignInStatus::Offline, cx);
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
            tab.signed_in(SignInStatus::Offline, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Held));
            tab.signed_in(online_as("main"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
        });
    }

    #[gpui::test]
    fn a_queued_script_does_not_start_for_another_character(cx: &mut TestAppContext) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.signed_in(SignInStatus::Offline, cx);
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
            tab.signed_in(SignInStatus::Offline, cx);
            tab.edit_queue(cx, |queue| {
                queue.add("hunt.ts".into(), Values::default());
                queue.play();
            });
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), None);
            tab.signed_in(SignInStatus::Offline, cx);
            tab.edit_queue(cx, |queue| queue.play());
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
        });
    }

    #[gpui::test]
    fn a_tab_with_no_saved_account_needs_you_only_after_its_connection_drops(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.signed_in(SignInStatus::Offline, cx);
            assert_eq!(tab.summary(cx).login, Login::LoggedOut);
            tab.signed_in(online_as("main"), cx);
            tab.identified(None, cx);
            tab.signed_in(SignInStatus::Offline, cx);
            assert_eq!(
                tab.summary(cx).login,
                Login::Disconnected { gave_up: false }
            );
            tab.signed_in(online_as("main"), cx);
            tab.signed_in(SignInStatus::LoggedOut, cx);
            assert_eq!(tab.summary(cx).login, Login::LoggedOut);
        });
    }

    #[test]
    fn launch_signs_a_logged_out_tab_back_in() {
        let failed = SignInStatus::Failed("Wrong password".into());
        let attempt = ReloginPhase::Attempt { attempt: 1, of: 3 };
        let now = std::time::Instant::now();
        let waiting = ReloginPhase::Waiting(Countdown {
            from: now,
            until: now,
        });
        assert!(signed_out(Some(&SignInStatus::Offline), &ReloginPhase::Off));
        assert!(signed_out(
            Some(&SignInStatus::Offline),
            &ReloginPhase::Armed
        ));
        assert!(signed_out(Some(&failed), &ReloginPhase::Off));
        assert!(!signed_out(Some(&SignInStatus::Offline), &waiting));
        assert!(!signed_out(Some(&SignInStatus::Offline), &attempt));
        assert!(!signed_out(Some(&online_as("main")), &ReloginPhase::Armed));
        assert!(!signed_out(
            Some(&SignInStatus::LoggingIn { attempt: 1, of: 3 }),
            &ReloginPhase::Off
        ));
        assert!(!signed_out(None, &ReloginPhase::Off));
    }
}
