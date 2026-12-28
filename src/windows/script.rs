use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, IntoElement as _,
    Pixels, SharedString, Size, Subscription, px, size,
};
use mira_ui::primitives::{Dialog, DialogBackdrop, DialogFocus};
use std::path::PathBuf;

use super::{
    PlayerView,
    inputs_dialog::{InputsDialog, InputsEvent},
    replace_dialog::Replacing,
    script_dialog::ScriptDialogs,
};
use crate::{
    ruffle::Runtime,
    script_inputs::Supplied,
    scripting::{Launch, Outcome, ToDialogs},
    tabs::{
        dialogs::{DialogQueue, DialogQueueChanged},
        inspector,
        jobs::{JobEvent, ScriptPhase, ScriptTimestamp, Tab},
        script::{Finished, Purpose, Script, ScriptHost},
        script_log::ScriptLog,
    },
};

impl EventEmitter<Finished> for PlayerView {}

#[derive(Default)]
pub(super) struct ScriptUi {
    dialogs: Option<OpenScriptDialogs>,
    inputs: Option<OpenInputsDialog>,
    pub(super) replacing: Option<Replacing>,
}

#[derive(Clone, Copy, PartialEq)]
enum TabDialog {
    Replace,
    Prompt,
    Inputs,
}

pub(super) const QUESTION_ROOM: Size<Pixels> = size(px(352.0), px(240.0));
const FORM_ROOM: Size<Pixels> = size(px(352.0), px(360.0));

#[derive(Clone, Copy)]
pub(super) struct DialogArea {
    pub(super) tile: Bounds<Pixels>,
    pub(super) games: Bounds<Pixels>,
    pub(super) bottom_left_radius: Pixels,
}

impl DialogArea {
    fn holding(self, room: Size<Pixels>) -> DialogBackdrop {
        let Size { width, height } = self.tile.size;
        let bounds = if width >= room.width && height >= room.height {
            self.tile
        } else {
            self.games
        };
        DialogBackdrop {
            bounds,
            bottom_left_radius: if bounds.bottom_left() == self.games.bottom_left() {
                self.bottom_left_radius
            } else {
                Pixels::ZERO
            },
        }
    }
}

struct OpenInputsDialog {
    view: Entity<InputsDialog>,
    _events: Subscription,
}

struct OpenScriptDialogs {
    view: Entity<ScriptDialogs>,
    _changes: Subscription,
}

impl ScriptUi {
    #[cfg(test)]
    pub(super) fn inputs(&self) -> Option<Entity<InputsDialog>> {
        Some(self.inputs.as_ref()?.view.clone())
    }
}

pub(super) fn failure(outcome: &Outcome) -> Option<SharedString> {
    ScriptPhase::ended(outcome)
        .failure()
        .map(|message| SharedString::from(message.to_owned()))
}

impl ScriptHost for PlayerView {
    fn ensure_player(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.closing() || self.status.is_err() {
            return false;
        }
        if let Some(error) = self.session.exit.failure() {
            self.player_failed(error.to_owned(), cx);
            return false;
        }
        true
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.control_revision += 1;
        self.recheck_replace();
        if let Some(inputs) = &self.script_ui.inputs
            && inputs.view.read(cx).open()
        {
            inputs
                .view
                .update(cx, |dialog, cx| dialog.run_changed(&self.script, cx));
        }
        self.automation.set_script_run(self.watched_run());
        self.publish_status(cx);
        cx.emit(crate::tabs::presence::TabSummaryChanged::State);
        cx.notify();
    }

    fn script(&self) -> &Script {
        &self.script
    }

    fn script_mut(&mut self) -> &mut Script {
        &mut self.script
    }

    fn runtime(&self) -> &Runtime {
        &self.session
    }

    fn span(&self) -> &tracing::Span {
        &self.span
    }

    fn script_log(&self) -> &Entity<ScriptLog> {
        &self.script_log
    }

    fn login_captured(&self) -> bool {
        self.captured_login.is_some()
    }

    fn asking_inputs(&self, cx: &App) -> bool {
        self.script_ui
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.view.read(cx).open())
    }

    fn close_inputs(&mut self, cx: &mut App) {
        if let Some(inputs) = &self.script_ui.inputs {
            inputs.view.update(cx, |view, cx| view.close(cx));
        }
    }

    fn dialog_queue(&self) -> &Entity<DialogQueue> {
        &self.dialog_queue
    }

    fn start_dialogs(
        &mut self,
        entry: PathBuf,
        messages: async_channel::Receiver<ToDialogs>,
        cx: &mut Context<Self>,
    ) {
        self.script_dialogs(cx);
        self.dialog_queue
            .update(cx, |dialogs, cx| dialogs.start(entry, messages, cx));
    }

    fn end_dialogs(&mut self, cx: &mut App) {
        self.dialog_queue.update(cx, |queue, cx| queue.end(cx));
    }

    fn watched_run(&self) -> Option<std::time::Instant> {
        self.script.status().watched.filter(|_| self.online())
    }

    fn tab(&self) -> Tab {
        Tab {
            now: ScriptTimestamp::now(),
            online: self.online(),
            safe: self.automation.scripts().safe_start_stop,
        }
    }

    fn ask_inputs(
        &mut self,
        entry: PathBuf,
        read: inspector::Inspected,
        purpose: Purpose,
        cx: &mut Context<Self>,
    ) {
        if let Some(inputs) = &self.script_ui.inputs {
            let view = inputs.view.clone();
            let shown = view.read_with(cx, |view, _| view.open() && *view.script() == entry);
            if shown {
                if purpose == Purpose::Start {
                    view.update(cx, |view, cx| view.ask_to_start(cx));
                }
                return;
            }
        }
        let view = cx.new(|cx| {
            let mut dialog = InputsDialog::new(entry, read, purpose, cx);
            dialog.dialog_focus = DialogFocus::new(cx).returning_to(self.focus.clone());
            dialog
        });
        let events = cx.subscribe(&view, |this, view, event: &InputsEvent, cx| {
            let entry = view.read(cx).script().clone();
            match event {
                InputsEvent::Start(values) if this.script.entry() == Some(&entry) => {
                    let inputs = Supplied::Values(values.clone());
                    this.start_script(Launch { entry, inputs }, cx);
                }
                InputsEvent::Start(_) => {}
                InputsEvent::Closed => {
                    this.script_event(JobEvent::Unasked(entry), cx);
                    this.changed(cx);
                }
            }
        });
        self.script_ui.inputs = Some(OpenInputsDialog {
            view,
            _events: events,
        });
        self.changed(cx);
    }
}

impl PlayerView {
    fn front_dialog(&self, cx: &App) -> Option<TabDialog> {
        if self.script_ui.replacing.as_ref().is_some_and(|it| it.open) {
            Some(TabDialog::Replace)
        } else if self.dialog_queue.read(cx).waiting() {
            Some(TabDialog::Prompt)
        } else if self.asking_inputs(cx) {
            Some(TabDialog::Inputs)
        } else {
            None
        }
    }

    pub(super) fn dialogs(&self, cx: &mut Context<Self>) -> [Option<AnyElement>; 3] {
        let front = self.front_dialog(cx);
        let over = |room| self.dialog_area.map(|area| area.holding(room));
        let ScriptUi {
            dialogs, inputs, ..
        } = &self.script_ui;
        let covered = |dialog, open: bool| open && front != Some(dialog);
        let inputs = inputs
            .as_ref()
            .filter(|_| !covered(TabDialog::Inputs, self.asking_inputs(cx)));
        let prompt = dialogs
            .as_ref()
            .filter(|_| !covered(TabDialog::Prompt, self.dialog_queue.read(cx).waiting()));
        [
            inputs.map(|inputs| {
                let over = over(FORM_ROOM);
                inputs.view.update(cx, |view, _| view.over = over);
                inputs.view.clone().into_any_element()
            }),
            prompt.map(|prompt| {
                if front == Some(TabDialog::Prompt) {
                    let over = over(prompt.view.read(cx).room());
                    prompt.view.update(cx, |view, _| view.over = over);
                }
                prompt.view.clone().into_any_element()
            }),
            self.replace_dialog(over(QUESTION_ROOM), cx)
                .map(Dialog::into_any_element),
        ]
    }

    pub(super) fn open_dialog(&self, cx: &App) -> Option<DialogFocus> {
        let ScriptUi {
            dialogs,
            inputs,
            replacing,
        } = &self.script_ui;
        Some(match self.front_dialog(cx)? {
            TabDialog::Replace => replacing.as_ref()?.focus.clone(),
            TabDialog::Prompt => dialogs.as_ref()?.view.read(cx).dialog_focus.clone(),
            TabDialog::Inputs => inputs.as_ref()?.view.read(cx).dialog_focus.clone(),
        })
    }

    pub(super) fn can_load(&self, cx: &App) -> bool {
        let replacing = self.script_ui.replacing.as_ref();
        !self.closing() && !self.asking_inputs(cx) && !replacing.is_some_and(|it| it.open)
    }

    pub(super) fn can_edit_inputs(&self, cx: &App) -> bool {
        self.script.has_inputs()
            && self.script.loading_options.is_none()
            && self.open_dialog(cx).is_none()
    }

    pub(super) fn disable_script(&mut self, cx: &mut App) -> Option<PathBuf> {
        self.script.disable(|| {
            if let Some(inputs) = self.script_ui.inputs.take() {
                inputs.view.update(cx, |view, cx| view.close(cx));
            }
            self.script_ui.dialogs = None;
            if let Some(replacing) = &mut self.script_ui.replacing {
                replacing.open = false;
            }
            self.dialog_queue.update(cx, |queue, cx| queue.end(cx));
        })
    }

    fn script_dialogs(&mut self, cx: &mut Context<Self>) {
        if self.script_ui.dialogs.is_some() {
            return;
        }
        let this = cx.weak_entity();
        let stop = move |cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.stop_script(cx));
        };
        let view = cx.new(|cx| {
            let mut dialogs = ScriptDialogs::new(self.dialog_queue.clone(), stop, cx);
            dialogs.dialog_focus = DialogFocus::new(cx).returning_to(self.focus.clone());
            dialogs
        });
        let changes = cx.subscribe(
            &self.dialog_queue,
            |this, view, _: &DialogQueueChanged, cx| {
                if this.script.jobs.ask(view.read(cx).waiting()) {
                    this.changed(cx);
                } else {
                    cx.emit(crate::tabs::presence::TabSummaryChanged::Activity);
                }
            },
        );
        self.script_ui.dialogs = Some(OpenScriptDialogs {
            view,
            _changes: changes,
        });
    }

    pub(super) fn connection_changed(&mut self, lost: bool, cx: &mut Context<Self>) {
        let event = if self.online() {
            JobEvent::Online
        } else {
            JobEvent::Offline {
                lost: lost
                    && self.automation.scripts().restart_after_reconnect
                    && self.account.is_some(),
            }
        };
        self.script_event(event, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        path::Path,
        rc::Rc,
        time::{Duration, Instant},
    };

    use serde_json::json;

    use super::{
        super::{
            Client, client, game_bar,
            glance::{Glance, tests::phases},
            scripts,
        },
        *,
    };
    use crate::{
        accounts::{
            Account, AccountId, AccountsStore, account_settings,
            setups::{Setup, SetupId, Step},
        },
        automation::{
            auto_relogin::{Recovery, Relogin},
            sign_in::ConnectionStatus,
            watchdog::{Fired, WatchdogAction, WatchdogTrigger},
        },
        bridge::BridgeError,
        domain::player::Identity,
        packages,
        ruffle::{
            Command, Msg,
            lite_tests::{LoginReply, switching_server},
        },
        script_inputs::{self, Values},
        scripting::{self, SkuaDiscovery},
        tabs::{
            access::PendingRuns,
            jobs::{JobRequest, Queue, ScriptStatus},
            launches::Attention,
            presence::{Home, Presence, Standing},
            queue::{QueueState, QueuedJob},
            registry::{TabPlayer, TabRegistry, TabWindow},
            script::UNLAUNCHABLE,
            setup::{Conflicts, DispatchOutcome, StoppableMembers, stoppable},
        },
        test_support::until,
    };

    #[gpui::test]
    fn reloading_a_skua_script_ignores_stale_input_checks(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let path = folder.join("daily.cs");
        std::fs::write(&path, "").unwrap();
        let pending = tab.update(cx, |tab, cx| {
            tab.load_script(path.clone(), false, cx);
            let issued = tab.script.next_read();
            tab.script.read(&path, false, issued);
            assert!(!tab.script.has_inputs());
            tab.script.next_read()
        });
        std::fs::write(&path, "// options added").unwrap();
        tab.update(cx, |tab, cx| {
            tab.load_script(path.clone(), false, cx);
            assert!(tab.script.has_inputs());
            tab.script.read(&path, false, pending);
            assert!(tab.script.has_inputs());
        });
        cx.run_until_parked();
        tab.read_with(cx, |tab, cx| assert!(!tab.asking_inputs(cx)));
        std::fs::remove_dir_all(folder).unwrap();
    }

    const KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;

    const FOREVER: &str = r#"import { Effect } from "effect";
export default function* () {
  yield* Effect.never;
}
"#;

    fn tab(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<PlayerView>, PathBuf, &mut gpui::VisualTestContext) {
        let folder = crate::test_support::scratch("tab-script");
        cx.update(|cx| {
            mira_ui::init(cx);
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs"), cx);
            packages::init_against(String::new(), folder.clone(), folder.clone(), cx);
        });
        let (tab, cx) = cx.add_window_view(PlayerView::detached);
        (tab, folder, cx)
    }

    fn account(username: &str) -> Account {
        Account {
            name: username.into(),
            username: username.into(),
            password: "hunter2".into(),
            server: None,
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

    fn kills(kills: u64) -> Values {
        json!({ "kills": kills }).as_object().unwrap().clone()
    }

    fn shown(tab: &PlayerView, cx: &App) -> Option<(String, ScriptPhase)> {
        let script = tab.summary(cx).script;
        let shown = script.shown.as_ref()?;
        Some((
            crate::scripting::catalog::file_name(&shown.entry),
            shown.phase.clone(),
        ))
    }

    fn logged(tab: &PlayerView, cx: &App) -> Vec<String> {
        let lines = tab.script_log.read(cx).page(None).lines;
        lines
            .into_iter()
            .map(|line| line.text.to_string())
            .collect()
    }

    fn fired(tab: &PlayerView, action: WatchdogAction) -> Fired {
        Fired {
            run: tab.watched_run().expect("a live run"),
            trigger: WatchdogTrigger::Stalled,
            action,
            minutes: 15,
        }
    }

    #[track_caller]
    fn settle(
        tab: &Entity<PlayerView>,
        cx: &mut gpui::VisualTestContext,
        done: impl Fn(&PlayerView, &App) -> bool,
    ) {
        until(cx, |cx| tab.read_with(cx, |tab, cx| done(tab, cx)));
    }

    fn end_runs(tab: &Entity<PlayerView>, cx: &mut gpui::VisualTestContext) {
        tab.update(cx, |tab, cx| tab.stop_script(cx));
        settle(tab, cx, |tab, _| tab.script.jobs.run().is_none());
    }

    fn running_tab(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<PlayerView>, PathBuf, &mut gpui::VisualTestContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation.update_scripts(|scripts| {
                scripts.safe_start_stop = false;
                scripts.restart_after_reconnect = true;
            });
        });
        (tab, folder, cx)
    }

    type Reply = async_channel::Sender<Result<bool, BridgeError>>;

    fn safe_tab(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<PlayerView>,
        PathBuf,
        std::sync::mpsc::Receiver<Msg>,
        &mut gpui::VisualTestContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let player = observe_retreats(&tab, cx);
        (tab, folder, player, cx)
    }

    fn observe_retreats(
        tab: &Entity<PlayerView>,
        cx: &mut impl gpui::AppContext,
    ) -> std::sync::mpsc::Receiver<Msg> {
        let (session, player) = crate::ruffle::Runtime::observed();
        tab.update(cx, |tab, _| {
            tab.session = session;
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = true);
        });
        player
    }

    fn walks(player: &std::sync::mpsc::Receiver<Msg>) -> Vec<Reply> {
        let retreat = |message| match message {
            Msg::Command(Command::Retreat(moved)) => Some(moved),
            _ => None,
        };
        player.try_iter().filter_map(retreat).collect()
    }

    fn with_no_inputs(entry: PathBuf) -> Launch {
        let inputs = Supplied::Values(Values::new());
        Launch { entry, inputs }
    }

    #[gpui::test]
    async fn player_failure_cancels_a_skua_input_check_before_the_exit_notification(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let read = tab.update(cx, |tab, cx| {
            let exit = tab.session.exit.clone();
            tab.session.exit.fail("Renderer failed");
            inspector::read_for_tab(folder.join("hunt.cs"), exit, SkuaDiscovery::Automatic, cx)
        });
        assert!(read.await.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_a_tab_cancels_its_pending_skua_input_check(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let read = tab.update(cx, |tab, cx| {
            let exit = tab.session.exit.clone();
            tab.shutdown();
            inspector::read_for_tab(folder.join("hunt.cs"), exit, SkuaDiscovery::Automatic, cx)
        });
        assert!(read.await.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn quitting_stops_a_live_script_and_player_even_if_the_tab_is_retained(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.clone();
        let (tab, folder, cx) = running_tab(cx);
        let entry = folder.join("hunt.ts");
        std::fs::write(&entry, FOREVER).unwrap();
        let (runtime, player) = crate::ruffle::Runtime::observed();
        tab.update(cx, |tab, cx| {
            tab.session = runtime;
            tab.start_script(with_no_inputs(entry), cx);
        });
        assert!(tab.read_with(cx, |tab, _| tab.script.status().live));
        app.update(|cx| {
            TabRegistry::on_quit(cx, move || {
                let messages: Vec<_> = player.try_iter().collect();
                assert!(messages.iter().any(|msg| matches!(msg, Msg::Stop)));
                assert!(
                    messages
                        .iter()
                        .any(|msg| matches!(msg, Msg::Script(scripting::ToPlayer::Ended(_))))
                );
            })
        });
        app.quit();
        drop(tab);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn skua_scripts(folder: &Path) -> PathBuf {
        let scripts = folder.join("Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let resources = std::env::current_dir().unwrap().join("target/Resources");
        scripting::init_skua_runner(
            crate::packages::dotnet::init(
                &resources,
                folder.join("private"),
                Default::default(),
                Default::default(),
            ),
            folder.to_owned(),
            folder.join("packages"),
            folder.join("cache"),
        );
        scripts
    }

    #[gpui::test]
    #[ignore = "needs scripts/build-skua"]
    fn skua_launch_reads_options_once_and_picks_up_changed_includes(cx: &mut gpui::TestAppContext) {
        use std::fs;

        if !crate::test_support::in_own_process() {
            return;
        }
        let (tab, folder, cx) = running_tab(cx);
        let scripts = skua_scripts(&folder);
        let entry = scripts.join("Hunt.cs");
        let helper = scripts.join("Settings.cs");
        let reads = folder.join("reads");
        let hunt = "//cs_include Settings.cs
public class Hunt : Settings { public void ScriptMain(IScriptInterface bot) {} }";
        fs::write(&entry, hunt).unwrap();
        let unavailable = format!(
            r#"public class Settings {{
    public Settings() {{
        File.AppendAllText(@"{}", "x");
        throw new InvalidOperationException("Options unavailable");
    }}
}}"#,
            reads.display()
        );
        fs::write(&helper, unavailable).unwrap();
        let launch = Launch {
            entry: entry.clone(),
            inputs: Supplied::StoreUnreadable,
        };
        tab.update(cx, |tab, cx| tab.start_script(launch, cx));
        let failed = |tab: &PlayerView, cx: &App| {
            matches!(shown(tab, cx), Some((_, ScriptPhase::Failed(_))))
        };
        settle(&tab, cx, failed);
        assert_eq!(fs::read_to_string(reads).unwrap(), "x");
        assert!(!tab.read_with(cx, |tab, _| tab.script.has_inputs()));

        let available = r#"public class Settings {
    public List<IOption> Options = new() { new Option<bool>("Collect", "Collect", "", true) };
}"#;
        fs::write(&helper, available).unwrap();
        let invalid = json!({ "Collect": 3 }).as_object().unwrap().clone();
        tab.update(cx, |tab, cx| {
            script_inputs::save(&entry, invalid, cx);
            let inputs = script_inputs::saved(&entry, cx);
            tab.start_script(Launch { entry, inputs }, cx);
        });
        settle(&tab, cx, failed);
        tab.update(cx, |tab, cx| {
            assert!(tab.script.has_inputs());
            let shown = shown(tab, cx).unwrap();
            let failure = shown.1.failure().unwrap();
            assert!(failure.contains("Collect"), "{failure}");
            tab.request_start(cx);
        });
        settle(&tab, cx, |tab, cx| tab.asking_inputs(cx));
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_beats_a_script_reply_dropped_during_teardown(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let hunt = folder.join("hunt.ts");
        let farm = folder.join("farm.ts");
        std::fs::write(
            &hunt,
            r#"import { Player } from "mira";
export default function* () { yield* Player.getMap(); }"#,
        )
        .unwrap();
        std::fs::write(&farm, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.queue_script(hunt, Values::new(), false, cx);
            tab.queue_script(farm, Values::new(), false, cx);
        });
        let call = loop {
            if let Msg::Script(call @ scripting::ToPlayer::Call(_)) =
                player.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                break call;
            }
        };
        tab.read_with(cx, |tab, _| {
            tab.session
                .fail_with_pending_call(call, anyhow::anyhow!("Renderer failed"))
        });
        settle(&tab, cx, |tab, _| {
            tab.script.jobs.run().is_none() || tab.script.status().waiting == 0
        });
        tab.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx)
        });
        tab.read_with(cx, |tab, cx| {
            assert_eq!(tab.script.status().waiting, 1);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            let log = tab.script_log.read(cx).page(None);
            let stop = log.lines.last().unwrap();
            assert_eq!(stop.text, "hunt.ts stopped because the player failed");
            assert_eq!(stop.detail.as_deref(), Some("Renderer failed"));
            assert_eq!(log.lines.len(), 2);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_while_asking_for_inputs_does_not_log_a_stop(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| tab.load_script(hunt, true, cx));
        settle(&tab, cx, |tab, cx| tab.asking_inputs(cx));
        tab.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx);
            assert!(!tab.asking_inputs(cx));
            assert!(logged(tab, cx).is_empty());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_prevents_a_buffered_retreat_from_launching(cx: &mut gpui::TestAppContext) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(hunt, kills(7), false, cx);
            tab.queue_script(folder.join("farm.ts"), Values::new(), false, cx);
            walks(&player).pop().unwrap().try_send(Ok(true)).unwrap();
            tab.session.exit.fail("Renderer failed");
        });
        cx.run_until_parked();
        tab.read_with(cx, |tab, cx| {
            assert!(tab.script.jobs.run().is_none());
            assert_eq!(tab.script.status().waiting, 1);
            let rows = tab.script.entries();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].values, Some(kills(7).into()));
            assert!(matches!(
                rows[0].state,
                QueueState::Ended {
                    outcome: Outcome::Stopped,
                    ..
                }
            ));
            assert!(rows[1].waiting());
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            assert_eq!(
                logged(tab, cx).last().unwrap(),
                "hunt.ts stopped because the player failed"
            );
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_cancels_a_pending_start_and_blocks_new_work(cx: &mut gpui::TestAppContext) {
        let (tab, _, player, cx) = safe_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.queue_script("farm.ts".into(), Values::default(), false, cx);
            let walk = walks(&player).pop().unwrap();
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
            tab.player_failed("Renderer failed".into(), cx);
            assert!(walk.try_send(Ok(true)).is_err());
            assert_eq!(
                logged(tab, cx).last().unwrap(),
                "hunt.ts stopped because the player failed"
            );

            tab.start_script(with_no_inputs("unasked.ts".into()), cx);
            tab.load_script("replacement.ts".into(), true, cx);
            tab.edit_queue(cx, Queue::play);
            tab.toggle_script(cx);
            tab.command(Command::OpenBank);
            assert!(!player.try_iter().any(|msg| matches!(msg, Msg::Command(_))));
            let status = tab.script.status();
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            assert!(!status.playing && !status.running && !status.can_skip);
            assert_eq!(status.waiting, 1);
            assert_eq!(
                crate::remote::sent(tab, cx)["actions"],
                serde_json::json!(["close"])
            );
        });
    }

    #[gpui::test]
    fn player_failure_stops_a_live_run_without_restarting_or_advancing(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.queue_script(hunt, Values::new(), false, cx);
            tab.queue_script(folder.join("farm.ts"), Values::new(), false, cx);
            let late = fired(tab, WatchdogAction::Restart);
            assert!(offers(&crate::remote::sent(tab, cx), "replace"));
            tab.player_failed("Renderer failed".into(), cx);
            let log = tab.script_log.read(cx).page(None);
            let stop = log.lines.last().unwrap();
            assert_eq!(stop.text, "hunt.ts stopped because the player failed");
            assert_eq!(stop.detail.as_deref(), Some("Renderer failed"));
            tab.watchdog_fired(late, cx);
            assert!(tab.watched_run().is_none());
            assert!(tab.seat.viewer().get("main").is_none());
            assert_eq!(
                crate::remote::sent(tab, cx)["actions"],
                serde_json::json!(["close"])
            );
        });
        settle(&tab, cx, |_, _| {
            player
                .try_iter()
                .any(|msg| matches!(msg, Msg::Script(crate::scripting::ToPlayer::Ended(_))))
        });
        tab.read_with(cx, |tab, cx| {
            let status = tab.script.status();
            assert!(!status.engaged && !status.keeps && !status.live && !status.playing);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            assert_eq!(status.waiting, 1);
            assert_eq!(started(tab, cx).len(), 1);
            assert_eq!(logged(tab, cx).len(), 2);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn leaving_the_retreat_before_a_run_ends_the_walk(cx: &mut gpui::TestAppContext) {
        let (tab, _, player, cx) = safe_tab(cx);
        type Way = fn(&mut PlayerView, &mut Context<PlayerView>);
        let ways: [(&str, Way); 5] = [
            ("Stop", |tab, cx| tab.stop_script(cx)),
            ("loading another file", |tab, cx| {
                tab.load_script("farm.ts".into(), false, cx)
            }),
            ("Skip", |tab, cx| tab.skip_script(cx)),
            ("a lost connection", |tab, cx| {
                tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx)
            }),
            ("another character signing in", |tab, cx| {
                tab.signed_in(online_as("alt"), cx)
            }),
        ];
        for (way, leave) in ways {
            tab.update(cx, |tab, cx| {
                tab.signed_in(online_as("main"), cx);
                tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            });
            let walk = walks(&player)
                .pop()
                .expect("the tab retreats before the run");
            assert!(!walk.is_closed(), "the player walks until {way}");
            let over = tab.update(cx, |tab, cx| {
                leave(tab, cx);
                walk.is_closed()
            });
            assert!(over, "the player still walks after {way}");
        }
    }

    #[gpui::test]
    fn the_walk_after_a_run_is_over_by_the_time_the_next_run_launches(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let (quick, hunt) = (folder.join("quick.ts"), folder.join("hunt.ts"));
        std::fs::write(&quick, "export default function* () {}").unwrap();
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(quick), cx));
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        let leaving = Some(("quick.ts".into(), ScriptPhase::Stopping));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == leaving);
        let walk = walks(&player)
            .pop()
            .expect("the tab retreats after the run");
        let (launched, over) = tab.update(cx, |tab, cx| {
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.start_script(with_no_inputs(hunt), cx);
            (tab.script.jobs.run().is_some(), walk.is_closed())
        });
        end_runs(&tab, cx);
        assert!(launched, "a tab not set to retreat launches at once");
        assert!(over, "hunt.ts launched while the player still walked");
    }

    #[gpui::test]
    fn closing_during_the_walk_after_a_run_records_how_the_run_ended(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let quick = folder.join("quick.ts");
        std::fs::write(&quick, "export default function* () {}").unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(quick), cx));
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        let leaving = Some(("quick.ts".into(), ScriptPhase::Stopping));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == leaving);
        let walk = walks(&player)
            .pop()
            .expect("the tab retreats after the run");

        let walking = tab.read_with(cx, |tab, cx| tab.closed(cx));
        walk.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        let arrived = tab.read_with(cx, |tab, cx| tab.closed(cx));

        let phase = arrived.as_ref().map(|script| &script.shown.phase);
        assert_eq!(phase, Some(&ScriptPhase::Finished));
        assert_eq!(
            walking, arrived,
            "the walk changes what a closed tab leaves"
        );
    }

    #[gpui::test]
    fn a_file_loaded_to_start_keeps_the_result_it_showed_if_the_start_never_begins(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
        let asks = format!("{KILLS}\nexport default function* () {{}}");
        std::fs::write(&hunt, &asks).unwrap();
        std::fs::write(&farm, &asks).unwrap();
        tab.update(cx, |tab, cx| {
            let inputs = Supplied::Values(kills(5));
            let entry = hunt.clone();
            tab.start_script(Launch { entry, inputs }, cx);
        });
        let finished = Some(("hunt.ts".into(), ScriptPhase::Finished));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == finished);
        let result = |tab: &PlayerView, cx: &App| tab.summary(cx).script.shown.clone();
        let earlier = tab.update(cx, |tab, cx| {
            let earlier = result(tab, cx);
            tab.load_script(hunt, true, cx);
            earlier
        });
        cx.run_until_parked();
        let (asked, same) = tab.update(cx, |tab, cx| {
            let asked = tab.asking_inputs(cx);
            tab.stop_script(cx);
            let same = result(tab, cx);
            tab.load_script(farm, true, cx);
            (asked, same)
        });
        cx.run_until_parked();
        let (asked_other, other) = tab.update(cx, |tab, cx| {
            let asked = tab.asking_inputs(cx);
            tab.stop_script(cx);
            (asked, shown(tab, cx))
        });
        assert!(asked && asked_other, "both starts ask for the kills");
        assert!(earlier.is_some());
        assert_eq!(same, earlier, "hunt.ts lost the result it showed");
        let loaded = Some(("farm.ts".into(), ScriptPhase::Loaded));
        assert_eq!(other, loaded, "farm.ts stays loaded");
    }

    #[gpui::test]
    fn the_player_walks_after_a_run_when_the_next_in_the_list_fails_to_launch(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let quick = folder.join("quick.ts");
        std::fs::write(&quick, "export default function* () {}").unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(quick, Values::default(), false, cx);
            tab.queue_script(folder.join(UNLAUNCHABLE), Values::default(), false, cx);
        });
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        settle(&tab, cx, |tab, cx| {
            shown(tab, cx).is_some_and(|(file, _)| file == UNLAUNCHABLE)
        });

        let after = walks(&player);
        let walking = tab.read_with(cx, shown);
        for walk in &after {
            walk.try_send(Ok(true)).unwrap();
        }
        cx.run_until_parked();

        assert_eq!(after.len(), 1, "walks asked for after quick.ts ran");
        let stopping = Some((UNLAUNCHABLE.into(), ScriptPhase::Stopping));
        assert_eq!(walking, stopping);
        let failed = ScriptPhase::Failed("couldn't spawn the script thread".into());
        assert_eq!(
            tab.read_with(cx, shown),
            Some((UNLAUNCHABLE.into(), failed))
        );
    }

    #[gpui::test]
    fn a_file_loaded_to_start_still_starts_when_the_queue_plays_before_the_run_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script(folder.join("a.ts"), Values::default(), false, cx);
            tab.load_script(folder.join("b.ts"), true, cx);
            tab.queue_script(folder.join("c.ts"), Values::default(), false, cx);
        });
        settle(&tab, cx, |tab, cx| {
            logged(tab, cx).iter().any(|line| line == "c.ts failed")
        });
        let logged = tab.read_with(cx, logged);
        assert!(
            logged.iter().any(|line| line == "b.ts started"),
            "{logged:?}"
        );
    }

    #[gpui::test]
    fn a_run_that_exits_while_a_restart_is_planned_does_not_restart(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            let exited = Outcome::Exited {
                logout: false,
                close_tab: false,
            };
            tab.script_ended(exited, cx);
            tab.signed_in(online_as("main"), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Finished))
            );
        });
    }

    #[gpui::test]
    fn open_inputs_stop_showing_the_running_preset_when_a_script_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let entry = folder.join("hunt.ts");
        std::fs::write(&entry, format!("{KILLS}\n{FOREVER}")).unwrap();
        tab.update(cx, |tab, cx| {
            script_inputs::edit(&entry, cx, |inputs| inputs.create("Daily", kills(5)));
            let preset = script_inputs::inputs(&entry, cx).unwrap().presets[0].id;
            tab.enqueue_script(
                JobRequest {
                    script: entry,
                    preset: Some(preset),
                    values: kills(5).into(),
                    replace: true,
                },
                cx,
            );
        });
        settle(&tab, cx, |tab, _| tab.script.status().live);
        tab.update(cx, |tab, cx| tab.edit_inputs(cx));
        settle(&tab, cx, |tab, cx| tab.asking_inputs(cx));
        let dialog = tab.read_with(cx, |tab, _| {
            tab.script_ui.inputs.as_ref().unwrap().view.clone()
        });
        dialog.read_with(cx, |dialog, _| {
            assert_eq!(dialog.running_preset.as_deref(), Some("Daily"));
        });
        end_runs(&tab, cx);
        dialog.read_with(cx, |dialog, _| {
            assert!(dialog.open());
            assert!(dialog.running_preset.is_none());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn stopping_a_start_that_asks_for_inputs_takes_the_question_away(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt, true, cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(tab.asking_inputs(cx));
            assert!(tab.can_stop(), "a start waiting for inputs can be stopped");
            tab.stop_script(cx);
            assert!(!tab.asking_inputs(cx));
            assert!(!tab.can_stop());
            let loaded = Some(("hunt.ts".into(), ScriptPhase::Loaded));
            assert_eq!(shown(tab, cx), loaded, "the file is back to loaded");
            assert_eq!(logged(tab, cx), Vec::<String>::new());
        });
    }

    #[gpui::test]
    fn stop_drops_the_inputs_question_for_a_file_still_being_read(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (forever, hunt) = (folder.join("forever.ts"), folder.join("hunt.ts"));
        std::fs::write(&forever, FOREVER).unwrap();
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(forever), cx));
        let running = Some(("forever.ts".into(), ScriptPhase::Running));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == running);
        tab.update(cx, |tab, cx| {
            tab.load_script(hunt.clone(), false, cx);
            tab.stop_script(cx);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
        tab.update(cx, |tab, cx| {
            assert_eq!(tab.script.entry(), Some(&hunt), "hunt.ts stays loaded");
            assert!(
                !tab.asking_inputs(cx),
                "the question opened for a file loaded before Stop"
            );
        });
    }

    #[gpui::test]
    fn editing_inputs_while_a_start_reads_the_file_does_not_drop_the_start(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, "export default function* () {}").unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt, false, cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            tab.request_start(cx);
            tab.edit_inputs(cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
        });
    }

    #[gpui::test]
    fn script_status_follows_the_running_tab_and_clears_on_stop(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let hunt = folder.join("hunt.ts");
        std::fs::write(
            &hunt,
            r#"import { Player, Script } from "mira";
export default function* () {
  yield* Script.status("Starting");
  yield* Player.getMap();
  for (let n = 1; n <= 18; n++) yield* Script.status(String(n) + "/50 Bone Dust");
  yield* Player.getMap();
}"#,
        )
        .unwrap();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.start_script(with_no_inputs(hunt.clone()), cx);
        });
        let next_call = || loop {
            if let Msg::Script(scripting::ToPlayer::Call(call)) =
                player.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                break call;
            }
        };
        settle(&tab, cx, |tab, _| {
            !tab.script.has_inputs() && tab.script_activity().as_deref() == Some("Starting")
        });
        let revision = tab.read_with(cx, |tab, _| tab.control_revision());
        next_call().reply.send(Ok(json!("battleunderb")));
        let _pending = next_call();
        cx.run_until_parked();
        assert_eq!(
            tab.read_with(cx, |tab, _| tab.script_activity()).as_deref(),
            Some("Starting")
        );
        cx.executor().advance_clock(Duration::from_millis(100));
        settle(&tab, cx, |tab, _| {
            tab.script_activity().as_deref() == Some("18/50 Bone Dust")
        });
        tab.update(cx, |tab, cx| {
            let shown = readers(tab, cx);
            assert_eq!(shown.dashboard["script"]["activity"], "18/50 Bone Dust");
            assert_eq!(shown.dashboard["script"]["phase"], "running");
            assert_eq!(shown.dashboard["revision"], revision);
            assert_eq!(shown.roster.as_deref(), Some("hunt.ts"));
            assert_eq!(shown.sidebar, "Running <1m · hunt.ts · 18/50 Bone Dust");
            tab.script.jobs.ask(true);
            let waiting = crate::remote::sent(tab, cx);
            assert!(waiting["script"]["activity"].is_null());
            assert_eq!(waiting["script"]["phase"], "needsInput");
            tab.script.jobs.ask(false);
            assert_eq!(tab.script_activity().as_deref(), Some("18/50 Bone Dust"));
            tab.stop_script(cx);
            assert!(tab.script_activity().is_none());
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(hunt), cx));
        settle(&tab, cx, |tab, _| tab.watched_run().is_some());
        assert!(tab.read_with(cx, |tab, _| tab.script_activity().is_none()));
        end_runs(&tab, cx);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_watchdog_fire_is_ignored_while_a_script_dialog_waits(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            let fired = fired(tab, WatchdogAction::Restart);
            tab.script.jobs.ask(true);
            assert_eq!(tab.watched_run(), None);
            tab.watchdog_fired(fired, cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::NeedsInput))
            );
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_watchdog_restart_works_on_a_tab_without_a_saved_account(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.queue_script(hunt, Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, WatchdogAction::Restart), cx);
        });
        settle(&tab, cx, |tab, cx| started(tab, cx).len() == 2);
        tab.update(cx, |tab, cx| {
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_held_script_restarts_for_its_character_after_the_tab_signs_in_with_a_saved_account(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.captured_login = tab.settings_account.clone();
            tab.queue_script(hunt, Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, WatchdogAction::Relogin), cx);
        });
        let held = Some(("hunt.ts".into(), ScriptPhase::Held));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == held);
        tab.update(cx, |tab, cx| {
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            tab.sign_in(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
            assert_eq!(started(tab, cx).len(), 2);
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_script_the_watchdog_relogs_restarts_even_if_the_tab_had_already_dropped(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.captured_login = tab.settings_account.clone();
            tab.queue_script(hunt, Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, WatchdogAction::Relogin), cx);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
        });
        let held = Some(("hunt.ts".into(), ScriptPhase::Held));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == held);
        tab.update(cx, |tab, cx| {
            tab.signed_in(ConnectionStatus::LoggingIn { attempt: 1, of: 4 }, cx);
            tab.signed_in(ConnectionStatus::Joining { server: None }, cx);
            assert_eq!(shown(tab, cx), held);
            tab.signed_in(online_as("main"), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn loading_a_script_only_asks_for_inputs_the_user_can_fill(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = tab(cx);
        let load = |file: &str, source, cx: &mut gpui::VisualTestContext| {
            let path = folder.join(file);
            std::fs::write(&path, source).unwrap();
            tab.update(cx, |tab, cx| tab.load_script(path, false, cx));
            cx.run_until_parked();
            tab.read_with(cx, |tab, cx| tab.asking_inputs(cx))
        };
        assert!(!load("broken.ts", "export const inputs = {", cx));
        assert!(load("hunt.ts", KILLS, cx));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn starting_a_loaded_file_again_asks_once_its_saved_inputs_no_longer_resolve(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| {
            script_inputs::save(&hunt, kills(10), cx);
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt.clone(), false, cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(!tab.asking_inputs(cx), "the saved inputs resolve");
            script_inputs::save(&hunt, Values::new(), cx);
            tab.request_start(cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(tab.asking_inputs(cx));
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::NeedsInput))
            );
        });
    }

    #[gpui::test]
    fn answering_the_inputs_question_starts_the_script_ahead_of_a_playing_queue(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt, true, cx);
        });
        cx.run_until_parked();
        let question = tab.update(cx, |tab, cx| {
            tab.queue_script("farm.ts".into(), Values::default(), false, cx);
            tab.script_ui.inputs().expect("the tab asks for the inputs")
        });
        question.update(cx, |_, cx| {
            cx.emit(InputsEvent::Start(kills(5)));
            cx.emit(InputsEvent::Closed);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
        });
    }

    const QUICK: &str = "export default function* () {}\n";

    struct Readers {
        sidebar: String,
        manager: String,
        stops: bool,
        header: Option<(String, Option<String>)>,
        bar: String,
        queue: Vec<Option<String>>,
        dashboard: serde_json::Value,
        roster: Option<String>,
    }

    fn readers(tab: &PlayerView, cx: &App) -> Readers {
        let now = Instant::now();
        let presence = Presence::Open(tab.summary(cx));
        let header = scripts::status_of(tab, cx)
            .map(|status| (status.text.to_string(), status.stop.map(String::from)));
        let listed = tab.seat.viewer().get("main");
        let row = |entry: &QueuedJob| scripts::progress(&entry.state).map(String::from);
        Readers {
            sidebar: tab.glance(now, cx).sentence().to_string(),
            manager: Glance::of(&presence, None, now).sentence().to_string(),
            stops: !stoppable([(AccountId::of("main"), &presence)], cx).is_empty(),
            header,
            bar: game_bar::script_control(tab, cx).label(),
            queue: tab.script.entries().iter().map(row).collect(),
            dashboard: crate::remote::sent(tab, cx),
            roster: listed.and_then(|listed| listed.status.script),
        }
    }

    fn offers(dashboard: &serde_json::Value, action: &str) -> bool {
        dashboard["actions"]
            .as_array()
            .is_some_and(|actions| actions.contains(&json!(action)))
    }

    fn offers_stop(dashboard: &serde_json::Value) -> bool {
        offers(dashboard, "stop")
    }

    #[gpui::test]
    fn every_reader_shows_when_a_playing_queue_needs_inputs(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (quick, kills) = (folder.join("quick.ts"), folder.join("kills.ts"));
        std::fs::write(&quick, QUICK).unwrap();
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(quick), cx));
        settle(&tab, cx, |tab, cx| {
            logged(tab, cx)
                .iter()
                .any(|line| line.starts_with("quick.ts finished"))
        });
        blocked_list(&tab, &kills, cx);
        tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert_eq!(readers.dashboard["statusLabel"], "Needs you");
            assert_eq!(readers.sidebar, "Needs you · kills.ts · Missing input");
            assert_eq!(tab.glance(Instant::now(), cx).behind, 0);
            assert_eq!(readers.manager, readers.sidebar);
            assert!(readers.stops);
            assert_eq!(
                readers.header,
                Some((
                    "kills.ts is waiting for you".into(),
                    Some("kills.ts".into())
                ))
            );
            assert_eq!(readers.bar, "Stop kills.ts");
            assert_eq!(readers.dashboard["script"]["name"], "kills.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "needsInput");
            assert_eq!(readers.dashboard["blocker"]["kind"], "missingInput");
            assert_eq!(
                readers.dashboard["blocker"]["jobId"],
                json!(tab.script.entries()[0].id)
            );
            assert!(offers_stop(&readers.dashboard));
            tab.signed_in(ConnectionStatus::Joining { server: None }, cx);
            let joining = crate::remote::sent(tab, cx);
            assert_eq!(joining["step"], "Logging in");
            assert!(joining["blocker"].is_null());
        });
    }

    #[gpui::test]
    fn the_dashboard_offers_a_run_where_the_scripts_window_starts_one(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        blocked_list(&tab, &kills, cx);
        tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Needs you · kills.ts · Missing input");
            assert!(offers(&readers.dashboard, "run"), "the dashboard refuses");
            assert!(offers_stop(&readers.dashboard));
            assert_eq!(readers.bar, "Stop kills.ts");
            let manager = Presence::Open(tab.summary(cx));
            assert_eq!(manager.busy_with(), None);
            tab.start_script(with_no_inputs(forever), cx);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        let running = Some(("forever.ts".into(), ScriptPhase::Running));
        assert_eq!(tab.read_with(cx, shown), running);
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_run_is_offered_exactly_when_the_status_says_one_can_start(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        for phase in phases() {
            for can_run in [true, false] {
                tab.update(cx, |tab, cx| {
                    tab.script.jobs.publish_as(ScriptStatus {
                        can_run,
                        can_stop: false,
                        ..ScriptStatus::showing("/s/hunt.ts", phase.clone(), None)
                    });
                    let bar = game_bar::script_control(tab, cx);
                    let start = matches!(bar, game_bar::ScriptControl::Start(Some(_)));
                    assert_eq!(start, can_run, "the game bar, {phase:?}");
                    let dashboard = crate::remote::sent(tab, cx);
                    assert_eq!(offers(&dashboard, "run"), can_run, "{phase:?}");
                });
            }
        }
    }

    #[gpui::test]
    fn every_reader_offers_stop_exactly_when_the_status_says_a_stop_does_something(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        for online in [true, false] {
            tab.update(cx, |tab, cx| {
                let status = if online {
                    online_as("main")
                } else {
                    ConnectionStatus::Disconnected(Relogin::Off)
                };
                tab.signed_in(status, cx);
            });
            for phase in phases() {
                for can_stop in [true, false] {
                    tab.update(cx, |tab, cx| {
                        let shown = ScriptStatus::showing("/s/hunt.ts", phase.clone(), None);
                        tab.script.jobs.publish_as(ScriptStatus {
                            can_stop,
                            engaged: shown.engaged && can_stop,
                            ..shown
                        });
                        let readers = readers(tab, cx);
                        assert_eq!(readers.stops, can_stop, "the manager, {phase:?} {online}");
                        let bar = readers.bar.starts_with("Stop ");
                        assert_eq!(bar, can_stop, "the game bar, {phase:?}");
                        if let Some((_, stop)) = &readers.header {
                            assert_eq!(stop.is_some(), can_stop, "the header, {phase:?}");
                        }
                        let dashboard = offers_stop(&readers.dashboard);
                        assert_eq!(dashboard, can_stop, "the dashboard, {phase:?}");
                    });
                }
            }
        }
    }

    fn init_client(cx: &mut gpui::TestAppContext) -> PathBuf {
        cx.executor().allow_parking();
        let folder = crate::test_support::scratch("live-client");
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs"), cx);
            packages::init_against(String::new(), folder.clone(), folder.clone(), cx);
            client::init(
                folder.clone(),
                crate::army::Armies::new(folder.join("armies")),
                cx,
            );
            let paired = [("Phone", "https://phone.test", 0)];
            let reach = Some(crate::remote::Reach::Checking);
            crate::remote::fake(&folder, &paired, reach, None, cx);
        });
        folder
    }

    async fn live_client(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::WindowHandle<client::Client>, PathBuf) {
        let folder = init_client(cx);
        let opening = cx.update(|cx| Client::open(Home::Shared, false, Attention::Front, cx));
        (opening.await.unwrap(), folder)
    }

    fn held_tab(
        game: gpui::WindowHandle<client::Client>,
        name: &str,
        status: ConnectionStatus,
        cx: &mut gpui::TestAppContext,
    ) -> Entity<PlayerView> {
        let tab = game.update(cx, |client, window, cx| {
            let tab = cx.new(|cx| PlayerView::detached(window, cx));
            client.hold(tab.clone(), window, cx);
            tab
        });
        let tab = tab.unwrap();
        tab.update(cx, |tab, cx| {
            tab.adopt(&account(name), Queue::default(), cx);
            tab.signed_in(status, cx);
            tab.automation.update_scripts(|scripts| {
                scripts.safe_start_stop = false;
                scripts.restart_after_reconnect = true;
            });
        });
        tab
    }

    async fn offline_client(
        cx: &mut gpui::TestAppContext,
        before_join: &'static [LoginReply],
    ) -> (
        gpui::WindowHandle<Client>,
        PathBuf,
        tokio::task::JoinHandle<()>,
    ) {
        let folder = init_client(cx);
        let (network, server) = switching_server(before_join);
        // Client copies the tab resources when the window opens.
        let game = cx.update(|cx| {
            crate::accounts::combat_profiles::init(folder.join("profiles"), cx);
            cx.global_mut::<TabRegistry>().use_test_network(network);
            Client::open(Home::Shared, false, Attention::Front, cx)
        });
        (game.await.unwrap(), folder, server)
    }

    #[gpui::test]
    async fn lite_can_choose_a_server_without_a_saved_password_or_player_view(
        cx: &mut gpui::TestAppContext,
    ) {
        use LoginReply::{Full, Unavailable};

        let (game, _, server) = offline_client(cx, &[Full, Full, Unavailable]).await;
        let mut hero = account("Hero");
        hero.password = "fixture".into();
        let id = hero.id();
        cx.update(|cx| {
            assert!(AccountsStore::read(cx).account(&id).is_none());
            account_settings::set_launch_in_lite(&id, true, cx);
            assert_eq!(account_settings::launch_in_lite(&id, cx), Some(true));
        });
        let tab = game
            .update(cx, |client, window, cx| {
                client
                    .open_account(&hero, Queue::default(), None, Attention::Front, window, cx)
                    .unwrap();
                client.sessions()[0].view.clone()
            })
            .unwrap();
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| {
                assert!(tab.native.is_none() && tab.session.is_lite());
                matches!(tab.login_status(), Ok(Some(ConnectionStatus::ChooseServer)))
            })
        });
        tab.read_with(cx, |tab, _| {
            assert_eq!(tab.servers, ["Twilly", "Members", "Busy"]);
            tab.automation
                .update_auto_relogin(|settings| settings.retries = 0);
        });
        for (server, reason) in [
            ("Members", "membership"),
            ("Busy", "full"),
            ("Busy", "HTTP 503"),
        ] {
            tab.read_with(cx, |tab, _| {
                assert!(tab.can_choose_server());
                tab.session.inbox().post(Msg::ChooseServer(server.into()));
            });
            until(cx, |cx| {
                tab.read_with(cx, |tab, _| {
                    matches!(tab.login_status(), Ok(Some(ConnectionStatus::Failed(message))) if message.contains(reason))
                })
            });
        }
        tab.read_with(cx, |tab, cx| {
            assert!(!tab.can_choose_server());
            assert!(AccountsStore::read(cx).account(&id).is_none());
            assert_eq!(
                tab.switch_character(cx),
                Some(&id),
                "retry must still be available"
            );
            tab.session.relog();
        });
        until(cx, |cx| tab.read_with(cx, |tab, _| tab.online()));
        tab.update(cx, |tab, cx| {
            assert!(matches!(tab.login_status(), Ok(Some(ConnectionStatus::Online {server: Some(name), ..})) if name == "Busy"));
            assert_eq!(tab.switch_character(cx), Some(&id));
            tab.session.stop();
        });
        server.await.unwrap();
    }

    #[gpui::test]
    async fn switching_a_live_player_to_lite_and_back_restores_rendering(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::domain::auth::LastLogin;

        let (game, _, server) = offline_client(cx, &[]).await;
        let mut hero = account("Hero");
        hero.password = "fixture".into();
        let id = hero.id();
        let tab = game
            .update(cx, |client, window, cx| {
                client
                    .open_account(&hero, Queue::default(), None, Attention::Front, window, cx)
                    .unwrap();
                client.sessions()[0].view.clone()
            })
            .unwrap();

        let switch = |lite, login, cx: &mut gpui::TestAppContext| {
            game.update(cx, |_, window, cx| {
                tab.update(cx, |tab, cx| {
                    let previous = tab.session.finished();
                    assert!(!tab.session.closing());
                    assert_ne!(tab.session.is_lite(), lite);
                    tab.switch_mode(&id, lite, Some(login), tab.switch_script(), window, cx)
                        .unwrap();
                    previous
                })
            })
            .unwrap()
        };
        let draw = |cx: &mut gpui::TestAppContext| {
            // No game assets are loaded from the web. Present the bundled loader.
            tab.update(cx, |tab, cx| {
                assert!(!tab.session.is_lite());
                tab.loading = super::super::Loading::Done;
                cx.notify();
            });
            until(cx, |cx| tab.read_with(cx, |tab, _| tab.pointer_ready()));
        };
        draw(cx);
        let regular = switch(
            true,
            LastLogin {
                credentials: hero.credentials(),
                server: "Twilly".into(),
            },
            cx,
        );
        until(cx, |cx| tab.read_with(cx, |tab, _| tab.online()));
        assert!(regular.has_changed().is_err());
        let login = tab
            .read_with(cx, |tab, _| {
                assert!(tab.picture().is_none());
                tab.session.current_login()
            })
            .await
            .unwrap()
            .unwrap();
        let lite = switch(false, login, cx);
        draw(cx);
        assert!(lite.has_changed().is_err());
        server.await.unwrap();
        tab.update(cx, |tab, _| tab.session.stop());
    }

    #[gpui::test]
    async fn switching_to_lite_reconnects_and_restarts_only_the_current_job(
        cx: &mut gpui::TestAppContext,
    ) {
        switch_while_running(true, cx).await;
    }

    #[gpui::test]
    async fn switching_to_lite_reconnects_and_keeps_the_queue_paused_without_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        switch_while_running(false, cx).await;
    }

    async fn switch_while_running(restart: bool, cx: &mut gpui::TestAppContext) {
        use crate::domain::auth::LastLogin;
        let (game, folder, server) = offline_client(cx, &[]).await;
        let id = AccountId::of("Hero");
        let tab = held_tab(game, "Hero", online_as("Hero"), cx);
        let (first, next) = (folder.join("hunt.ts"), folder.join("next.ts"));
        std::fs::write(&first, FOREVER).unwrap();
        std::fs::write(&next, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.automation
                .update_scripts(|s| s.restart_after_reconnect = restart);
            tab.captured_login = tab.settings_account.clone();
            tab.queue_script(first.clone(), Values::new(), false, cx);
            tab.queue_script(next.clone(), Values::new(), false, cx);
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_some())
        });
        let expected = if restart {
            &["hunt.ts", "hunt.ts"][..]
        } else {
            &["hunt.ts"][..]
        };
        game.update(cx, |_, window, cx| {
            tab.update(cx, |tab, cx| {
                let mut login = account("Hero").credentials();
                login.password = "fixture".into();
                tab.switch_mode(
                    &id,
                    true,
                    Some(LastLogin {
                        credentials: login,
                        server: "Twilly".into(),
                    }),
                    tab.switch_script(),
                    window,
                    cx,
                )
                .unwrap();
                assert!(tab.session.is_lite());
                assert!(!tab.online());
            });
        })
        .unwrap();
        until(cx, |cx| {
            tab.read_with(cx, |tab, cx| {
                tab.online()
                    && tab.script.jobs.run().is_some() == restart
                    && started(tab, cx) == expected
                    && account_settings::get(&id, cx).options.lite
            })
        });
        assert_eq!(queued_scripts(&tab, cx), [first, next]);
        tab.update(cx, |tab, cx| {
            assert_eq!(tab.script.status().waiting, 1);
            assert_eq!(tab.script.status().playing, restart);
            assert_eq!(tab.switch_character(cx), Some(&id));
            tab.stop_script(cx);
        });
        idle(&tab, cx);
        tab.update(cx, |tab, _| tab.session.stop());
        server.await.unwrap();
    }

    #[gpui::test]
    async fn fleet_server_selection_distinguishes_preference_sign_in_and_switching(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::commands::{self, ServerSelection, ServerSelectionError};
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", ConnectionStatus::ChooseServer, cx);
        let player = observe_retreats(&tab, cx);
        let number = tab.read_with(cx, |tab, _| tab.tab_id().number());
        let connect = || ServerSelection::Connect {
            tab: number,
            server: "Twig".into(),
        };
        cx.update(|cx| {
            assert!(matches!(
                commands::select_server(connect(), cx),
                Err(ServerSelectionError::NoAccount)
            ));
            let id =
                AccountsStore::save_account(None, crate::accounts::Draft::of(&account("main")), cx)
                    .unwrap();
            commands::select_server(
                ServerSelection::Preference {
                    account: id.clone(),
                    server: Some("Artix".into()),
                },
                cx,
            )
            .unwrap();
            commands::select_server(connect(), cx).unwrap();
            assert_eq!(
                AccountsStore::read(cx)
                    .account(&id)
                    .unwrap()
                    .server
                    .as_deref(),
                Some("Artix")
            );
        });
        assert!(player.try_iter().any(
            |message| matches!(message, Msg::SignIn {server: Some(name), ..} if name == "Twig")
        ));
        tab.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
        cx.update(|cx| {
            cx.set_global(crate::fleet::servers::ServerDirectory::sample(vec![
                crate::net::sample_server("Twig", 42, 100, 20),
            ]));
            assert!(matches!(
                commands::select_server(
                    ServerSelection::Connect {
                        tab: number,
                        server: "Unknown".into()
                    },
                    cx
                ),
                Err(ServerSelectionError::UnknownServer)
            ));
            commands::select_server(connect(), cx).unwrap();
        });
        assert!(player.try_iter().any(|message| matches!(message, Msg::SignIn { credentials, server: Some(name) } if credentials.username == "main" && name == "Twig")));
        for status in [
            ConnectionStatus::Reconnecting(Recovery::Attempt { attempt: 1, of: 4 }),
            ConnectionStatus::Joining { server: None },
            ConnectionStatus::LoggingIn { attempt: 2, of: 4 },
        ] {
            tab.update(cx, |tab, cx| {
                tab.signed_in(status, cx);
            });
            cx.update(|cx| commands::select_server(connect(), cx))
                .unwrap();
            assert!(player.try_iter().any(
                |message| matches!(message, Msg::SignIn {server: Some(name), ..} if name == "Twig")
            ));
        }
        AccountsStore::flush(&mut cx.to_async()).await.unwrap();
        tab.update(cx, |tab, _| {
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false)
        });
        cx.update(|cx| commands::close_tab(number, cx)).unwrap();
        assert!(cx.read(|cx| TabRegistry::find(number, cx).is_none()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn replacing_stopping_or_closing_a_tab_withdraws_older_starts(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tabs::access::TabCommand;
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", ConnectionStatus::LoggedOut, cx);
        let number = tab.read_with(cx, |tab, _| tab.tab_id().number());
        for command in [
            TabCommand::ReplaceWith(with_no_inputs(folder.join("hunt.ts"))),
            TabCommand::Stop,
            TabCommand::Close,
        ] {
            cx.update(|cx| {
                let runs = PendingRuns::edit(cx);
                let accepted = runs.accept();
                let older = runs.start_accepted(&AccountId::of("main"), accepted);
                let handle = TabRegistry::find(number, cx).unwrap();
                assert!(handle.dispatch(command, cx).is_ok());
                assert!(!older.wanted());
            });
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn fleet_close_cancels_a_launch_waiting_for_its_window(cx: &mut gpui::TestAppContext) {
        use crate::{fleet::commands, tabs::setup::DispatchOutcome};
        let folder = init_client(cx);
        save_accounts(&["main"], cx);
        let id = AccountId::of("main");
        let opening = cx.update(|cx| {
            cx.global_mut::<TabRegistry>().detached = true;
            let opening = commands::launch_account(&id, Attention::Background, cx).unwrap();
            commands::close_account(&id, cx).unwrap().detach();
            opening
        });
        assert_eq!(opening.await, DispatchOutcome::Withdrawn);
        cx.run_until_parked();
        assert!(cx.read(|cx| Client::holding(&id, cx).is_none()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn fleet_stop_and_window_shutdown_cancel_only_their_accounts(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::commands;
        let (game, folder) = live_client(cx).await;
        held_tab(game, "main", online_as("main"), cx);
        let ids = ["main", "alt", "other"].map(AccountId::of);
        let [main, alt, other] = cx.update(|cx| {
            let runs = ids.each_ref().map(|id| {
                let pending = PendingRuns::edit(cx);
                let accepted = pending.accept();
                pending.start_accepted(id, accepted)
            });
            commands::stop_accounts(&ids[1..], cx);
            runs
        });
        assert!(main.wanted());
        assert!(!alt.wanted() && !other.wanted());
        game.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(!main.wanted());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn fleet_close_while_opening_a_window_withdraws_the_account_run(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::commands::{self, RunInputs, RunMode, ScriptRef, ScriptTarget};
        let folder = init_client(cx);
        save_accounts(&["main"], cx);
        let id = AccountId::of("main");
        let path = folder.join("daily.ts");
        std::fs::write(&path, QUICK).unwrap();
        let _close = cx.update(|cx| {
            cx.global_mut::<TabRegistry>().detached = true;
            cx.observe_new::<Client>(|_, _, cx| {
                commands::close_account(&AccountId::of("main"), cx)
                    .unwrap()
                    .detach();
            })
        });
        let result = commands::run_script(
            ScriptTarget::Account(id.clone(), Attention::Background),
            RunMode::Run,
            ScriptRef::Path(path),
            RunInputs::Current,
            &mut cx.to_async(),
        )
        .await;
        assert_eq!(result, Err(commands::TabRefusal::Gone));
        cx.run_until_parked();
        assert!(cx.read(|cx| Client::holding(&id, cx).is_none()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn viewers_hear_when_a_run_dropped_while_its_window_opened_has_landed(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::commands::{RunInputs, RunMode, ScriptRef, ScriptTarget, run_script};
        use futures::FutureExt as _;
        let folder = init_client(cx);
        save_accounts(&["main"], cx);
        let id = AccountId::of("main");
        let path = folder.join("daily.ts");
        std::fs::write(&path, QUICK).unwrap();
        let (waiting, opened) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let _subscriptions = cx.update(|cx| {
            cx.global_mut::<TabRegistry>().detached = true;
            let (id, waiting, opened) = (id.clone(), waiting.clone(), opened.clone());
            [
                cx.observe_global::<PendingRuns>(move |cx| {
                    waiting.set(PendingRuns::pending_script(&id, cx).is_some())
                }),
                cx.observe_new::<Client>(move |_, _, _| opened.set(true)),
            ]
        });
        let mut app = cx.to_async();
        let mut run = Box::pin(run_script(
            ScriptTarget::Account(id.clone(), Attention::Background),
            RunMode::Run,
            ScriptRef::Path(path),
            RunInputs::Current,
            &mut app,
        ));
        while !opened.get() {
            assert!(run.as_mut().now_or_never().is_none());
            cx.executor().tick();
        }
        assert!(waiting.get());
        drop(run);
        cx.run_until_parked();
        assert!(cx.read(|cx| Client::holding(&id, cx).is_some()));
        assert!(!waiting.get());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn fleet_commands_launch_and_close_a_saved_account_and_keep_one_off_inputs(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::commands::{self, RunInputs, RunMode, ScriptTarget};
        let (game, folder) = live_client(cx).await;
        cx.update(|cx| cx.global_mut::<TabRegistry>().detached = true);
        save_accounts(&["main"], cx);
        let id = AccountId::of("main");
        AccountsStore::flush(&mut cx.to_async()).await.unwrap();
        let entry = folder.join("hunt.ts");
        std::fs::write(
            &entry,
            r#"export const inputs = {kills: {type:"number", label:"Kills"}};
            export default function* () {}"#,
        )
        .unwrap();
        use futures::FutureExt as _;
        let target = || ScriptTarget::Account(id.clone(), Attention::Background);
        assert!(matches!(
            cx.update(|cx| commands::restart_script(target(), cx)),
            Err(commands::TabRefusal::NotNow)
        ));
        let pending = || {
            let mut app = cx.to_async();
            let script = commands::ScriptRef::Path(entry.clone());
            let target = target();
            async move {
                commands::run_script(
                    target,
                    RunMode::Run,
                    script,
                    RunInputs::Overrides(kills(1)),
                    &mut app,
                )
                .await
            }
        };
        let mut cancelled = std::pin::pin!(pending());
        assert!(cancelled.as_mut().now_or_never().is_none());
        cx.update(|cx| commands::close_account(&id, cx))
            .unwrap()
            .await;
        assert_eq!(cancelled.await, Err(commands::TabRefusal::Stale));
        let mut older = std::pin::pin!(pending());
        assert!(older.as_mut().now_or_never().is_none());
        commands::run_script(
            ScriptTarget::Account(id.clone(), Attention::Background),
            RunMode::Run,
            commands::ScriptRef::Path(entry.clone()),
            RunInputs::Overrides(kills(7)),
            &mut cx.to_async(),
        )
        .await
        .unwrap();
        assert_eq!(older.await, Err(commands::TabRefusal::Stale));
        cx.run_until_parked();
        game.read_with(cx, |client, cx| {
            let tab = &client.sessions()[client.session_of(&id, cx).unwrap()].view;
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries[0].script, entry);
            assert_eq!(entries[0].values, Some(kills(7).into()));
        })
        .unwrap();
        cx.update(|cx| commands::close_account(&id, cx))
            .unwrap()
            .await;
        assert!(cx.read(|cx| Client::holding(&id, cx).is_none()));
        cx.update(|cx| commands::launch_account(&id, Attention::Background, cx))
            .unwrap()
            .await;
        cx.run_until_parked();
        assert!(cx.read(|cx| Client::holding(&id, cx).is_some()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn fleet_dialogs_update_without_waiting_for_a_tab_status_change(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            fleet::{commands, view::FleetView},
            scripting::{Dialog, DialogRequest},
            tabs::dialogs::DialogReply,
        };
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        cx.update(|cx| {
            AccountsStore::save_account(None, crate::accounts::Draft::of(&account("main")), cx)
                .unwrap();
            crate::remote::attach(cx);
        });
        cx.run_until_parked();
        let view = cx.update(FleetView::lease);
        let (send, messages) = async_channel::unbounded();
        tab.update(cx, |tab, cx| {
            tab.start_dialogs(folder.join("daily.ts"), messages, cx)
        });
        let mut answers = vec![];
        for id in 1..=2 {
            let (dialog, answer) = Dialog::test(
                id,
                DialogRequest::Prompt {
                    message: id.to_string(),
                    title: None,
                    default: None,
                    placeholder: None,
                },
            );
            send.try_send(ToDialogs::Open(dialog)).unwrap();
            answers.push(answer);
        }
        cx.run_until_parked();
        let read = |cx: &gpui::TestAppContext| {
            view.read_with(cx, |view, _| view.snapshot().tabs[0].clone())
        };
        let first = read(cx);
        cx.executor().advance_clock(Duration::from_millis(100));
        let snapshot = cx.read(crate::remote::published);
        assert_eq!(snapshot["tabs"], json!([]));
        let linked = &snapshot["accounts"][0];
        assert_eq!(linked["id"], "main");
        assert_eq!(linked["tabId"], first.id.number());
        assert!(linked.get("password").is_none());
        assert_eq!(linked["blocker"]["label"], "Script prompt");
        assert_eq!(
            linked["blocker"]["dialogId"],
            first.active_dialog.as_ref().unwrap().reply_id.0
        );
        assert_eq!(linked["blocker"]["request"]["op"], "prompt");
        assert_eq!(linked["blocker"]["request"]["message"], "1");
        assert!(offers(linked, "reply_dialog"));
        let number = first.id.number();
        tab.update(cx, |tab, cx| tab.changed(cx));
        let refreshed = read(cx);
        assert_ne!(refreshed.controls.revision, first.controls.revision);
        assert!(std::sync::Arc::ptr_eq(
            first.active_dialog.as_ref().unwrap(),
            refreshed.active_dialog.as_ref().unwrap()
        ));
        let id = first.active_dialog.unwrap().reply_id;
        cx.update(|cx| {
            assert!(
                commands::reply_dialog(number, id, DialogReply::Accept { text: None }, cx).is_err()
            );
            commands::reply_dialog(
                number,
                id,
                DialogReply::Accept {
                    text: Some("first".into()),
                },
                cx,
            )
        })
        .unwrap();
        assert_eq!(answers[0](), Some(json!("first")));
        let next = read(cx).active_dialog.unwrap().reply_id;
        assert_ne!(next, id);
        cx.update(|cx| {
            assert!(commands::reply_dialog(number, id, DialogReply::Cancel, cx).is_err());
            commands::reply_dialog(number, next, DialogReply::Cancel, cx).unwrap();
        });
        assert_eq!(answers[1](), Some(json!(null)));
        assert!(read(cx).active_dialog.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn fleet_queue_commands_follow_visible_indices_and_preserve_the_current_job(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::{commands, view::FleetView};
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let _player = observe_retreats(&tab, cx);
        let view = cx.update(FleetView::lease);
        let read = |cx: &gpui::TestAppContext| {
            view.read_with(cx, |view, _| view.snapshot().tabs[0].clone())
        };
        let number = read(cx).id.number();
        assert!(!read(cx).queue_paused);
        use commands::{RunInputs, RunMode, ScriptRef, ScriptTarget};
        save_accounts(&["main"], cx);
        let id = AccountId::of("main");
        let add = async |name: &str, target, cx: &mut gpui::TestAppContext| {
            let path = folder.join(name);
            std::fs::write(&path, "export default function* () {}").unwrap();
            commands::run_script(
                target,
                RunMode::Enqueue,
                ScriptRef::Path(path),
                RunInputs::Current,
                &mut cx.to_async(),
            )
            .await
            .unwrap();
        };
        let account = || ScriptTarget::Account(id.clone(), Attention::Background);
        assert!(matches!(
            cx.update(|cx| commands::restart_script(account(), cx)),
            Err(commands::TabRefusal::NotNow)
        ));
        add("a.ts", ScriptTarget::Tab(number), cx).await;
        add("b.ts", account(), cx).await;
        add("c.ts", ScriptTarget::Tab(number), cx).await;
        let paused = read(cx);
        tab.update(cx, |tab, cx| tab.changed(cx));
        let refreshed = read(cx);
        assert_ne!(paused.controls.revision, refreshed.controls.revision);
        assert!(std::sync::Arc::ptr_eq(&paused.queue, &refreshed.queue));
        assert!(read(cx).queue_paused);
        cx.update(|cx| commands::resume_queue(number, cx).unwrap());
        let running = read(cx);
        assert!(!running.queue_paused);
        let [a, b, c] = &*running.queue else { panic!() };
        let web = tab.read_with(cx, crate::remote::sent);
        let waiting = web["queue"]["waiting"].as_array().unwrap();
        assert_eq!(waiting.len(), 2);
        assert_eq!(
            waiting[0],
            json!({ "id": b.id, "index": 1, "scriptId": null, "name": "b.ts" })
        );
        assert_eq!(waiting[1]["id"], json!(c.id));
        assert!(!web.to_string().contains(folder.to_str().unwrap()));
        cx.update(|cx| commands::pause_queue(number, cx).unwrap());
        add("d.ts", account(), cx).await;
        cx.update(|cx| {
            assert!(commands::move_queued(number, b.id, 0, cx).is_err());
            commands::move_queued(number, b.id, 2, cx).unwrap();
        });
        assert_eq!(read(cx).queue[1].id, c.id);
        cx.update(|cx| {
            commands::remove_queued(number, c.id, cx).unwrap();
        });
        let paused = read(cx);
        assert!(paused.queue_paused);
        assert_eq!(paused.queue[0].id, a.id);
        assert_eq!(paused.queue[1].id, b.id);
        assert_eq!(paused.queue[2].script, folder.join("d.ts"));
        cx.update(|cx| {
            commands::resume_queue(number, cx).unwrap();
            commands::skip_current(number, cx).unwrap();
            commands::clear_queue(number, cx).unwrap();
        });
        let after = read(cx);
        assert_eq!(after.queue.len(), 1);
        assert_eq!(after.queue[0].id, b.id);
        cx.update(|cx| commands::pause_queue(number, cx).unwrap());
        assert!(read(cx).queue_paused);
        cx.update(|cx| commands::resume_queue(number, cx).unwrap());
        assert!(!read(cx).queue_paused);
        cx.update(|cx| commands::skip_current(number, cx).unwrap());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn an_attached_dashboard_coalesces_login_changes_and_removes_closed_tabs(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", ConnectionStatus::LoggedOut, cx);
        cx.update(crate::remote::attach);
        cx.run_until_parked();
        let first = cx.read(crate::remote::published);
        assert_eq!(first["tabs"][0]["login"], "loggedOut");

        let advance = |ms, cx: &mut gpui::TestAppContext| {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(ms));
            cx.run_until_parked();
            cx.read(crate::remote::published)
        };
        tab.update(cx, |tab, cx| {
            tab.signed_in(ConnectionStatus::LoggingIn { attempt: 1, of: 3 }, cx)
        });
        assert_eq!(advance(50, cx), first);
        tab.update(cx, |tab, cx| {
            tab.signed_in(ConnectionStatus::ChooseServer, cx)
        });
        assert_eq!(advance(49, cx), first);
        let next = advance(1, cx);
        assert_eq!(next["revision"], first["revision"].as_u64().unwrap() + 1);
        assert_eq!(next["tabs"][0]["login"], "chooseServer");

        game.update(cx, |client, window, cx| {
            client.close_account(&AccountId::of("main"), window, cx);
        })
        .unwrap();
        assert_eq!(advance(100, cx)["tabs"], json!([]));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn waits_for_a_launch(
        game: gpui::WindowHandle<client::Client>,
        tab: &Entity<PlayerView>,
        cx: &mut gpui::TestAppContext,
    ) -> bool {
        let account = tab.read_with(cx, |tab, _| tab.account_id()).unwrap();
        game.read_with(cx, |client, _| client.waiting(&account).is_some())
            .unwrap()
    }

    fn answered(
        mut sent: crate::remote::Sent,
        cx: &mut gpui::TestAppContext,
    ) -> Result<(), String> {
        let mut reply = None;
        until(cx, |_| {
            reply = reply.take().or_else(|| sent.reply());
            reply.is_some()
        });
        reply.unwrap()
    }

    fn blocked_list(tab: &Entity<PlayerView>, script: &Path, cx: &mut gpui::TestAppContext) {
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(script.to_owned(), Values::new());
                queue.set_values(id, None);
                queue.play();
            });
        });
    }

    fn confirm_close(window: &mut gpui::VisualTestContext) {
        crate::test_support::press(window, "tab enter");
    }

    #[gpui::test]
    async fn closing_a_tab_stops_the_run_before_returning_home(cx: &mut gpui::TestAppContext) {
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let player = observe_retreats(&tab, cx);
        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(script.clone()), cx)
        });
        walks(&player).pop().unwrap().try_send(Ok(true)).unwrap();
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.status().live)
        });
        let mut window = gpui::VisualTestContext::from_window(game.into(), cx);
        window.dispatch_action(client::CloseSession);
        window.simulate_keystrokes("escape");
        assert!(tab.read_with(cx, |tab, _| tab.watched_run().is_some()));
        assert!(walks(&player).is_empty());

        window.dispatch_action(client::CloseSession);
        confirm_close(&mut window);
        assert!(tab.read_with(cx, |tab, _| tab.watched_run().is_none()));
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| !tab.script.status().live)
        });
        let [home] = walks(&player).try_into().unwrap();
        assert!(tab.read_with(cx, |tab, _| tab.player_running()));
        cx.dispatch_action(game.into(), client::CloseSession);
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
        assert!(walks(&player).is_empty());
        home.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        assert!(!tab.read_with(cx, |tab, _| tab.player_running()));
        assert_eq!(cx.update(|cx| TabRegistry::open_tabs(cx)), 0);
        assert!(cx.windows().contains(&game.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_a_window_without_confirmation_retreats_in_parallel(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let mut window = gpui::VisualTestContext::from_window(game.into(), cx);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        let other = held_tab(game, "other", online_as("other"), cx);
        let offline = held_tab(
            game,
            "offline",
            ConnectionStatus::Disconnected(Relogin::Off),
            cx,
        );
        let running = observe_retreats(&main, cx);
        let idle = observe_retreats(&alt, cx);
        let disconnected = observe_retreats(&offline, cx);
        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        main.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
        walks(&running).pop().unwrap().try_send(Ok(true)).unwrap();
        until(cx, |cx| {
            main.read_with(cx, |tab, _| tab.script.status().live)
        });
        cx.update(|cx| crate::settings::set_confirm_close(false, cx));
        assert!(!window.simulate_close());
        assert!(!window.simulate_close());
        until(cx, |cx| {
            main.read_with(cx, |tab, _| !tab.script.status().live)
        });
        let [first] = walks(&running).try_into().unwrap();
        let [second] = walks(&idle).try_into().unwrap();
        assert!(walks(&disconnected).is_empty());
        assert!(!other.read_with(cx, |tab, _| tab.player_running()));
        first.try_send(Ok(false)).unwrap();
        cx.run_until_parked();
        assert!(!main.read_with(cx, |tab, _| tab.player_running()));
        assert!(cx.windows().contains(&game.into()));
        assert!(
            cx.update(|cx| Client::holding(&AccountId::of("alt"), cx))
                .is_none()
        );
        let home = Home::Shared;
        let next = cx
            .update(|cx| Client::open(home, false, Attention::Background, cx))
            .await
            .unwrap();
        assert_ne!(next, game);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert!(!cx.windows().contains(&game.into()));
        assert!(second.is_closed());
        assert!(cx.windows().contains(&next.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_an_account_finishes_an_existing_walk_without_launching(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let other = held_tab(game, "alt", online_as("alt"), cx);
        let player = observe_retreats(&tab, cx);
        tab.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(folder.join("hunt.ts")), cx)
        });
        let [home] = walks(&player).try_into().unwrap();
        game.update(cx, |client, window, cx| {
            client.close_account(&AccountId::of("main"), window, cx);
            client.close_account(&AccountId::of("alt"), window, cx);
        })
        .unwrap();
        assert!(!other.read_with(cx, |tab, _| tab.player_running()));
        assert!(walks(&player).is_empty());
        home.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| TabRegistry::open_tabs(cx)), 0);
        assert!(!tab.read_with(cx, |tab, _| tab.player_running()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_idle_accounts_finishes_when_the_player_cannot_return_home(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        for name in ["offline", "failed", "refused"] {
            let tab = held_tab(game, name, online_as(name), cx);
            let player = observe_retreats(&tab, cx);
            game.update(cx, |client, window, cx| {
                client.close_account(&AccountId::of(name), window, cx);
            })
            .unwrap();
            let [home] = walks(&player).try_into().unwrap();
            match name {
                "offline" => tab.update(cx, |tab, cx| {
                    tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx)
                }),
                "failed" => tab.update(cx, |tab, cx| {
                    tab.player_failed("Renderer failed".into(), cx)
                }),
                _ => home.try_send(Err(BridgeError::Stopped)).unwrap(),
            }
            cx.run_until_parked();
            assert_eq!(cx.update(|cx| TabRegistry::open_tabs(cx)), 0, "{name}");
            assert!(home.is_closed());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_a_window_asks_once_for_scripts_in_background_tabs(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let mut window = gpui::VisualTestContext::from_window(game.into(), cx);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        assert!(window.simulate_close());

        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        alt.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(script.clone()), cx)
        });
        until(cx, |cx| {
            alt.read_with(cx, |tab, _| tab.script.status().live)
        });
        assert!(!window.simulate_close());
        window.run_until_parked();
        window.simulate_keystrokes("escape");
        assert!(alt.read_with(cx, |tab, _| tab.script.status().live));
        cx.update(|cx| crate::settings::set_confirm_close(false, cx));
        assert!(window.simulate_close());
        cx.update(|cx| crate::settings::set_confirm_close(true, cx));

        main.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
        until(cx, |cx| {
            main.read_with(cx, |tab, _| tab.script.status().live)
        });
        let idle = held_tab(game, "idle", online_as("idle"), cx);
        let player = observe_retreats(&idle, cx);
        assert!(!window.simulate_close());
        assert!(!window.simulate_close());
        window.run_until_parked();
        assert!(walks(&player).is_empty());
        confirm_close(&mut window);
        let [home] = walks(&player).try_into().unwrap();
        assert!(cx.windows().contains(&game.into()));
        drop(home);
        cx.run_until_parked();
        assert!(!cx.windows().contains(&game.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    #[ignore = "needs scripts/build-skua"]
    async fn the_dashboard_checks_a_skua_script_before_reading_its_options(
        cx: &mut gpui::TestAppContext,
    ) {
        if !crate::test_support::in_own_process() {
            return;
        }
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let scripts = skua_scripts(&folder);
        let hunt = scripts.join("Hunt.cs");
        let reads = folder.join("reads");
        let source = format!(
            r#"public class Hunt {{
    public Hunt() {{ File.AppendAllText(@"{}", "x"); }}
    public void ScriptMain(IScriptInterface bot) {{}}
}}"#,
            reads.display()
        );
        std::fs::write(&hunt, "").unwrap();
        let sent = cx.update(|cx| {
            let sent = crate::remote::send(&tab, "run", Some(&hunt), cx);
            std::fs::write(&hunt, source).unwrap();
            sent
        });
        assert_eq!(answered(sent, cx), Err("Script".into()));
        assert!(!reads.exists());
        let sent = cx.update(|cx| crate::remote::send(&tab, "run", Some(&hunt), cx));
        assert_eq!(answered(sent, cx), Ok(()));
        assert!(reads.exists());
        tab.update(cx, |tab, cx| tab.stop_script(cx));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn player_failure_during_dashboard_preflight_refuses_the_run(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        let sent = cx.update(|cx| {
            let sent = crate::remote::send(&tab, "run", Some(&hunt), cx);
            tab.read(cx).session.exit.fail("Renderer failed");
            sent
        });
        assert_eq!(answered(sent, cx), Err("NotNow".into()));
        tab.read_with(cx, |tab, cx| {
            assert_eq!(
                crate::remote::sent(tab, cx)["actions"],
                serde_json::json!(["close"])
            );
            assert!(matches!(
                tab.summary(cx).login,
                crate::tabs::presence::Login::Broken(_)
            ));
            assert!(tab.script.jobs.run().is_none());
            assert!(logged(tab, cx).is_empty());
        });
        let waiting = held_tab(
            game,
            "alt",
            ConnectionStatus::Disconnected(Relogin::Off),
            cx,
        );
        waiting.update(cx, |tab, cx| {
            tab.queue_script(folder.join("farm.ts"), Values::new(), false, cx);
            assert!(tab.signed_out() && tab.can_stop());
            tab.session.exit.fail("Player stopped");
            assert_eq!(
                crate::remote::sent(tab, cx)["actions"],
                serde_json::json!(["close"])
            );
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_dashboards_run_does_what_the_scripts_windows_run_does(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        let tabs = ["main", "alt"].map(|name| {
            let tab = held_tab(game, name, online_as(name), cx);
            blocked_list(&tab, &kills, cx);
            tab
        });
        let [main, alt] = &tabs;

        main.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(forever.clone()), cx);
        });
        let sent = cx.update(|cx| crate::remote::send(alt, "run", Some(&forever), cx));
        assert_eq!(answered(sent, cx), Ok(()));
        until(cx, |cx| {
            let runs = |tab: &Entity<PlayerView>| tab.read_with(cx, |tab, _| tab.watched_run());
            tabs.iter().all(|tab| runs(tab).is_some())
        });
        let state = |tab: &Entity<PlayerView>, cx: &mut gpui::TestAppContext| {
            tab.read_with(cx, |tab, cx| {
                let list = tab.script.status();
                (shown(tab, cx), list.playing, list.waiting)
            })
        };
        let running = Some(("forever.ts".into(), ScriptPhase::Running));
        assert_eq!(state(main, cx), (running.clone(), true, 1), "the window");
        assert_eq!(state(alt, cx), (running, true, 1), "the dashboard");

        for tab in &tabs {
            tab.update(cx, |tab, cx| tab.stop_script(cx));
            idle(tab, cx);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_dashboards_replace_does_what_replacing_in_the_game_window_does(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        let other = folder.join("other.ts");
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        std::fs::write(&other, FOREVER).unwrap();
        let tabs = ["main", "alt"].map(|name| {
            let tab = held_tab(game, name, online_as(name), cx);
            blocked_list(&tab, &kills, cx);
            tab.update(cx, |tab, cx| {
                tab.start_script(with_no_inputs(forever.clone()), cx);
            });
            tab
        });
        let [main, alt] = &tabs;
        let state = |tab: &Entity<PlayerView>, cx: &mut gpui::TestAppContext| {
            tab.read_with(cx, |tab, cx| {
                let list = tab.script.status();
                (shown(tab, cx), list.playing, list.waiting)
            })
        };
        let running = |name: &str| Some((name.to_owned(), ScriptPhase::Running));
        until(cx, |cx| {
            let ready = (running("forever.ts"), true, 1);
            state(main, cx) == ready && state(alt, cx) == ready
        });

        main.update(cx, |tab, cx| tab.load_script(other.clone(), true, cx));
        let sent = cx.update(|cx| crate::remote::send(alt, "replace", Some(&other), cx));
        assert_eq!(answered(sent, cx), Ok(()));
        until(cx, |cx| state(main, cx).0 == running("other.ts"));
        until(cx, |cx| state(alt, cx).0 == running("other.ts"));
        assert_eq!(state(main, cx), (running("other.ts"), false, 1));
        assert_eq!(state(alt, cx), (running("other.ts"), false, 1));

        for tab in &tabs {
            tab.update(cx, |tab, cx| tab.stop_script(cx));
            idle(tab, cx);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_dashboard_offers_each_command_exactly_when_the_status_says_it_does_something(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        for online in [true, false] {
            tab.update(cx, |tab, cx| {
                let status = if online {
                    online_as("main")
                } else {
                    ConnectionStatus::Disconnected(Relogin::Off)
                };
                tab.signed_in(status, cx);
            });
            for phase in phases() {
                for (can_run, can_stop) in
                    [(true, true), (true, false), (false, true), (false, false)]
                {
                    tab.update(cx, |tab, cx| {
                        tab.script.jobs.publish_as(ScriptStatus {
                            can_run,
                            can_stop,
                            ..ScriptStatus::showing("/s/hunt.ts", phase.clone(), None)
                        });
                        let dashboard = crate::remote::sent(tab, cx);
                        let offered = ["run", "replace", "stop", "login"]
                            .map(|action| offers(&dashboard, action));
                        let does_something =
                            [online && can_run, online && !can_run, can_stop, !online];
                        assert_eq!(
                            offered, does_something,
                            "{phase:?} {can_run} {can_stop} {online}"
                        );
                    });
                }
            }
        }
    }

    fn save_accounts(usernames: &[&str], cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            for name in usernames {
                AccountsStore::save_account(None, crate::accounts::Draft::of(&account(name)), cx)
                    .unwrap();
            }
        });
    }

    fn save_setup(members: &[&str], scripts: &[&Path], cx: &mut gpui::TestAppContext) -> SetupId {
        let fill = |setup: &mut Setup| {
            setup.members = members.iter().map(|name| AccountId::of(name)).collect();
            setup.queue = scripts.iter().copied().map(Step::of).collect();
        };
        cx.update(|cx| {
            let name = format!("Setup {}", AccountsStore::read(cx).setups().len());
            let (id, _) = AccountsStore::save_setup(None, &name, fill, cx).unwrap();
            id
        })
    }

    async fn start_setup(
        id: SetupId,
        conflicts: Conflicts,
        cx: &mut gpui::TestAppContext,
    ) -> Result<(), Vec<String>> {
        use crate::fleet::commands::{SavedSetup, SetupLaunchRequest, Unstarted, start_setup};
        let request = SetupLaunchRequest {
            setup: SavedSetup::Id(id),
            conflicts,
            attention: Attention::Background,
        };
        match start_setup(request, |_| true, &mut cx.to_async()).await {
            Ok(reached) => {
                assert_eq!(reached.await, DispatchOutcome::Reached);
                Ok(())
            }
            Err(Unstarted::Conflicts(busy)) => Err(busy.names()),
            Err(_) => panic!("the setup didn't start"),
        }
    }

    fn check_setup(
        id: SetupId,
        conflicts: Conflicts,
        cx: &mut gpui::TestAppContext,
    ) -> gpui::Task<DispatchOutcome> {
        use crate::fleet::commands::{SavedSetup, SetupLaunchRequest, start_setup};
        let latest = |cx: &App| PendingRuns::pending_script(&AccountId::of("main"), cx);
        let earlier = cx.read(latest);
        let started = cx.update(|cx| {
            cx.spawn(async move |cx| {
                let request = SetupLaunchRequest {
                    setup: SavedSetup::Id(id),
                    conflicts,
                    attention: Attention::Background,
                };
                let started = start_setup(request, |_| true, cx).await;
                started.ok().expect("the setup starts").await
            })
        });
        while cx.read(latest) == earlier {
            assert!(cx.executor().tick());
        }
        started
    }

    fn stop_setup(id: SetupId, cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let setup = AccountsStore::read(cx).setup(id).unwrap().clone();
            crate::fleet::commands::stop_setup(&setup, cx);
        });
    }

    fn at_work(id: SetupId, cx: &mut gpui::TestAppContext) -> StoppableMembers {
        cx.read(|cx| {
            let members = AccountsStore::read(cx).setup(id).unwrap().members.clone();
            let presences = TabRegistry::presences(members, cx);
            stoppable(
                presences
                    .iter()
                    .map(|(id, presence)| (id.clone(), presence)),
                cx,
            )
        })
    }

    fn idle(tab: &Entity<PlayerView>, cx: &mut gpui::TestAppContext) {
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
    }

    fn queued_scripts(tab: &Entity<PlayerView>, cx: &mut gpui::TestAppContext) -> Vec<PathBuf> {
        tab.read_with(cx, |tab, _| {
            let entries = tab.script.entries().into_iter();
            entries.map(|entry| entry.script).collect()
        })
    }

    fn started(tab: &PlayerView, cx: &App) -> Vec<String> {
        let lines = logged(tab, cx).into_iter();
        lines
            .filter_map(|line| Some(line.split_once(" started")?.0.to_owned()))
            .collect()
    }

    #[gpui::test]
    async fn a_setup_leaves_out_a_failed_player_and_stops_the_members_still_running(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main", "alt"], cx);
        let script = folder.join("hunt.ts");
        std::fs::write(&script, FOREVER).unwrap();
        let setup = save_setup(&["main", "alt"], &[&script], cx);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        start_setup(setup, Conflicts::Ask, cx).await.unwrap();
        assert_eq!(at_work(setup, cx).running.len(), 2);

        alt.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx);
            let log = tab.script_log.read(cx).page(None);
            assert_eq!(
                log.lines.last().unwrap().text,
                "hunt.ts stopped because the player failed"
            );
        });
        assert_eq!(at_work(setup, cx).all(), [AccountId::of("main")]);
        stop_setup(setup, cx);
        idle(&main, cx);
        assert!(at_work(setup, cx).is_empty());

        std::fs::write(&script, QUICK).unwrap();
        start_setup(setup, Conflicts::Ask, cx).await.unwrap();
        idle(&main, cx);
        cx.read(|cx| {
            assert_eq!(started(main.read(cx), cx).len(), 2);
            assert_eq!(started(alt.read(cx), cx).len(), 1);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_setup_runs_its_steps_in_order_and_leaves_its_member_done(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let [daily, boss] = ["daily.ts", "boss.ts"].map(|name| folder.join(name));
        std::fs::write(&daily, QUICK).unwrap();
        std::fs::write(&boss, QUICK).unwrap();
        let setup = save_setup(&["main"], &[&daily, &boss, &daily], cx);
        let tab = held_tab(game, "main", online_as("main"), cx);
        start_setup(setup, Conflicts::Ask, cx).await.unwrap();
        idle(&tab, cx);
        tab.read_with(cx, |tab, cx| {
            assert_eq!(started(tab, cx), ["daily.ts", "boss.ts", "daily.ts"]);
            assert_eq!(tab.summary(cx).standing(), Standing::Done);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_setup_waits_behind_a_running_script_unless_it_replaces_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let [manual, first, second] =
            ["manual.ts", "first.ts", "second.ts"].map(|name| folder.join(name));
        std::fs::write(&manual, FOREVER).unwrap();
        std::fs::write(&first, QUICK).unwrap();
        std::fs::write(&second, QUICK).unwrap();
        let setup = save_setup(&["main"], &[&first, &second], cx);
        let tab = held_tab(game, "main", online_as("main"), cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script(manual.clone(), Values::new(), false, cx)
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.watched_run().is_some())
        });
        let running = tab.read_with(cx, |tab, _| tab.watched_run());

        assert_eq!(
            start_setup(setup, Conflicts::Ask, cx).await,
            Err(vec![account("main").name])
        );
        start_setup(setup, Conflicts::Skip, cx).await.unwrap();
        assert_eq!(queued_scripts(&tab, cx), std::slice::from_ref(&manual));

        start_setup(setup, Conflicts::Enqueue, cx).await.unwrap();
        assert_eq!(
            queued_scripts(&tab, cx),
            [manual.clone(), first.clone(), second.clone()]
        );
        assert_eq!(tab.read_with(cx, |tab, _| tab.watched_run()), running);

        start_setup(setup, Conflicts::Replace, cx).await.unwrap();
        idle(&tab, cx);
        tab.read_with(cx, |tab, cx| {
            assert_eq!(started(tab, cx), ["manual.ts", "first.ts", "second.ts"]);
            assert_eq!(tab.script.status().waiting, 0);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_script_started_on_a_tab_outlives_an_older_setup_still_being_checked(
        cx: &mut gpui::TestAppContext,
    ) {
        type Start = fn(&mut PlayerView, PathBuf, &mut Context<PlayerView>);
        let starts: [(&str, Start); 4] = [
            ("Run", |tab, script, cx| {
                tab.start_script(with_no_inputs(script), cx)
            }),
            ("Load and start", |tab, script, cx| {
                tab.load_script(script, true, cx)
            }),
            ("Start", |tab, _, cx| tab.request_start(cx)),
            ("Try again", |tab, _, cx| tab.retry_script(cx)),
        ];
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main", "alt"], cx);
        let [manual, farm] = ["manual.ts", "farm.ts"].map(|name| folder.join(name));
        std::fs::write(&farm, QUICK).unwrap();
        let setup = save_setup(&["main", "alt"], &[&farm], cx);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        for (index, (name, start)) in starts.into_iter().enumerate() {
            std::fs::write(&manual, "Army.").unwrap();
            main.update(cx, |tab, cx| {
                tab.start_script(with_no_inputs(manual.clone()), cx)
            });
            until(cx, |cx| {
                main.read_with(cx, |tab, _| tab.script.status().can_retry)
            });
            std::fs::write(&manual, FOREVER).unwrap();

            let replace = check_setup(setup, Conflicts::Replace, cx);
            main.update(cx, |tab, cx| start(tab, manual.clone(), cx));
            assert_eq!(replace.await, DispatchOutcome::Reached);
            until(cx, |cx| {
                let farmed = alt.read_with(cx, |tab, cx| started(tab, cx).len());
                farmed == index + 1 && main.read_with(cx, |tab, _| tab.watched_run().is_some())
            });
            let scripts = main.read_with(cx, started);
            assert_eq!(scripts, vec!["manual.ts"; 2 * (index + 1)], "{name}");
            main.update(cx, |tab, cx| tab.stop_script(cx));
            idle(&main, cx);
            idle(&alt, cx);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn stale_inputs_leave_the_new_question_and_a_pending_setup_alone(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::fleet::commands::{
            self, RunInputs, RunMode, SavedSetup, ScriptRef, ScriptTarget, SetupLaunchRequest,
        };
        use futures::FutureExt as _;

        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let hunt = folder.join("hunt.ts");
        let farm = folder.join("farm.ts");
        std::fs::write(&hunt, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&farm, QUICK).unwrap();
        let setup = save_setup(&["main"], &[&farm], cx);
        let tab = held_tab(game, "main", online_as("main"), cx);
        let ask = |cx: &mut gpui::TestAppContext| {
            tab.update(cx, |tab, cx| tab.load_script(hunt.clone(), true, cx));
            cx.run_until_parked();
            tab.read_with(cx, |tab, _| tab.script.jobs.input_job().unwrap())
        };
        let previous = ask(cx);
        let current = ask(cx);
        let request = SetupLaunchRequest {
            setup: SavedSetup::Id(setup),
            conflicts: Conflicts::Replace,
            attention: Attention::Background,
        };
        let mut app = cx.to_async();
        let mut pending = std::pin::pin!(commands::start_setup(request, |_| true, &mut app));
        assert!(pending.as_mut().now_or_never().is_none());
        let number = tab.read_with(cx, |tab, _| tab.tab_id().number());
        let answer = commands::run_script(
            ScriptTarget::Tab(number),
            RunMode::AnswerInputs(previous),
            ScriptRef::Path(hunt),
            RunInputs::Overrides(kills(5)),
            &mut cx.to_async(),
        )
        .await;
        assert_eq!(answer, Err(commands::TabRefusal::NotNow));
        tab.read_with(cx, |tab, cx| {
            assert!(tab.asking_inputs(cx));
            assert_eq!(tab.script.jobs.input_job(), Some(current));
        });
        assert_eq!(pending.await.ok().unwrap().await, DispatchOutcome::Reached);
        idle(&tab, cx);
        assert_eq!(tab.read_with(cx, started), ["farm.ts"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_start_with_no_script_loaded_leaves_a_setup_being_checked_alone(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let farm = folder.join("farm.ts");
        std::fs::write(&farm, QUICK).unwrap();
        let setup = save_setup(&["main"], &[&farm], cx);
        let tab = held_tab(game, "main", online_as("main"), cx);
        let replace = check_setup(setup, Conflicts::Replace, cx);
        tab.update(cx, |tab, cx| tab.request_start(cx));
        assert_eq!(replace.await, DispatchOutcome::Reached);
        idle(&tab, cx);
        assert_eq!(tab.read_with(cx, started), ["farm.ts"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn scripts_queued_on_a_tab_outlive_an_older_replace_but_not_an_older_enqueue(
        cx: &mut gpui::TestAppContext,
    ) {
        type Edit = fn(&mut Queue, PathBuf);
        let edits: [(&str, bool, Edit, DispatchOutcome, &[&str]); 3] = [
            (
                "Add to queue",
                false,
                |queue, script| _ = queue.add(script, Values::new()),
                DispatchOutcome::Withdrawn,
                &["manual.ts", "after.ts"],
            ),
            (
                "Play",
                true,
                |queue, _| queue.play(),
                DispatchOutcome::Withdrawn,
                &["manual.ts", "after.ts"],
            ),
            (
                "Clear",
                true,
                |queue, _| queue.clear(),
                DispatchOutcome::Reached,
                &["farm.ts", "after.ts"],
            ),
        ];
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let [manual, farm, after] =
            ["manual.ts", "farm.ts", "after.ts"].map(|name| folder.join(name));
        for script in [&manual, &farm, &after] {
            std::fs::write(script, QUICK).unwrap();
        }
        let replacing = save_setup(&["main"], &[&farm], cx);
        let enqueuing = save_setup(&["main"], &[&after], cx);
        let tab = held_tab(game, "main", online_as("main"), cx);
        for (name, listed, edit, replaced, ran) in edits {
            let earlier = tab.read_with(cx, |tab, cx| started(tab, cx).len());
            if listed {
                tab.update(cx, |tab, cx| {
                    tab.edit_queue(cx, |queue| {
                        queue.add(manual.clone(), Values::new());
                    })
                });
            }
            let replace = check_setup(replacing, Conflicts::Replace, cx);
            let enqueue = check_setup(enqueuing, Conflicts::Enqueue, cx);
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, |queue| edit(queue, manual.clone()))
            });
            assert_eq!(replace.await, replaced, "{name}");
            assert_eq!(enqueue.await, DispatchOutcome::Reached, "{name}");
            idle(&tab, cx);
            let scripts = tab.read_with(cx, |tab, cx| started(tab, cx).split_off(earlier));
            assert_eq!(scripts, ran, "{name}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_replace_accepted_after_a_fleet_enqueue_clears_what_it_added(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            fleet::commands::{RunInputs, RunMode, ScriptRef, ScriptTarget, run_script},
            tabs::{jobs::ResolvedStep, setup::dispatch},
        };
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let [added, farm] = ["added.ts", "farm.ts"].map(|name| folder.join(name));
        std::fs::write(&added, QUICK).unwrap();
        std::fs::write(&farm, FOREVER).unwrap();
        let setup = save_setup(&["main"], &[&farm], cx);
        let main = AccountId::of("main");
        let tab = held_tab(game, "main", online_as("main"), cx);
        let enqueue = cx.update(|cx| {
            let target = ScriptTarget::Account(main.clone(), Attention::Background);
            let script = ScriptRef::Path(added.clone());
            cx.spawn(async move |cx| {
                run_script(target, RunMode::Enqueue, script, RunInputs::Current, cx).await
            })
        });
        while cx.read(|cx| PendingRuns::pending_script(&main, cx).is_none()) {
            assert!(cx.executor().tick());
        }
        let accepted = cx.update(|cx| PendingRuns::edit(cx).accept());
        assert_eq!(enqueue.await, Ok(()));
        assert_eq!(queued_scripts(&tab, cx), [added]);

        let replace = cx.update(|cx| {
            let setup = AccountsStore::read(cx).setup(setup).unwrap().clone();
            let step = ResolvedStep {
                script: farm.clone(),
                values: Default::default(),
                preset: None,
            };
            let attention = Attention::Background;
            let replace = Conflicts::Replace;
            dispatch(&setup, vec![step], replace, attention, accepted, cx)
        });
        let replace = replace.ok().expect("the setup starts");
        assert_eq!(replace.await, DispatchOutcome::Reached);
        assert_eq!(queued_scripts(&tab, cx), [farm]);
        tab.update(cx, |tab, cx| tab.stop_script(cx));
        idle(&tab, cx);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_setup_logs_in_a_signed_out_tab_with_the_inputs_it_started_with_until_it_is_stopped(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let script = folder.join("hunt.ts");
        std::fs::write(&script, format!("{KILLS}\n{FOREVER}")).unwrap();
        cx.update(|cx| script_inputs::save(&script, kills(5), cx));
        let setup = save_setup(&["main"], &[&script], cx);
        let tab = held_tab(game, "main", ConnectionStatus::LoggedOut, cx);
        start_setup(setup, Conflicts::Ask, cx).await.unwrap();
        cx.update(|cx| script_inputs::save(&script, kills(9), cx));
        assert!(waits_for_a_launch(game, &tab, cx));
        let values = tab.read_with(cx, |tab, _| tab.script.entries()[0].values.clone());
        assert_eq!(values, Some(kills(5).into()));

        stop_setup(setup, cx);
        assert!(!waits_for_a_launch(game, &tab, cx));
        assert!(!tab.read_with(cx, |tab, _| tab.script.status().playing));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn replacing_a_paused_step_after_its_preset_changed_runs_only_the_new_values(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        save_accounts(&["main"], cx);
        let script = folder.join("hunt.ts");
        std::fs::write(&script, format!("{KILLS}\n{FOREVER}")).unwrap();
        let tab = held_tab(game, "main", ConnectionStatus::LoggedOut, cx);
        let setup = save_setup(&["main"], &[&script], cx);
        let [first, second] = cx.update(|cx| {
            script_inputs::edit(&script, cx, |inputs| {
                inputs.create("First", kills(1));
                inputs.create("Second", kills(2));
            });
            let presets = &script_inputs::inputs(&script, cx).unwrap().presets;
            [presets[0].id, presets[1].id]
        });
        let choose = |preset, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                AccountsStore::edit_setup(setup, |setup| setup.queue[0].preset = Some(preset), cx)
            })
            .unwrap()
        };
        choose(first, cx);
        start_setup(setup, Conflicts::Ask, cx).await.unwrap();
        tab.update(cx, |tab, cx| {
            tab.stop_script(cx);
            tab.signed_in(online_as("main"), cx);
            assert!(!tab.script.status().playing);
            assert_eq!(tab.script.entries()[0].values, Some(kills(1).into()));
        });
        choose(second, cx);
        start_setup(setup, Conflicts::Replace, cx).await.unwrap();
        tab.update(cx, |tab, cx| {
            let entries = tab.script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].values, Some(kills(2).into()));
            assert!(entries[0].underway());
            assert_eq!(tab.script.jobs.preset(), Some(second));
            tab.stop_script(cx);
        });
        idle(&tab, cx);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_dashboards_stop_cancels_the_launch_the_managers_stop_cancels(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
        let accounts = ["first", "main", "alt"]
            .map(|name| json!({ "name": name, "username": name, "password": "hunter2" }));
        let saved = json!({ "version": 2, "accounts": accounts, "setups": [] });
        std::fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
        cx.update(crate::accounts::AccountsStore::reload);
        let tabs = ["main", "alt"].map(|name| {
            let tab = held_tab(game, name, online_as(name), cx);
            tab.update(cx, |tab, cx| {
                tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
                tab.queue_script(hunt.clone(), Values::default(), false, cx);
            });
            tab
        });
        game.update(cx, |client, window, cx| {
            client.launch(&account("first"), Attention::Background, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        game.update(cx, |client, window, cx| {
            for name in ["main", "alt"] {
                let request = JobRequest {
                    preset: None,
                    script: farm.clone(),
                    values: Default::default(),
                    replace: true,
                };
                client.run_script(&account(name), request, Attention::Background, window, cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
        let [main, alt] = &tabs;
        let state = |tab: &Entity<PlayerView>, cx: &mut gpui::TestAppContext| {
            let playing = tab.read_with(cx, |tab, _| tab.script.status().playing);
            (waits_for_a_launch(game, tab, cx), playing)
        };
        assert_eq!(state(main, cx), (true, true));
        assert_eq!(state(alt, cx), (true, true));

        game.update(cx, |client, _, cx| {
            client.stop_script(&AccountId::of("main"), cx)
        })
        .unwrap();
        let sent = cx.update(|cx| crate::remote::send(alt, "stop", None, cx));
        assert_eq!(answered(sent, cx), Ok(()));
        assert_eq!(state(main, cx), (false, false), "the Manager's Stop");
        assert_eq!(state(alt, cx), (false, false), "the dashboard's Stop");

        let unlinked = game.update(cx, |client, window, cx| {
            let tab = cx.new(|cx| PlayerView::detached(window, cx));
            client.hold(tab.clone(), window, cx);
            tab
        });
        let unlinked = unlinked.unwrap();
        unlinked.update(cx, |tab, cx| {
            tab.queue_script(hunt, Values::default(), false, cx);
        });
        let sent = cx.update(|cx| crate::remote::send(&unlinked, "stop", None, cx));
        assert_eq!(answered(sent, cx), Ok(()));
        assert!(!unlinked.read_with(cx, |tab, _| tab.script.status().playing));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn every_stop_cancels_a_signed_out_tabs_login_and_leaves_its_script_paused(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let hunt = folder.join("hunt.ts");
        let stops = ["bar", "window", "manager", "dashboard"];
        save_accounts(&["first", "untouched"], cx);
        save_accounts(&stops, cx);
        game.update(cx, |client, window, cx| {
            client.launch(&account("first"), Attention::Background, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        let signed_out_and_asked = |name: &str, cx: &mut gpui::TestAppContext| {
            let tab = held_tab(game, name, ConnectionStatus::Disconnected(Relogin::Off), cx);
            game.update(cx, |client, window, cx| {
                let request = JobRequest {
                    preset: None,
                    script: hunt.clone(),
                    values: Default::default(),
                    replace: false,
                };
                let attention = Attention::Background;
                client.run_script(&account(name), request, attention, window, cx);
            })
            .unwrap();
            tab
        };
        let [bar, window, manager, dashboard] = stops.map(|name| signed_out_and_asked(name, cx));
        let untouched = signed_out_and_asked("untouched", cx);
        let left = |tab: &Entity<PlayerView>, cx: &mut gpui::TestAppContext| {
            let waits = waits_for_a_launch(game, tab, cx);
            tab.read_with(cx, |tab, _| {
                let listed: Vec<_> = tab.script.entries().into_iter().map(|e| e.script).collect();
                let playing = tab.script.status().playing;
                (waits, tab.signed_out(), listed, playing)
            })
        };
        let asked = (true, true, vec![hunt.clone()], true);
        for tab in [&bar, &window, &manager, &dashboard, &untouched] {
            assert_eq!(left(tab, cx), asked);
        }

        bar.update(cx, |tab, cx| tab.toggle_script(cx));
        let client = game.entity(cx).unwrap();
        cx.update(|cx| {
            let pinned = super::super::ToolTarget::Pinned(window.entity_id());
            scripts::open(client, folder.clone(), folder.clone(), pinned, cx);
        });
        cx.run_until_parked();
        let scripts =
            cx.update(|cx| crate::windows::single_window::shown::<scripts::ScriptsWindow>(cx));
        let scripts = scripts.expect("the Scripts window opened");
        scripts
            .update(cx, |scripts, _, cx| scripts.stop(cx))
            .unwrap();
        cx.update(|cx| Client::stop_accounts(&[AccountId::of("manager")], cx));
        let sent = cx.update(|cx| crate::remote::send(&dashboard, "stop", None, cx));
        assert_eq!(answered(sent, cx), Ok(()));
        cx.run_until_parked();
        for _ in 0..=stops.len() {
            game.update(cx, |client, window, cx| client.take_turn(window, cx))
                .unwrap();
            cx.run_until_parked();
        }

        let stopped = (false, true, vec![hunt], false);
        assert_eq!(left(&bar, cx), stopped, "the game bar's Stop");
        assert_eq!(left(&window, cx), stopped, "the Scripts window's Stop");
        assert_eq!(left(&manager, cx), stopped, "the Manager's Stop");
        assert_eq!(left(&dashboard, cx), stopped, "the dashboard's Stop");
        let logged_in = untouched.read_with(cx, |tab, _| !tab.signed_out());
        assert!(logged_in, "a login nobody stopped takes its turn");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_manager_stops_a_queued_script_and_a_run_the_watchdog_is_restarting(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let kills = folder.join("kills.ts");
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        let stoppable = |tab: &PlayerView, cx: &App| {
            let manager = Presence::Open(tab.summary(cx));
            manager.running_or_queued().map(Path::to_path_buf)
        };
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(kills.clone(), Values::new());
                queue.set_values(id, None);
                queue.play();
            });
            let queued = readers(tab, cx);
            assert_eq!(queued.manager, "Needs you · kills.ts · Missing input");
            assert!(queued.stops);
            assert_eq!(stoppable(tab, cx), Some(kills));
            tab.stop_script(cx);
            assert_eq!(shown(tab, cx), None);
            assert_eq!(stoppable(tab, cx), None);

            tab.edit_queue(cx, Queue::clear);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, WatchdogAction::Restart), cx);
            let restarting = readers(tab, cx);
            assert!(restarting.manager.ends_with(" · Stopping"));
            assert!(restarting.stops);
            assert_eq!(stoppable(tab, cx), Some("hunt.ts".into()));
            tab.stop_script(cx);
            assert!(!readers(tab, cx).stops);
            assert_eq!(stoppable(tab, cx), None);
            tab.script_ended(Outcome::Stopped, cx);
            let stopped = Some(("hunt.ts".into(), ScriptPhase::Stopped));
            assert_eq!(shown(tab, cx), stopped, "the watchdog restarted it");
        });
    }

    #[gpui::test]
    fn a_manager_run_of_a_script_that_is_stopping_starts_it_once_the_stop_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        for (replace, runs) in [(false, 1), (true, 3)] {
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, Queue::clear);
                tab.queue_script(forever.clone(), Values::new(), false, cx);
            });
            settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
            tab.update(cx, |tab, cx| {
                assert_eq!(started(tab, cx).len(), runs);
                tab.stop_script(cx);
                let stopping = Some(("forever.ts".into(), ScriptPhase::Stopping));
                assert_eq!(shown(tab, cx), stopping);
                let manager = Presence::Open(tab.summary(cx));
                assert_eq!(manager.busy_with(), None, "the Manager skips the tab");
                tab.queue_script(forever.clone(), Values::new(), replace, cx);
                assert_eq!(
                    started(tab, cx).len(),
                    runs,
                    "it started before the stop ended"
                );
            });
            settle(&tab, cx, |tab, cx| {
                started(tab, cx).len() > runs && tab.script.jobs.run().is_some()
            });
            cx.run_until_parked();
            tab.update(cx, |tab, cx| {
                assert_eq!(started(tab, cx).len(), runs + 1, "replace: {replace}");
                let running = Some(("forever.ts".into(), ScriptPhase::Running));
                assert_eq!(shown(tab, cx), running);
                assert_eq!(tab.script.status().waiting, 0, "a second copy waits");
                let rows: Vec<bool> = tab
                    .script
                    .entries()
                    .iter()
                    .map(QueuedJob::underway)
                    .collect();
                assert_eq!(rows, [false, true], "the stopped run, then the new one");
            });
            end_runs(&tab, cx);
        }
    }

    #[gpui::test]
    fn the_manager_leaves_a_script_alone_while_the_tab_will_restart_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        let busy_with = |tab: &PlayerView, cx: &App| {
            let manager = Presence::Open(tab.summary(cx));
            manager.busy_with().map(Path::to_path_buf)
        };
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            let stopping = Some(("hunt.ts".into(), ScriptPhase::Stopping));
            assert_eq!(shown(tab, cx), stopping);
            assert_eq!(busy_with(tab, cx), Some("hunt.ts".into()));
            tab.script_ended(Outcome::Stopped, cx);
            let held = Some(("hunt.ts".into(), ScriptPhase::Held));
            assert_eq!(shown(tab, cx), held);
            assert_eq!(busy_with(tab, cx), Some("hunt.ts".into()));
            tab.stop_script(cx);
            assert_eq!(busy_with(tab, cx), None);
        });
    }

    const BROKEN: &str = "export default function* () {\n  throw new Error(\"bank is full\");\n}\n";

    #[gpui::test]
    fn restart_is_offered_only_after_a_failure_and_runs_the_script_again(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (quick, broken) = (folder.join("quick.ts"), folder.join("broken.ts"));
        let (forever, kills) = (folder.join("forever.ts"), folder.join("kills.ts"));
        std::fs::write(&quick, QUICK).unwrap();
        std::fs::write(&broken, BROKEN).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        let logged = |tab: &PlayerView, cx: &App, event: &str| {
            let lines = logged(tab, cx);
            lines.iter().filter(|line| line.starts_with(event)).count()
        };
        let restarts = |tab: &PlayerView| tab.script.status().can_retry;
        tab.update(cx, |tab, cx| {
            tab.load_script(quick.clone(), false, cx);
            assert!(!restarts(tab));
            tab.start_script(with_no_inputs(quick), cx);
        });
        settle(&tab, cx, |tab, cx| {
            logged(tab, cx, "quick.ts finished") == 1
        });
        tab.update(cx, |tab, cx| {
            assert!(!restarts(tab), "a finished script");
            tab.retry_script(cx);
            assert_eq!(logged(tab, cx, "quick.ts started"), 1, "it ran again");
            tab.start_script(with_no_inputs(forever), cx);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        end_runs(&tab, cx);
        tab.update(cx, |tab, cx| {
            assert!(!restarts(tab), "a stopped script");
            tab.retry_script(cx);
            assert_eq!(logged(tab, cx, "forever.ts started"), 1, "it ran again");
            tab.start_script(with_no_inputs(broken), cx);
        });
        settle(&tab, cx, |tab, cx| logged(tab, cx, "broken.ts failed") == 1);
        tab.update(cx, |tab, cx| {
            assert!(restarts(tab), "a failed script");
            tab.retry_script(cx);
        });
        settle(&tab, cx, |tab, cx| logged(tab, cx, "broken.ts failed") == 2);
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(kills, Values::new());
                queue.set_values(id, None);
                queue.play();
            });
            let queued = readers(tab, cx);
            assert_eq!(queued.manager, "Needs you · kills.ts · Missing input");
            assert!(queued.stops && !restarts(tab));
            tab.retry_script(cx);
            assert_eq!(logged(tab, cx, "broken.ts started"), 2, "it ran again");
        });
    }

    #[gpui::test]
    fn every_reader_shows_a_run_as_stopping_until_it_ends(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(forever, Values::new(), false, cx)
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        tab.update(cx, |tab, cx| {
            assert_eq!(readers(tab, cx).queue, [Some("Running".to_owned())]);
            tab.stop_script(cx);
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Running <1m · forever.ts · Stopping");
            assert_eq!(readers.manager, "Running <1m · forever.ts · Stopping");
            assert!(!readers.stops);
            assert_eq!(readers.header, Some(("Stopping forever.ts".into(), None)));
            assert_eq!(readers.bar, "Stopping forever.ts");
            assert_eq!(readers.queue, [Some("Stopping".to_owned())]);
            assert_eq!(readers.dashboard["script"]["phase"], "stopping");
            assert!(!offers_stop(&readers.dashboard));
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
    }

    #[gpui::test]
    fn the_bar_and_the_dashboard_offer_the_same_start_during_the_walk_after_a_stop(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(forever), cx));
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        end_runs(&tab, cx);
        let walk = walks(&player)
            .pop()
            .expect("the tab retreats after the run");
        let can_run = tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert!(!walk.is_closed(), "the player has arrived");
            assert_eq!(readers.sidebar, "Running <1m · forever.ts · Stopping");
            assert_eq!(readers.manager, "Running <1m · forever.ts · Stopping");
            assert!(!readers.stops);
            assert_eq!(readers.header, Some(("Stopping forever.ts".into(), None)));
            assert_eq!(readers.dashboard["script"]["phase"], "stopping");
            let can_run = tab.script.status().can_run;
            let bar = game_bar::script_control(tab, cx);
            let start = matches!(bar, game_bar::ScriptControl::Start(Some(_)));
            assert_eq!(start, can_run, "the game bar");
            assert_eq!(offers(&readers.dashboard, "run"), can_run);
            assert!(!offers_stop(&readers.dashboard));
            can_run
        });
        assert!(can_run, "a start is refused during the walk");
    }

    #[gpui::test]
    fn every_reader_shows_a_queued_script_held_for_a_reconnect_as_waiting_to_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(forever, Values::new(), false, cx)
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        tab.update(cx, |tab, cx| {
            tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx)
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
        tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert_eq!(
                readers.sidebar,
                "Needs you · forever.ts · Disconnected · Auto relogin is off"
            );
            assert_eq!(readers.manager, readers.sidebar);
            assert!(readers.stops);
            assert_eq!(readers.queue, [Some("Waiting to restart".to_owned())]);
            assert_eq!(
                readers.header,
                Some((
                    "forever.ts restarts after reconnecting".into(),
                    Some("forever.ts".into())
                ))
            );
            assert_eq!(readers.bar, "Stop forever.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "held");
            assert!(offers_stop(&readers.dashboard));
            tab.stop_script(cx);
        });
    }

    #[gpui::test]
    fn a_start_that_asks_for_its_inputs_is_not_published_as_running(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let kills = folder.join("kills.ts");
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        tab.update(cx, |tab, cx| tab.load_script(kills, true, cx));
        settle(&tab, cx, |tab, cx| tab.asking_inputs(cx));
        tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert_eq!(readers.roster, None);
            assert_eq!(readers.sidebar, "Needs you · kills.ts · Missing input");
            assert_eq!(
                readers.header,
                Some((
                    "kills.ts is waiting for you".into(),
                    Some("kills.ts".into())
                ))
            );
            assert_eq!(readers.bar, "Stop kills.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "needsInput");
            assert_eq!(readers.dashboard["blocker"]["label"], "Missing input");
        });
    }

    #[gpui::test]
    fn a_browser_is_offered_the_login_before_the_inputs_it_cannot_set_yet(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let kills = folder.join("kills.ts");
        std::fs::write(&kills, KILLS).unwrap();
        tab.update(cx, |tab, cx| tab.load_script(kills, true, cx));
        settle(&tab, cx, |tab, cx| tab.asking_inputs(cx));
        let failed = ConnectionStatus::Failed("wrong password".into());
        let cases = [
            (
                ConnectionStatus::Disconnected(Relogin::Off),
                "disconnected",
                "Disconnected",
                true,
            ),
            (
                ConnectionStatus::LoggedOut,
                "disconnected",
                "Not logged in",
                true,
            ),
            (failed, "loginFailed", "Login failed", true),
            (
                ConnectionStatus::ChooseServer,
                "chooseServer",
                "Choose server",
                false,
            ),
            (
                ConnectionStatus::Joining { server: None },
                "missingInput",
                "Missing input",
                false,
            ),
            (online_as("main"), "missingInput", "Missing input", false),
        ];
        for (status, kind, label, login) in cases {
            tab.update(cx, |tab, cx| {
                tab.signed_in(status, cx);
                let dashboard = readers(tab, cx).dashboard;
                assert_eq!(dashboard["script"]["phase"], "needsInput", "{label}");
                assert_eq!(dashboard["status"], "needsYou", "{label}");
                assert_eq!(
                    dashboard["blocker"],
                    json!({"kind": kind, "label": label}),
                    "{label}"
                );
                assert_eq!(offers(&dashboard, "login"), login, "{label}");
            });
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn every_reader_names_a_file_that_is_loaded_and_not_started(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let quick = folder.join("quick.ts");
        std::fs::write(&quick, QUICK).unwrap();
        tab.update(cx, |tab, cx| {
            tab.load_script(quick, false, cx);
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Idle · quick.ts");
            assert_eq!(readers.manager, readers.sidebar);
            assert!(!readers.stops);
            assert_eq!(readers.bar, "Run quick.ts");
            assert_eq!(readers.header, None);
            assert_eq!(readers.dashboard["script"]["name"], "quick.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "loaded");
            assert_eq!(readers.roster, None);
        });
    }
}
