use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{App, Context, Entity, EventEmitter, SharedString};

use super::{
    Loading, RuffleView,
    account_card::{self, Glance},
    script_names,
};
use crate::{
    accounts::{Account, AccountId},
    automation::{auto_relogin::Phase, sign_in::Status},
    domain::player::Identity,
    roster,
    scripting::Values,
};

pub(crate) struct Changed;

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
    pub(crate) entry: PathBuf,
    pub(crate) name: SharedString,
    pub(crate) phase: ScriptPhase,
    pub(crate) since: Option<Instant>,
}

impl ScriptState {
    pub(crate) fn queued(entry: &Path, cx: &App) -> Self {
        Self {
            entry: entry.to_path_buf(),
            name: script_names::name(entry, cx),
            phase: ScriptPhase::Queued,
            since: None,
        }
    }

    pub(crate) fn running(&self) -> bool {
        matches!(self.phase, ScriptPhase::Running | ScriptPhase::NeedsInput)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ScriptPhase {
    Queued,
    Running,
    NeedsInput,
    Stopping,
    Finished,
    Stopped,
    Failed(SharedString),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Summary {
    pub(crate) login: Login,
    pub(crate) place: Option<Place>,
    pub(crate) character: Option<Character>,
    pub(crate) script: Option<ScriptState>,
}

impl RuffleView {
    pub(super) fn sign_in(
        &mut self,
        account: &Account,
        script: Option<(PathBuf, Values)>,
        cx: &mut Context<Self>,
    ) {
        self.link(account);
        if let Some((script, values)) = script {
            self.queue.add(script, values);
            self.queue.play();
        }
        self.use_account_settings(account.id(), cx);
        self.status = None;
        self.session
            .sign_in(account.credentials(), account.server.clone());
        self.changed(cx);
    }

    pub(super) fn adopt(&mut self, account: &Account, cx: &mut Context<Self>) {
        self.link(account);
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
                let player = AccountId::of(&identity.name);
                if self
                    .settings_account
                    .as_ref()
                    .is_some_and(|last| *last != player)
                {
                    self.queue.pause();
                }
                self.use_account_settings(player, cx);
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
            self.queue.pause();
        }
        cx.emit(Identified(player.to_owned()));
        true
    }

    pub(super) fn signed_in(&mut self, status: Status, cx: &mut Context<Self>) {
        let lost = matches!(status, Status::Offline);
        match &status {
            Status::Online { player, .. } => {
                self.identified(Some(player.clone()), cx);
            }
            _ => self.script.went_offline(),
        }
        self.status = Some(status);
        if lost {
            self.connection_lost(cx);
        }
        self.resume_script(cx);
        self.run_queued(cx);
        self.changed(cx);
    }

    pub(super) fn linked_account(&self) -> Option<AccountId> {
        self.account.as_ref().map(Link::id)
    }

    pub(super) fn online(&self) -> bool {
        matches!(self.status, Some(Status::Online { .. }))
    }

    pub(super) fn watched_run(&self) -> Option<Instant> {
        self.script.watched().filter(|_| self.online())
    }

    pub(super) fn queue_script(
        &mut self,
        script: PathBuf,
        values: Values,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        if replace {
            self.queue.add_next(script, values);
            self.skip_script(cx);
        } else if !self.queue.waits_for(&script) {
            self.queue.add(script, values);
        }
        self.queue.play();
        self.run_queued(cx);
        self.changed(cx);
    }

    pub(super) fn run_queued(&mut self, cx: &mut Context<Self>) {
        self.run_next(false, cx);
    }

    pub(super) fn run_next(&mut self, continuing: bool, cx: &mut Context<Self>) {
        if !self.online() || self.script.running() || self.script.restarting() {
            return;
        }
        if let Some(launch) = self.queue.start_next(Instant::now()) {
            self.begin_script(launch, !continuing, cx);
        }
    }

    fn waiting(&self) -> Option<&Path> {
        self.queue
            .next()
            .filter(|_| self.queue.playing() && !self.script.running())
            .map(|entry| entry.script.as_path())
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.control_revision += 1;
        self.automation.set_script_run(self.watched_run());
        self.publish_status(cx);
        cx.emit(Changed);
        cx.notify();
    }

    pub(super) fn publish_status(&mut self, cx: &App) {
        let server = match &self.status {
            Some(Status::Online { server, .. }) => server.clone(),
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
                .state(cx)
                .filter(ScriptState::running)
                .map(|state| state.name.into()),
        });
        self.seat.publish(status);
    }

    pub(crate) fn summary(&self, cx: &App) -> Summary {
        let login = match (&self.error, self.status.as_ref()) {
            (Some(error), _) => Login::Broken(error.clone().into()),
            (None, None) => Login::Loading(match self.loading {
                Loading::Percent(percent) => Some(percent),
                Loading::Started | Loading::Done => None,
            }),
            (None, Some(Status::LoggingIn { attempt, of })) => Login::LoggingIn {
                attempt: *attempt,
                of: *of,
            },
            (None, Some(Status::Retrying { attempt, of })) => Login::Retrying {
                attempt: *attempt,
                of: *of,
            },
            (None, Some(Status::ChooseServer)) => Login::ChooseServer,
            (None, Some(Status::Online { .. })) => Login::Online,
            (None, Some(Status::Offline | Status::LoggedOut)) if relogging(&self.auto_relogin) => {
                Login::Reconnecting
            }
            (None, Some(Status::Offline | Status::LoggedOut)) => Login::Disconnected,
            (None, Some(Status::Failed(error))) => Login::Failed(error.clone().into()),
        };
        let online = login == Login::Online;
        let place = online.then(|| {
            let location = self.bar.location();
            Place {
                server: match self.status.as_ref() {
                    Some(Status::Online { server, .. }) => server.clone().map(Into::into),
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
        let queued = self.waiting().map(|script| ScriptState::queued(script, cx));
        Summary {
            login,
            place,
            character,
            script: queued.or_else(|| self.script.state(cx)),
        }
    }

    pub(super) fn glance(&self, now: Instant, cx: &App) -> Glance {
        let at_login = match self.status.as_ref() {
            None => matches!(self.loading, Loading::Done),
            Some(Status::Offline | Status::LoggedOut) => true,
            Some(_) => false,
        };
        if at_login && self.account.is_none() && self.error.is_none() {
            return Glance::quiet("Not logged in");
        }
        let loaded = || {
            let entry = self.script.entry()?;
            Some((script_names::name(entry, cx), entry.as_path()))
        };
        Glance {
            queued: self.queue.ahead(),
            ..account_card::glance(&self.summary(cx), loaded, now)
        }
    }

    pub(super) fn title(&self) -> SharedString {
        self.account_name()
            .or_else(|| self.character())
            .map_or_else(|| "New tab".into(), |title| title.to_owned().into())
    }

    pub(super) fn character(&self) -> Option<&str> {
        self.bar.character()
    }

    pub(crate) fn tab_id(&self) -> crate::roster::TabId {
        self.seat.tab()
    }

    pub(crate) fn control_revision(&self) -> u64 {
        self.control_revision
    }

    pub(crate) fn can_run(&self) -> bool {
        self.online() && !self.script.stoppable() && self.waiting().is_none()
    }

    pub(crate) fn can_replace(&self) -> bool {
        self.online() && self.script.running()
    }

    pub(crate) fn can_stop(&self) -> bool {
        self.script.can_stop()
    }

    pub(crate) fn script_log(&self) -> &Entity<super::ScriptLog> {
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
        self.account.is_some() && signed_out(self.status.as_ref(), &self.auto_relogin)
    }

    pub(super) fn sign_in_again(&mut self, account: &Account, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.sign_in(account, None, cx);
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

pub(crate) fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.display().to_string(),
    )
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::automation::auto_relogin::Countdown;

    fn tab(cx: &mut TestAppContext) -> (Entity<RuffleView>, &mut VisualTestContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::characters::init(std::env::temp_dir().join("mira-no-characters"), cx);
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
        tab.summary(cx).script.map(|script| script.phase)
    }

    #[gpui::test]
    fn a_script_interrupted_as_one_character_does_not_restart_when_another_signs_in(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.restart_after_reconnect = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
            tab.signed_in(Status::Offline, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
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
            tab.adopt(&account("main"), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.restart_after_reconnect = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(Status::Offline, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
            tab.signed_in(online_as("main"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
        });
    }

    #[gpui::test]
    fn a_queued_script_does_not_start_for_another_character(cx: &mut TestAppContext) {
        let (tab, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), cx);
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
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Queued));
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), None);
            tab.signed_in(Status::Offline, cx);
            tab.queue.play();
            tab.signed_in(online_as("alt"), cx);
            assert_eq!(phase(tab, cx), Some(ScriptPhase::Running));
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
