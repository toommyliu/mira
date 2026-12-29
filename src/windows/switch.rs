use gpui::{Context, Task, Window};
use ruffle_core::backend::ui::MouseCursor;

use super::{ClientMode, Loading, Mounted, PlayerView, TabResources};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    automation::sign_in::ConnectionStatus,
    ruffle::view::ViewEvent,
    scripting::{Outcome, Run},
    tabs::{
        jobs::{Jobs, Queue, RunEvent},
        presence::{PresenceChanged, TabSummaryChanged},
        resume::Terminal,
        script::{ScriptHost as _, TabRequest},
    },
};

pub(super) struct Switch {
    to: ClientMode,
    account: AccountId,
    server: Option<String>,
    terminal: Option<Terminal>,
    pub(super) held: Box<Jobs<Run>>,
    stage: Stage,
}

enum Stage {
    Retreating,
    Reopening(Task<()>),
}

impl PlayerView {
    pub(super) fn switch_mode(
        &mut self,
        to: ClientMode,
        account: AccountId,
        saved_server: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let server = match self.login_status() {
            Ok(Some(ConnectionStatus::Online {
                server: Some(server),
                ..
            })) => Some(server.clone()),
            _ => saved_server,
        };
        self.switch = Some(Switch {
            to,
            account,
            server,
            terminal: self.script.jobs.run().map(Run::terminal),
            held: Box::new(self.script.jobs.take_for_switch()),
            stage: Stage::Retreating,
        });
        if !self.defer_close(cx) {
            cx.emit(TabRequest::Reopen);
        }
    }

    pub(super) fn close_tab(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(Stage::Reopening(task)) = self.switch.take().map(|switch| switch.stage) {
            drop(task);
            return false;
        }
        self.defer_close(cx)
    }

    pub(super) fn retreating(&self) -> bool {
        self.switch
            .as_ref()
            .is_some_and(|switch| matches!(switch.stage, Stage::Retreating))
    }

    pub(super) fn reopen(&mut self, resources: &TabResources, cx: &mut Context<Self>) {
        if !self.retreating() {
            return;
        }
        let took = self
            .script
            .status()
            .watched
            .map(|since| since.elapsed())
            .unwrap_or_default();
        if let Some(entry) = self.disable_script(cx) {
            self.log_run(
                &entry,
                RunEvent::Ended {
                    outcome: Outcome::Stopped,
                    took,
                },
                cx,
            );
        }
        self.stop_player();
        self.loading = Loading::Started;
        self.status = Ok(None);
        self.bar.located(None);
        self.bar.identified(None);
        self.stats = None;
        self.stats_placement = Default::default();
        self.cursor = MouseCursor::Arrow;
        self.text_field_focused = false;
        self.marked = None;
        self.hovered = false;
        self.mouse = Default::default();
        self.modifiers = Default::default();
        self.covering_minimal = false;
        self.login_captured = false;
        self.servers.clear();

        let worker = self.worker.clone();
        let resources = resources.clone();
        let task = cx.spawn(async move |view, cx| {
            worker.await;
            let Ok(window) = view.read_with(cx, |view, _| view.window) else {
                return;
            };
            let _ = window.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| view.resume(&resources, window, cx));
            });
        });
        self.switch.as_mut().unwrap().stage = Stage::Reopening(task);
        self.control_revision += 1;
        cx.emit(PresenceChanged);
        cx.emit(TabSummaryChanged::State);
        cx.notify();
    }

    fn resume(&mut self, resources: &TabResources, window: &mut Window, cx: &mut Context<Self>) {
        let Some(switch) = self.switch.take() else {
            return;
        };
        self.script.jobs = *switch.held;
        if let Some(result) = switch.terminal.as_ref().and_then(|terminal| terminal.get()) {
            self.script.jobs.settle_switch(&result.outcome);
        }
        self.reset_automation();
        match self.remount(switch.to, &switch.account, resources, window, cx) {
            Ok(mut account) => {
                account.server = switch.server;
                self.sign_in(&account, Queue::default(), cx);
            }
            Err(error) => {
                self.status = Err(error.to_string());
                self.signing_in(switch.account, Queue::default(), cx);
                self.disable_script(cx);
                self.changed(cx);
            }
        }
    }

    fn remount(
        &mut self,
        to: ClientMode,
        id: &AccountId,
        resources: &TabResources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Account> {
        let Some(account) = AccountsStore::read(cx)
            .account(id)
            .filter(|account| account.has_credentials())
            .cloned()
        else {
            anyhow::bail!("Save the account and password before logging in.");
        };
        let Mounted {
            session,
            native,
            worker,
            span,
            captured,
            exited,
            outputs,
        } = Self::mount(
            to,
            Some(id.clone()),
            resources,
            &self.automation,
            &self.seat,
            window,
            cx,
        )?;
        self.session = session;
        self.native = native;
        self.worker = worker;
        self.span = span;
        let exit = self.session.exit().clone();
        self.outputs = Some(Self::watch_outputs(
            outputs,
            exit.clone(),
            exited,
            &self.automation,
            cx,
        ));
        if let Some(player) = self.session.headed() {
            self.full_screen = window.is_fullscreen();
            player.set_full_screen(self.full_screen);
            self._window_events = Some(Self::watch_window(&self.focus, window, cx));
            let area = self
                .dialog_area
                .map_or(self.player_bounds, |area| area.tile);
            self.seed_layout(area, window);
            self.send_view_event(ViewEvent::Focus(
                window.is_window_active() && self.focus.is_focused(window),
            ));
            self.restore_modifiers(window);
            self.throttle(window);
        } else {
            self.automation.set_occluded(false);
            self.automation.set_unfocused(false);
        }
        self.packets
            .update(cx, |log, cx| log.attach(captured, exit, cx));
        Ok(account)
    }
}
