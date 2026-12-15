use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EntityId, FocusHandle, Focusable as _,
    FontWeight, HighlightStyle, InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent,
    ParentElement as _, Pixels, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, WeakEntity,
    Window, actions, div, prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone, h_flex, nav,
    primitives::{
        Alert, Align, Button, Checkbox, CheckedState, Dialog, DropdownMenu, Field, Icon, Input,
        InputEvent, Kbd, List, ListItem, MenuItem, Numeric, Scrollbar, Select, Switch, Tab, Tabs,
        ToggleGroup,
        button::{Size, Variant},
        icon,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Changed, Client, RuffleView,
    client::{CloseSession, bar_separator},
    form, scripts,
    shown_tab::{self, ShownTab, Target},
};
use crate::{
    builder::{
        self, Anchor, Call, CheckKind, Filled, Group, Live, Node, Part, Place, Problem, Program,
        Saved, Section, Spec as _, Step, StepId, Template,
    },
    combat_profiles,
    domain::world::Location,
    packages::move_to_trash,
    scripting::{Launch, Supplied, Values},
    single_window::Spec,
};

actions!(
    mira,
    [
        SaveBuiltScript,
        NewBuiltScript,
        RunBuiltScript,
        DuplicateStep
    ]
);

const CONTEXT: &str = "ScriptBuilder";
const WIDTH: f32 = 1100.0;
const HEIGHT: f32 = 680.0;
const MIN_WIDTH: f32 = 900.0;
const MIN_HEIGHT: f32 = 440.0;

const PADDING: Pixels = px(16.0);
const LIST_INSET: Pixels = px(12.0);
const INDENT: Pixels = px(16.0);
const NUMBER_WIDTH: Pixels = px(22.0);
const SCRIPT_WIDTH: Pixels = px(180.0);
const PAGES_WIDTH: Pixels = px(520.0);
const TEXT_WIDTH: Pixels = px(140.0);
const WHOLE_WIDTH: Pixels = px(96.0);
const CHOICE_WIDTH: Pixels = px(180.0);
const CONDITION_WIDTH: Pixels = px(220.0);
const NEW_NAME: &str = "Untitled script";
const MAX_NAME: usize = 60;
const MAX_DESCRIPTION: usize = 200;
const MAX_TIMES: i64 = 1_000_000;
const MAX_TIMEOUT: i64 = 86_400;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-s", SaveBuiltScript, Some(CONTEXT)),
        KeyBinding::new("cmd-n", NewBuiltScript, Some(CONTEXT)),
        KeyBinding::new("cmd-enter", RunBuiltScript, Some(CONTEXT)),
        KeyBinding::new("cmd-d", DuplicateStep, Some(CONTEXT)),
    ]);
}

pub(super) fn close(client: EntityId, cx: &mut App) {
    shown_tab::close(client, |builder: &Builder| &builder.client, cx);
}

pub(crate) fn open(client: Entity<Client>, folder: PathBuf, target: Target, cx: &mut App) {
    shown_tab::open(
        Spec {
            name: "the script builder",
            title: "Script builder",
            size: size(px(WIDTH), px(HEIGHT)),
            min_size: size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            root: |builder: &Builder| &builder.focus,
        },
        client,
        |builder| &builder.client,
        move |builder, _, cx| {
            builder.retarget(target, cx);
            builder.rescan(cx);
        },
        move |client, window, cx| {
            let builder = cx.new(|cx| Builder::new(client, folder, target, window, cx));
            let weak = builder.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |builder, cx| builder.may_close(cx))
                    .unwrap_or(true)
            });
            builder
        },
        cx,
    );
}

enum Origin {
    Saved {
        path: PathBuf,
        program: Program,
        edited: bool,
    },
    New(Program),
}

struct Draft {
    origin: Origin,
    program: Program,
    selected: Option<Anchor>,
}

impl Draft {
    fn new(name: String) -> Self {
        let program = Program {
            name,
            ..Program::default()
        };
        Self {
            origin: Origin::New(program.clone()),
            program,
            selected: None,
        }
    }

    fn read(path: &Path) -> Result<Self, builder::ReadError> {
        let opened = builder::read(path)?;
        Ok(Self {
            origin: Origin::Saved {
                path: path.to_owned(),
                program: opened.program.clone(),
                edited: opened.edited,
            },
            program: opened.program,
            selected: None,
        })
    }

    fn path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::Saved { path, .. } => Some(path),
            Origin::New(_) => None,
        }
    }

    fn changed(&self) -> bool {
        let (Origin::Saved { program, .. } | Origin::New(program)) = &self.origin;
        self.program != *program
    }

    fn edited_by_hand(&self) -> bool {
        matches!(self.origin, Origin::Saved { edited: true, .. })
    }

    fn label(&self) -> SharedString {
        match self.program.name.trim() {
            "" => "Untitled".into(),
            name => name.to_owned().into(),
        }
    }

    fn unsaved(&self) -> Option<(&'static str, Tone)> {
        match (&self.origin, self.changed()) {
            (Origin::New(_), _) => Some(("Not saved yet", Tone::Accent)),
            (Origin::Saved { .. }, true) => Some(("Unsaved changes", Tone::Warning)),
            (Origin::Saved { .. }, false) => None,
        }
    }

    fn destination(&self, folder: &Path) -> Option<PathBuf> {
        let file = builder::file_name(&self.program.name)?;
        let folder = self.path().and_then(Path::parent).unwrap_or(folder);
        Some(folder.join(file))
    }
}

fn same_file(one: &Path, other: &Path) -> bool {
    matches!(
        (fs::canonicalize(one), fs::canonicalize(other)),
        (Ok(one), Ok(other)) if one == other
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Group(Group),
    Script,
}

impl Page {
    const COUNT: usize = Group::ALL.len() + 1;

    fn at(index: usize) -> Self {
        Group::ALL
            .get(index)
            .map_or(Page::Script, |group| Page::Group(*group))
    }

    fn index(self) -> usize {
        match self {
            Page::Group(group) => Group::ALL
                .iter()
                .position(|listed| *listed == group)
                .expect("every group is listed"),
            Page::Script => Group::ALL.len(),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Page::Group(group) => group.label(),
            Page::Script => "Script",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Chosen,
    Offer(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Field(usize),
    Check(usize),
    Times,
    Timeout,
}

struct Texts {
    step: StepId,
    inputs: Vec<(Slot, Entity<Input>)>,
    _subscriptions: Vec<Subscription>,
}

impl Texts {
    fn get(&self, slot: Slot) -> Option<Entity<Input>> {
        self.inputs
            .iter()
            .find(|(at, _)| *at == slot)
            .map(|(_, input)| input.clone())
    }
}

struct Offer {
    group: Group,
    section: Section,
    step: Step,
    texts: Texts,
}

struct Line {
    anchor: Anchor,
    depth: usize,
    number: Option<usize>,
    text: SharedString,
    shown: SharedString,
    command: Range<usize>,
    labels: Rc<[Range<usize>]>,
    skipped: bool,
    problem: bool,
}

const ARGUMENT_GAP: char = '\u{2003}';

fn shown(call: &Call) -> (String, Vec<Range<usize>>) {
    let mut text = call.command.clone();
    let mut labels = Vec::new();
    for argument in &call.arguments {
        text.push(ARGUMENT_GAP);
        if let Some(label) = argument.label {
            labels.push(text.len()..text.len() + label.len());
            text.push_str(label);
            text.push(' ');
        }
        text.push_str(&argument.value);
    }
    (text, labels)
}

fn lines(program: &Program, problems: &[Problem]) -> Rc<[Line]> {
    builder::rows(&program.steps)
        .into_iter()
        .map(|row| {
            let call = match (row.anchor.part, &row.step.node) {
                (Part::Head, _) => row.step.call(),
                (Part::Otherwise, _) => Call::bare("Otherwise"),
                (Part::End, Node::If { .. }) => Call::bare("End if"),
                (Part::End, _) => Call::bare("End repeat"),
            };
            let (shown, labels) = shown(&call);
            Line {
                anchor: row.anchor,
                depth: row.depth,
                number: row.number,
                text: call.text().into(),
                shown: shown.into(),
                command: 0..call.command.len(),
                labels: labels.into(),
                skipped: row.skipped,
                problem: row.anchor.part == Part::Head
                    && problems
                        .iter()
                        .any(|problem| problem.step == row.anchor.step),
            }
        })
        .collect()
}

enum Blocked {
    Name(String),
    Step(StepId, String),
    Write(String),
}

enum Leave {
    To(PathBuf),
    New,
    Close,
}

enum Confirm {
    Delete,
    Stop(SharedString),
    Leave(Leave),
}

pub(crate) struct Builder {
    client: Entity<Client>,
    focus: FocusHandle,
    target: Target,
    shown: Option<ShownTab>,
    folder: PathBuf,
    saved: Vec<Saved>,
    draft: Draft,
    previous: Option<PathBuf>,
    name: Entity<Input>,
    description: Entity<Input>,
    page: Page,
    offers: Vec<Offer>,
    page_scrolls: [ScrollHandle; Page::COUNT],
    steps_focus: FocusHandle,
    steps_scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    editing: Option<Texts>,
    problems: Vec<Problem>,
    lines: Rc<[Line]>,
    notice: Option<SharedString>,
    confirm: Option<Confirm>,
    scanning: Option<Task<()>>,
    trash: fn(&Path) -> std::io::Result<()>,
    _view_changes: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Builder {
    fn new(
        client: Entity<Client>,
        folder: PathBuf,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| Input::new("Script name", cx).max_length(MAX_NAME));
        let description = cx.new(|cx| {
            Input::new("Description", cx)
                .placeholder("What it does")
                .max_length(MAX_DESCRIPTION)
        });
        let offers = Group::ALL
            .into_iter()
            .flat_map(|group| {
                group
                    .sections()
                    .iter()
                    .map(move |section| (group, *section))
            })
            .enumerate()
            .map(|(index, (group, section))| {
                let step = section.shows.build();
                let texts = Self::texts(Form::Offer(index), &step, window, cx);
                Offer {
                    group,
                    section,
                    step,
                    texts,
                }
            })
            .collect();
        let subscriptions = vec![
            cx.observe(&client, |this, _, cx| this.show(cx)),
            cx.subscribe_in(&name, window, Self::name_event),
            cx.subscribe_in(&description, window, Self::description_event),
            cx.observe_global::<combat_profiles::Store>(|_, cx| cx.notify()),
        ];
        let mut builder = Self {
            client,
            focus: cx.focus_handle(),
            target,
            shown: None,
            folder,
            saved: Vec::new(),
            draft: Draft::new(NEW_NAME.to_owned()),
            previous: None,
            name,
            description,
            page: Page::at(0),
            offers,
            page_scrolls: std::array::from_fn(|_| ScrollHandle::new()),
            steps_focus: cx.focus_handle(),
            steps_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            editing: None,
            problems: Vec::new(),
            lines: Rc::from([]),
            notice: None,
            confirm: None,
            scanning: None,
            trash: move_to_trash,
            _view_changes: None,
            _subscriptions: subscriptions,
        };
        builder.show(cx);
        builder.rescan(cx);
        builder.show_draft(Draft::new(NEW_NAME.to_owned()), window, cx);
        builder
    }

    fn retarget(&mut self, target: Target, cx: &mut Context<Self>) {
        self.target = target;
        self.show(cx);
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let switched = shown_tab::show(
            &mut self.shown,
            &mut self.target,
            &self.client,
            |this: &mut Self, cx| this.show(cx),
            |_, _| Vec::new(),
            cx,
        );
        if switched {
            if let Some(Confirm::Stop(_)) = self.confirm {
                self.confirm = None;
            }
            self._view_changes = self
                .view()
                .map(|view| cx.subscribe(&view, |_, _, _: &Changed, cx| cx.notify()));
        }
    }

    fn view(&self) -> Option<Entity<RuffleView>> {
        self.shown.as_ref()?.view.upgrade()
    }

    fn player(&self) -> Option<Entity<RuffleView>> {
        self.shown.as_ref().and_then(ShownTab::player)
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        let folder = self.folder.clone();
        let scan = cx.background_spawn(async move { builder::list(&folder) });
        self.scanning = Some(cx.spawn(async move |this, cx| {
            let saved = scan.await;
            let _ = this.update(cx, |this, cx| {
                this.saved = saved;
                this.scanning = None;
                cx.notify();
            });
        }));
    }

    fn step(&self) -> Option<&Step> {
        builder::find(&self.draft.program.steps, self.draft.selected?.step)
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.draft.selected?;
        self.lines.iter().position(|line| line.anchor == selected)
    }

    fn recheck(&mut self) {
        self.problems = builder::compile(&self.draft.program)
            .err()
            .unwrap_or_default();
        self.lines = lines(&self.draft.program, &self.problems);
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        self.recheck();
        cx.notify();
    }

    fn show_draft(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = draft;
        self.notice = None;
        self.confirm = None;
        let (name, description) = (
            self.draft.program.name.clone(),
            self.draft.program.description.clone(),
        );
        self.name.update(cx, |input, cx| {
            input.set_text(name, cx);
            input.set_invalid(false, cx);
        });
        self.description
            .update(cx, |input, cx| input.set_text(description, cx));
        self.recheck();
        self.close_editor(window, cx);
        cx.notify();
    }

    fn start_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.draft.path() {
            self.previous = Some(path.to_owned());
        }
        let taken = |name: &str| {
            builder::file_name(name).is_none_or(|file| self.folder.join(file).exists())
        };
        let name = std::iter::once(NEW_NAME.to_owned())
            .chain((2..).map(|number| format!("{NEW_NAME} {number}")))
            .find(|name| !taken(name))
            .expect("some numbered name is free");
        self.show_draft(Draft::new(name), window, cx);
        self.edit_name(window, cx);
    }

    fn open_saved(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match Draft::read(path) {
            Ok(draft) => self.show_draft(draft, window, cx),
            Err(error) => {
                self.notice = Some(error.to_string().into());
                self.rescan(cx);
                cx.notify();
            }
        }
    }

    fn confirming(&self) -> bool {
        self.confirm.is_some()
    }

    fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.changed() {
            self.confirm = Some(Confirm::Leave(leave));
            cx.notify();
        } else {
            self.go(leave, window, cx);
        }
    }

    fn go(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        match leave {
            Leave::To(path) => self.open_saved(&path, window, cx),
            Leave::New => self.start_new(window, cx),
            Leave::Close => window.remove_window(),
        }
    }

    fn leave_after_saving(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Confirm::Leave(leave)) = self.confirm.take() else {
            return;
        };
        match self.save_draft(cx) {
            Ok(_) => self.go(leave, window, cx),
            Err(blocked) => self.show_blocked(blocked, window, cx),
        }
    }

    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.draft.changed() {
            return true;
        }
        self.confirm = Some(Confirm::Leave(Leave::Close));
        cx.notify();
        false
    }

    fn typing_in_editor(&self, window: &Window, cx: &App) -> bool {
        self.editing
            .iter()
            .flat_map(|texts| &texts.inputs)
            .any(|(_, input)| input.focus_handle(cx).is_focused(window))
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing_in_editor(window, cx) {
            window.focus(&self.focus, cx);
        }
        self.editing = None;
    }

    fn finish_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            nav::focus_first(&self.steps_focus, window, cx);
            cx.notify();
        }
    }

    fn select(&mut self, selected: Option<Anchor>, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.editing.as_ref().map(|texts| texts.step);
        self.draft.selected = selected;
        if shown.is_some() && selected.map(|anchor| anchor.step) != shown {
            let typing = self.typing_in_editor(window, cx);
            self.retext(Form::Chosen, window, cx);
            if typing {
                window.focus(&self.focus, cx);
            }
        }
        if let Some(row) = self.selected_row() {
            self.steps_scroll.scroll_to_item(row);
        }
        cx.notify();
    }

    fn select_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.lines.get(row).map(|line| line.anchor);
        self.select(selected, window, cx);
    }

    fn edit_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_editor(window, cx);
        self.page = Page::Script;
        self.name.update(cx, |input, cx| {
            input.select_all(cx);
            input.focus_handle(cx).focus(window, cx);
        });
        cx.notify();
    }

    fn name_event(
        &mut self,
        input: &Entity<Input>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => {
                let text = input.read(cx).text().to_owned();
                let invalid = builder::file_name(&text).is_none();
                input.update(cx, |input, cx| input.set_invalid(invalid, cx));
                if self.draft.program.name != text {
                    self.draft.program.name = text;
                    self.edited(cx);
                }
            }
            InputEvent::Submitted => window.focus(&self.focus, cx),
        }
    }

    fn description_event(
        &mut self,
        input: &Entity<Input>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => {
                let text = input.read(cx).text().to_owned();
                if self.draft.program.description != text {
                    self.draft.program.description = text;
                    self.edited(cx);
                }
            }
            InputEvent::Submitted => window.focus(&self.focus, cx),
        }
    }

    fn texts(form: Form, step: &Step, window: &mut Window, cx: &mut Context<Self>) -> Texts {
        struct Wanted {
            slot: Slot,
            label: &'static str,
            hint: &'static str,
            numeric: Option<Numeric>,
            suffix: Option<&'static str>,
            text: String,
        }
        fn fields<K: builder::Spec>(
            filled: &Filled<K>,
            slot: fn(usize) -> Slot,
            wanted: &mut Vec<Wanted>,
        ) {
            for (index, (field, text)) in filled.values().enumerate() {
                let (hint, numeric) = match field.input {
                    builder::Input::Text { hint } => (hint, None),
                    builder::Input::Whole { min, max, hint } => {
                        (hint, Some(Numeric { min, max, step: 1 }))
                    }
                    builder::Input::Choice(_) | builder::Input::Flag => continue,
                };
                wanted.push(Wanted {
                    slot: slot(index),
                    label: field.label,
                    hint,
                    numeric,
                    suffix: None,
                    text: text.to_owned(),
                });
            }
        }
        let mut wanted = Vec::new();
        match &step.node {
            Node::Do(action) => fields(action, Slot::Field, &mut wanted),
            Node::If { when, .. } | Node::While { when, .. } => {
                fields(&when.test, Slot::Check, &mut wanted);
            }
            Node::Repeat { times, .. } => wanted.push(Wanted {
                slot: Slot::Times,
                label: "Times",
                hint: "",
                numeric: Some(Numeric {
                    min: 1,
                    max: MAX_TIMES,
                    step: 1,
                }),
                suffix: None,
                text: times.clone(),
            }),
            Node::Forever { .. } => {}
            Node::Wait { until, timeout } => {
                fields(&until.test, Slot::Check, &mut wanted);
                wanted.push(Wanted {
                    slot: Slot::Timeout,
                    label: "Give up after, in seconds",
                    hint: "Never",
                    numeric: Some(Numeric {
                        min: 1,
                        max: MAX_TIMEOUT,
                        step: 1,
                    }),
                    suffix: Some("s"),
                    text: timeout.clone(),
                });
            }
        }
        let mut subscriptions = Vec::new();
        let inputs = wanted
            .into_iter()
            .map(|wanted| {
                let slot = wanted.slot;
                let input = cx.new(|cx| {
                    let mut input = Input::new(wanted.label, cx).placeholder(wanted.hint);
                    if let Some(numeric) = wanted.numeric {
                        input = input.numeric(numeric);
                    }
                    if let Some(suffix) = wanted.suffix {
                        input = input.suffix(suffix);
                    }
                    input.set_text(wanted.text, cx);
                    input
                });
                subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event, window, cx| match (event, form) {
                        (InputEvent::Changed, _) => {
                            let text = input.read(cx).text().to_owned();
                            this.set_value(form, slot, text, cx);
                        }
                        (InputEvent::Submitted, Form::Chosen) => this.finish_editing(window, cx),
                        (InputEvent::Submitted, Form::Offer(index)) => {
                            this.add_first(index, window, cx);
                        }
                    },
                ));
                (slot, input)
            })
            .collect();
        Texts {
            step: step.id,
            inputs,
            _subscriptions: subscriptions,
        }
    }

    fn retext(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        match form {
            Form::Chosen => {
                self.editing = self.step().map(|step| Self::texts(form, step, window, cx));
            }
            Form::Offer(index) => {
                if let Some(offer) = self.offers.get_mut(index) {
                    offer.texts = Self::texts(form, &offer.step, window, cx);
                }
            }
        }
    }

    fn edit(&mut self, form: Form, cx: &mut Context<Self>, change: impl FnOnce(&mut Step)) {
        match form {
            Form::Chosen => {
                let Some(anchor) = self.draft.selected else {
                    return;
                };
                let Some(step) = builder::find_mut(&mut self.draft.program.steps, anchor.step)
                else {
                    return;
                };
                change(step);
                self.edited(cx);
            }
            Form::Offer(index) => {
                let Some(offer) = self.offers.get_mut(index) else {
                    return;
                };
                change(&mut offer.step);
                self.notice = None;
                cx.notify();
            }
        }
    }

    fn set_value(&mut self, form: Form, slot: Slot, value: String, cx: &mut Context<Self>) {
        self.edit(form, cx, |step| match (slot, &mut step.node) {
            (Slot::Field(index), Node::Do(action)) => action.set(index, value),
            (Slot::Check(index), node) => {
                if let Some(check) = node.check_mut() {
                    check.test.set(index, value);
                }
            }
            (Slot::Times, Node::Repeat { times, .. }) => *times = value,
            (Slot::Timeout, Node::Wait { timeout, .. }) => *timeout = value,
            _ => {}
        });
    }

    fn set_check(
        &mut self,
        form: Form,
        kind: CheckKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(form, cx, |step| {
            if let Some(check) = step.node.check_mut() {
                check.test = check.test.recast(kind);
            }
        });
        self.retext(form, window, cx);
    }

    fn set_otherwise(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(Form::Chosen, cx, |step| {
            if let Node::If { otherwise, .. } = &mut step.node {
                match (on, otherwise.as_deref()) {
                    (true, None) => *otherwise = Some(Vec::new()),
                    (false, Some([])) => *otherwise = None,
                    _ => {}
                }
            }
        });
        if self.draft.selected.is_some() && self.selected_row().is_none() {
            let head = self
                .draft
                .selected
                .map(|selected| Anchor::head(selected.step));
            self.select(head, window, cx);
        }
    }

    fn use_location(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        let location = self
            .player()
            .and_then(|view| view.read(cx).bar.location().cloned());
        let Some(location) = location else {
            self.notice = Some("This tab isn't in a map yet.".into());
            cx.notify();
            return;
        };
        self.edit(form, cx, |step| match &mut step.node {
            Node::Do(action) => locate(action, &location),
            node => {
                if let Some(check) = node.check_mut() {
                    locate(&mut check.test, &location);
                }
            }
        });
        self.retext(form, window, cx);
    }

    fn add(
        &mut self,
        offer: usize,
        template: Template,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(step) = self
            .offers
            .get(offer)
            .map(|offer| template.fill(&offer.step))
        else {
            return;
        };
        if let Some(missing) = builder::missing(&step) {
            self.notice = Some(missing.into());
            cx.notify();
            return;
        }
        let added = Anchor::head(step.id);
        let place = self
            .draft
            .selected
            .or_else(|| self.lines.last().map(|line| line.anchor))
            .map_or(Place::Start, Place::After);
        if !builder::insert(&mut self.draft.program.steps, place, step) {
            return;
        }
        self.edited(cx);
        self.select(Some(added), window, cx);
    }

    fn add_first(&mut self, offer: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(template) = self
            .offers
            .get(offer)
            .and_then(|offer| offer.section.adds.first())
        {
            self.add(offer, *template, window, cx);
        }
    }

    fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.retext(Form::Chosen, window, cx);
        if let Some((_, input)) = self.editing.as_ref().and_then(|texts| texts.inputs.first()) {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn remove_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.draft.selected else {
            return;
        };
        let Some(removed) = builder::remove(&mut self.draft.program.steps, selected.step) else {
            return;
        };
        self.edited(cx);
        self.select(removed.next.map(Anchor::head), window, cx);
    }

    fn duplicate_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.draft.selected else {
            return;
        };
        let Some(copy) = builder::duplicate(&mut self.draft.program.steps, selected.step) else {
            return;
        };
        self.edited(cx);
        self.select(Some(Anchor::head(copy)), window, cx);
    }

    fn reorder(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(moved) = builder::move_row(&mut self.draft.program.steps, from, to) {
            self.edited(cx);
            self.select(Some(Anchor::head(moved)), window, cx);
        }
    }

    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.draft.path().or(self.previous.as_deref()) {
            Some(path) => {
                let path = path.to_owned();
                self.open_saved(&path, window, cx);
            }
            None => self.show_draft(Draft::new(NEW_NAME.to_owned()), window, cx),
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm = None;
        let Some(path) = self.draft.path().map(Path::to_owned) else {
            return;
        };
        if let Err(error) = (self.trash)(&path) {
            self.notice = Some(format!("Couldn't move the script to the Trash: {error}").into());
            cx.notify();
            return;
        }
        let at = self.saved.iter().position(|saved| saved.path == path);
        let next = at
            .and_then(|at| {
                self.saved
                    .get(at + 1)
                    .or_else(|| self.saved.get(at.checked_sub(1)?))
            })
            .map(|saved| saved.path.clone());
        self.saved.retain(|saved| saved.path != path);
        self.previous = None;
        match next {
            Some(next) => self.open_saved(&next, window, cx),
            None => self.show_draft(Draft::new(NEW_NAME.to_owned()), window, cx),
        }
        self.rescan(cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(blocked) = self.save_draft(cx) {
            self.show_blocked(blocked, window, cx);
        }
        cx.notify();
    }

    fn show_blocked(&mut self, blocked: Blocked, window: &mut Window, cx: &mut Context<Self>) {
        match blocked {
            Blocked::Name(problem) => {
                self.edit_name(window, cx);
                self.notice = Some(problem.into());
            }
            Blocked::Step(step, problem) => {
                self.select(Some(Anchor::head(step)), window, cx);
                self.edit_selected(window, cx);
                self.notice = Some(problem.into());
            }
            Blocked::Write(problem) => self.notice = Some(problem.into()),
        }
        cx.notify();
    }

    fn save_draft(&mut self, cx: &mut Context<Self>) -> Result<PathBuf, Blocked> {
        let draft = &self.draft;
        let destination = draft
            .destination(&self.folder)
            .ok_or_else(|| Blocked::Name("Give the script a name.".into()))?;
        let replaced = draft
            .path()
            .filter(|path| *path != destination)
            .map(Path::to_owned);
        let renames_in_place = replaced
            .as_deref()
            .is_some_and(|path| same_file(path, &destination));
        if destination.exists() && draft.path() != Some(&destination) && !renames_in_place {
            return Err(Blocked::Name(format!(
                "Another script in the folder is already named \u{201c}{}\u{201d}.",
                draft.program.name.trim()
            )));
        }
        if let Some(folder) = destination.parent() {
            fs::create_dir_all(folder)
                .map_err(|error| Blocked::Write(format!("Couldn't save the script: {error}")))?;
        }
        builder::write(&destination, &draft.program)
            .map_err(|error| Blocked::Write(format!("Couldn't save the script: {error}")))?;
        if let Some(replaced) = replaced.filter(|_| !renames_in_place) {
            let _ = fs::remove_file(replaced);
        }
        self.draft.origin = Origin::Saved {
            path: destination.clone(),
            program: self.draft.program.clone(),
            edited: false,
        };
        self.notice = None;
        self.rescan(cx);
        Ok(destination)
    }

    fn unfinished(&self) -> Option<Blocked> {
        let problem = self.problems.first()?;
        let number = self
            .lines
            .iter()
            .find(|line| line.anchor == Anchor::head(problem.step))
            .and_then(|line| line.number)?;
        Some(Blocked::Step(
            problem.step,
            format!("Step {number}: {}", problem.message),
        ))
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.player() else {
            return;
        };
        if !view.read(cx).script.status().can_run {
            return;
        }
        if let Some(blocked) = self.unfinished() {
            self.show_blocked(blocked, window, cx);
            return;
        }
        let entry = match self.draft.path().filter(|_| !self.draft.changed()) {
            Some(path) => path.to_owned(),
            None => match self.save_draft(cx) {
                Ok(path) => path,
                Err(blocked) => {
                    self.show_blocked(blocked, window, cx);
                    return;
                }
            },
        };
        let launch = Launch {
            entry,
            inputs: Supplied::Values(Values::new()),
        };
        view.update(cx, |view, cx| view.start_script(launch, cx));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        if let Some(view) = self.view() {
            view.update(cx, |view, cx| view.stop_script(cx));
        }
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        cx.notify();
    }

    fn script_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> DropdownMenu {
        let shown = self.draft.label();
        let open = self.draft.path();
        let rows: Rc<[(SharedString, Option<PathBuf>)]> = self
            .saved
            .iter()
            .map(|saved| {
                let other = (Some(saved.path.as_path()) != open).then(|| saved.path.clone());
                (saved.name.clone().into(), other)
            })
            .chain(
                (open.is_none() || !self.saved.iter().any(|saved| Some(&*saved.path) == open))
                    .then(|| (shown.clone(), None)),
            )
            .collect();
        let this = cx.weak_entity();
        DropdownMenu::new("script-menu")
            .align(Align::End)
            .trigger(
                Button::new("script-menu-trigger", format!("Script: {shown}"))
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .shows_value()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .max_w(SCRIPT_WIDTH)
                            .truncate()
                            .text_color(theme.foreground)
                            .child(shown),
                    ),
            )
            .items(move |_, _| {
                let scripts = rows.iter().map(|(label, other)| {
                    let this = this.clone();
                    let other = other.clone();
                    let shown = other.is_none();
                    MenuItem::action(label.clone(), move |window, cx| {
                        if let Some(path) = &other {
                            this.update(cx, |builder, cx| {
                                if !builder.confirming() {
                                    builder.leave(Leave::To(path.clone()), window, cx);
                                }
                            })
                            .ok();
                        }
                    })
                    .checked(shown)
                });
                let this = this.clone();
                scripts
                    .chain([
                        MenuItem::separator().pinned(),
                        MenuItem::action("New script", move |window, cx| {
                            this.update(cx, |builder, cx| builder.leave(Leave::New, window, cx))
                                .ok();
                        })
                        .shortcut("⌘N")
                        .pinned(),
                    ])
                    .collect()
            })
    }

    fn steps(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let typography = theme.typography;
        let lines = self.lines.clone();
        let muted = theme.muted_foreground;
        let attention = theme.tone(Tone::Attention).2;
        let (this, mover, opener, menus) = (
            cx.weak_entity(),
            cx.weak_entity(),
            cx.weak_entity(),
            cx.weak_entity(),
        );
        let list = (!lines.is_empty()).then(|| {
            List::new("steps", "Steps", lines.len(), move |row| {
                let line = &lines[row];
                let step = line.anchor.part == Part::Head;
                let number = line.number.map(|number| number.to_string());
                let lead = h_flex()
                    .child(
                        div()
                            .w(NUMBER_WIDTH)
                            .text_caption(typography)
                            .font_features(tabular())
                            .text_color(muted)
                            .children(number),
                    )
                    .child(div().w(INDENT * line.depth as f32));
                let command = HighlightStyle {
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                };
                let label = HighlightStyle {
                    color: Some(muted),
                    ..Default::default()
                };
                let highlights: Vec<_> = step
                    .then(|| (line.command.clone(), command))
                    .into_iter()
                    .chain(
                        line.labels
                            .iter()
                            .filter(|_| step && !line.skipped)
                            .map(|range| (range.clone(), label)),
                    )
                    .collect();
                let item = ListItem::new(line.text.clone()).start_slot(lead).child(
                    div()
                        .truncate()
                        .when(!step || line.skipped, |text| text.text_color(muted))
                        .child(StyledText::new(line.shown.clone()).with_highlights(highlights)),
                );
                let item = match (line.problem, step && line.skipped) {
                    (true, _) => item.description("Not finished").end_slot(
                        icon(Icon::TriangleAlert, attention).size(Size::Small.icon_size()),
                    ),
                    (false, true) => item.end_slot("Skipped"),
                    (false, false) => item,
                };
                if !step {
                    return item;
                }
                let (menus, id, skipped) = (menus.clone(), line.anchor.step, line.skipped);
                item.context_menu(format!("step-{row}"), move |_, _| {
                    step_menu(&menus, id, skipped)
                })
            })
            .selected(self.selected_row())
            .fill()
            .flush()
            .track_scroll(&self.steps_scroll)
            .on_select(move |row, window, cx| {
                this.update(cx, |builder, cx| builder.select_row(row, window, cx))
                    .ok();
            })
            .on_activate(move |_, window, cx| {
                opener
                    .update(cx, |builder, cx| builder.edit_selected(window, cx))
                    .ok();
            })
            .on_reorder(move |from, to, window, cx| {
                mover
                    .update(cx, |builder, cx| builder.reorder(from, to, window, cx))
                    .ok();
            })
        });
        let hint = self.lines.is_empty().then(|| {
            div()
                .flex_1()
                .px(LIST_INSET + theme.space(2.0))
                .pt(LIST_INSET)
                .text_caption(typography)
                .text_color(muted)
                .child("Add steps from the tabs.")
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .track_focus(&self.steps_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                if matches!(stroke.key.as_str(), "backspace" | "delete")
                    && !stroke.modifiers.modified()
                {
                    this.remove_step(window, cx);
                    cx.stop_propagation();
                }
            }))
            .children(self.draft.edited_by_hand().then(|| {
                div().flex_none().px(LIST_INSET).pt(LIST_INSET).child(Alert::new(
                    "edited-by-hand",
                    Tone::Warning,
                    "This script was changed outside the builder. Saving replaces those changes.",
                ))
            }))
            .children(list)
            .children(hint)
            .child(self.list_bar(theme, cx))
    }

    fn list_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let row = self.selected_row();
        let head = self
            .draft
            .selected
            .filter(|selected| selected.part == Part::Head);
        let up = head.and(row).filter(|row| *row > 0);
        let down = head.and_then(|head| {
            let last = self
                .lines
                .iter()
                .rposition(|line| line.anchor.step == head.step)?;
            row.filter(|_| last + 1 < self.lines.len())
        });
        let quiet = |button: Button, enabled: bool| {
            button
                .variant(Variant::Ghost)
                .size(Size::Small)
                .disabled(!enabled)
                .when(row.is_none(), |button| button.tooltip("Select a step"))
        };
        h_flex()
            .flex_none()
            .min_h(theme.layout.toolbar)
            .px(LIST_INSET)
            .gap(theme.space(0.5))
            .border_t_1()
            .border_color(theme.border)
            .child(
                quiet(
                    Button::icon("move-step-up", Icon::ArrowUp, "Move up"),
                    up.is_some(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(row) = up {
                        this.reorder(row, row - 1, window, cx);
                    }
                })),
            )
            .child(
                quiet(
                    Button::icon("move-step-down", Icon::ArrowDown, "Move down"),
                    down.is_some(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(row) = down {
                        this.reorder(row, row + 1, window, cx);
                    }
                })),
            )
            .child(
                quiet(
                    Button::icon("edit-step", Icon::Pencil, "Edit"),
                    row.is_some(),
                )
                .on_click(cx.listener(|this, _, window, cx| this.edit_selected(window, cx))),
            )
            .child(
                quiet(Button::new("duplicate-step", "Duplicate"), row.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.duplicate_step(window, cx))),
            )
            .child(
                quiet(Button::new("remove-step", "Remove"), row.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.remove_step(window, cx))),
            )
    }

    fn script_form(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let layout = theme.layout;
        let library = combat_profiles::library(cx);
        let chosen = self.draft.program.profile.trim();
        let mut profiles: Vec<SharedString> = std::iter::once("Tab's profile".into())
            .chain(library.names().map(|name| name.to_owned().into()))
            .collect();
        let known = match chosen {
            "" => Some(0),
            chosen => profiles.iter().position(|name| name.as_ref() == chosen),
        };
        let picked = known.unwrap_or_else(|| {
            profiles.push(chosen.to_owned().into());
            profiles.len() - 1
        });
        let choices = profiles.clone();
        let this = cx.weak_entity();
        let profile = Select::new("script-profile", "Combat profile", profiles, Some(picked))
            .full_width()
            .invalid(known.is_none())
            .on_select(move |index, _, cx| {
                let name = match index {
                    0 => String::new(),
                    index => choices[index].to_string(),
                };
                let _ = this.update(cx, |builder, cx| {
                    builder.draft.program.profile = name;
                    builder.edited(cx);
                });
            });
        let this = cx.weak_entity();
        let failure = ToggleGroup::new(
            "script-on-failure",
            "When a step fails",
            ["Keep going", "Stop"],
            usize::from(self.draft.program.stop_on_failure),
        )
        .full_width()
        .on_select(move |choice, _, cx| {
            let _ = this.update(cx, |builder, cx| {
                builder.draft.program.stop_on_failure = choice == 1;
                builder.edited(cx);
            });
        });
        let missing = known.is_none().then(|| {
            form::note("No combat profile has this name.", true, theme)
                .ml(form::LABEL_WIDTH + layout.space(2.0))
                .mt(layout.space(-1.5))
                .text_color(theme.tone(Tone::Attention).2)
                .into_any_element()
        });
        [
            form::row(layout, "Name", true, self.name.clone()).into_any_element(),
            form::row(layout, "Description", true, self.description.clone()).into_any_element(),
            form::row(layout, "Profile", true, profile).into_any_element(),
        ]
        .into_iter()
        .chain(missing)
        .chain([form::row(layout, "On failure", true, failure).into_any_element()])
        .collect()
    }

    fn field_cells<K: builder::Spec>(
        &self,
        form: Form,
        filled: &Filled<K>,
        slot: fn(usize) -> Slot,
        texts: &Texts,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        filled
            .values()
            .enumerate()
            .map(|(index, (field, value))| {
                let slot = slot(index);
                let this = cx.weak_entity();
                let id = SharedString::from(format!("field-{index}-{}", field.key));
                let typed = || div().children(texts.get(slot));
                match field.input {
                    builder::Input::Text { .. } => {
                        cell(field.label, typed()).flex_1().min_w(TEXT_WIDTH)
                    }
                    builder::Input::Whole { .. } => {
                        cell(field.label, typed()).flex_none().min_w(WHOLE_WIDTH)
                    }
                    builder::Input::Choice(choices) => {
                        let picked = choices.iter().position(|choice| choice.value == value);
                        let labels = choices.iter().map(|choice| choice.label);
                        let pick = move |index: usize, _: &mut Window, cx: &mut App| {
                            let value = choices[index].value.to_owned();
                            let _ = this
                                .update(cx, |builder, cx| builder.set_value(form, slot, value, cx));
                        };
                        let control = if choices.len() <= 2 {
                            ToggleGroup::new(id, field.label, labels, picked.unwrap_or(0))
                                .on_select(pick)
                                .into_any_element()
                        } else {
                            Select::new(id, field.label, labels, picked)
                                .width(CHOICE_WIDTH)
                                .on_select(pick)
                                .into_any_element()
                        };
                        cell(field.label, control).flex_none()
                    }
                    builder::Input::Flag => div().flex_none().child(
                        Checkbox::new(id, field.label, checked(value == "true")).on_toggle(
                            move |on, _, cx| {
                                let _ = this.update(cx, |builder, cx| {
                                    builder.set_value(form, slot, on.to_string(), cx)
                                });
                            },
                        ),
                    ),
                }
                .into_any_element()
            })
            .collect()
    }

    fn check_cells(
        &self,
        form: Form,
        check: &builder::Check,
        texts: &Texts,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let kind = check.test.kind();
        let this = cx.weak_entity();
        let kinds = Select::new(
            "check-kind",
            "Condition",
            CheckKind::ALL.map(|kind| kind.label()),
            CheckKind::ALL.iter().position(|listed| *listed == kind),
        )
        .width(CONDITION_WIDTH)
        .on_select(move |index, window, cx| {
            let _ = this.update(cx, |builder, cx| {
                builder.set_check(form, CheckKind::ALL[index], window, cx)
            });
        });
        let this = cx.weak_entity();
        let opposite = Checkbox::new("check-opposite", "Opposite", checked(check.negated))
            .on_toggle(move |on, _, cx| {
                let _ = this.update(cx, |builder, cx| {
                    builder.edit(form, cx, |step| {
                        if let Some(check) = step.node.check_mut() {
                            check.negated = on;
                        }
                    })
                });
            });
        std::iter::once(cell("Condition", kinds).flex_none().into_any_element())
            .chain(self.field_cells(form, &check.test, Slot::Check, texts, cx))
            .chain([div().flex_none().child(opposite).into_any_element()])
            .collect()
    }

    fn cells(
        &self,
        form: Form,
        step: &Step,
        texts: &Texts,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let whole = |label: &'static str, slot: Slot| {
            cell(label, div().children(texts.get(slot)))
                .flex_none()
                .min_w(WHOLE_WIDTH)
                .into_any_element()
        };
        match &step.node {
            Node::Do(action) => self.field_cells(form, action, Slot::Field, texts, cx),
            Node::If { when, .. } | Node::While { when, .. } => {
                self.check_cells(form, when, texts, cx)
            }
            Node::Repeat { .. } => vec![whole("Times", Slot::Times)],
            Node::Forever { .. } => Vec::new(),
            Node::Wait { until, .. } => {
                let mut cells = self.check_cells(form, until, texts, cx);
                cells.push(whole("Give up after", Slot::Timeout));
                cells
            }
        }
    }

    fn location_button(&self, form: Form, step: &Step, cx: &mut Context<Self>) -> Option<Button> {
        let located = match &step.node {
            Node::Do(action) => action.values().any(|(field, _)| field.live.is_some()),
            node => node
                .check()
                .is_some_and(|check| check.test.values().any(|(field, _)| field.live.is_some())),
        };
        let available = self.player().is_some();
        located.then(|| {
            Button::new("use-location", "Use current location")
                .variant(Variant::Ghost)
                .disabled(!available)
                .when(!available, |button| {
                    button.tooltip("Open a tab to read its location")
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.use_location(form, window, cx)),
                )
        })
    }

    fn offer(
        &self,
        index: usize,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let offer = &self.offers[index];
        let form = Form::Offer(index);
        let adds: Vec<Button> = offer
            .section
            .adds
            .iter()
            .enumerate()
            .map(|(place, template)| {
                let template = *template;
                let missing = builder::missing(&template.fill(&offer.step));
                Button::new(("add-step", place), template.label())
                    .disabled(missing.is_some())
                    .when_some(missing, Button::tooltip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.add(index, template, window, cx);
                    }))
            })
            .collect();
        let commands = h_flex()
            .flex_none()
            .ml_auto()
            .gap(theme.space(1.5))
            .children(self.location_button(form, &offer.step, cx))
            .children(adds);
        div()
            .id(("offer", index))
            .flex()
            .flex_wrap()
            .items_end()
            .gap(theme.space(2.0))
            .when(!first, |section| {
                section
                    .pt(theme.space(3.0))
                    .border_t_1()
                    .border_color(theme.border)
            })
            .children(self.cells(form, &offer.step, &offer.texts, cx))
            .child(commands)
            .into_any_element()
    }

    fn pages(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let tabs = Tabs::new("builder-pages", "Steps to add", Page::COUNT, |index| {
            Tab::new(Page::at(index).label())
        })
        .line()
        .selected(self.page.index())
        .on_select(move |index, _, cx| {
            let _ = this.update(cx, |builder, cx| {
                builder.page = Page::at(index);
                cx.notify();
            });
        });
        let (gap, content) = match self.page {
            Page::Script => (theme.space(4.0), self.script_form(theme, cx)),
            Page::Group(group) => (
                theme.space(3.0),
                (0..self.offers.len())
                    .filter(|index| self.offers[*index].group == group)
                    .enumerate()
                    .map(|(place, index)| self.offer(index, place == 0, theme, cx))
                    .collect(),
            ),
        };
        let scroll = &self.page_scrolls[self.page.index()];
        v_flex()
            .size_full()
            .child(theme.toolbar().child(tabs))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id(("page", self.page.index()))
                            .size_full()
                            .gap(gap)
                            .p(PADDING)
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .children(content),
                    )
                    .child(Scrollbar::new("page-scrollbar", scroll.clone()).persistent()),
            )
    }

    fn editor(
        &self,
        step: &Step,
        texts: &Texts,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let header = theme
            .toolbar()
            .px(PADDING)
            .child(heading(step.title().into()).flex_1())
            .child(
                Button::new("done-editing", "Done")
                    .size(Size::Small)
                    .on_click(cx.listener(|this, _, window, cx| this.finish_editing(window, cx))),
            );
        let problem = self
            .problems
            .iter()
            .find(|problem| problem.step == step.id)
            .map(|problem| {
                let text = SharedString::from(problem.message.clone());
                form::note(text.clone(), true, theme)
                    .id("step-problem")
                    .role(Role::Status)
                    .aria_label(text)
                    .text_color(theme.tone(Tone::Attention).2)
                    .into_any_element()
            });
        let cells = self.cells(Form::Chosen, step, texts, cx);
        let location = self.location_button(Form::Chosen, step, cx);
        let fields = (!cells.is_empty() || location.is_some()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(theme.space(2.0))
                .children(cells)
                .children(location.map(|button| h_flex().flex_none().ml_auto().child(button)))
                .into_any_element()
        });
        let branch = match &step.node {
            Node::If { otherwise, .. } => {
                let this = cx.weak_entity();
                let filled = otherwise.as_ref().is_some_and(|steps| !steps.is_empty());
                Some(
                    Switch::new("step-otherwise", "Otherwise branch", otherwise.is_some())
                        .trailing()
                        .disabled(filled)
                        .when(filled, |branch| {
                            branch.description("Remove its steps first.")
                        })
                        .on_toggle(move |on, window, cx| {
                            let _ = this
                                .update(cx, |builder, cx| builder.set_otherwise(on, window, cx));
                        })
                        .into_any_element(),
                )
            }
            _ => None,
        };
        let this = cx.weak_entity();
        let skip = Switch::new("step-skipped", "Skip this step", step.skipped)
            .trailing()
            .on_toggle(move |on, _, cx| {
                let _ = this.update(cx, |builder, cx| {
                    builder.edit(Form::Chosen, cx, |step| step.skipped = on)
                });
            });
        let rows = problem
            .into_iter()
            .chain(fields)
            .chain(branch)
            .chain([skip.into_any_element()]);
        v_flex().size_full().child(header).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .id("step-editor")
                        .size_full()
                        .gap(theme.space(4.0))
                        .p(PADDING)
                        .overflow_y_scroll()
                        .track_scroll(&self.editor_scroll)
                        .children(rows),
                )
                .child(Scrollbar::new("editor-scrollbar", self.editor_scroll.clone()).persistent()),
        )
    }

    fn footer(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let typography = theme.typography;
        let saved = self.draft.path().is_some();
        let unsaved = self.draft.unsaved();
        let attention = theme.tone(Tone::Attention).2;
        let status = match (&self.notice, self.problems.len(), unsaved) {
            (Some(notice), ..) => Some((notice.clone(), theme.destructive)),
            (None, 0, Some((text, tone))) => Some((text.into(), theme.tone(tone).2)),
            (None, 0, None) => None,
            (None, 1, _) => Some(("1 step isn't finished".into(), attention)),
            (None, unfinished, _) => Some((
                format!("{unfinished} steps aren't finished").into(),
                attention,
            )),
        };
        let revert = self.draft.changed().then(|| {
            Button::new("revert-script", if saved { "Revert" } else { "Discard" })
                .variant(Variant::Ghost)
                .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx)))
        });
        let blocked = match self.player() {
            None if self.shown.is_some() => Some("The player on this tab stopped"),
            None => Some("Open a tab to run it"),
            Some(view) if !view.read(cx).script.status().can_run => {
                Some("A script is already running on this tab")
            }
            Some(_) => None,
        };
        theme
            .footer()
            .child(
                Button::new("delete-script", "Delete…")
                    .variant(Variant::Ghost)
                    .disabled(!saved)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm = Some(Confirm::Delete);
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_end()
                    .children(status.map(|(text, color)| {
                        div()
                            .id("builder-status")
                            .role(Role::Status)
                            .aria_label(text.clone())
                            .min_w_0()
                            .truncate()
                            .text_body(typography)
                            .text_color(color)
                            .child(text)
                    })),
            )
            .children(revert)
            .child(
                Button::new("save-script", "Save")
                    .end_slot(Kbd::hint("⌘S"))
                    .disabled(unsaved.is_none() && !self.draft.edited_by_hand())
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .child(
                Button::new("run-script", "Run")
                    .variant(Variant::Primary)
                    .end_slot(Kbd::hint("⌘⏎"))
                    .disabled(blocked.is_some())
                    .when_some(blocked, Button::tooltip)
                    .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
            )
    }

    fn dialogs(&self, cx: &mut Context<Self>) -> [Dialog; 3] {
        let label = self.draft.label();
        let undo = if self.draft.path().is_some() {
            "Revert"
        } else {
            "Discard"
        };
        let stopping = match &self.confirm {
            Some(Confirm::Stop(name)) => name.clone(),
            _ => SharedString::default(),
        };
        let close = || {
            let this = cx.weak_entity();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.dismiss(cx));
            }
        };
        [
            Dialog::new(
                "delete-script",
                matches!(self.confirm, Some(Confirm::Delete)),
                format!("Delete \u{201c}{label}\u{201d}?"),
            )
            .alert()
            .description("Its file moves to the Trash. Queues and schedules that use it will fail.")
            .action(
                Button::new("keep-script", "Keep")
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
            )
            .action(
                Button::new("confirm-delete-script", "Delete")
                    .variant(Variant::Danger)
                    .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
            )
            .on_close(close()),
            Dialog::new(
                "stop-script",
                matches!(self.confirm, Some(Confirm::Stop(_))),
                format!("Stop {stopping}?"),
            )
            .alert()
            .action(
                Button::new("keep-running", "Keep running")
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
            )
            .default_action(
                Button::new("confirm-stop-script", "Stop")
                    .variant(Variant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
            .on_close(close()),
            Dialog::new(
                "unsaved-script",
                matches!(self.confirm, Some(Confirm::Leave(_))),
                format!("Save changes to \u{201c}{label}\u{201d}?"),
            )
            .alert()
            .description(format!(
                "To leave without saving, cancel and choose {undo}."
            ))
            .action(
                Button::new("keep-editing", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
            )
            .default_action(
                Button::new("save-and-leave", "Save")
                    .variant(Variant::Primary)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.leave_after_saving(window, cx)),
                    ),
            )
            .on_close(close()),
        ]
    }
}

fn locate<K: builder::Spec>(filled: &mut Filled<K>, location: &Location) {
    for (index, field) in filled.kind().fields().iter().enumerate() {
        let value = match field.live {
            Some(Live::Map) => &location.map,
            Some(Live::Cell) => &location.cell,
            Some(Live::Pad) => &location.pad,
            None => continue,
        };
        filled.set(index, value.clone());
    }
}

fn step_menu(this: &WeakEntity<Builder>, step: StepId, skipped: bool) -> Vec<MenuItem> {
    type Act = fn(&mut Builder, &mut Window, &mut Context<Builder>);
    let act = |label: &'static str, run: Act| {
        let this = this.clone();
        MenuItem::action(label, move |window, cx| {
            let _ = this.update(cx, |builder, cx| {
                builder.select(Some(Anchor::head(step)), window, cx);
                run(builder, window, cx);
            });
        })
    };
    vec![
        act("Edit", Builder::edit_selected),
        act("Duplicate", Builder::duplicate_step),
        act(
            if skipped { "Don\u{2019}t skip" } else { "Skip" },
            |builder, _, cx| builder.edit(Form::Chosen, cx, |step| step.skipped = !step.skipped),
        ),
        MenuItem::separator(),
        act("Remove", Builder::remove_step),
    ]
}

fn cell(label: &'static str, control: impl IntoElement) -> Div {
    div().child(Field::new(label, control))
}

fn checked(on: bool) -> CheckedState {
    if on {
        CheckedState::Checked
    } else {
        CheckedState::Unchecked
    }
}

fn heading(text: SharedString) -> Div {
    div()
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

impl Render for Builder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let status = self
            .view()
            .and_then(|view| scripts::status_of(view.read(cx), cx));
        let header = shown_tab::header(
            "Script builder",
            &self.client,
            self.shown.as_ref(),
            self.target,
            Self::retarget,
            window,
            cx,
        )
        .when_some(status, |header, status| {
            let (client, target) = (self.client.clone(), self.target);
            let name = status.stop.clone();
            header.child(scripts::run_status(
                status,
                cx.listener(move |this, _, _, cx| {
                    if let Some(name) = &name {
                        this.confirm = Some(Confirm::Stop(name.clone()));
                        cx.notify();
                    }
                }),
                move |_, cx| scripts::show_log(client.clone(), target, cx),
                &theme,
            ))
        })
        .child(bar_separator(cx))
        .child(self.script_menu(&theme, cx));
        let side = match (self.step(), &self.editing) {
            (Some(step), Some(texts)) => self.editor(step, texts, &theme, cx).into_any_element(),
            _ => self.pages(&theme, cx).into_any_element(),
        };
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.steps(&theme, cx))
            .child(
                v_flex()
                    .flex_none()
                    .w(PAGES_WIDTH)
                    .h_full()
                    .min_h_0()
                    .border_l_1()
                    .border_color(theme.border)
                    .child(side),
            );
        let footer = self.footer(&theme, cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(&theme)
            .key_context(format!("{FOCUS_SCOPE} {CONTEXT}").as_str())
            .id("script-builder")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.editing.is_some() && !this.confirming() {
                    this.finish_editing(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &SaveBuiltScript, window, cx| {
                if !this.confirming() {
                    this.save(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewBuiltScript, window, cx| {
                if !this.confirming() {
                    this.leave(Leave::New, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RunBuiltScript, window, cx| {
                if !this.confirming() {
                    this.run(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DuplicateStep, window, cx| {
                if !this.confirming() {
                    this.duplicate_step(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| {
                if this.may_close(cx) {
                    window.remove_window();
                }
            }))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::quit::Overlay)
            .child(header)
            .child(body)
            .child(footer)
            .children(self.dialogs(cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;

    use super::*;
    use crate::{
        builder::Kind,
        domain::{
            profiles::{Library, Profile},
            world::Arrival,
        },
    };

    fn folder(name: &str) -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let root = std::env::temp_dir().join(format!(
            "mira-builder-{name}-{:x}",
            u64::from_ne_bytes(random)
        ));
        fs::create_dir_all(root.join("scripts")).unwrap();
        let mut library = Library::default();
        library.put(None, "Farm".into(), Profile::generic());
        fs::write(root.join("profiles.json"), library.to_json()).unwrap();
        root
    }

    fn gem_run() -> Program {
        serde_json::from_value(json!({
            "name": "Gem run",
            "description": "Farms Tainted Gems and banks them.",
            "profile": "Farm",
            "steps": [
                { "type": "do", "kind": "autoDrops", "with": { "items": "Tainted Gem, 18927" } },
                { "type": "do", "kind": "joinMap", "with": { "map": "tercessuinotlim", "cell": "m2" } },
                {
                    "type": "while",
                    "when": { "kind": "hasItem", "with": { "item": "Tainted Gem", "quantity": "50" }, "not": true },
                    "body": [
                        { "type": "do", "kind": "killFor", "with": { "monster": "Dark Makai", "item": "Tainted Gem", "quantity": "50" } },
                        {
                            "type": "if",
                            "when": { "kind": "hp", "with": { "is": "atMost", "percent": "30" } },
                            "then": [{ "type": "do", "kind": "rest" }],
                            "otherwise": [{ "type": "do", "kind": "log", "with": { "message": "Still healthy" }, "skipped": true }],
                        },
                    ],
                },
                { "type": "do", "kind": "deposit", "with": { "items": "Tainted Gem" } },
                { "type": "do", "kind": "stop", "with": { "then": "logout" } },
            ],
        }))
        .unwrap()
    }

    fn crowded() -> Program {
        let mut program = gem_run();
        program.name = "Tainted Gems for the Nulgath insignia farm, banked every run".into();
        program.steps.insert(
            1,
            serde_json::from_value(json!({
                "type": "do",
                "kind": "buy",
                "with": { "item": "Unidentified 13 voucher of Nulgath (non-member)", "quantity": "250" },
            }))
            .unwrap(),
        );
        program.steps.push(
            serde_json::from_value(json!({
                "type": "wait",
                "until": { "kind": "playerHere", "with": { "player": "" } },
                "timeout": "30",
            }))
            .unwrap(),
        );
        program
    }

    fn load(
        builder: &mut Builder,
        program: Program,
        window: &mut Window,
        cx: &mut Context<Builder>,
    ) {
        let draft = Draft {
            origin: Origin::New(program.clone()),
            program,
            selected: None,
        };
        builder.show_draft(draft, window, cx);
    }

    fn select(builder: &mut Builder, text: &str, window: &mut Window, cx: &mut Context<Builder>) {
        let row = builder
            .lines
            .iter()
            .position(|line| line.text.as_ref() == text)
            .unwrap_or_else(|| panic!("no row reads {text}"));
        builder.select_row(row, window, cx);
    }

    fn offer_of(builder: &Builder, template: Template) -> usize {
        builder
            .offers
            .iter()
            .position(|offer| offer.section.adds.contains(&template))
            .unwrap_or_else(|| panic!("no section adds {}", template.label()))
    }

    fn show(
        builder: &mut Builder,
        template: Template,
        window: &mut Window,
        cx: &mut Context<Builder>,
    ) -> usize {
        let index = offer_of(builder, template);
        builder.page = Page::Group(builder.offers[index].group);
        if let Some((_, input)) = builder.offers[index].texts.inputs.first() {
            input.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
        index
    }

    fn typed(texts: &Texts, cx: &App) -> Vec<String> {
        texts
            .inputs
            .iter()
            .map(|(_, input)| input.read(cx).text().to_owned())
            .collect()
    }

    fn shape(builder: &Builder) -> Vec<String> {
        builder
            .lines
            .iter()
            .map(|line| format!("{}{}", "  ".repeat(line.depth), line.text))
            .collect()
    }

    struct Host(Entity<Builder>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .font_family(cx.theme().font_family.clone())
                .child(self.0.clone())
        }
    }

    fn snapshot_at(
        name: &str,
        window_size: gpui::Size<Pixels>,
        keys: &'static [&'static str],
        prepare: impl Fn(&mut Builder, &mut Window, &mut Context<Builder>) + 'static,
    ) {
        let root = folder(name);
        let scripts = root.join("scripts");
        for written in mira_ui::snapshot_after(name, window_size, keys, move |window, cx| {
            combat_profiles::init(root.join("profiles.json"), cx);
            let client = Client::empty_for_tests(&root, cx);
            let tab = cx.new(|cx| RuffleView::detached(window, cx));
            client.update(cx, |client, cx| client.hold(tab, window, cx));
            let builder =
                cx.new(|cx| Builder::new(client, scripts.clone(), Target::Selected, window, cx));
            builder.update(cx, |builder, cx| prepare(builder, window, cx));
            let focus = builder.read(cx).focus.clone();
            window.focus(&focus, cx);
            cx.new(|_| Host(builder))
        }) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }

    fn snapshot(
        name: &str,
        prepare: impl Fn(&mut Builder, &mut Window, &mut Context<Builder>) + 'static,
    ) {
        snapshot_at(name, size(px(WIDTH), px(HEIGHT)), &[], prepare);
    }

    const KILL_FOR: &str =
        "Kill for item (Monster Dark Makai, Item Tainted Gem, Quantity 50, Look in Whole map)";

    #[test]
    fn snapshot_builder() {
        snapshot("builder-step", |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(builder, KILL_FOR, window, cx);
            let kill = offer_of(builder, Template::Do(Kind::Kill));
            builder.set_value(Form::Offer(kill), Slot::Field(0), "Frogzard".into(), cx);
            builder.retext(Form::Offer(kill), window, cx);
        });
        for group in Group::ALL {
            let name = format!("builder-{}", group.label().to_lowercase());
            snapshot(&name, move |builder, window, cx| {
                load(builder, gem_run(), window, cx);
                builder.page = Page::Group(group);
            });
        }
        snapshot("builder-script", |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            builder.page = Page::Script;
        });
        snapshot("builder-edit", |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(builder, KILL_FOR, window, cx);
            builder.edit_selected(window, cx);
        });
        snapshot("builder-edit-condition", |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(builder, "If (HP, Is At most, Percent 30)", window, cx);
            builder.edit_selected(window, cx);
        });
        snapshot("builder-new", |_, _, _| {});
        snapshot_at(
            "builder-min",
            size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            &[],
            |builder, window, cx| {
                let mut program = crowded();
                program.profile = "Void solo".into();
                load(builder, program, window, cx);
                builder.page = Page::Group(Group::Item);
                select(
                    builder,
                    "Wait until (Player is in the room, Give up after 30 s)",
                    window,
                    cx,
                );
            },
        );
        snapshot_at(
            "builder-min-edit",
            size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            &[],
            |builder, window, cx| {
                let mut program = crowded();
                program.profile = "Void solo".into();
                load(builder, program, window, cx);
                select(
                    builder,
                    "Wait until (Player is in the room, Give up after 30 s)",
                    window,
                    cx,
                );
                builder.edit_selected(window, cx);
            },
        );
        snapshot_at(
            "builder-min-script",
            size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            &[],
            |builder, window, cx| {
                let mut program = crowded();
                program.profile = "Void solo".into();
                load(builder, program, window, cx);
                builder.page = Page::Script;
            },
        );
        snapshot_at(
            "builder-min-blocked",
            size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            &[],
            |builder, window, cx| {
                load(builder, crowded(), window, cx);
                builder.run(window, cx);
            },
        );
    }

    #[test]
    fn snapshot_builder_menus_and_dialogs() {
        snapshot("builder-unsaved", |builder, window, cx| {
            let scripts = builder.folder.clone();
            builder::write(&scripts.join("Gem run.ts"), &gem_run()).unwrap();
            builder.open_saved(&scripts.join("Gem run.ts"), window, cx);
            select(
                builder,
                "Join map (Map tercessuinotlim, Cell m2)",
                window,
                cx,
            );
            builder.set_value(Form::Chosen, Slot::Field(1), "r10".into(), cx);
            builder.leave(Leave::New, window, cx);
        });
        snapshot("builder-edited-by-hand", |builder, window, cx| {
            let path = builder.folder.join("Gem run.ts");
            builder::write(&path, &gem_run()).unwrap();
            let text = fs::read_to_string(&path).unwrap().replace("m2", "r10");
            fs::write(&path, text).unwrap();
            builder.open_saved(&path, window, cx);
        });
    }

    struct Opened<'a> {
        builder: Entity<Builder>,
        tab: Entity<RuffleView>,
        scripts: PathBuf,
        cx: &'a mut VisualTestContext,
    }

    fn open<'a>(name: &str, cx: &'a mut TestAppContext) -> Opened<'a> {
        let root = folder(name);
        let scripts = root.join("scripts");
        cx.update(|cx| {
            mira_ui::init(cx);
            bind_keys(cx);
            combat_profiles::init(root.join("profiles.json"), cx);
            crate::settings::init(root.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                root.join("packages"),
                root.join("skua"),
                root.join("github-token"),
                cx,
            );
            crate::script_inputs::init(root.join("inputs.json"), cx);
        });
        let folder = scripts.clone();
        let mut held = None;
        let (builder, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let client = Client::empty_for_tests(&root, cx);
            let tab = cx.new(|cx| RuffleView::detached(window, cx));
            client.update(cx, |client, cx| client.hold(tab.clone(), window, cx));
            held = Some(tab);
            let mut builder = Builder::new(client, folder, Target::Selected, window, cx);
            builder.trash = |path| fs::remove_file(path);
            window.focus(&builder.focus, cx);
            builder
        });
        cx.run_until_parked();
        Opened {
            builder,
            tab: held.unwrap(),
            scripts,
            cx,
        }
    }

    fn press(cx: &mut VisualTestContext, keys: &'static str) {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            cx.run_until_parked();
        }
    }

    fn update<R>(
        builder: &Entity<Builder>,
        cx: &mut VisualTestContext,
        change: impl FnOnce(&mut Builder, &mut Window, &mut Context<Builder>) -> R,
    ) -> R {
        let result =
            cx.update(|window, cx| builder.update(cx, |builder, cx| change(builder, window, cx)));
        cx.run_until_parked();
        result
    }

    #[gpui::test]
    fn enter_in_a_section_adds_its_step_after_the_selected_row_and_keeps_what_was_typed(
        cx: &mut TestAppContext,
    ) {
        let Opened { builder, cx, .. } = open("add", cx);
        let kill = update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(
                builder,
                "Repeat while not (Inventory has item, Item Tainted Gem, Quantity 50)",
                window,
                cx,
            );
            show(builder, Template::Do(Kind::Kill), window, cx)
        });
        cx.simulate_input("Frogzard");
        press(cx, "enter enter");
        builder.read_with(cx, |builder, cx| {
            assert_eq!(
                shape(builder)[2..6],
                [
                    "Repeat while not (Inventory has item, Item Tainted Gem, Quantity 50)",
                    "  Kill (Monster Frogzard)",
                    "  Kill (Monster Frogzard)",
                    &format!("  {KILL_FOR}"),
                ]
            );
            assert_eq!(builder.selected_row(), Some(4));
            assert!(builder.editing.is_none());
            assert!(builder.problems.is_empty());
            assert_eq!(typed(&builder.offers[kill].texts, cx), ["Frogzard"]);
        });
    }

    #[gpui::test]
    fn the_buttons_of_a_section_add_different_steps_from_the_same_fields(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("shared", cx);
        update(&builder, cx, |builder, window, cx| {
            show(builder, Template::Do(Kind::JoinMap), window, cx);
        });
        cx.simulate_input("tercessuinotlim");
        press(cx, "tab");
        cx.simulate_input("m2");
        press(cx, "tab");
        cx.simulate_input("Left");
        press(cx, "tab tab enter tab enter tab enter");
        builder.read_with(cx, |builder, _| {
            assert_eq!(
                shape(builder),
                [
                    "Join map (Map tercessuinotlim, Cell m2, Pad Left)",
                    "Jump to cell (Cell m2, Pad Left)",
                    "Set spawn point",
                ]
            );
        });
    }

    #[gpui::test]
    fn a_step_missing_a_value_is_not_added_and_says_what_it_needs(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("missing", cx);
        update(&builder, cx, |builder, window, cx| {
            show(builder, Template::Do(Kind::Kill), window, cx);
        });
        press(cx, "enter");
        builder.read_with(cx, |builder, _| {
            assert!(builder.lines.is_empty());
            assert_eq!(builder.notice.as_deref(), Some("Monster is empty."));
            assert!(!builder.draft.changed());
        });
        cx.simulate_input("*");
        cx.run_until_parked();
        assert_eq!(
            builder.read_with(cx, |builder, _| builder.notice.clone()),
            None
        );
        press(cx, "enter");
        assert_eq!(
            builder.read_with(cx, |builder, _| shape(builder)),
            ["Kill (Monster *)"]
        );
    }

    #[gpui::test]
    fn switching_tabs_keeps_what_each_section_holds(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("pages", cx);
        let kill = update(&builder, cx, |builder, window, cx| {
            show(builder, Template::Do(Kind::Kill), window, cx)
        });
        cx.simulate_input("Frogzard");
        press(cx, "shift-tab right");
        assert_eq!(
            builder.read_with(cx, |builder, _| builder.page),
            Page::Group(Group::Map)
        );
        press(cx, "left");
        builder.read_with(cx, |builder, cx| {
            assert_eq!(builder.page, Page::Group(Group::Combat));
            assert_eq!(typed(&builder.offers[kill].texts, cx), ["Frogzard"]);
            assert!(builder.lines.is_empty());
            assert!(!builder.draft.changed());
        });
    }

    #[gpui::test]
    fn a_step_added_with_nothing_selected_goes_to_the_end(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("append", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            let beep = offer_of(builder, Template::Do(Kind::Beep));
            builder.add(beep, Template::Do(Kind::Beep), window, cx);
        });
        builder.read_with(cx, |builder, _| {
            assert_eq!(shape(builder).last().unwrap(), "Beep (Times 1)");
            assert_eq!(builder.selected_row(), Some(builder.lines.len() - 1));
        });
    }

    #[gpui::test]
    fn a_condition_section_adds_an_if_or_a_repeat_with_its_condition(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("logic", cx);
        update(&builder, cx, |builder, window, cx| {
            let when = show(builder, Template::If, window, cx);
            builder.set_check(Form::Offer(when), CheckKind::InMap, window, cx);
            show(builder, Template::If, window, cx);
        });
        cx.simulate_input("battleon");
        press(cx, "enter");
        update(&builder, cx, |builder, window, cx| {
            let when = offer_of(builder, Template::While);
            builder.edit(Form::Offer(when), cx, |step| {
                step.node.check_mut().unwrap().negated = true;
            });
            builder.select(None, window, cx);
            builder.add(when, Template::While, window, cx);
        });
        builder.read_with(cx, |builder, _| {
            assert_eq!(
                shape(builder),
                [
                    "If (In map, Map battleon)",
                    "End if",
                    "Repeat while not (In map, Map battleon)",
                    "End repeat",
                ]
            );
            assert!(!builder.draft.program.steps.is_empty());
        });
    }

    #[gpui::test]
    fn the_step_list_removes_with_backspace_and_edits_a_step_with_enter(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("list-keys", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
        });
        press(cx, "tab tab tab down backspace");
        builder.read_with(cx, |builder, _| {
            assert_eq!(shape(builder)[0], "Join map (Map tercessuinotlim, Cell m2)");
            assert_eq!(builder.selected_row(), Some(0));
            assert!(builder.editing.is_none());
        });
        press(cx, "enter");
        cx.update(|window, cx| {
            let builder = builder.read(cx);
            let (_, map) = &builder.editing.as_ref().unwrap().inputs[0];
            assert!(map.focus_handle(cx).is_focused(window));
        });
        press(cx, "cmd-a");
        cx.simulate_input("battleon");
        press(cx, "escape");
        builder.read_with(cx, |builder, _| {
            assert_eq!(shape(builder)[0], "Join map (Map battleon, Cell m2)");
            assert!(builder.editing.is_none());
        });
        press(cx, "down");
        assert_eq!(
            builder.read_with(cx, |builder, _| builder.selected_row()),
            Some(1),
            "closing the editor gives the keys back to the list"
        );
    }

    #[gpui::test]
    fn the_buttons_under_the_list_move_the_selected_step(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("list-bar", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
        });
        let second = cx.debug_bounds("row-1").expect("the second step's row");
        cx.simulate_click(second.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        press(cx, "tab enter");
        builder.read_with(cx, |builder, _| {
            assert_eq!(shape(builder)[0], "Join map (Map tercessuinotlim, Cell m2)");
            assert_eq!(builder.selected_row(), Some(0));
        });
    }

    #[gpui::test]
    fn a_step_that_needs_a_value_says_so_until_it_has_one(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("problem", cx);
        update(&builder, cx, |builder, window, cx| {
            let mut program = gem_run();
            program.steps.push(Template::Do(Kind::Equip).build());
            load(builder, program, window, cx);
            select(builder, "Equip item", window, cx);
            builder.edit_selected(window, cx);
        });
        let problems = |cx: &mut VisualTestContext| {
            builder.read_with(cx, |builder, _| {
                builder
                    .problems
                    .iter()
                    .map(|problem| problem.message.clone())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(problems(cx), ["Item is empty."]);
        cx.simulate_input("Blade of Awe");
        cx.run_until_parked();
        assert!(problems(cx).is_empty());
    }

    #[gpui::test]
    fn saving_writes_a_script_that_opens_again_with_the_same_steps(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("save", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
        });
        press(cx, "cmd-s");
        let path = scripts.join("Gem run.ts");
        assert_eq!(builder::read(&path).unwrap().program, gem_run());
        builder.read_with(cx, |builder, _| {
            assert_eq!(builder.draft.path(), Some(path.as_path()));
            assert!(!builder.draft.changed());
            assert_eq!(builder.draft.unsaved(), None);
            let listed: Vec<&str> = builder.saved.iter().map(|saved| &*saved.name).collect();
            assert_eq!(listed, ["Gem run"]);
        });
        press(cx, "cmd-n");
        assert!(builder.read_with(cx, |builder, _| builder.draft.path().is_none()));
        update(&builder, cx, |builder, window, cx| {
            builder.leave(Leave::To(path.clone()), window, cx);
        });
        builder.read_with(cx, |builder, _| {
            assert_eq!(builder.draft.program, gem_run());
            assert!(!builder.draft.edited_by_hand());
        });
    }

    #[gpui::test]
    fn saving_a_script_changed_outside_the_builder_writes_its_steps_again(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("by-hand", cx);
        fs::create_dir_all(&scripts).unwrap();
        let path = scripts.join("Gem run.ts");
        builder::write(&path, &gem_run()).unwrap();
        let built = fs::read_to_string(&path).unwrap();
        let changed = built.replacen("\n/* mira:builder", "\nconsole.log(1);\n/* mira:builder", 1);
        assert_ne!(changed, built);
        fs::write(&path, changed).unwrap();
        update(&builder, cx, |builder, window, cx| {
            builder.open_saved(&path, window, cx);
        });
        builder.read_with(cx, |builder, _| {
            assert!(builder.draft.edited_by_hand());
            assert_eq!(builder.draft.program, gem_run());
        });
        press(cx, "cmd-s");
        assert_eq!(fs::read_to_string(&path).unwrap(), built);
        assert!(!builder.read_with(cx, |builder, _| builder.draft.edited_by_hand()));
    }

    #[gpui::test]
    fn renaming_a_saved_script_moves_its_file(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("rename", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            builder.save(window, cx);
            builder
                .name
                .update(cx, |input, cx| input.set_text("Gems", cx));
        });
        press(cx, "cmd-s");
        assert!(!scripts.join("Gem run.ts").exists());
        assert_eq!(
            builder::read(&scripts.join("Gems.ts"))
                .unwrap()
                .program
                .name,
            "Gems"
        );
    }

    #[gpui::test]
    fn a_name_another_script_has_saves_nothing(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("taken", cx);
        let theirs = "export default function* () {}\n";
        fs::write(scripts.join("Gem run.ts"), theirs).unwrap();
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
        });
        press(cx, "cmd-s");
        assert_eq!(
            fs::read_to_string(scripts.join("Gem run.ts")).unwrap(),
            theirs
        );
        builder.read_with(cx, |builder, _| {
            assert_eq!(
                builder.notice.as_deref(),
                Some("Another script in the folder is already named \u{201c}Gem run\u{201d}.")
            );
            assert!(builder.draft.path().is_none());
            assert_eq!(builder.page, Page::Script);
        });
        cx.simulate_input("Gems");
        cx.run_until_parked();
        press(cx, "cmd-s");
        assert!(scripts.join("Gems.ts").exists());
    }

    #[gpui::test]
    fn run_saves_the_script_and_starts_it_on_the_shown_tab(cx: &mut TestAppContext) {
        let Opened {
            builder,
            tab,
            scripts,
            cx,
        } = open("run", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
        });
        press(cx, "cmd-enter");
        let path = scripts.join("Gem run.ts");
        assert_eq!(builder::read(&path).unwrap().program, gem_run());
        tab.read_with(cx, |tab, _| {
            let status = tab.script.status();
            assert_eq!(
                status.shown.as_ref().map(|shown| shown.entry.clone()),
                Some(path.clone())
            );
            assert!(!status.can_run);
        });
        builder.read_with(cx, |builder, _| assert_eq!(builder.notice, None));
    }

    #[gpui::test]
    fn run_stops_at_the_first_unfinished_step(cx: &mut TestAppContext) {
        let Opened {
            builder,
            tab,
            scripts,
            cx,
        } = open("unfinished", cx);
        update(&builder, cx, |builder, window, cx| {
            let mut program = gem_run();
            program.steps.push(Template::Do(Kind::Equip).build());
            load(builder, program, window, cx);
        });
        press(cx, "cmd-enter");
        builder.read_with(cx, |builder, _| {
            assert_eq!(builder.notice.as_deref(), Some("Step 10: Item is empty."));
            assert_eq!(builder.step().unwrap().title(), "Equip item");
            assert!(builder.editing.is_some());
        });
        assert!(!scripts.join("Gem run.ts").exists());
        assert!(tab.read_with(cx, |tab, _| tab.script.status().shown.is_none()));
    }

    #[gpui::test]
    fn an_unfinished_script_still_saves(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("draft", cx);
        update(&builder, cx, |builder, window, cx| {
            let mut program = gem_run();
            program.steps.push(Template::Do(Kind::Equip).build());
            load(builder, program, window, cx);
        });
        press(cx, "cmd-s");
        let saved = builder::read(&scripts.join("Gem run.ts")).unwrap().program;
        assert_eq!(saved.steps.len(), 6);
    }

    #[gpui::test]
    fn leaving_unsaved_changes_asks_whether_to_save_them(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("leave", cx);
        let asking = |cx: &mut VisualTestContext| {
            builder.read_with(cx, |builder, _| {
                matches!(builder.confirm, Some(Confirm::Leave(_)))
            })
        };
        press(cx, "cmd-n");
        assert!(!asking(cx), "an untouched new script has nothing to save");
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            builder.save(window, cx);
            select(builder, "Put in bank (Items Tainted Gem)", window, cx);
            builder.remove_step(window, cx);
        });
        press(cx, "cmd-n");
        assert!(asking(cx));
        press(cx, "escape");
        assert!(!asking(cx));
        builder.read_with(cx, |builder, _| {
            assert_eq!(builder.draft.program.steps.len(), 4)
        });
        press(cx, "cmd-n enter");
        assert!(!asking(cx));
        assert_eq!(
            builder::read(&scripts.join("Gem run.ts"))
                .unwrap()
                .program
                .steps
                .len(),
            4
        );
        assert!(builder.read_with(cx, |builder, _| builder.draft.path().is_none()));
    }

    #[gpui::test]
    fn option_arrows_move_the_selected_step_through_blocks(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("move", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
        });
        let second = cx.debug_bounds("row-1").expect("the second step's row");
        cx.simulate_click(second.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        press(cx, "alt-down");
        builder.read_with(cx, |builder, _| {
            assert_eq!(
                shape(builder)[1..4],
                [
                    "Repeat while not (Inventory has item, Item Tainted Gem, Quantity 50)",
                    "  Join map (Map tercessuinotlim, Cell m2)",
                    "  Kill for item (Monster Dark Makai, Item Tainted Gem, Quantity 50, Look in Whole map)",
                ]
            );
            assert_eq!(builder.selected_row(), Some(2));
        });
        press(cx, "alt-up alt-up");
        builder.read_with(cx, |builder, _| {
            assert_eq!(shape(builder)[0], "Join map (Map tercessuinotlim, Cell m2)");
            assert_eq!(builder.selected_row(), Some(0));
        });
        press(cx, "alt-up");
        builder.read_with(cx, |builder, _| {
            assert_eq!(shape(builder)[0], "Join map (Map tercessuinotlim, Cell m2)");
        });
    }

    #[gpui::test]
    fn removing_and_duplicating_keep_a_step_selected(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("edit", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(builder, "Rest (Until full)", window, cx);
            builder.remove_step(window, cx);
        });
        builder.read_with(cx, |builder, _| {
            assert_eq!(
                builder.step().unwrap().call().text(),
                "If (HP, Is At most, Percent 30)"
            );
        });
        press(cx, "cmd-d");
        builder.read_with(cx, |builder, _| {
            let ifs = shape(builder)
                .iter()
                .filter(|line| line.trim() == "If (HP, Is At most, Percent 30)")
                .count();
            assert_eq!(ifs, 2);
            assert_eq!(builder.selected_row(), Some(8));
        });
    }

    #[gpui::test]
    fn use_current_location_fills_the_map_cell_and_pad(cx: &mut TestAppContext) {
        let Opened {
            builder, tab, cx, ..
        } = open("location", cx);
        let join = update(&builder, cx, |builder, window, cx| {
            let join = show(builder, Template::Do(Kind::JoinMap), window, cx);
            builder.use_location(Form::Offer(join), window, cx);
            assert_eq!(
                builder.notice.as_deref(),
                Some("This tab isn't in a map yet.")
            );
            join
        });
        tab.update(cx, |tab, _| {
            tab.bar.located(Some(Arrival {
                location: Location {
                    map: "battleon".into(),
                    room: Some(4),
                    house: None,
                    cell: "Enter".into(),
                    pad: "Spawn".into(),
                },
                identity: None,
                joined: true,
            }));
        });
        update(&builder, cx, |builder, window, cx| {
            builder.use_location(Form::Offer(join), window, cx);
            builder.add(join, Template::Do(Kind::JumpToCell), window, cx);
        });
        builder.read_with(cx, |builder, cx| {
            assert_eq!(builder.notice, None);
            assert_eq!(
                typed(&builder.offers[join].texts, cx),
                ["battleon", "Enter", "Spawn"]
            );
            assert_eq!(shape(builder), ["Jump to cell (Cell Enter, Pad Spawn)"]);
        });
        update(&builder, cx, |builder, window, cx| {
            let mut program = gem_run();
            program.steps.truncate(2);
            load(builder, program, window, cx);
            select(
                builder,
                "Join map (Map tercessuinotlim, Cell m2)",
                window,
                cx,
            );
            builder.edit_selected(window, cx);
            builder.use_location(Form::Chosen, window, cx);
        });
        builder.read_with(cx, |builder, cx| {
            assert_eq!(
                builder.step().unwrap().call().text(),
                "Join map (Map battleon, Cell Enter, Pad Spawn)"
            );
            assert_eq!(
                typed(builder.editing.as_ref().unwrap(), cx),
                ["battleon", "Enter", "Spawn"]
            );
        });
    }

    #[gpui::test]
    fn changing_a_condition_keeps_the_values_both_kinds_use(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("condition", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(
                builder,
                "Repeat while not (Inventory has item, Item Tainted Gem, Quantity 50)",
                window,
                cx,
            );
            builder.edit_selected(window, cx);
            builder.set_check(Form::Chosen, CheckKind::BankHas, window, cx);
        });
        builder.read_with(cx, |builder, cx| {
            assert_eq!(
                builder.step().unwrap().call().text(),
                "Repeat while not (Bank has item, Item Tainted Gem, Quantity 50)"
            );
            assert_eq!(
                typed(builder.editing.as_ref().unwrap(), cx),
                ["Tainted Gem", "50"]
            );
        });
    }

    #[gpui::test]
    fn an_otherwise_branch_with_steps_stays_until_they_are_removed(cx: &mut TestAppContext) {
        let Opened { builder, cx, .. } = open("otherwise", cx);
        let branches = |cx: &mut VisualTestContext| {
            builder.read_with(cx, |builder, _| {
                shape(builder)
                    .iter()
                    .filter(|line| line.trim() == "Otherwise")
                    .count()
            })
        };
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            select(builder, "Otherwise", window, cx);
            builder.set_otherwise(false, window, cx);
        });
        assert_eq!(branches(cx), 1);
        update(&builder, cx, |builder, window, cx| {
            select(builder, "Log message (Message Still healthy)", window, cx);
            builder.remove_step(window, cx);
            select(builder, "Otherwise", window, cx);
            builder.set_otherwise(false, window, cx);
        });
        assert_eq!(branches(cx), 0);
        builder.read_with(cx, |builder, _| {
            assert_eq!(
                builder.step().unwrap().call().text(),
                "If (HP, Is At most, Percent 30)"
            );
        });
    }

    #[gpui::test]
    fn deleting_a_script_removes_its_file_and_opens_the_next_one(cx: &mut TestAppContext) {
        let Opened {
            builder,
            scripts,
            cx,
            ..
        } = open("delete", cx);
        let mut other = gem_run();
        other.name = "Bone dust".into();
        builder::write(&scripts.join("Bone dust.ts"), &other).unwrap();
        builder::write(&scripts.join("Gem run.ts"), &gem_run()).unwrap();
        update(&builder, cx, |builder, window, cx| {
            builder.rescan(cx);
            builder.open_saved(&scripts.join("Gem run.ts"), window, cx);
        });
        update(&builder, cx, |builder, window, cx| {
            builder.delete(window, cx)
        });
        assert!(!scripts.join("Gem run.ts").exists());
        builder.read_with(cx, |builder, _| {
            assert_eq!(builder.draft.program.name, "Bone dust");
            let listed: Vec<&str> = builder.saved.iter().map(|saved| &*saved.name).collect();
            assert_eq!(listed, ["Bone dust"]);
        });
    }

    #[gpui::test]
    fn stopping_a_running_script_asks_first(cx: &mut TestAppContext) {
        let Opened {
            builder, tab, cx, ..
        } = open("stop", cx);
        update(&builder, cx, |builder, window, cx| {
            load(builder, gem_run(), window, cx);
            builder.run(window, cx);
        });
        let underway =
            |cx: &mut VisualTestContext| tab.read_with(cx, |tab, _| tab.script.status().can_stop);
        assert!(underway(cx));
        update(&builder, cx, |builder, _, cx| {
            builder.confirm = Some(Confirm::Stop("Gem run".into()));
            cx.notify();
        });
        press(cx, "escape");
        assert!(underway(cx));
        update(&builder, cx, |builder, _, cx| {
            builder.confirm = Some(Confirm::Stop("Gem run".into()));
            builder.stop(cx);
        });
        assert!(!underway(cx));
    }
}
