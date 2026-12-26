use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use futures::future::join_all;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Role, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription,
    Task, Window, div, prelude::FluentBuilder as _, px, relative,
};
use mira_ui::{
    StyledExt as _, Theme, Tone, h_flex, nav,
    primitives::{
        Alert, Button, Dialog, Marquee, Scrollbar,
        button::{Size, Variant},
    },
    v_flex,
};
use uuid::Uuid;

use super::{
    Manager, Noted, Notice, RunPlan, Says, Scope, Topic, blocker, dotnet_refusal,
    overview::small,
    picker::{About, Picker, tag},
    plural,
    presets::{self, PresetMenu},
    refusal,
    schedule::loading,
    targets::{Candidate, Effect, Picks, Roster, Targets, all_stay, effects_line},
    view::{Fade, list_fade},
    with,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    fleet::{
        commands::{
            self, RunInputs, RunMode, ScriptInputsSnapshot, ScriptRef, ScriptTarget, TabRefusal,
        },
        view::FleetSnapshot,
    },
    packages,
    script_inputs::{self, Declared, Definition, Meta, Preset, ScriptInputStore, Values},
    tabs::{access::Accepted, launches::Attention, script_catalog::ScriptCatalog},
    windows::{
        inputs_form::{self, InputsForm, ScriptFile},
        redacted,
        script_form::{self, FieldDraft},
    },
};

const WIDTH: Pixels = px(960.0);
const WIDTH_FOR_ONE: Pixels = px(720.0);
const HEIGHT: Pixels = px(720.0);
const SCRIPTS: Pixels = px(260.0);
const DETAIL_MIN: Pixels = px(320.0);
pub(super) const ACCOUNTS: Pixels = px(280.0);
const PRESETS_MIN: Pixels = px(96.0);
const FOOTER_LINES: usize = 3;
const LOADING_DELAY: Duration = Duration::from_millis(300);
pub(super) const COMPILE_DELAY: Duration = Duration::from_millis(120);
const SCRIPT_UNREAD: &str = "Mira couldn't read this script";
const INPUTS_UNREAD: &str = "Inputs haven't loaded";

pub(super) enum RunRequest {
    All { shown: Vec<AccountId> },
    Accounts(Vec<AccountId>),
    Account(AccountId),
}

enum Choice {
    Waiting,
    Nothing,
    Script(Box<Chosen>),
}

pub(super) struct Chosen {
    script: PathBuf,
    about: About,
    preset: Option<Uuid>,
    read: Read,
    kept: Option<Fields>,
    supply: Supply,
    slow: bool,
    _reading: [Task<()>; 2],
}

enum Read {
    Pending,
    Ready(Option<Fields>),
    Unread,
    Broken(SharedString),
    Unreadable,
}

struct Fields {
    form: Entity<InputsForm>,
    start: Start,
    _edits: Subscription,
}

struct Start {
    values: Values,
    drafts: Vec<FieldDraft>,
    replaced: bool,
}

enum Supply {
    Blocked(SharedString),
    Stored(Option<Values>),
    Edited(Values),
}

pub(super) struct RunDialog {
    pub(super) open: bool,
    fade: Fade,
    pub(super) targets: Targets,
    pub(super) picker: Picker,
    choice: Choice,
    queueing: bool,
    pub(super) failures: HashMap<AccountId, &'static str>,
    detail_scroll: ScrollHandle,
    changes: Vec<Subscription>,
}

#[derive(PartialEq)]
struct Queued {
    script: PathBuf,
    preset: Option<Uuid>,
    inputs: RunInputs,
    picked: Option<HashSet<AccountId>>,
}

struct Outlook {
    count: usize,
    busy: bool,
    blocked: bool,
    already_running: bool,
    note: String,
    effects: HashMap<AccountId, Effect>,
}

impl Outlook {
    fn can_run(&self) -> bool {
        !self.blocked && !self.already_running
    }
}

pub(super) fn fitting(definition: &Definition, sources: &[&Values]) -> Values {
    definition
        .fields()
        .iter()
        .filter_map(|field| {
            let value = sources
                .iter()
                .filter_map(|values| values.get(&field.key))
                .find(|value| field.check(value).is_ok())?;
            Some((field.key.clone(), value.clone()))
        })
        .collect()
}

impl Start {
    fn of(definition: &Definition, values: Values) -> Self {
        Self {
            drafts: script_form::drafts(definition, &fitting(definition, &[&values])),
            replaced: definition.fields().iter().any(|field| {
                let value = values.get(&field.key);
                value.is_some_and(|value| field.check(value).is_err())
            }),
            values,
        }
    }
}

impl Fields {
    fn new(
        script: &Path,
        definition: Definition,
        stored: Values,
        last: Option<Self>,
        cx: &mut Context<Manager>,
    ) -> Self {
        let mut typed = Values::new();
        if let Some(last) = last {
            let form = last.form.read(cx);
            if form.current() && form.definition() == Some(&definition) {
                return last.follow(stored, cx);
            }
            typed = fitting(&definition, &[&form.touched_values()]);
        }
        let start = Start::of(&definition, stored);
        let values = fitting(&definition, &[&typed, &start.values]);
        let file = ScriptFile::new(script, None);
        let read = Ok(Declared {
            meta: Meta::default(),
            inputs: Ok(Some(definition)),
        });
        let form = cx.new(|cx| {
            let form = InputsForm::queued(Some(file), &values, read, None, cx);
            let mut form = form.errors_after_a_visit(cx);
            form.touch(|field| typed.contains_key(&field.key));
            form
        });
        Self {
            _edits: cx.observe(&form, |this, _, cx| this.settle_inputs(cx)),
            form,
            start,
        }
    }

    fn follow(mut self, stored: Values, cx: &mut Context<Manager>) -> Self {
        self.start_from(stored, cx);
        let start = &self.start.drafts;
        self.form.update(cx, |form, cx| form.refill(start, cx));
        self
    }

    fn start_from(&mut self, stored: Values, cx: &App) {
        if let Some(definition) = self.form.read(cx).definition() {
            self.start = Start::of(definition, stored);
        }
    }

    fn edited(&self, cx: &App) -> bool {
        self.form.read(cx).drafts() != self.start.drafts
    }

    fn supply(&self, preset_gone: bool, cx: &App) -> Supply {
        let form = self.form.read(cx);
        match form.edited() {
            Some(values) if preset_gone || self.start.replaced || self.edited(cx) => {
                Supply::Edited(values)
            }
            Some(values) => Supply::Stored(Some(values)),
            None => {
                Supply::Blocked(blocker::problem(form).unwrap_or_else(|| "Choose inputs".into()))
            }
        }
    }
}

impl Chosen {
    fn start_over(&mut self) {
        self.kept = self.take_fields();
        self.slow = false;
    }

    fn take_fields(&mut self) -> Option<Fields> {
        match std::mem::replace(&mut self.read, Read::Pending) {
            Read::Ready(Some(fields)) => Some(fields),
            _ => self.kept.take(),
        }
    }

    fn preset(&self) -> Option<Uuid> {
        self.preset
            .filter(|_| !matches!(self.read, Read::Ready(None)))
    }

    fn stored(&self, cx: &App) -> Option<Values> {
        let inputs = script_inputs::for_launch(&self.script, cx)?;
        Some(match self.preset() {
            Some(id) => inputs.preset(id)?.values.clone(),
            None => inputs.current.clone(),
        })
    }

    fn presets<'a>(&self, cx: &'a App) -> &'a [Preset] {
        script_inputs::inputs(&self.script, cx).map_or(&[], |inputs| &inputs.presets)
    }

    fn preset_gone(&self, cx: &App) -> bool {
        self.preset()
            .is_some_and(|id| self.presets(cx).iter().all(|preset| preset.id != id))
    }

    fn fields(&self) -> Option<&Fields> {
        match &self.read {
            Read::Ready(Some(fields)) => Some(fields),
            _ => self.kept.as_ref(),
        }
    }

    fn fields_mut(&mut self) -> Option<&mut Fields> {
        match &mut self.read {
            Read::Ready(Some(fields)) => Some(fields),
            _ => self.kept.as_mut(),
        }
    }

    fn touched(&self, cx: &App) -> bool {
        self.fields()
            .is_some_and(|fields| fields.form.read(cx).touched())
    }

    fn preset_lost(&self, cx: &App) -> bool {
        let holds_values = matches!(self.read, Read::Ready(Some(_))) && self.touched(cx);
        self.preset_gone(cx) && !holds_values
    }

    fn supplied(&self, cx: &App) -> Supply {
        match &self.read {
            Read::Broken(_) => Supply::Blocked(SCRIPT_UNREAD.into()),
            Read::Unreadable => Supply::Blocked("Mira can't open your saved script inputs".into()),
            _ if self.preset_lost(cx) => Supply::Blocked("Choose another preset".into()),
            Read::Pending if packages::is_skua_script(&self.script) => {
                Supply::Blocked(INPUTS_UNREAD.into())
            }
            Read::Pending | Read::Unread if self.touched(cx) => {
                Supply::Blocked(INPUTS_UNREAD.into())
            }
            Read::Pending => Supply::Stored(None),
            Read::Ready(None) | Read::Unread => Supply::Stored(self.stored(cx)),
            Read::Ready(Some(fields)) => fields.supply(self.preset_gone(cx), cx),
        }
    }

    fn order(&self) -> Option<RunInputs> {
        match (&self.supply, self.preset()) {
            (Supply::Blocked(_), _) => None,
            (Supply::Edited(values), _) => Some(RunInputs::Overrides(values.clone())),
            (Supply::Stored(_), Some(id)) => Some(RunInputs::Preset(id)),
            (Supply::Stored(_), None) => Some(RunInputs::Current),
        }
    }

    pub(super) fn values(&self) -> Option<&Values> {
        match &self.supply {
            Supply::Edited(values) | Supply::Stored(Some(values)) => Some(values),
            Supply::Stored(None) | Supply::Blocked(_) => None,
        }
    }

    #[cfg(test)]
    pub(super) fn reading(&self) -> bool {
        matches!(self.read, Read::Pending)
    }

    fn edited_fields(&self, cx: &App) -> Option<&Fields> {
        match &self.read {
            Read::Ready(Some(fields)) if fields.edited(cx) => Some(fields),
            _ => None,
        }
    }
}

impl RunDialog {
    pub(super) fn script(&self) -> Option<&Path> {
        self.chosen().map(|chosen| chosen.script.as_path())
    }

    pub(super) fn chosen(&self) -> Option<&Chosen> {
        match &self.choice {
            Choice::Script(chosen) => Some(chosen),
            Choice::Waiting | Choice::Nothing => None,
        }
    }

    fn chosen_mut(&mut self) -> Option<&mut Chosen> {
        match &mut self.choice {
            Choice::Script(chosen) => Some(chosen),
            Choice::Waiting | Choice::Nothing => None,
        }
    }

    fn queued(&self) -> Option<Queued> {
        let chosen = self.chosen()?;
        Some(Queued {
            script: chosen.script.clone(),
            preset: chosen.preset(),
            inputs: chosen.order()?,
            picked: match &self.targets {
                Targets::One(_) => None,
                Targets::Many(picks) => Some(picks.picked().clone()),
            },
        })
    }

    fn outlook(&self, candidates: &[Candidate], cx: &App) -> Outlook {
        let picked: Vec<&Candidate> = candidates
            .iter()
            .filter(|candidate| candidate.picked)
            .collect();
        let effect = |chosen: &Chosen, candidate: &Candidate| {
            let (account, presence) = (candidate.account, candidate.presence);
            let (same, accepted) = (self.targets.same(), Accepted::default());
            let values = chosen.values();
            let plan = RunPlan::of(
                account,
                presence,
                &chosen.script,
                values,
                same,
                accepted,
                cx,
            );
            Effect::of(&plan, presence)
        };
        let effects: Vec<Effect> = self
            .chosen()
            .into_iter()
            .flat_map(|chosen| picked.iter().map(|candidate| effect(chosen, candidate)))
            .collect();
        let listing = self.picker.listing(cx);
        let reason = match self.chosen().map(|chosen| &chosen.supply) {
            None => Some("Choose a script".into()),
            Some(_) if listing.finds_nothing() => Some("No scripts match".into()),
            Some(_) if !listing.keeps(self.script()) => Some("Choose a script".into()),
            Some(_) if picked.is_empty() => {
                Some(self.targets.missing(AccountsStore::read(cx)).to_owned())
            }
            Some(Supply::Blocked(reason)) => Some(reason.to_string()),
            Some(Supply::Stored(_) | Supply::Edited(_)) => None,
        };
        let first = picked.first().map_or_else(SharedString::default, |first| {
            redacted::account(first.account, cx)
        });
        Outlook {
            count: picked.len(),
            busy: picked.iter().any(|each| each.presence.has_work()),
            blocked: reason.is_some(),
            already_running: all_stay(&effects),
            note: reason.unwrap_or_else(|| effects_line(&effects, &first)),
            effects: picked
                .iter()
                .map(|candidate| candidate.id.clone())
                .zip(effects)
                .collect(),
        }
    }

    fn failed(&self, candidates: &[Candidate]) -> Option<String> {
        let failed: Vec<&'static str> = candidates
            .iter()
            .filter(|candidate| candidate.picked)
            .filter_map(|candidate| self.failures.get(&candidate.id).copied())
            .collect();
        match (&self.targets, failed.as_slice()) {
            (_, []) => None,
            (Targets::One(_), [error, ..]) => Some((*error).to_owned()),
            (Targets::Many(_), failed) => Some(format!(
                "Couldn't add the script to {}. See why in the list.",
                plural(failed.len(), "queue")
            )),
        }
    }

    fn run_label(&self, count: usize) -> String {
        match (&self.targets, count) {
            (Targets::One(_), _) | (Targets::Many(_), 0) => "Run script".to_owned(),
            (Targets::Many(_), count) => format!("Run on {}", plural(count, "account")),
        }
    }

    fn title(&self, cx: &App) -> SharedString {
        match &self.targets {
            Targets::One(id) => AccountsStore::read(cx).account(id),
            Targets::Many(_) => None,
        }
        .map_or_else(
            || "Run script".into(),
            |account| format!("Run script on {}", redacted::account(account, cx)).into(),
        )
    }
}

impl Manager {
    pub(super) fn open_run(&mut self, request: RunRequest, _: &mut Window, cx: &mut Context<Self>) {
        let mut seen = None;
        let targets = match request {
            RunRequest::Account(id) => Targets::One(id),
            RunRequest::Accounts(given) => Targets::Many(Picks::new(self.page.scope(), given, cx)),
            RunRequest::All { shown } => {
                seen = Some(shown);
                Targets::Many(Picks::new(Scope::All, Vec::new(), cx))
            }
        };
        self.run = Some(RunDialog {
            open: true,
            fade: Fade::default(),
            targets,
            picker: Picker::new(|search| search.shortcut("/"), Self::run_searched, cx),
            choice: Choice::Waiting,
            queueing: false,
            failures: HashMap::new(),
            detail_scroll: ScrollHandle::new(),
            changes: vec![
                cx.observe_global::<ScriptCatalog>(Self::sync_script),
                cx.observe_global::<ScriptInputStore>(Self::follow_saved_inputs),
            ],
        });
        drop(ScriptCatalog::ensure_fresh(cx));
        if let Some(seen) = seen {
            self.pick_free(&seen, cx);
        }
        self.sync_script(cx);
    }

    fn close_run(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.run.as_mut().filter(|run| run.open) {
            run.open = false;
            run.changes.clear();
            if let Some(chosen) = run.chosen_mut() {
                chosen._reading = [Task::ready(()), Task::ready(())];
            }
            self.drag = None;
            cx.notify();
        }
    }

    fn sync_script(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &self.run else {
            return;
        };
        if ScriptCatalog::latest(cx).is_none() {
            return;
        }
        match &run.choice {
            Choice::Nothing => {}
            Choice::Waiting => {
                if let Some(script) = run.picker.listing(cx).first() {
                    self.choose_script(script.to_owned(), cx);
                }
            }
            Choice::Script(chosen) => {
                match About::of(&chosen.script, &run.picker.listing(cx), cx) {
                    Some(about) => {
                        let touched = chosen.touched(cx);
                        if let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) {
                            chosen.about = about;
                        }
                        if !touched {
                            self.choose_a_match(cx);
                        }
                        self.read_script_inputs(cx);
                    }
                    None => self.set_choice(Choice::Nothing),
                }
            }
        }
        cx.notify();
    }

    fn set_choice(&mut self, choice: Choice) {
        if let Some(run) = &mut self.run {
            run.choice = choice;
        }
    }

    pub(super) fn choose_script(&mut self, script: PathBuf, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else {
            return;
        };
        cx.notify();
        run.picker.reveal(&script, cx);
        if run.script() == Some(&script) {
            return;
        }
        run.failures.clear();
        run.detail_scroll.set_offset(Default::default());
        let Some(about) = About::of(&script, &run.picker.listing(cx), cx) else {
            run.choice = Choice::Nothing;
            return;
        };
        run.choice = Choice::Script(Box::new(Chosen {
            script,
            about,
            preset: None,
            read: Read::Pending,
            kept: None,
            supply: Supply::Stored(None),
            slow: false,
            _reading: [Task::ready(()), Task::ready(())],
        }));
        self.read_script_inputs(cx);
    }

    pub(super) fn choose_script_file(&mut self, script: PathBuf, cx: &mut Context<Self>) {
        let Some(run) = &self.run else {
            return;
        };
        let search = run.picker.search.clone();
        search.update(cx, |search, cx| search.set_text(String::new(), cx));
        self.choose_script(script, cx);
    }

    fn read_script_again(&mut self, cx: &mut Context<Self>) {
        if let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) {
            chosen.start_over();
        }
        self.read_script_inputs(cx);
    }

    fn follow_saved_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) else {
            return;
        };
        let readable = script_inputs::for_launch(&chosen.script, cx).is_some();
        let was_readable = match chosen.read {
            Read::Pending | Read::Broken(_) => readable,
            Read::Ready(_) | Read::Unread => true,
            Read::Unreadable => false,
        };
        if readable != was_readable {
            chosen.start_over();
            return self.read_script_inputs(cx);
        }
        if let Some(stored) = chosen.stored(cx) {
            chosen.read = match std::mem::replace(&mut chosen.read, Read::Pending) {
                Read::Ready(Some(fields)) => Read::Ready(Some(fields.follow(stored, cx))),
                read => read,
            };
        }
        self.settle_inputs(cx);
    }

    fn read_script_inputs(&mut self, cx: &mut Context<Self>) {
        self.settle_inputs(cx);
        if let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) {
            let script = chosen.script.clone();
            let compiles = packages::is_skua_script(&script);
            let read = cx.spawn(async move |this, cx| {
                if compiles {
                    cx.background_executor().timer(COMPILE_DELAY).await;
                }
                let read = commands::inspect_script_inputs(script, cx).await;
                let _ = this.update(cx, |this, cx| this.script_inputs_read(read, cx));
            });
            let slow = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOADING_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(chosen) = this.run.as_mut().and_then(RunDialog::chosen_mut) {
                        chosen.slow = true;
                        cx.notify();
                    }
                });
            });
            chosen._reading = [read, slow];
        }
    }

    fn script_inputs_read(&mut self, snapshot: ScriptInputsSnapshot, cx: &mut Context<Self>) {
        let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) else {
            return;
        };
        chosen.kept = chosen.take_fields();
        chosen.read = match snapshot {
            ScriptInputsSnapshot::Read {
                unread: Some(reason),
                ..
            } => {
                let script = chosen.script.display();
                tracing::warn!(%reason, %script, "couldn't read a script's inputs");
                Read::Unread
            }
            ScriptInputsSnapshot::Read {
                definition: Some(definition),
                ..
            } if !definition.fields().is_empty() => {
                let last = chosen.kept.take();
                let stored = chosen
                    .stored(cx)
                    .or_else(|| last.as_ref().map(|last| last.start.values.clone()))
                    .unwrap_or_default();
                let fields = Fields::new(&chosen.script, definition, stored, last, cx);
                Read::Ready(Some(fields))
            }
            ScriptInputsSnapshot::Read { .. } => Read::Ready(None),
            ScriptInputsSnapshot::Broken(message) => Read::Broken(message.into()),
            ScriptInputsSnapshot::DotnetUnavailable(failure) => {
                Read::Broken(dotnet_refusal(failure))
            }
            ScriptInputsSnapshot::Unreadable => Read::Unreadable,
        };
        self.settle_inputs(cx);
    }

    fn settle_inputs(&mut self, cx: &mut Context<Self>) {
        if let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) {
            chosen.supply = chosen.supplied(cx);
            cx.notify();
        }
    }

    pub(super) fn pick_run_preset(&mut self, preset: Option<Uuid>, cx: &mut Context<Self>) {
        let Some(chosen) = self.run.as_mut().and_then(RunDialog::chosen_mut) else {
            return;
        };
        let keeps_values = preset.is_none() && chosen.preset_gone(cx) && chosen.touched(cx);
        chosen.preset = preset;
        let stored = chosen.stored(cx).unwrap_or_default();
        if keeps_values {
            if let Some(fields) = chosen.fields_mut() {
                fields.start_from(stored, cx);
                fields.form.update(cx, |form, _| form.touch(|_| true));
            }
            return self.settle_inputs(cx);
        }
        chosen.kept = None;
        if let Read::Ready(Some(fields)) = &chosen.read
            && let Some(definition) = fields.form.read(cx).definition().cloned()
        {
            let fields = Fields::new(&chosen.script, definition, stored, None, cx);
            chosen.read = Read::Ready(Some(fields));
        }
        self.settle_inputs(cx);
    }

    fn ready_run(&self, cx: &App) -> Option<(Vec<Account>, Outlook)> {
        let run = self.run.as_ref().filter(|run| run.open && !run.queueing)?;
        let presences = self.presences(cx);
        let candidates = run.targets.candidates(&presences, cx);
        let outlook = run.outlook(&candidates, cx);
        let targets = candidates
            .into_iter()
            .filter(|candidate| candidate.picked)
            .map(|candidate| candidate.account.clone())
            .collect();
        (!outlook.blocked).then_some((targets, outlook))
    }

    pub(super) fn start_run(&mut self, cx: &mut Context<Self>) {
        let Some((targets, outlook)) = self.ready_run(cx) else {
            return;
        };
        let Some(run) = &self.run else {
            return;
        };
        let Some(chosen) = run.chosen() else {
            return;
        };
        if !outlook.can_run() {
            return;
        }
        let noted = Noted {
            same: run.targets.same(),
            values: chosen.values().cloned(),
            typed: matches!(chosen.supply, Supply::Edited(_)),
        };
        let script = chosen.script.clone();
        let values = match &chosen.supply {
            Supply::Edited(values) => Some(values.clone()),
            Supply::Stored(_) | Supply::Blocked(_) => {
                chosen.preset().and_then(|_| chosen.stored(cx))
            }
        };
        self.close_run(cx);
        self.run_with(targets, script, values, Some(noted), cx);
    }

    pub(super) fn queue_run(&mut self, cx: &mut Context<Self>) {
        let Some((targets, _)) = self.ready_run(cx) else {
            return;
        };
        let Some(run) = &mut self.run else {
            return;
        };
        let Some(asked) = run.queued() else {
            return;
        };
        let queued: Vec<_> = targets
            .into_iter()
            .map(|account| {
                let target = ScriptTarget::Account(account.id(), Attention::Background);
                let script = ScriptRef::Path(asked.script.clone());
                let inputs = asked.inputs.clone();
                cx.spawn(async move |_, cx| {
                    let queued = commands::run_script(target, RunMode::Enqueue, script, inputs, cx);
                    let refused = queued.await.err()?;
                    Some((account, refused))
                })
            })
            .collect();
        run.queueing = true;
        run.failures.clear();
        let dialog = run.picker.search.entity_id();
        self.settle(Topic::Actions);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = join_all(queued).await;
            let _ = this.update(cx, |this, cx| {
                let failures = done.into_iter().flatten().collect();
                this.queue_answered(dialog, &asked, failures, cx);
            });
        })
        .detach();
    }

    fn queue_answered(
        &mut self,
        dialog: gpui::EntityId,
        asked: &Queued,
        failures: Vec<(Account, TabRefusal)>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let run = self.run.as_mut().filter(|run| run.open);
        let run = run.filter(|run| run.picker.search.entity_id() == dialog);
        let unchanged = run.is_some_and(|run| {
            run.queueing = false;
            run.queued().as_ref() == Some(asked)
        });
        let retry = unchanged && !failures.is_empty() && {
            let offered = self.offered(cx);
            failures
                .iter()
                .all(|(account, _)| offered.contains(&account.id()))
        };
        if unchanged && !retry {
            self.close_run(cx);
        }
        if failures.is_empty() {
            return;
        }
        if retry {
            let unread = failures
                .iter()
                .any(|(_, refused)| matches!(refused, TabRefusal::Inputs));
            let failed: HashMap<_, _> = failures
                .iter()
                .map(|(account, refused)| (account.id(), refusal(refused)))
                .collect();
            self.keep_failed(failed.keys().cloned().collect(), cx);
            if let Some(run) = &mut self.run {
                run.failures = failed;
            }
            if unread {
                self.read_script_inputs(cx);
            }
            return;
        }
        let accounts = failures
            .into_iter()
            .map(|(account, refused)| (account, refusal(&refused)))
            .collect();
        self.notice = Some(Notice {
            topic: Topic::Actions,
            says: Says::Refused {
                doing: "add the script to the queue on",
                accounts,
            },
        });
    }

    pub(super) fn run_dialog(
        &self,
        theme: &Theme,
        run: &RunDialog,
        fleet: &FleetSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dialog = Dialog::new("run-script", run.open, run.title(cx));
        if run.fade.over(run.open, window, cx) {
            return dialog;
        }
        let candidates = run.targets.candidates(&fleet.accounts, cx);
        let outlook = run.outlook(&candidates, cx);
        let failed = run.failed(&candidates);
        let accounts = match &run.targets {
            Targets::One(_) => None,
            Targets::Many(picks) => {
                let roster = Roster::of_run(run, picks, &candidates, &outlook.effects, cx);
                Some(self.account_list(theme, picks, roster, window, cx))
            }
        };
        let viewport = window.viewport_size();
        let max_width = if accounts.is_none() {
            WIDTH_FOR_ONE
        } else {
            WIDTH
        };
        let width = max_width.min(viewport.width * 0.88);
        let height = HEIGHT.min(viewport.height * 0.8);
        let stacked = width < SCRIPTS + DETAIL_MIN + ACCOUNTS;
        let scripts = div()
            .flex_none()
            .w(SCRIPTS)
            .h_full()
            .min_h_0()
            .child(self.script_picker(theme, run, window, cx));
        let detail = script_detail(theme, run, cx);
        let columns = h_flex()
            .items_stretch()
            .size_full()
            .min_h_0()
            .child(scripts);
        let columns = match accounts {
            None => columns.child(
                detail
                    .flex_1()
                    .h_full()
                    .border_l_1()
                    .border_color(theme.border),
            ),
            Some(accounts) if stacked => columns.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .min_h_0()
                    .border_l_1()
                    .border_color(theme.border)
                    .child(detail.flex_none().max_h(relative(0.5)))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .border_t_1()
                            .border_color(theme.border)
                            .child(accounts),
                    ),
            ),
            Some(accounts) => columns
                .child(
                    detail
                        .flex_1()
                        .h_full()
                        .border_l_1()
                        .border_color(theme.border),
                )
                .child(
                    div()
                        .flex_none()
                        .w(ACCOUNTS)
                        .h_full()
                        .min_h_0()
                        .border_l_1()
                        .border_color(theme.border)
                        .child(accounts),
                ),
        };
        let queue = outlook.busy.then(|| {
            Button::new("run-queue", "Add to queue")
                .disabled(outlook.blocked)
                .busy(run.queueing)
                .on_click(cx.listener(|this, _, _, cx| this.queue_run(cx)))
        });
        let primary = Button::new("run-now", run.run_label(outlook.count))
            .variant(Variant::Primary)
            .disabled(run.queueing || !outlook.can_run())
            .shortcut("⌘⏎")
            .when(!outlook.note.is_empty(), |button| {
                button.description(outlook.note.clone())
            })
            .on_click(cx.listener(|this, _, _, cx| this.start_run(cx)));
        let file = Button::new("run-file", "Choose a file…")
            .variant(Variant::Ghost)
            .on_click(cx.listener(|this, _, window, cx| {
                this.choose_file(window, cx, |this, script, cx| {
                    this.choose_script_file(script, cx)
                });
            }));
        let start = h_flex()
            .flex_1()
            .min_w_0()
            .gap(theme.space(2.0))
            .child(file)
            .child(footer_note(
                theme,
                failed.map(Into::into),
                outlook.note.into(),
            ));
        let close = cx.listener(|this, _: &(), _, cx| this.close_run(cx));
        dialog
            .width(width)
            .panes(height, columns)
            .footer_start_slot(start)
            .when_some(queue, Dialog::action)
            .action(primary)
            .on_close(move |window, cx| close(&(), window, cx))
    }
}

pub(super) fn footer_note(
    theme: &Theme,
    failed: Option<SharedString>,
    note: SharedString,
) -> Stateful<Div> {
    let failing = failed.is_some();
    let failed = failed.unwrap_or_default();
    let text = SharedString::from([&*failed, &*note].join(" ").trim().to_owned());
    let red = HighlightStyle {
        color: Some(theme.destructive),
        ..Default::default()
    };
    div()
        .id("footer-note")
        .role(if failing { Role::Alert } else { Role::Status })
        .aria_label(text.clone())
        .flex_1()
        .min_w_0()
        .text_right()
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .line_clamp(FOOTER_LINES)
        .text_ellipsis()
        .child(StyledText::new(text).with_highlights([(0..failed.len(), red)]))
}

fn unread_alert(title: &'static str, body: SharedString, cx: &mut Context<Manager>) -> AnyElement {
    Alert::new("run-unread", Tone::Danger, title)
        .body(body)
        .action(
            Button::new("run-unread-retry", "Try again")
                .size(Size::Small)
                .on_click(cx.listener(|this, _, _, cx| this.read_script_again(cx))),
        )
        .into_any_element()
}

fn inputs_note(theme: &Theme, text: &'static str) -> AnyElement {
    quiet(theme, text)
        .id("run-inputs-note")
        .role(Role::Status)
        .aria_label(text)
        .into_any_element()
}

pub(super) fn quiet(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(small(theme))
        .text_color(theme.muted_foreground)
        .child(text.into())
}

fn script_detail(theme: &Theme, run: &RunDialog, cx: &mut Context<Manager>) -> Div {
    let column = div().flex().flex_col().min_w_0().min_h_0();
    let Some(chosen) = run.chosen() else {
        return column;
    };
    let scroll = &run.detail_scroll;
    column.child(chosen_head(theme, chosen, cx)).child(
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_initial()
            .min_h_0()
            .child(
                v_flex()
                    .id("run-detail")
                    .min_h_0()
                    .flex_initial()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .px(theme.space(4.0))
                    .pt(theme.space(3.0))
                    .pb(theme.space(4.0))
                    .gap(theme.space(3.0))
                    .child(nav::pane_start(scroll.clone()))
                    .children(chosen_detail(theme, chosen, cx))
                    .child(nav::pane_end()),
            )
            .child(list_fade(theme.popover, -scroll.offset().y))
            .child(Scrollbar::new("run-detail-scrollbar", scroll.clone())),
    )
}

fn chosen_head(theme: &Theme, chosen: &Chosen, cx: &mut Context<Manager>) -> Div {
    let about = &chosen.about;
    let title = h_flex()
        .items_start()
        .justify_between()
        .gap(theme.space(2.0))
        .child(
            div()
                .min_w_0()
                .text_size(theme.typography.body + px(1.0))
                .line_height(theme.layout.control_sm)
                .font_weight(FontWeight::SEMIBOLD)
                .child(about.name.clone()),
        )
        .children(preset_menu(theme, chosen, cx));
    v_flex()
        .flex_none()
        .px(theme.space(4.0))
        .pt(theme.space(4.0))
        .child(title)
        .children(about.place.clone().map(|place| {
            div()
                .font_family(theme.mono_family.clone())
                .text_caption(theme.typography)
                .text_color(theme.muted_foreground)
                .child(Marquee::new(place.clone(), place))
        }))
}

fn chosen_detail(theme: &Theme, chosen: &Chosen, cx: &mut Context<Manager>) -> Vec<AnyElement> {
    let about = &chosen.about;
    let tags = (!about.tags.is_empty()).then(|| {
        h_flex()
            .flex_wrap()
            .gap(theme.space(1.0))
            .children(about.tags.iter().map(|name| tag(theme, name.clone())))
    });
    let mut detail: Vec<AnyElement> = about
        .description
        .clone()
        .map(|text| quiet(theme, text).into_any_element())
        .into_iter()
        .collect();
    detail.extend(tags.map(IntoElement::into_any_element));
    detail.extend(inputs_detail(theme, chosen, cx));
    detail
}

fn preset_menu(
    theme: &Theme,
    chosen: &Chosen,
    cx: &mut Context<Manager>,
) -> Option<impl IntoElement + use<>> {
    if matches!(chosen.read, Read::Ready(None)) {
        return None;
    }
    let presets = chosen.presets(cx);
    let menu = presets::menu(
        "run-inputs",
        PresetMenu {
            label: "Presets".into(),
            presets,
            chosen: chosen.preset,
            variant: Variant::Secondary,
            focus: None,
        },
        theme,
        with(cx, |this, preset, cx| this.pick_run_preset(preset, cx)),
    )?;
    let edited = chosen
        .edited_fields(cx)
        .filter(|_| chosen.preset.is_some() && !chosen.preset_gone(cx));
    let edited = edited.map(|_| {
        div()
            .flex_none()
            .text_caption(theme.typography)
            .text_color(theme.muted_foreground)
            .child("Edited")
    });
    Some(
        h_flex()
            .debug_selector(|| "run-inputs".into())
            .flex_initial()
            .min_w(PRESETS_MIN)
            .max_w(relative(0.55))
            .justify_end()
            .gap(theme.space(2.0))
            .children(edited)
            .child(menu),
    )
}

fn inputs_detail(theme: &Theme, chosen: &Chosen, cx: &mut Context<Manager>) -> Vec<AnyElement> {
    let fields = match &chosen.read {
        Read::Broken(message) => {
            return vec![unread_alert(SCRIPT_UNREAD, message.clone(), cx)];
        }
        Read::Unreadable => {
            let script = &chosen.script;
            let alert = inputs_form::unreadable_alert(script.clone(), script, cx);
            return vec![alert.into_any_element()];
        }
        Read::Unread if chosen.touched(cx) => {
            let title = "Mira couldn't read this script's inputs";
            let body = "Try again to run it with what you typed.".into();
            return vec![unread_alert(title, body, cx)];
        }
        Read::Unread => {
            let text = "Mira couldn't read this script's inputs, so it runs with its saved ones.";
            return vec![inputs_note(theme, text)];
        }
        Read::Ready(None) => {
            return vec![inputs_note(theme, "This script has no inputs.")];
        }
        Read::Pending if chosen.slow => {
            return vec![
                loading(theme, "run-inputs-loading", "Loading inputs…").into_any_element(),
            ];
        }
        Read::Pending => return Vec::new(),
        Read::Ready(Some(_)) if chosen.preset_lost(cx) => return Vec::new(),
        Read::Ready(Some(fields)) => fields,
    };
    inputs_form::elements(&fields.form, theme, cx)
}
