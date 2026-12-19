use std::{path::Path, sync::Arc, time::Instant};

use gpui::{App, Context, Entity, EventEmitter, SharedString};

use super::{
    Loading, RuffleView,
    account_card::{self, Glance},
};
use crate::{
    accounts::{Account, AccountId},
    automation::{auto_relogin::Phase, sign_in::Status},
    domain::player::Identity,
    roster,
    tabs::{
        jobs::{Queue, ScriptPhase, ScriptStatus, ScriptSummary},
        script_catalog,
        script_log::ScriptLog,
    },
};

pub(crate) enum Changed {
    State,
    Activity,
}

impl EventEmitter<Changed> for RuffleView {}

pub(crate) struct Updated;

impl EventEmitter<Updated> for RuffleView {}

pub(crate) struct Identified(pub(crate) String);

impl EventEmitter<Identified> for RuffleView {}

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

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Login {
    Loading(Option<u8>),
    LoggingIn { attempt: u32, of: u32 },
    Retrying { attempt: u32, of: u32 },
    ChooseServer,
    Online,
    Reconnecting,
    Disconnected,
    Failed(SharedString),
    Broken(SharedString),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub(crate) server: Option<SharedString>,
    pub(crate) area: Option<SharedString>,
    pub(crate) cell: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Character {
    pub(crate) level: Option<u32>,
    pub(crate) class: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptState {
    pub(crate) name: SharedString,
    pub(crate) shown: ScriptSummary,
}

impl ScriptState {
    pub(crate) fn queued(entry: &Path, cx: &App) -> Self {
        Self {
            name: script_catalog::name(entry, cx),
            shown: ScriptSummary {
                entry: entry.to_path_buf(),
                phase: ScriptPhase::Queued,
                since: None,
            },
        }
    }
}

#[cfg(test)]
impl ScriptState {
    pub(crate) fn test(entry: &str, phase: ScriptPhase, since: Option<Instant>) -> Self {
        Self {
            name: crate::scripting::catalog::file_name(Path::new(entry)).into(),
            shown: ScriptSummary {
                entry: entry.into(),
                phase,
                since,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Summary {
    pub(crate) login: Login,
    pub(crate) place: Option<Place>,
    pub(crate) character: Option<Character>,
    pub(crate) script: Arc<ScriptStatus>,
    pub(crate) name: Option<SharedString>,
    pub(crate) activity: Option<SharedString>,
}

#[cfg(test)]
impl Summary {
    pub(crate) fn test(login: Login, script: Option<ScriptState>) -> Self {
        let (name, status) = match script {
            Some(ScriptState { name, shown }) => (
                Some(name),
                ScriptStatus::showing(shown.entry, shown.phase, shown.since),
            ),
            None => (None, ScriptStatus::default()),
        };
        Self {
            login,
            place: None,
            character: None,
            script: Arc::new(status),
            activity: None,
            name,
        }
    }
}

impl RuffleView {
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

    pub(super) fn adopt(&mut self, account: &Account, pending_jobs: Queue, cx: &mut Context<Self>) {
        self.link(account);
        self.signing_in(account.id(), pending_jobs, cx);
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
        cx.emit(Identified(player.to_owned()));
        true
    }

    pub(super) fn signed_in(&mut self, status: Status, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        if let Status::Online { player, .. } = &status {
            self.identified(Some(player.clone()), cx);
        }
        self.status = Ok(Some(status));
        self.connection_changed(cx);
        self.changed(cx);
    }

    pub(super) fn linked_account(&self) -> Option<AccountId> {
        self.account.as_ref().map(Link::id)
    }

    fn login_status(&self) -> Result<Option<&Status>, &str> {
        if let Some(error) = self.session.exit.failure() {
            return Err(error);
        }
        self.status
            .as_ref()
            .map(Option::as_ref)
            .map_err(String::as_str)
    }

    pub(super) fn online(&self) -> bool {
        matches!(self.login_status(), Ok(Some(Status::Online { .. })))
    }

    pub(super) fn watched_run(&self) -> Option<Instant> {
        self.script.status().watched.filter(|_| self.online())
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.control_revision += 1;
        self.automation.set_script_run(self.watched_run());
        self.publish_status(cx);
        cx.emit(Changed::State);
        cx.notify();
    }

    pub(super) fn publish_status(&mut self, cx: &App) {
        if self.session.closing() {
            return;
        }
        let server = match self.login_status() {
            Err(_) => return self.seat.publish(None),
            Ok(Some(Status::Online { server, .. })) => server.clone(),
            _ => None,
        };
        let status = self.bar.identity().map(|identity| roster::Status {
            username: identity.name.clone(),
            place: server
                .zip(self.bar.location())
                .map(|(server, location)| roster::Place {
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

    pub(crate) fn summary(&self, cx: &App) -> Summary {
        let status = self.login_status();
        let login = match status {
            Err(error) => Login::Broken(error.to_owned().into()),
            Ok(None) => Login::Loading(match self.loading {
                Loading::Percent(percent) => Some(percent),
                Loading::Started | Loading::Done => None,
            }),
            Ok(Some(Status::LoggingIn { attempt, of })) => Login::LoggingIn {
                attempt: *attempt,
                of: *of,
            },
            Ok(Some(Status::Retrying { attempt, of })) => Login::Retrying {
                attempt: *attempt,
                of: *of,
            },
            Ok(Some(Status::ChooseServer)) => Login::ChooseServer,
            Ok(Some(Status::Online { .. })) => Login::Online,
            Ok(Some(Status::Offline | Status::LoggedOut)) if relogging(&self.auto_relogin) => {
                Login::Reconnecting
            }
            Ok(Some(Status::Offline | Status::LoggedOut)) => Login::Disconnected,
            Ok(Some(Status::Failed(error))) => Login::Failed(error.clone().into()),
        };
        let online = login == Login::Online;
        let place = online.then(|| {
            let location = self.bar.location();
            Place {
                server: match status {
                    Ok(Some(Status::Online { server, .. })) => server.clone().map(Into::into),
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
        let at_login = match self.login_status() {
            Ok(None) => matches!(self.loading, Loading::Done),
            Ok(Some(Status::Offline | Status::LoggedOut)) => true,
            _ => false,
        };
        if at_login && self.account.is_none() {
            return Glance::quiet("Not logged in");
        }
        account_card::glance(&self.summary(cx), now)
    }

    pub(super) fn title(&self) -> SharedString {
        self.account_name()
            .or_else(|| self.character())
            .map_or_else(|| "New tab".into(), |title| title.to_owned().into())
    }

    pub(super) fn character(&self) -> Option<&str> {
        self.bar.character()
    }

    pub(crate) fn tab_id(&self) -> crate::ids::TabId {
        self.seat.tab()
    }

    pub(crate) fn control_revision(&self) -> u64 {
        self.control_revision
    }

    pub(crate) fn can_run(&self) -> bool {
        self.online() && self.script.status().can_run
    }

    pub(crate) fn can_replace(&self) -> bool {
        self.online() && !self.script.status().can_run
    }

    pub(crate) fn can_stop(&self) -> bool {
        self.script.status().can_stop && self.player_running()
    }

    pub(crate) fn script_log(&self) -> &Entity<ScriptLog> {
        &self.script_log
    }

    pub(super) fn username(&self) -> Option<&str> {
        self.account.as_ref().map(|link| link.username.as_str())
    }

    pub(super) fn account_name(&self) -> Option<&str> {
        self.account.as_ref().map(|link| link.name.as_str())
    }

    pub(crate) fn account_id(&self) -> Option<AccountId> {
        self.account.as_ref().map(Link::id)
    }

    pub(crate) fn signed_out(&self) -> bool {
        self.account.is_some()
            && self
                .login_status()
                .is_ok_and(|status| signed_out(status, &self.auto_relogin))
    }

    pub(super) fn sign_in_again(&mut self, account: &Account, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.sign_in(account, Queue::default(), cx);
        }
    }

    pub(super) fn could_not_sign_in(&mut self, error: String, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.signed_in(Status::Failed(error), cx);
        }
    }
}

fn signed_out(status: Option<&Status>, relogin: &Phase) -> bool {
    matches!(
        status,
        Some(Status::Offline | Status::LoggedOut | Status::Failed(_))
    ) && !relogging(relogin)
}

fn relogging(relogin: &Phase) -> bool {
    matches!(
        relogin,
        Phase::Waiting(_) | Phase::Attempt { .. } | Phase::Backoff { .. }
    )
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{automation::auto_relogin::Countdown, script_inputs::Values};

    fn tab(cx: &mut TestAppContext) -> (Entity<RuffleView>, &mut VisualTestContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::accounts::account_settings::init(
                std::env::temp_dir().join("mira-no-characters"),
                cx,
            );
        });
        cx.add_window_view(RuffleView::detached)
    }

    fn account(username: &str) -> Account {
        Account {
            name: username.into(),
            username: username.into(),
            password: "hunter2".into(),
            server: None,
        }
    }

    fn online_as(name: &str) -> Status {
        Status::Online {
            server: None,
            player: Identity {
                name: name.into(),
                guild: None,
                level: Some(100),
                class: None,
            },
        }
    }

    fn phase(tab: &RuffleView, cx: &App) -> Option<ScriptPhase> {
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
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Starting));
            tab.signed_in(Status::Offline, cx);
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
            tab.signed_in(Status::Offline, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Held));
            tab.signed_in(online_as("main"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Starting));
        });
    }

    #[gpui::test]
    fn a_queued_script_does_not_start_for_another_character(cx: &mut TestAppContext) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.signed_in(Status::Offline, cx);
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
            tab.signed_in(Status::Offline, cx);
            tab.edit_queue(cx, |queue| {
                queue.add("hunt.ts".into(), Values::default());
                queue.play();
            });
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), None);
            tab.signed_in(Status::Offline, cx);
            tab.edit_queue(cx, |queue| queue.play());
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Starting));
        });
    }

    #[test]
    fn launch_signs_a_logged_out_tab_back_in() {
        let failed = Status::Failed("Wrong password".into());
        let attempt = Phase::Attempt { attempt: 1, of: 3 };
        let now = std::time::Instant::now();
        let waiting = Phase::Waiting(Countdown {
            from: now,
            until: now,
        });
        assert!(signed_out(Some(&Status::Offline), &Phase::Off));
        assert!(signed_out(Some(&Status::Offline), &Phase::Armed));
        assert!(signed_out(Some(&failed), &Phase::Off));
        assert!(!signed_out(Some(&Status::Offline), &waiting));
        assert!(!signed_out(Some(&Status::Offline), &attempt));
        assert!(!signed_out(Some(&online_as("main")), &Phase::Armed));
        assert!(!signed_out(
            Some(&Status::LoggingIn { attempt: 1, of: 3 }),
            &Phase::Off
        ));
        assert!(!signed_out(None, &Phase::Off));
    }
}
