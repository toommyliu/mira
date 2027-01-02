pub(super) mod presets;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable as _, FontWeight, InteractiveElement as _, IntoElement, MouseButton, MouseUpEvent,
    ParentElement as _, Pixels, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, Tone,
    components::Chips,
    h_flex,
    primitives::{
        Alert, Button, Checkbox, CheckedState, Icon, Input, InputEvent, Select,
        button::{Size, Variant},
    },
    v_flex,
};

use super::{
    form::{muted, note},
    script_form::{Draft, FieldDraft, drafts, error, starting, usable, values, with_entries},
};
use crate::{
    script_inputs::{self, Declared, Definition, InputField, InputKind, Meta, Values},
    tabs::inspector::{InputError, InputRead},
};

pub(super) enum FormState {
    Broken {
        title: &'static str,
        message: SharedString,
    },
    Plain {
        unread: Option<SharedString>,
    },
    Fields {
        definition: Definition,
        drafts: Vec<FieldDraft>,
        texts: Vec<Option<Entity<Input>>>,
        picks: Vec<Option<FocusHandle>>,
        _changes: Vec<Subscription>,
    },
}

#[derive(PartialEq, Eq)]
pub(super) struct ScriptFile {
    entry: PathBuf,
    selected: PathBuf,
}

impl ScriptFile {
    pub(super) fn new(entry: &Path, selected: Option<&Path>) -> Self {
        Self {
            entry: entry.to_owned(),
            selected: selected.map_or_else(|| crate::data_file::canonical(entry), Path::to_owned),
        }
    }
}

#[derive(PartialEq, Eq)]
enum Source {
    Saved(ScriptFile),
    Queued(Option<ScriptFile>),
}

impl Source {
    fn script(&self) -> Option<&Path> {
        match self {
            Self::Saved(file) => Some(&file.selected),
            Self::Queued(_) => None,
        }
    }

    fn current_script(&self) -> Option<&Path> {
        self.script().filter(|_| self.current())
    }

    fn current(&self) -> bool {
        match self {
            Self::Saved(file) | Self::Queued(Some(file)) => {
                crate::data_file::canonical(&file.entry) == file.selected
            }
            Self::Queued(None) => false,
        }
    }
}

#[derive(Default)]
enum Visits {
    #[default]
    Ignored,
    Counted(HashSet<usize>),
}

impl Visits {
    fn add(&mut self, index: usize) -> bool {
        match self {
            Self::Ignored => false,
            Self::Counted(visited) => visited.insert(index),
        }
    }

    fn shows_error(&self, index: usize) -> bool {
        match self {
            Self::Ignored => true,
            Self::Counted(visited) => visited.contains(&index),
        }
    }
}

pub(super) struct InputsForm {
    source: Source,
    pub(super) meta: Meta,
    pub(super) state: FormState,
    saved: Option<Values>,
    touched: HashSet<usize>,
    visits: Visits,
    reload_requested: bool,
    presets: presets::State,
    _store: Option<Subscription>,
}

pub(super) struct Unfinished {
    source: Source,
    definition: Definition,
    drafts: Vec<FieldDraft>,
    saved: Option<Values>,
}

pub(super) struct Edited(pub(super) Option<Values>);

impl EventEmitter<Edited> for InputsForm {}

pub(super) struct Submitted;

impl EventEmitter<Submitted> for InputsForm {}

impl InputsForm {
    pub(super) fn saved(
        file: ScriptFile,
        read: InputRead,
        unread: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = saved_values(&file.selected, cx);
        let shown = saved.clone().unwrap_or_default();
        let mut form = Self::new(Source::Saved(file), read, unread, &shown, cx);
        form.saved = saved;
        form._store = Some(cx.observe_global::<script_inputs::ScriptInputStore>(Self::sync_saved));
        form
    }

    pub(super) fn current(&self) -> bool {
        self.source.current()
    }

    pub(super) fn queued(
        file: Option<ScriptFile>,
        values: &Values,
        read: InputRead,
        unread: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(Source::Queued(file), read, unread, values, cx)
    }

    fn new(
        source: Source,
        read: InputRead,
        unread: Option<SharedString>,
        shown: &Values,
        cx: &mut Context<Self>,
    ) -> Self {
        let (meta, read) = match read {
            Ok(Declared { meta, inputs }) => (meta, inputs.map_err(InputError::invalid)),
            Err(error) => (Meta::default(), Err(error)),
        };
        let state = match read {
            Err(error) => {
                let (title, message) = match error {
                    InputError::Script(title, message) => (title, message),
                    InputError::DotnetUnavailable(error) => {
                        ("Couldn't load .NET", error.into_message())
                    }
                };
                FormState::Broken {
                    title,
                    message: message.into(),
                }
            }
            Ok(None) => {
                if let Some(reason) = &unread {
                    tracing::warn!(%reason, "couldn't read a script's inputs");
                }
                FormState::Plain { unread }
            }
            Ok(Some(definition)) => {
                let drafts = drafts(&definition, shown);
                let mut texts = Vec::new();
                let picks = definition
                    .fields()
                    .iter()
                    .map(|field| {
                        matches!(
                            field.kind,
                            InputKind::Boolean { .. }
                                | InputKind::Select { .. }
                                | InputKind::MultiSelect { .. }
                        )
                        .then(|| cx.focus_handle())
                    })
                    .collect();
                let mut changes = Vec::new();
                for (index, (field, draft)) in definition.fields().iter().zip(&drafts).enumerate() {
                    let text = match &draft.draft {
                        Draft::Text(text) => text.clone(),
                        Draft::Entries { typing, .. } => typing.clone(),
                        Draft::Toggle(_) | Draft::Choice(_) | Draft::Choices(_) => {
                            texts.push(None);
                            continue;
                        }
                    };
                    let invalid = error(field, draft).is_some();
                    let label = field.label.clone();
                    let input = cx.new(|cx| {
                        let mut input = Input::new(label, cx);
                        input.set_text(text, cx);
                        input.set_invalid(invalid, cx);
                        input
                    });
                    changes.push(cx.subscribe(
                        &input,
                        move |this, input, event: &InputEvent, cx| match event {
                            InputEvent::Changed => {
                                let text = input.read(cx).text().to_owned().into();
                                this.typed(index, text, cx);
                            }
                            InputEvent::Submitted => {
                                this.visited(index, cx);
                                if !this.add_typed(index, cx) {
                                    cx.emit(Submitted);
                                }
                            }
                        },
                    ));
                    texts.push(Some(input));
                }
                FormState::Fields {
                    definition,
                    drafts,
                    texts,
                    picks,
                    _changes: changes,
                }
            }
        };
        Self {
            source,
            meta,
            state,
            saved: None,
            touched: HashSet::new(),
            visits: Visits::default(),
            reload_requested: false,
            presets: presets::State::default(),
            _store: None,
        }
    }

    pub(super) fn errors_after_a_visit(mut self, cx: &mut Context<Self>) -> Self {
        if let FormState::Fields { texts, .. } = &self.state {
            self.visits = Visits::Counted(HashSet::new());
            for input in texts.iter().flatten() {
                input.update(cx, |input, cx| input.set_invalid(false, cx));
            }
        }
        self
    }

    fn visited(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.visits.add(index) {
            return;
        }
        let invalid = self.shown_error(index).is_some();
        if let Some(input) = self.text(index) {
            input.update(cx, |input, cx| input.set_invalid(invalid, cx));
        }
        cx.notify();
    }

    fn shown_error(&self, index: usize) -> Option<SharedString> {
        match &self.state {
            FormState::Fields {
                definition, drafts, ..
            } if self.visits.shows_error(index) => {
                error(definition.fields().get(index)?, drafts.get(index)?)
            }
            _ => None,
        }
    }

    pub(super) fn definition(&self) -> Option<&Definition> {
        match &self.state {
            FormState::Fields { definition, .. } => Some(definition),
            FormState::Broken { .. } | FormState::Plain { .. } => None,
        }
    }

    pub(super) fn drafts(&self) -> &[FieldDraft] {
        match &self.state {
            FormState::Fields { drafts, .. } => drafts,
            FormState::Broken { .. } | FormState::Plain { .. } => &[],
        }
    }

    pub(super) fn edited(&self) -> Option<Values> {
        match &self.state {
            FormState::Fields {
                definition, drafts, ..
            } => values(definition, drafts),
            FormState::Broken { .. } | FormState::Plain { .. } => None,
        }
    }

    pub(super) fn usable_values(&self) -> Values {
        self.usable(|_| true)
    }

    pub(super) fn touched_values(&self) -> Values {
        self.usable(|index| self.touched.contains(&index))
    }

    fn usable(&self, wanted: impl Fn(usize) -> bool) -> Values {
        let fields = self.definition().map_or(&[][..], Definition::fields);
        fields
            .iter()
            .zip(self.drafts())
            .enumerate()
            .filter(|(index, _)| wanted(*index))
            .filter_map(|(_, (field, draft))| Some((field.key.clone(), usable(field, draft)?)))
            .collect()
    }

    pub(super) fn current_values(&self, cx: &App) -> Option<Values> {
        if !self.current() {
            return None;
        }
        self.ready_values(cx)
    }

    pub(super) fn ready_values(&self, cx: &App) -> Option<Values> {
        match &self.state {
            FormState::Broken { .. } => None,
            FormState::Plain { unread: None } => Some(Values::new()),
            _ if self.unreadable(cx) => None,
            FormState::Plain { unread: Some(_) } => Some(self.saved.clone().unwrap_or_default()),
            FormState::Fields {
                definition, drafts, ..
            } => values(definition, drafts),
        }
    }

    pub(super) fn errored(&self, cx: &App) -> Vec<usize> {
        match &self.state {
            FormState::Fields {
                definition, drafts, ..
            } if !self.unreadable(cx) => definition
                .fields()
                .iter()
                .zip(drafts)
                .enumerate()
                .filter(|(_, (field, draft))| error(field, draft).is_some())
                .map(|(index, _)| index)
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn step(&self, cursor: Option<usize>, by: isize, cx: &App) -> Option<usize> {
        let errors = self.errored(cx);
        if by > 0 {
            errors
                .iter()
                .copied()
                .find(|&field| cursor.is_none_or(|at| field > at))
                .or_else(|| errors.first().copied())
        } else {
            errors
                .iter()
                .rev()
                .copied()
                .find(|&field| cursor.is_none_or(|at| field < at))
                .or_else(|| errors.last().copied())
        }
    }

    pub(super) fn item_of(&self, field: usize, cx: &App) -> usize {
        let (unreadable, stale) = self.leading(cx);
        usize::from(unreadable) + usize::from(stale) + field
    }

    pub(super) fn focus_handle(&self, field: usize, cx: &App) -> Option<FocusHandle> {
        if let Some(input) = self.text(field) {
            return Some(input.focus_handle(cx));
        }
        match &self.state {
            FormState::Fields { picks, .. } => picks.get(field).cloned().flatten(),
            FormState::Broken { .. } | FormState::Plain { .. } => None,
        }
    }

    pub(super) fn text(&self, field: usize) -> Option<Entity<Input>> {
        match &self.state {
            FormState::Fields { texts, .. } => texts.get(field).cloned().flatten(),
            FormState::Broken { .. } | FormState::Plain { .. } => None,
        }
    }

    fn draft(&self, index: usize) -> Option<&Draft> {
        match &self.state {
            FormState::Fields { drafts, .. } => drafts.get(index).map(|draft| &draft.draft),
            FormState::Broken { .. } | FormState::Plain { .. } => None,
        }
    }

    fn typed(&mut self, index: usize, text: SharedString, cx: &mut Context<Self>) {
        let draft = match self.draft(index) {
            Some(Draft::Entries { entries, .. }) => Draft::Entries {
                entries: entries.clone(),
                typing: text,
            },
            _ => Draft::Text(text),
        };
        self.set_draft(index, draft, cx);
    }

    fn add_typed(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let Some(Draft::Entries { entries, typing }) = self.draft(index) else {
            return false;
        };
        if typing.is_empty() {
            return false;
        }
        let entries = with_entries(entries.clone(), entries.len(), typing);
        self.set_draft(
            index,
            Draft::Entries {
                entries,
                typing: SharedString::default(),
            },
            cx,
        );
        if let Some(input) = self.text(index) {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        true
    }

    fn change_entries(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut Vec<SharedString>),
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Draft::Entries { entries, typing }) = self.draft(index) else {
            return false;
        };
        let (mut entries, typing) = (entries.clone(), typing.clone());
        change(&mut entries);
        let emptied = entries.is_empty();
        self.set_draft(index, Draft::Entries { entries, typing }, cx);
        emptied
    }

    pub(super) fn set_draft(&mut self, index: usize, draft: Draft, cx: &mut Context<Self>) {
        let FormState::Fields {
            definition,
            drafts,
            texts,
            ..
        } = &mut self.state
        else {
            return;
        };
        let (Some(field), Some(slot)) = (definition.fields().get(index), drafts.get_mut(index))
        else {
            return;
        };
        if matches!(draft, Draft::Text(_) | Draft::Entries { .. }) && slot.draft == draft {
            return;
        }
        *slot = FieldDraft { draft, stale: None };
        self.touched.insert(index);
        if let Some(Some(input)) = texts.get(index) {
            let invalid = self.visits.shows_error(index) && error(field, slot).is_some();
            input.update(cx, |input, cx| input.set_invalid(invalid, cx));
        }
        self.store(cx);
    }

    pub(super) fn reset(&mut self, cx: &mut Context<Self>) {
        let FormState::Fields {
            definition,
            drafts,
            texts,
            ..
        } = &mut self.state
        else {
            return;
        };
        for (field, draft) in definition.fields().iter().zip(drafts.iter_mut()) {
            *draft = FieldDraft {
                draft: starting(field),
                stale: None,
            };
        }
        show_drafts(definition, drafts, texts, &self.visits, cx);
        self.touch(|_| true);
        self.store(cx);
    }

    pub(super) fn touched(&self) -> bool {
        !self.touched.is_empty()
    }

    pub(super) fn touch(&mut self, wanted: impl Fn(&InputField) -> bool) {
        let fields = self.definition().map_or(&[][..], Definition::fields);
        let touched: Vec<usize> = fields
            .iter()
            .enumerate()
            .filter(|(_, field)| wanted(field))
            .map(|(index, _)| index)
            .collect();
        self.touched.extend(touched);
    }

    pub(super) fn refill(&mut self, fresh: &[FieldDraft], cx: &mut Context<Self>) {
        let FormState::Fields {
            definition,
            drafts,
            texts,
            ..
        } = &mut self.state
        else {
            return;
        };
        let mut changed = false;
        for (index, (draft, fresh)) in drafts.iter_mut().zip(fresh).enumerate() {
            if !self.touched.contains(&index) && draft != fresh {
                draft.clone_from(fresh);
                changed = true;
            }
        }
        if changed {
            show_drafts(definition, drafts, texts, &self.visits, cx);
            cx.notify();
        }
    }

    pub(super) fn holds_edits(&self) -> bool {
        self.touched() && self.edited() != self.saved
    }

    pub(super) fn detach(&mut self) -> Option<Unfinished> {
        self._store = None;
        self.presets = presets::State::default();
        let FormState::Fields {
            definition, drafts, ..
        } = std::mem::replace(&mut self.state, FormState::Plain { unread: None })
        else {
            return None;
        };
        if !self.touched()
            || (self.source.script().is_none() || self.saved.is_some())
                && values(&definition, &drafts).is_some()
        {
            return None;
        }
        Some(Unfinished {
            source: std::mem::replace(&mut self.source, Source::Queued(None)),
            definition,
            drafts,
            saved: self.saved.take(),
        })
    }

    pub(super) fn restore(&mut self, unfinished: Unfinished, cx: &mut Context<Self>) {
        let recovered = unfinished.saved.is_none()
            && self.saved.as_ref().is_some_and(Values::is_empty)
            && self
                .source
                .script()
                .is_some_and(|script| script_inputs::started_fresh(script, cx));
        if let FormState::Fields {
            definition,
            drafts,
            texts,
            ..
        } = &mut self.state
            && self.source == unfinished.source
            && *definition == unfinished.definition
            && (self.saved == unfinished.saved || recovered)
        {
            *drafts = unfinished.drafts;
            show_drafts(definition, drafts, texts, &self.visits, cx);
            self.touch(|_| true);
            if recovered {
                self.store(cx);
            }
        }
    }

    fn store(&mut self, cx: &mut Context<Self>) {
        self.reload_requested = false;
        self.presets.undo = None;
        if !self.current() {
            return;
        }
        let edited = self.edited();
        if let (Some(script), Some(edited)) = (self.source.script(), &edited)
            && !script_inputs::unreadable(script, cx)
        {
            script_inputs::save(script, edited.clone(), cx);
        }
        cx.emit(Edited(edited));
        cx.notify();
    }

    fn sync_saved(&mut self, cx: &mut Context<Self>) {
        let Some(script) = self.source.script() else {
            return;
        };
        cx.notify();
        let saved = saved_values(script, cx);
        let reloaded = self.reload_requested && !script_inputs::unsaved(script, cx);
        if (!reloaded && saved == self.saved) || !self.current() {
            return;
        }
        if reloaded {
            self.reload_requested = false;
            self.touched.clear();
        }
        self.presets.undo = None;
        let unfinished = self.holds_edits() && self.edited().is_none();
        let readable_before = std::mem::replace(&mut self.saved, saved.clone()).is_some();
        if unfinished && readable_before {
            return;
        }
        let (
            Some(saved),
            FormState::Fields {
                definition,
                drafts: shown,
                texts,
                ..
            },
        ) = (saved, &mut self.state)
        else {
            return;
        };
        let own = values(definition, shown);
        if !readable_before && saved.is_empty() && script_inputs::started_fresh(script, cx) {
            if let Some(own) = own {
                script_inputs::save(script, own, cx);
            }
            return;
        }
        let fresh = drafts(definition, &saved);
        if (!reloaded && own.as_ref() == Some(&saved)) || fresh == *shown {
            return;
        }
        *shown = fresh;
        show_drafts(definition, shown, texts, &self.visits, cx);
    }

    fn unreadable(&self, cx: &App) -> bool {
        self.source
            .script()
            .is_some_and(|s| script_inputs::unreadable(s, cx))
    }

    fn leading(&self, cx: &App) -> (bool, bool) {
        let stale = match &self.state {
            FormState::Fields { drafts, .. } => drafts.iter().any(|draft| draft.stale.is_some()),
            FormState::Broken { .. } | FormState::Plain { .. } => false,
        };
        let store = self.source.script().is_some_and(|s| {
            needs_script_recovery(s, cx)
                || script_inputs::unsaved(s, cx)
                || script_inputs::conflict(s, cx).is_some()
        });
        (store, stale)
    }
}

fn saved_values(script: &std::path::Path, cx: &App) -> Option<Values> {
    script_inputs::inputs(script, cx).map(|inputs| inputs.current.clone())
}

fn show_drafts(
    definition: &Definition,
    drafts: &[FieldDraft],
    texts: &[Option<Entity<Input>>],
    visits: &Visits,
    cx: &mut App,
) {
    let fields = definition.fields().iter().zip(drafts).zip(texts);
    for (index, ((field, draft), input)) in fields.enumerate() {
        if let (Some(input), Draft::Text(text) | Draft::Entries { typing: text, .. }) =
            (input, &draft.draft)
        {
            let invalid = visits.shows_error(index) && error(field, draft).is_some();
            let text = text.clone();
            input.update(cx, |input, cx| {
                if input.text() != text.as_ref() {
                    input.set_text(text, cx);
                }
                input.set_invalid(invalid, cx);
            });
        }
    }
}

const UNREADABLE: &str = "Couldn't open saved inputs";
const COMMAS: &str = "Separate entries with commas";

pub(super) fn needs_script_recovery(script: &Path, cx: &App) -> bool {
    cx.global::<script_inputs::ScriptInputStore>()
        .open_error()
        .is_none()
        && script_inputs::unreadable(script, cx)
}

fn io_message(error: &std::io::Error) -> &'static str {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::PermissionDenied => "Allow access to your Mira folder.",
        ErrorKind::StorageFull => "Free up disk space and try again.",
        _ => "Check your Mira folder and try again.",
    }
}

pub(super) fn global_alert(cx: &App) -> Option<Alert> {
    let store = cx.global::<script_inputs::ScriptInputStore>();
    let mut message = io_message(store.open_error()?).to_owned();
    if let Some(missed) = crate::schedules::missed_runs(cx) {
        message.push(' ');
        message.push_str(missed);
    }
    Some(
        Alert::new("inputs-unreadable", Tone::Warning, UNREADABLE)
            .body(message)
            .action(
                Button::new("inputs-retry", "Try again")
                    .size(Size::Small)
                    .busy(store.recovering())
                    .on_click(|_, _, cx| script_inputs::ScriptInputStore::retry(cx)),
            ),
    )
}

pub(super) fn unreadable_alert(entry: PathBuf, shown: &Path, cx: &App) -> Alert {
    if let Some(alert) = global_alert(cx) {
        return alert;
    }
    let recovery = script_inputs::Recovery::shown(shown, cx);
    use script_inputs::RecoveryProblem;
    let (message, button) = match recovery.problem() {
        RecoveryProblem::Unsupported => {
            return Alert::new("inputs-unreadable", Tone::Warning, UNREADABLE)
                .body("These saved inputs were created by a newer version of Mira. Update Mira to open them.");
        }
        RecoveryProblem::Io(error) | RecoveryProblem::Adoption(_, error) => (
            io_message(error).to_owned(),
            Button::new("inputs-retry", "Try again"),
        ),
        RecoveryProblem::Package(root) => (
            format!(
                "Check {} in {} or restore it from a backup.",
                crate::packages::RECEIPT,
                root.file_name()
                    .unwrap_or(root.as_os_str())
                    .to_string_lossy()
            ),
            Button::new("inputs-retry", "Try again"),
        ),
        RecoveryProblem::Corrupt(_) => (
            "The file is damaged. Starting fresh resets this script's inputs and clears its presets.".into(),
            Button::new("inputs-start-fresh", "Start fresh"),
        ),
    };
    Alert::new("inputs-unreadable", Tone::Warning, UNREADABLE)
        .body(message)
        .action(
            button
                .size(Size::Small)
                .on_click(move |_, _, cx| recovery.run(&entry, cx)),
        )
}

struct Visit {
    form: WeakEntity<InputsForm>,
    index: usize,
    focus: FocusHandle,
    pressed_elsewhere: bool,
    _leaves: Subscription,
}

impl Visit {
    fn new(
        form: WeakEntity<InputsForm>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let leaves = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            if !this.pressed_elsewhere {
                this.end(window, cx);
            }
        });
        Self {
            form,
            index,
            focus,
            pressed_elsewhere: false,
            _leaves: leaves,
        }
    }

    fn released(&mut self, window: &mut Window, cx: &mut App) {
        let pressed = std::mem::take(&mut self.pressed_elsewhere);
        if pressed && !self.focus.contains_focused(window, cx) {
            self.end(window, cx);
        }
    }

    fn end(&self, window: &mut Window, cx: &mut App) {
        let (form, index) = (self.form.clone(), self.index);
        window.defer(cx, move |_, cx| {
            let _ = form.update(cx, |form, cx| form.visited(index, cx));
        });
    }
}

#[derive(IntoElement)]
struct Visited {
    form: WeakEntity<InputsForm>,
    index: usize,
    field: Div,
}

impl RenderOnce for Visited {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { form, index, field } = self;
        let key = SharedString::from(format!("visit-{}-{index}", form.entity_id()));
        let visit =
            window.use_keyed_state(key, cx, |window, cx| Visit::new(form, index, window, cx));
        let released = |visit: &Entity<Visit>| {
            let visit = visit.clone();
            move |_: &MouseUpEvent, window: &mut Window, cx: &mut App| {
                visit.update(cx, |visit, cx| visit.released(window, cx));
            }
        };
        field
            .track_focus(&visit.read(cx).focus)
            .capture_any_mouse_up(released(&visit))
            .on_mouse_up_out(MouseButton::Left, released(&visit))
            .on_mouse_down_out(move |event, window, cx| {
                visit.update(cx, |visit, cx| {
                    if visit.focus.contains_focused(window, cx) {
                        visit.pressed_elsewhere = event.button == MouseButton::Left;
                    }
                });
            })
    }
}

pub(super) fn elements(form: &Entity<InputsForm>, theme: &Theme, cx: &App) -> Vec<AnyElement> {
    let layout = theme.layout;
    let inputs = form.read(cx);
    let (definition, drafts, texts, picks) = match &inputs.state {
        FormState::Broken { title, message } => {
            return vec![
                Alert::new("script-broken", Tone::Danger, *title)
                    .body(message.clone())
                    .into_any_element(),
            ];
        }
        FormState::Plain { unread } => return vec![no_inputs(theme, unread.as_ref())],
        FormState::Fields {
            definition,
            drafts,
            texts,
            picks,
            ..
        } => (definition, drafts, texts, picks),
    };
    let this = form.downgrade();
    let saved = inputs.source.script().is_some();
    let (store, stale) = inputs.leading(cx);
    let store = store.then(|| {
        if let Source::Saved(file) = &inputs.source
            && inputs.unreadable(cx)
        {
            unreadable_alert(file.entry.clone(), &file.selected, cx)
        } else if let Some(script) = inputs.source.script()
            && let Some(change) = script_inputs::disk_change(script, cx)
        {
            use script_inputs::DiskChange;
            let (title, body) = match change {
                DiskChange::Modified => (
                    "Saved inputs changed",
                    "Reloading discards your unsaved input and preset changes.",
                ),
                DiskChange::Deleted => (
                    "Saved inputs were deleted",
                    "Reloading discards your unsaved changes and restores default inputs.",
                ),
                DiskChange::Damaged => (
                    "Saved inputs are damaged",
                    "You have unsaved changes. Fix or restore the saved inputs file before reloading.",
                ),
                DiskChange::Newer => (
                    "Unsaved changes",
                    "Update Mira to read the newer input format.",
                ),
                DiskChange::Unavailable => (
                    "Unsaved changes",
                    "Couldn't reload inputs. Check access to your Mira folder.",
                ),
            };
            let this = this.clone();
            Alert::new("inputs-unsaved", Tone::Warning, title)
                .body(body)
                .action(
                    Button::new("inputs-reload", "Reload")
                        .size(Size::Small)
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |form, cx| {
                                if let Some(script) = form.source.script() {
                                    form.reload_requested = true;
                                    script_inputs::reload(script, cx);
                                }
                            });
                        }),
                )
        } else if let Some(script) = inputs.source.script()
            && !script_inputs::unsaved(script, cx)
            && let Some(backup) = script_inputs::conflict(script, cx)
        {
            let backup = backup.to_owned();
            let shown = backup.clone();
            let script = script.to_owned();
            Alert::new("inputs-conflict", Tone::Warning, "Some saved inputs differ")
                .body("Review the other values in Finder.")
                .action(
                    h_flex()
                        .gap(layout.space(1.0))
                        .child(
                            Button::new("show-backup", "Show backup")
                                .size(Size::Small)
                                .on_click(move |_, _, cx| cx.reveal_path(&backup)),
                        )
                        .child(
                            Button::icon("dismiss-conflict", Icon::X, "Dismiss warning")
                                .variant(Variant::Ghost)
                                .size(Size::Small)
                                .tooltip("Dismiss warning and keep the backup")
                                .on_click(move |_, _, cx| {
                                    script_inputs::dismiss_conflict(&script, &shown, cx)
                                }),
                        ),
                )
        } else {
            Alert::new("inputs-unsaved", Tone::Warning, "Couldn't save inputs")
                .body("Your changes stay active until Mira quits. Edit any input to try saving again.")
        }
    });
    let stale = stale.then(|| {
        let this = this.clone();
        h_flex()
            .justify_between()
            .gap(layout.space(3.0))
            .child(muted(
                theme,
                if saved {
                    "Some saved values don't fit this script anymore."
                } else {
                    "Some queued values don't fit this script anymore."
                },
            ))
            .child(
                Button::new("inputs-reset", "Reset")
                    .size(Size::Small)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |form, cx| form.reset(cx));
                    }),
            )
    });
    let fields =
        definition
            .fields()
            .iter()
            .zip(drafts)
            .enumerate()
            .map(|(index, (field, draft))| {
                let set = {
                    let this = this.clone();
                    move |draft: Draft, cx: &mut App| {
                        let _ = this.update(cx, |form, cx| form.set_draft(index, draft, cx));
                    }
                };
                let label = SharedString::from(field.label.clone());
                let chips = match (&draft.draft, &texts[index]) {
                    (Draft::Entries { entries, .. }, Some(input)) if !entries.is_empty() => {
                        Some(entry_chips(
                            this.clone(),
                            index,
                            label.clone(),
                            entries,
                            input.focus_handle(cx),
                        ))
                    }
                    _ => None,
                };
                let control = match (&field.kind, &draft.draft, &texts[index]) {
                    (InputKind::Boolean { .. }, Draft::Toggle(on), _) => {
                        let state = if *on {
                            CheckedState::Checked
                        } else {
                            CheckedState::Unchecked
                        };
                        Checkbox::new(("input", index), label.clone(), state)
                            .when_some(picks[index].clone(), Checkbox::focus)
                            .on_toggle(move |on, _, cx| set(Draft::Toggle(on), cx))
                            .into_any_element()
                    }
                    (InputKind::Select { options, .. }, Draft::Choice(chosen), _) => Select::new(
                        ("input", index),
                        label.clone(),
                        options.iter().cloned().map(SharedString::from),
                        *chosen,
                    )
                    .placeholder("Choose…")
                    .full_width()
                    .when_some(picks[index].clone(), Select::focus)
                    .invalid(inputs.shown_error(index).is_some())
                    .on_select(move |chosen, _, cx| set(Draft::Choice(Some(chosen)), cx))
                    .into_any_element(),
                    (InputKind::MultiSelect { options, .. }, Draft::Choices(chosen), _) => {
                        let set = Rc::new(set);
                        v_flex()
                            .gap(layout.space(1.0))
                            .children(options.iter().enumerate().map(|(option, name)| {
                                let set = set.clone();
                                let chosen = chosen.clone();
                                let state = if chosen[option] {
                                    CheckedState::Checked
                                } else {
                                    CheckedState::Unchecked
                                };
                                Checkbox::new(
                                    SharedString::from(format!("input-{index}-{option}")),
                                    name.clone(),
                                    state,
                                )
                                .when_some(
                                    picks[index].as_ref().filter(|_| option == 0).cloned(),
                                    Checkbox::focus,
                                )
                                .on_toggle(move |on, _, cx| {
                                    let mut chosen = chosen.clone();
                                    chosen[option] = on;
                                    set(Draft::Choices(chosen), cx);
                                })
                            }))
                            .into_any_element()
                    }
                    (_, _, Some(input)) => input.clone().into_any_element(),
                    _ => div().into_any_element(),
                };
                let control = match field.kind {
                    InputKind::Boolean { .. } => control,
                    InputKind::Text {
                        required: false, ..
                    }
                    | InputKind::MultiText {
                        required: false, ..
                    } => mira_ui::primitives::Field::new(format!("{label} · optional"), control)
                        .into_any_element(),
                    _ => mira_ui::primitives::Field::new(label, control).into_any_element(),
                };
                let starts_group = field.group.is_some()
                    && definition
                        .fields()
                        .get(index.wrapping_sub(1))
                        .map(|previous| &previous.group)
                        != Some(&field.group);
                v_flex()
                    .debug_selector(move || format!("input-{index}"))
                    .gap(layout.space(1.0))
                    .when_some(
                        field.group.clone().filter(|_| starts_group),
                        |column, group| {
                            column.child(
                                div()
                                    .pt(layout.space(2.0))
                                    .text_body(theme.typography)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(group),
                            )
                        },
                    )
                    .child(control)
                    .map(
                        |column| match (inputs.shown_error(index), &field.description) {
                            (Some(problem), _) => column
                                .child(note(problem, true, theme).text_color(theme.destructive)),
                            (None, Some(description)) => {
                                column.child(note(description.clone(), true, theme))
                            }
                            (None, None) => column,
                        },
                    )
                    .when(
                        matches!(field.kind, InputKind::MultiText { .. }),
                        |column| column.child(note(COMMAS, true, theme)),
                    )
                    .when_some(chips, |column, chips| {
                        column.child(div().mt(layout.space(1.0)).child(chips))
                    })
                    .map(|field| {
                        if matches!(inputs.visits, Visits::Counted(_)) {
                            let form = this.clone();
                            Visited { form, index, field }.into_any_element()
                        } else {
                            field.into_any_element()
                        }
                    })
            });
    store
        .map(IntoElement::into_any_element)
        .into_iter()
        .chain(stale.map(IntoElement::into_any_element))
        .chain(fields.map(IntoElement::into_any_element))
        .collect()
}

pub(super) fn no_inputs(theme: &Theme, unread: Option<&SharedString>) -> AnyElement {
    match unread {
        None => div()
            .id("no-inputs")
            .role(gpui::Role::Status)
            .aria_label("This script has no inputs.")
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(muted(theme, "This script has no inputs."))
            .into_any_element(),
        Some(_) => Alert::new(
            "options-unread",
            Tone::Warning,
            "Couldn't read script inputs",
        )
        .body("This script will run with saved inputs and defaults.")
        .into_any_element(),
    }
}

fn entry_chips(
    form: WeakEntity<InputsForm>,
    index: usize,
    label: SharedString,
    entries: &[SharedString],
    input: FocusHandle,
) -> Chips {
    let shown: Rc<[SharedString]> = entries.into();
    let change = move |at: usize, change: &dyn Fn(&mut Vec<SharedString>, usize), cx: &mut App| {
        let Some(entry) = shown.get(at) else {
            return false;
        };
        form.update(cx, |form, cx| {
            form.change_entries(
                index,
                |entries| {
                    if let Some(at) = entries.iter().position(|known| known == entry) {
                        change(entries, at);
                    }
                },
                cx,
            )
        })
        .unwrap_or(false)
    };
    let change = Rc::new(change);
    let (removing, editing, moving) = (change.clone(), change.clone(), change);
    Chips::new(("input-entries", index), label, entries.iter().cloned())
        .on_remove(move |at, window, cx| {
            if removing(at, &|entries, at| drop(entries.remove(at)), cx) {
                window.focus(&input, cx);
            }
        })
        .on_edit(move |at, text, _, cx| {
            if text.split(',').all(|entry| entry.trim().is_empty()) {
                return;
            }
            editing(
                at,
                &|entries, at| {
                    entries.remove(at);
                    *entries = with_entries(std::mem::take(entries), at, &text);
                },
                cx,
            );
        })
        .on_reorder(move |from, to, _, cx| {
            moving(
                from,
                &|entries, from| {
                    let entry = entries.remove(from);
                    entries.insert(to.min(entries.len()), entry);
                },
                cx,
            );
        })
}

pub(super) fn error_steps(
    errors: usize,
    theme: &Theme,
    step: impl Fn(&isize, &mut Window, &mut App) + 'static,
) -> [AnyElement; 3] {
    let label = SharedString::from(super::manager::plural(errors, "error"));
    let step = Rc::new(step);
    let button = |id: &'static str, glyph: Icon, name: &'static str, by: isize| {
        let step = step.clone();
        Button::icon(id, glyph, name)
            .variant(Variant::Ghost)
            .size(Size::Small)
            .hide_tooltip()
            .on_click(move |_, window, cx| step(&by, window, cx))
            .into_any_element()
    };
    [
        div()
            .pr(theme.space(1.0))
            .child(status_text("input-errors", label))
            .into_any_element(),
        button("previous-error", Icon::ChevronUp, "Previous error", -1),
        button("next-error", Icon::ChevronDown, "Next error", 1),
    ]
}

pub(super) fn reveal_item(
    scroll: &ScrollHandle,
    index: usize,
    above: Pixels,
    below: Pixels,
) -> bool {
    let Some(item) = scroll.bounds_for_item(index) else {
        return false;
    };
    let viewport = scroll.bounds();
    let shown = scroll.offset();
    let mut offset = shown;
    let top = item.top() + offset.y;
    let bottom = item.bottom() + offset.y;
    if top < viewport.top() + above {
        offset.y += viewport.top() + above - top;
    } else if bottom > viewport.bottom() - below {
        offset.y -= (bottom - (viewport.bottom() - below)).min(top - (viewport.top() + above));
    }
    offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.0));
    scroll.set_offset(offset);
    offset != shown
}

pub(super) fn status_text(
    id: &'static str,
    text: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let text = text.into();
    div()
        .id(id)
        .role(gpui::Role::Status)
        .aria_label(text.clone())
        .child(text)
}
