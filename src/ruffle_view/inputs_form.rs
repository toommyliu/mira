pub(super) mod presets;
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use futures::FutureExt as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity,
    Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, Tone,
    components::{Chips, Empty},
    h_flex,
    primitives::{
        Alert, Button, Checkbox, CheckedState, Icon, Input, InputEvent, Select, Switch,
        button::{Size, Variant},
    },
    v_flex,
};

use super::{
    form::{muted, note},
    script_form::{Draft, FieldDraft, drafts, error, starting, values, with_entries},
};
use crate::{
    script_inputs::{self, Declared, Definition, ExtractError, Kind, Meta, Values},
    scripting::{self, catalog::file_name},
};

#[derive(Debug)]
pub(crate) enum InputError {
    Script(&'static str, String),
    DotnetUnavailable(scripting::RuntimeFailure),
}

impl InputError {
    pub(crate) fn invalid(message: String) -> Self {
        Self::Script("This script's inputs are invalid", message)
    }
}

pub(crate) type Read = Result<Declared, InputError>;
pub(super) type Inspected = (Read, Option<SharedString>);

fn read_skua(
    script: &Path,
    discovery: scripting::SkuaDiscovery,
    stopped: &dyn Fn() -> bool,
) -> Option<Inspected> {
    match scripting::describe_skua(script, discovery, stopped) {
        Ok((described, _)) => Some(skua_read(Ok(described))),
        Err(scripting::SkuaHalt::Failed(message)) => Some(skua_read(Err(message))),
        Err(scripting::SkuaHalt::Runtime(message)) => {
            Some((Err(InputError::DotnetUnavailable(message)), None))
        }
        Err(scripting::SkuaHalt::Stopped) => None,
    }
}

pub(super) fn read_for_tab(
    script: PathBuf,
    exit: crate::ruffle::PlayerExit,
    discovery: scripting::SkuaDiscovery,
    cx: &mut App,
) -> impl Future<Output = Option<Inspected>> + use<> {
    if !crate::packages::is_skua_script(&script) {
        return read_static(script, cx)
            .map(|read| Some((read, None)))
            .left_future();
    }
    let (send, result) = tokio::sync::oneshot::channel();
    let started = crate::worker::Worker::spawn("mira-skua-inputs", move || {
        let read = read_skua(&script, discovery, &|| exit.stopped() || send.is_closed());
        let _ = send.send(read);
    })
    .map(|worker| worker.track((), None, cx));
    async move {
        if let Err(error) = started {
            return Some(skua_read(Err(error.to_string())));
        }
        result.await.unwrap_or_else(|_| {
            Some(skua_read(Err(
                "The input check stopped unexpectedly.".into()
            )))
        })
    }
    .right_future()
}

pub(crate) fn read_for_start(script: PathBuf, cx: &App) -> Task<Read> {
    if !crate::packages::is_skua_script(&script) {
        return read_static(script, cx);
    }
    cx.background_spawn(async move {
        read_skua(&script, scripting::SkuaDiscovery::Explicit, &|| false)
            .expect("nothing stops this read")
            .0
    })
}

pub(super) fn read_static(script: PathBuf, cx: &App) -> Task<Read> {
    cx.background_spawn(async move {
        let display = file_name(&script);
        let unreadable = |error| {
            InputError::Script(
                "This script can't be read",
                format!("Couldn't read {display}: {error}"),
            )
        };
        if crate::packages::is_skua_script(&script) {
            fs::File::open(&script).map_err(unreadable)?;
            return Ok(Declared {
                meta: Meta::default(),
                inputs: Ok(None),
            });
        }
        let text = fs::read_to_string(&script).map_err(unreadable)?;
        script_inputs::extract(&display, &script, &text).map_err(|error| match error {
            ExtractError::Syntax(message) => {
                InputError::Script("This script has a syntax error", message)
            }
            ExtractError::Meta(message) => {
                InputError::Script("This script's meta is invalid", message)
            }
        })
    })
}

pub(super) fn skua_read(described: Result<scripting::SkuaDescribed, String>) -> Inspected {
    let (inputs, unread) = match described {
        Err(message) => {
            return (
                Err(InputError::Script("Couldn't load Skua options", message)),
                None,
            );
        }
        Ok(scripting::SkuaDescribed::Inputs(definition)) => (definition, None),
        Ok(scripting::SkuaDescribed::Unread(reason)) => (None, Some(reason.into())),
    };
    let declared = Declared {
        meta: Meta::default(),
        inputs: Ok(inputs),
    };
    (Ok(declared), unread)
}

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

pub(super) struct InputsForm {
    source: Source,
    pub(super) meta: Meta,
    pub(super) state: FormState,
    saved: Option<Values>,
    touched: bool,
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
        read: Read,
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
        read: Read,
        unread: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(Source::Queued(file), read, unread, values, cx)
    }

    fn new(
        source: Source,
        read: Read,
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
                        (".NET unavailable", error.into_message())
                    }
                };
                FormState::Broken {
                    title,
                    message: message.into(),
                }
            }
            Ok(None) => FormState::Plain { unread },
            Ok(Some(definition)) => {
                let drafts = drafts(&definition, shown);
                let mut texts = Vec::new();
                let picks = definition
                    .fields()
                    .iter()
                    .map(|field| {
                        matches!(
                            field.kind,
                            Kind::Boolean { .. } | Kind::Select { .. } | Kind::MultiSelect { .. }
                        )
                        .then(|| cx.focus_handle())
                    })
                    .collect();
                let mut changes = Vec::new();
                for (index, (field, draft)) in definition.fields().iter().zip(&drafts).enumerate() {
                    let (text, placeholder) = match &draft.draft {
                        Draft::Text(text) => (text.clone(), None),
                        Draft::Entries { typing, .. } => {
                            (typing.clone(), Some("Separate entries with commas"))
                        }
                        Draft::Toggle(_) | Draft::Choice(_) | Draft::Choices(_) => {
                            texts.push(None);
                            continue;
                        }
                    };
                    let invalid = error(field, draft).is_some();
                    let label = field.label.clone();
                    let input = cx.new(|cx| {
                        let mut input = Input::new(label, cx);
                        if let Some(placeholder) = placeholder {
                            input = input.placeholder(placeholder);
                        }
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
            touched: false,
            reload_requested: false,
            presets: presets::State::default(),
            _store: None,
        }
    }

    pub(super) fn definition(&self) -> Option<&Definition> {
        match &self.state {
            FormState::Fields { definition, .. } => Some(definition),
            FormState::Broken { .. } | FormState::Plain { .. } => None,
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

    pub(super) fn step(
        &self,
        cursor: Option<usize>,
        by: isize,
        cx: &App,
    ) -> Option<(usize, usize)> {
        let errored = self.errored(cx);
        let count = errored.len() as isize;
        if count == 0 {
            return None;
        }
        let next = match cursor {
            Some(at) => (at as isize + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        } as usize;
        Some((next, errored[next]))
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
        self.touched = true;
        if let Some(Some(input)) = texts.get(index) {
            let invalid = error(field, slot).is_some();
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
        show_drafts(definition, drafts, texts, cx);
        self.touched = true;
        self.store(cx);
    }

    pub(super) fn holds_edits(&self) -> bool {
        self.touched && self.edited() != self.saved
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
        if !self.touched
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
            self.touched = true;
            show_drafts(definition, drafts, texts, cx);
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
            self.touched = false;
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
        show_drafts(definition, shown, texts, cx);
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
    cx: &mut App,
) {
    for ((field, draft), input) in definition.fields().iter().zip(drafts).zip(texts) {
        if let (Some(input), Draft::Text(text) | Draft::Entries { typing: text, .. }) =
            (input, &draft.draft)
        {
            let invalid = error(field, draft).is_some();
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

pub(super) fn needs_script_recovery(script: &Path, cx: &App) -> bool {
    cx.global::<script_inputs::ScriptInputStore>()
        .open_error()
        .is_none()
        && script_inputs::unreadable(script, cx)
}

pub(super) fn global_alert(cx: &App) -> Option<Alert> {
    let path = cx
        .global::<script_inputs::ScriptInputStore>()
        .recovery_path()?;
    Some(unreadable_alert(path.to_owned(), path, cx))
}

pub(super) fn unreadable_alert(entry: PathBuf, shown: &Path, cx: &App) -> Alert {
    let recovery = script_inputs::Recovery::shown(shown, cx);
    use script_inputs::Problem;
    use std::io::ErrorKind;
    let (title, mut message, button) = match recovery.problem() {
        Problem::Unsupported => {
            return Alert::new("inputs-unreadable", Tone::Warning, "Newer input format")
                .body("Update Mira to read these inputs.");
        }
        Problem::Io(error) | Problem::Adoption(_, error) => (
            "Inputs unavailable",
            match error.kind() {
                ErrorKind::PermissionDenied => "Allow access to your Mira folder.".into(),
                ErrorKind::StorageFull => "Free up disk space and try again.".into(),
                ErrorKind::IsADirectory | ErrorKind::NotADirectory => {
                    "Check the files in your Mira folder.".into()
                }
                _ => error.to_string(),
            },
            Button::new("inputs-retry", "Retry"),
        ),
        Problem::Record(path) => (
            "Damaged migration record",
            format!(
                "Restore {} from backup.",
                path.file_name().unwrap().display()
            ),
            Button::new("inputs-retry", "Retry"),
        ),
        Problem::Corrupt(_) => (
            "Damaged inputs",
            "Back up and reset.".into(),
            Button::new("inputs-start-fresh", "Start fresh"),
        ),
    };
    if crate::schedules::paused_by(cx).is_some() {
        if !message.ends_with(['.', '!', '?']) {
            message.push('.');
        }
        message.push(' ');
        message.push_str(crate::schedules::RECOVERY_WARNING);
    }
    Alert::new("inputs-unreadable", Tone::Warning, title)
        .body(message)
        .action(
            button
                .size(Size::Small)
                .busy(cx.global::<script_inputs::ScriptInputStore>().recovering())
                .on_click(move |_, _, cx| recovery.run(&entry, cx)),
        )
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
        FormState::Plain { unread } => return vec![no_inputs(unread.as_ref())],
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
                    "Inputs changed on disk",
                    "Reload discards unsaved inputs and preset changes.",
                ),
                DiskChange::Deleted => (
                    "Saved inputs deleted",
                    "Reload discards unsaved changes and restores defaults.",
                ),
                DiskChange::Damaged => (
                    "Unsaved changes",
                    "Repair the damaged inputs before reloading.",
                ),
                DiskChange::Newer => (
                    "Unsaved changes",
                    "Update Mira to read the newer input format.",
                ),
                DiskChange::Unavailable => (
                    "Unsaved changes",
                    "Couldn’t reload inputs. Check access to your Mira folder.",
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
            Alert::new("inputs-unsaved", Tone::Warning, "Inputs couldn't be saved")
                .body("They apply until Mira quits. Your next change tries saving them again.")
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
                    (Kind::Boolean { .. }, Draft::Toggle(on), _) => {
                        Switch::new(("input", index), label.clone(), *on)
                            .trailing()
                            .when_some(picks[index].clone(), Switch::focus)
                            .on_toggle(move |on, _, cx| set(Draft::Toggle(on), cx))
                            .into_any_element()
                    }
                    (Kind::Select { options, .. }, Draft::Choice(chosen), _) => Select::new(
                        ("input", index),
                        label.clone(),
                        options.iter().cloned().map(SharedString::from),
                        *chosen,
                    )
                    .placeholder("Choose…")
                    .full_width()
                    .when_some(picks[index].clone(), Select::focus)
                    .invalid(error(field, draft).is_some())
                    .on_select(move |chosen, _, cx| set(Draft::Choice(Some(chosen)), cx))
                    .into_any_element(),
                    (Kind::MultiSelect { options, .. }, Draft::Choices(chosen), _) => {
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
                    (kind, _, Some(input)) => div()
                        .when(matches!(kind, Kind::Number { .. }), |slot| {
                            slot.flex_none().w(px(80.0))
                        })
                        .child(input.clone())
                        .into_any_element(),
                    _ => div().into_any_element(),
                };
                let control = match field.kind {
                    Kind::Boolean { .. } => control,
                    Kind::Number { .. } => h_flex()
                        .justify_between()
                        .gap(layout.space(2.0))
                        .child(div().min_w_0().font_weight(FontWeight::MEDIUM).child(label))
                        .child(control)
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
                    .gap(layout.space(1.0))
                    .when_some(
                        field.group.clone().filter(|_| starts_group),
                        |column, group| {
                            column.child(
                                div()
                                    .pt(layout.space(2.0))
                                    .text_caption(theme.typography)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .child(group),
                            )
                        },
                    )
                    .child(control)
                    .map(|column| match (error(field, draft), &field.description) {
                        (Some(problem), _) => {
                            column.child(note(problem, true, theme).text_color(theme.destructive))
                        }
                        (None, Some(description)) => {
                            column.child(note(description.clone(), true, theme))
                        }
                        (None, None) => column,
                    })
                    .when_some(chips, |column, chips| {
                        column.child(div().mt(layout.space(1.0)).child(chips))
                    })
            });
    store
        .map(IntoElement::into_any_element)
        .into_iter()
        .chain(stale.map(IntoElement::into_any_element))
        .chain(fields.map(IntoElement::into_any_element))
        .collect()
}

pub(super) fn no_inputs(unread: Option<&SharedString>) -> AnyElement {
    match unread {
        None => div()
            .id("no-inputs")
            .role(gpui::Role::Status)
            .aria_label("No inputs")
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(Empty::new("No inputs", "Nothing to set before it runs.").compact())
            .into_any_element(),
        Some(reason) => Alert::new(
            "options-unread",
            Tone::Warning,
            "Couldn't read this script's options",
        )
        .body(format!("It runs with saved values and defaults. {reason}"))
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
    let label: SharedString = match errors {
        1 => "1 error".into(),
        count => format!("{count} errors").into(),
    };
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

pub(super) fn status_text(id: &'static str, text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .role(gpui::Role::Status)
        .aria_label(text.clone())
        .child(text)
}
