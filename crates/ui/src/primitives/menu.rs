use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::Duration,
};

use gpui::{
    Anchored, AnyElement, App, Bounds, Context, DispatchPhase, Div, ElementId, Entity, FocusHandle,
    HitboxBehavior, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, RenderOnce, Role, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Toggled, Window,
    canvas, deferred, div, linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};

use super::{
    Button, Icon, Scrollbar,
    button::{KeyHandler, PressHandler, TriggerHandler},
    safe_triangle::SafeTriangle,
    small_icon,
};
use crate::{
    ActiveTheme as _, FocusNext, FocusPrevious, StyledExt as _, Theme, h_flex,
    nav::{self, ActiveDescendant as _, Axis, Step, Typeahead},
    theme::{Layout, PointerCursor as _},
    v_flex,
};

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
pub(crate) type ItemsBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Vec<MenuItem>>;

pub(crate) const MENU_MAX_HEIGHT: Pixels = px(360.0);
pub(crate) const SELECT_MAX_HEIGHT: Pixels = px(288.0);
pub(crate) const PANEL_INSET: Pixels = px(4.0);
const LEAD_SLOT: Pixels = px(14.0);
const CHECK_SLOT: Pixels = px(12.0);
const DISMISS_SIZE: Pixels = px(18.0);
pub(crate) use super::placement::COLLISION_MARGIN as WINDOW_MARGIN;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Check,
    Radio,
    Switch,
}

enum Kind {
    Action(Handler),
    Footer {
        status: SharedString,
        icon: Icon,
        busy: bool,
        action: Handler,
    },
    Submenu(Vec<MenuItem>),
    Header,
    Separator,
}

type Preview = Box<dyn FnOnce(&App) -> AnyElement>;

pub struct MenuItem {
    id: Option<ElementId>,
    kind: Kind,
    label: SharedString,
    preview: Option<Preview>,
    start: Option<AnyElement>,
    end: Option<AnyElement>,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
    detail: Option<AnyElement>,
    shortcut: Option<SharedString>,
    key: Option<SharedString>,
    checked: Option<bool>,
    lead: Option<AnyElement>,
    mark: Mark,
    disabled: bool,
    danger: bool,
    keep_open: bool,
    pinned: bool,
    dismiss: Option<(SharedString, Handler)>,
}

impl MenuItem {
    fn with(kind: Kind, label: SharedString) -> Self {
        Self {
            id: None,
            kind,
            label,
            preview: None,
            start: None,
            end: None,
            description: None,
            children: Vec::new(),
            detail: None,
            shortcut: None,
            key: None,
            checked: None,
            lead: None,
            mark: Mark::Check,
            disabled: false,
            danger: false,
            keep_open: false,
            pinned: false,
            dismiss: None,
        }
    }

    pub fn action(
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::with(Kind::Action(Rc::new(f)), label.into())
    }

    pub fn footer_action(
        status: impl Into<SharedString>,
        icon: Icon,
        label: impl Into<SharedString>,
        busy: bool,
        action: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::with(
            Kind::Footer {
                status: status.into(),
                icon,
                busy,
                action: Rc::new(action),
            },
            label.into(),
        )
        .keep_open()
        .pinned()
    }

    pub fn switch(
        label: impl Into<SharedString>,
        on: bool,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let mut item = Self::action(label, f).checked(on).keep_open();
        item.mark = Mark::Switch;
        item
    }

    pub fn radio(
        label: impl Into<SharedString>,
        checked: bool,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let mut item = Self::action(label, f).checked(checked);
        item.mark = Mark::Radio;
        item
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<MenuItem>) -> Self {
        Self::with(Kind::Submenu(items), label.into())
    }

    pub fn header(label: impl Into<SharedString>) -> Self {
        Self::with(Kind::Header, label.into())
    }

    pub fn separator() -> Self {
        Self::with(Kind::Separator, SharedString::default())
    }

    pub fn preview(mut self, render: impl FnOnce(&App) -> AnyElement + 'static) -> Self {
        self.preview = Some(Box::new(render));
        self
    }

    pub fn start_slot(mut self, element: impl IntoElement) -> Self {
        self.start = Some(element.into_any_element());
        self
    }

    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn detail(mut self, element: impl IntoElement) -> Self {
        self.detail = Some(element.into_any_element());
        self
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    pub fn lead_slot(mut self, element: impl IntoElement) -> Self {
        self.lead = Some(element.into_any_element());
        self
    }

    pub fn disabled(mut self, off: bool) -> Self {
        self.disabled = off;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn keep_open(mut self) -> Self {
        self.keep_open = true;
        self
    }

    pub fn pinned(mut self) -> Self {
        self.pinned = true;
        self
    }

    pub fn dismiss(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.dismiss = Some((label.into(), Rc::new(f)));
        self
    }

    fn navigable(&self) -> bool {
        match self.kind {
            Kind::Action(_) | Kind::Submenu(_) => !self.disabled,
            Kind::Footer { busy, .. } => !busy && !self.disabled,
            Kind::Header | Kind::Separator => false,
        }
    }
}

impl ParentElement for MenuItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Highlight {
    Row(usize),
    Footer,
}

impl Highlight {
    fn at(index: usize, footer: bool) -> Self {
        if footer {
            Self::Footer
        } else {
            Self::Row(index)
        }
    }
}

pub(crate) struct Meta {
    footer: bool,
    label: SharedString,
    key: Option<SharedString>,
    navigable: bool,
    on_select: Option<Handler>,
    dismiss: Option<Handler>,
    keep_open: bool,
    submenu: Option<Rc<[Meta]>>,
}

fn metas(items: &[MenuItem]) -> Rc<[Meta]> {
    items
        .iter()
        .map(|item| Meta {
            footer: matches!(item.kind, Kind::Footer { .. }),
            label: item.label.clone(),
            key: item.key.clone(),
            navigable: item.navigable(),
            on_select: match &item.kind {
                Kind::Action(handler)
                | Kind::Footer {
                    action: handler, ..
                } if item.navigable() => Some(handler.clone()),
                _ => None,
            },
            dismiss: item.dismiss.as_ref().map(|(_, handler)| handler.clone()),
            keep_open: item.keep_open,
            submenu: match &item.kind {
                Kind::Submenu(items) => Some(metas(items)),
                _ => None,
            },
        })
        .collect()
}

use super::placement::{Align, Placement, Side};

pub(crate) fn attach(
    placement: Placement,
    anchor: Bounds<Pixels>,
    state: &Entity<MenuState>,
    on_outside: PressHandler,
    window: &mut Window,
    panel: impl FnOnce(&mut Window) -> AnyElement,
) -> Div {
    popup_layer(
        placement.anchored_to(anchor),
        state,
        on_outside,
        [panel(window)],
    )
}

pub(super) fn popup_layer(
    positioner: Anchored,
    state: &Entity<MenuState>,
    on_outside: PressHandler,
    children: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div().absolute().child(
        deferred(
            positioner.child(
                div()
                    .relative()
                    .child(dismiss_probe(state, on_outside))
                    .children(children),
            ),
        )
        .with_priority(super::layer::POPUP),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopupKind {
    Menu,
    ListBox,
}

pub(crate) struct MenuState {
    pub(crate) open: bool,
    highlighted: Option<Highlight>,
    submenu: Option<(usize, Option<usize>)>,
    pub(crate) position: Option<Point<Pixels>>,
    return_focus: Option<FocusHandle>,
    focus: FocusHandle,
    aim: Rc<SafeTriangle>,
    submenu_rows: RefCell<HashMap<usize, Bounds<Pixels>>>,
    rest_scroll: MenuScroll,
    submenu_scroll: MenuScroll,
    typeahead: Typeahead,
    hovered: bool,
    row: Option<FocusHandle>,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
    started: bool,
    pub(crate) opened_from_keyboard: bool,
    pub(super) stays_open_in_background: bool,
    on_open: Option<Handler>,
    pub(super) on_close: Option<Handler>,
    _activation: Subscription,
    _release: Subscription,
    focus_out: Option<Subscription>,
}

impl MenuState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation = cx.observe_window_activation(window, |menu, window, cx| {
            if !window.is_window_active() && menu.open && !menu.stays_open_in_background {
                close_soon(cx.entity(), window, cx);
            }
        });
        let release = cx.on_release_in(window, |menu, window, cx| {
            if menu.open
                && let Some(on_close) = &menu.on_close
            {
                on_close(window, cx);
            }
        });
        Self {
            open: false,
            highlighted: None,
            submenu: None,
            position: None,
            return_focus: None,
            focus: cx.focus_handle(),
            aim: Rc::default(),
            submenu_rows: RefCell::default(),
            rest_scroll: MenuScroll::default(),
            submenu_scroll: MenuScroll::default(),
            typeahead: Typeahead::default(),
            hovered: false,
            row: None,
            trigger_bounds: Rc::default(),
            started: false,
            opened_from_keyboard: false,
            stays_open_in_background: false,
            on_open: None,
            on_close: None,
            _activation: activation,
            _release: release,
            focus_out: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(super) fn trigger_bounds(&self) -> Bounds<Pixels> {
        self.trigger_bounds.get()
    }
}

pub(crate) fn trigger_probe(state: &Entity<MenuState>) -> impl IntoElement {
    let state = state.clone();
    canvas(
        move |area, window, cx| {
            let menu = state.read(cx);
            let moved = menu.trigger_bounds.replace(area) != area;
            if !menu.open {
                return;
            }
            if area.intersect(&window.content_mask().bounds).is_empty() {
                close_soon(state.clone(), window, cx);
            } else if moved {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

pub(crate) fn over_trigger(state: &Entity<MenuState>, event: &MouseDownEvent, cx: &App) -> bool {
    event.button == MouseButton::Left
        && state
            .read(cx)
            .trigger_bounds
            .get()
            .contains(&event.position)
}

pub(crate) fn dismiss(state: &Entity<MenuState>) -> PressHandler {
    let state = state.clone();
    Rc::new(move |event, window, cx| {
        if !over_trigger(&state, event, cx) {
            let restore = state.read(cx).focus.contains_focused(window, cx);
            close(&state, restore, window, cx);
        }
    })
}

pub(crate) fn dismiss_probe(
    state: &Entity<MenuState>,
    on_outside: PressHandler,
) -> impl IntoElement + use<> {
    let state = state.clone();
    canvas(
        |_, window, _| {
            window.insert_hitbox(
                Bounds::new(Point::default(), window.viewport_size()),
                HitboxBehavior::Normal,
            )
        },
        move |_, probe, window, _| {
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && state.read(cx).open
                    && probe.is_hovered_at(event.position, window)
                {
                    on_outside(event, window, cx);
                }
            });
        },
    )
    .absolute()
}

pub(crate) fn state(
    id: &ElementId,
    default_open: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<MenuState> {
    let state = window.use_keyed_state((id.clone(), "menu"), cx, MenuState::new);
    if default_open && !state.read(cx).started {
        state.update(cx, |menu, _| {
            menu.started = true;
            menu.open = true;
        });
    }
    state
}

pub(crate) fn open(
    state: &Entity<MenuState>,
    highlighted: Option<Highlight>,
    position: Option<Point<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) {
    let return_focus = window.focused(cx);
    let (focus, on_open) = state.update(cx, |menu, cx| {
        menu.open = true;
        menu.started = true;
        menu.aim.reset();
        menu.highlighted = highlighted;
        menu.rest_scroll.reveal.set(true);
        menu.submenu = None;
        menu.hovered = false;
        menu.position = position;
        menu.return_focus = return_focus;
        cx.notify();
        (menu.focus.clone(), menu.on_open.clone())
    });
    window.focus(&focus, cx);
    if let Some(on_open) = on_open {
        on_open(window, cx);
    }
}

pub(crate) fn hand_off(
    from: &Entity<MenuState>,
    to: &Entity<MenuState>,
    highlighted: Option<Highlight>,
    window: &mut Window,
    cx: &mut App,
) {
    let return_focus = from.update(cx, |menu, cx| {
        menu.open = false;
        menu.aim.reset();
        menu.submenu = None;
        cx.notify();
        menu.return_focus.take()
    });
    open(to, highlighted, None, window, cx);
    to.update(cx, |menu, _| menu.return_focus = return_focus);
}

pub(crate) fn close(state: &Entity<MenuState>, restore: bool, window: &mut Window, cx: &mut App) {
    let (return_focus, on_close) = state.update(cx, |menu, cx| {
        let was_open = std::mem::take(&mut menu.open);
        menu.aim.reset();
        menu.submenu = None;
        menu.typeahead = Typeahead::default();
        cx.notify();
        let on_close = menu.on_close.clone().filter(|_| was_open);
        (menu.return_focus.take(), on_close)
    });
    if restore && let Some(handle) = return_focus {
        window.focus(&handle, cx);
    }
    if let Some(on_close) = on_close {
        on_close(window, cx);
    }
}

pub(super) fn close_when_focus_leaves(
    state: &Entity<MenuState>,
    window: &mut Window,
    cx: &mut App,
) {
    if state.read(cx).focus_out.is_some() {
        return;
    }
    state.update(cx, |menu, cx| {
        let focus = menu.focus.clone();
        menu.focus_out = Some(cx.on_focus_out(&focus, window, |menu, _, window, cx| {
            let left_window = menu.stays_open_in_background && !window.is_window_active();
            if !menu.open || left_window {
                return;
            }
            let state = cx.entity();
            window.defer(cx, move |window, cx| {
                if !state.read(cx).focus.contains_focused(window, cx) {
                    close(&state, false, window, cx);
                }
            });
        }));
    });
}

fn close_soon(state: Entity<MenuState>, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let menu = state.read(cx);
        if menu.open {
            let restore = menu.focus.contains_focused(window, cx);
            close(&state, restore, window, cx);
        }
    });
}

fn activate(
    metas: &Rc<[Meta]>,
    index: usize,
    state: &Entity<MenuState>,
    keyboard: bool,
    shift: bool,
    window: &mut Window,
    cx: &mut App,
) {
    state.read(cx).aim.reset();
    let meta = &metas[index];
    if !meta.navigable {
        return;
    }
    if let Some(sub) = &meta.submenu {
        let first = keyboard
            .then(|| nav::step(None, sub.len(), Step::First, false, |i| sub[i].navigable))
            .flatten();
        state.update(cx, |menu, cx| {
            menu.highlighted = Some(Highlight::Row(index));
            menu.submenu_scroll.reveal.set(keyboard);
            menu.submenu = Some((index, first));
            cx.notify();
        });
        return;
    }
    let Some(on_select) = meta.on_select.clone() else {
        return;
    };
    let held = shift && state.read(cx).row.is_some();
    if !meta.keep_open && !held {
        close(state, true, window, cx);
    }
    on_select(window, cx);
}

fn typeahead(
    event: &KeyDownEvent,
    metas: &[Meta],
    current: Option<usize>,
    state: &Entity<MenuState>,
    cx: &mut App,
) -> Option<usize> {
    state.update(cx, |menu, cx| {
        menu.typeahead.find(
            &event.keystroke,
            cx.background_executor().now(),
            metas
                .iter()
                .enumerate()
                .filter(|(_, meta)| meta.navigable)
                .map(|(i, meta)| (i, &meta.label)),
            current,
        )
    })
}

fn keyed(event: &KeyDownEvent, metas: &[Meta]) -> Option<usize> {
    if event.keystroke.modifiers.modified() {
        return None;
    }
    let key = event.keystroke.key.as_str();
    metas
        .iter()
        .position(|meta| meta.navigable && meta.key.as_deref() == Some(key))
}

fn key_down(
    metas: &Rc<[Meta]>,
    kind: PopupKind,
    state: &Entity<MenuState>,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let key = event.keystroke.key.as_str();
    if event.is_held && matches!(key, "enter" | "space") {
        cx.stop_propagation();
        return;
    }
    let shift = event.keystroke.modifiers.shift;
    state.update(cx, |menu, _| {
        menu.aim.reset();
        menu.typeahead.end_unless_typed(&event.keystroke)
    });
    let (highlighted, submenu) = current(metas, state.read(cx));
    let activates = key == "enter"
        || (key == "space"
            && !state
                .read(cx)
                .typeahead
                .typing(cx.background_executor().now()));
    if key == "tab" {
        close(state, true, window, cx);
        return;
    }
    if matches!(key, "backspace" | "delete") {
        let active = match submenu {
            Some((parent, at)) => at.and_then(|i| metas[parent].submenu.as_ref()?.get(i)),
            None => highlighted.map(|i| &metas[i]),
        };
        if let Some(dismiss) = active.and_then(|item| item.dismiss.as_ref()) {
            run_dismiss(dismiss, state, window, cx);
        }
        cx.stop_propagation();
        return;
    }
    if let Some((parent, Some(at))) = submenu
        && let Some(sub) = &metas[parent].submenu
    {
        if key == "escape" || key == "left" {
            state.update(cx, |menu, cx| {
                menu.submenu = None;
                cx.notify();
            });
            cx.stop_propagation();
            return;
        }
        if activates {
            activate(sub, at, state, true, shift, window, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(index) = keyed(event, sub) {
            activate(sub, index, state, true, shift, window, cx);
            cx.stop_propagation();
            return;
        }
        let next = Step::from_key(event, Axis::Vertical)
            .and_then(|step| nav::step(Some(at), sub.len(), step, true, |i| sub[i].navigable))
            .or_else(|| typeahead(event, sub, Some(at), state, cx));
        if let Some(next) = next {
            state.update(cx, |menu, cx| {
                menu.submenu_scroll.reveal.set(true);
                menu.submenu = Some((parent, Some(next)));
                cx.notify();
            });
        }
        cx.stop_propagation();
        return;
    }
    match key {
        "escape" => back_to_row(state, window, cx),
        "enter" | "space" if activates => {
            if let Some(index) = highlighted {
                activate(metas, index, state, true, shift, window, cx);
            }
        }
        "left" | "right" => {
            let submenu =
                highlighted.filter(|&index| key == "right" && metas[index].submenu.is_some());
            match (submenu, kind) {
                (Some(index), _) => activate(metas, index, state, true, shift, window, cx),
                (None, PopupKind::ListBox) => {}
                (None, PopupKind::Menu) if key == "left" && state.read(cx).row.is_some() => {
                    back_to_row(state, window, cx)
                }
                (None, PopupKind::Menu) => return,
            }
        }
        _ if let Some(index) = keyed(event, metas) => {
            activate(metas, index, state, true, shift, window, cx);
        }
        _ => {
            let next = Step::from_key(event, Axis::Vertical)
                .and_then(|step| {
                    nav::step(highlighted, metas.len(), step, true, |i| metas[i].navigable)
                })
                .or_else(|| typeahead(event, metas, highlighted, state, cx));
            let Some(next) = next else {
                return;
            };
            state.update(cx, |menu, cx| {
                menu.highlighted = Some(Highlight::at(next, metas[next].footer));
                menu.rest_scroll.reveal.set(true);
                menu.submenu = None;
                cx.notify();
            });
        }
    }
    cx.stop_propagation();
}

fn run_dismiss(dismiss: &Handler, state: &Entity<MenuState>, window: &mut Window, cx: &mut App) {
    dismiss(window, cx);
    let menu = state.read(cx);
    if !menu.open {
        return;
    }
    let focus = menu.focus.clone();
    if let Some(moved) = window.focused(cx).filter(|focused| *focused != focus) {
        state.update(cx, |menu, _| menu.return_focus = Some(moved));
        window.focus(&focus, cx);
    }
}

fn back_to_row(state: &Entity<MenuState>, window: &mut Window, cx: &mut App) {
    match state.read(cx).row.clone() {
        Some(row) => {
            close(state, false, window, cx);
            window.focus(&row, cx);
        }
        None => close(state, true, window, cx),
    }
}

#[derive(Default)]
struct MenuScroll {
    handle: ScrollHandle,
    reveal: Cell<bool>,
}

impl MenuScroll {
    fn reveal_highlighted(
        &self,
        highlighted: Option<usize>,
        scrolled: &Range<usize>,
        checked: Option<&Checked>,
        layout: Layout,
        window: &mut Window,
    ) -> Option<usize> {
        if !self.reveal.replace(false) {
            return None;
        }
        let index = highlighted.filter(|index| scrolled.contains(index))? - scrolled.start;
        if self.handle.bounds().size.height <= Pixels::ZERO {
            self.reveal.set(true);
            window.request_animation_frame();
        } else {
            if let Some(checked) = checked {
                scroll_clear_of_arrow(&self.handle, index, checked.index, arrow_fade(layout));
            }
            self.handle.scroll_to_item(index);
        }
        Some(index)
    }
}

fn arrow_fade(layout: Layout) -> Pixels {
    layout.control * 1.5
}

fn scroll_clear_of_arrow(handle: &ScrollHandle, index: usize, checked: usize, fade: Pixels) {
    let Some(row) = handle.bounds_for_item(index) else {
        return;
    };
    let viewport = handle.bounds();
    let mut offset = handle.offset();
    offset.y = match checked.cmp(&index) {
        Ordering::Less => offset.y.max(viewport.top() + fade - row.top()),
        Ordering::Greater => offset.y.min(viewport.bottom() - fade - row.bottom()),
        Ordering::Equal => return,
    };
    handle.set_offset(offset);
}

fn current(metas: &[Meta], menu: &MenuState) -> (Option<usize>, Option<(usize, Option<usize>)>) {
    let highlighted = menu.highlighted.and_then(|highlight| match highlight {
        Highlight::Row(index) => metas.get(index).filter(|item| !item.footer).map(|_| index),
        Highlight::Footer => metas.iter().rposition(|item| item.footer),
    });
    let submenu = menu.submenu.and_then(|(parent, at)| {
        let sub = metas.get(parent)?.submenu.as_ref()?;
        let selected = at.and_then(|at| {
            let start = at.min(sub.len());
            (start..sub.len())
                .chain((0..start).rev())
                .find(|&i| sub[i].navigable)
        });
        Some((parent, selected))
    });
    (highlighted, submenu)
}

fn scrolled(items: &[MenuItem]) -> Range<usize> {
    let start = items.iter().take_while(|item| item.pinned).count();
    let end = items.len()
        - items[start..]
            .iter()
            .rev()
            .take_while(|item| item.pinned)
            .count();
    start..end
}

struct Checked {
    index: usize,
    label: SharedString,
    surface: Hsla,
}

fn checks_lead(items: &[MenuItem]) -> bool {
    items
        .iter()
        .any(|item| item.checked.is_some() && item.mark != Mark::Switch)
        && items
            .iter()
            .any(|item| item.shortcut.is_some() || item.lead.is_some())
}

fn checked(items: &[MenuItem], scrolled: &Range<usize>, surface: Hsla) -> Option<Checked> {
    let mut checked = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.checked == Some(true) && item.mark != Mark::Switch);
    let (index, item) = checked.next().filter(|_| checked.next().is_none())?;
    scrolled.contains(&index).then(|| Checked {
        index: index - scrolled.start,
        label: item.label.clone(),
        surface,
    })
}

fn split(mut rows: Vec<AnyElement>, scrolled: &Range<usize>) -> [Vec<AnyElement>; 3] {
    let after = rows.split_off(scrolled.end);
    let middle = rows.split_off(scrolled.start);
    [rows, middle, after]
}

pub(crate) fn first_navigable(items: &[MenuItem], from_end: bool) -> Option<Highlight> {
    nav::step(
        None,
        items.len(),
        if from_end { Step::Last } else { Step::First },
        false,
        |i| items[i].navigable(),
    )
    .map(|i| Highlight::at(i, matches!(items[i].kind, Kind::Footer { .. })))
}

pub(crate) fn panel_shell(id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
    let typography = theme.typography;
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .min_w(px(128.0))
        .p(PANEL_INSET)
        .rounded(theme.radius.panel)
        .bg(theme.popover)
        .shadow(theme.popup_shadow())
        .text_body(typography)
        .text_color(theme.popover_foreground)
}

fn switch_mark(on: bool, theme: &Theme) -> Div {
    super::switch::track(true, f32::from(on), theme)
}

type Cursor = (Option<usize>, Option<(usize, Option<usize>)>);

#[derive(IntoElement)]
struct OpenSubmenu {
    label: SharedString,
    items: Vec<MenuItem>,
    metas: Rc<[Meta]>,
    state: Entity<MenuState>,
    index: usize,
    highlighted: Option<usize>,
    row: Bounds<Pixels>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "a row claims the active descendant only while the menu's focus handle is focused in this window"
)]
fn rows(
    items: Vec<MenuItem>,
    metas: &Rc<[Meta]>,
    ((highlighted, submenu), submenu_row): (Cursor, Option<Bounds<Pixels>>),
    parent: Option<usize>,
    kind: PopupKind,
    state: &Entity<MenuState>,
    window: &Window,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let focus = &state.read(cx).focus;
    let layout = theme.layout;
    let typography = theme.typography;
    let gutter = items
        .iter()
        .any(|item| item.checked.is_some() && item.mark != Mark::Switch);
    let checks_lead = checks_lead(&items);
    let dismissible = items
        .iter()
        .any(|item| item.dismiss.is_some() && item.end.is_none());
    let lead = checks_lead || items.iter().any(|item| item.lead.is_some());
    let count = metas.iter().filter(|meta| meta.navigable).count();
    let mut position = 0;
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let MenuItem {
                id,
                kind: item_kind,
                label,
                start,
                end,
                description,
                children,
                detail,
                shortcut,
                key,
                checked,
                lead: mark_slot,
                mark,
                disabled,
                danger,
                dismiss,
                ..
            } = item;
            match item_kind {
                Kind::Separator => divider(theme).into_any_element(),
                Kind::Header => div()
                    .flex_none()
                    .px(layout.space(2.0))
                    .when(lead, |header| header.pl(layout.space(4.0) + LEAD_SLOT))
                    .pt(layout.space(1.5))
                    .pb(layout.space(1.5))
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child(label)
                    .into_any_element(),
                Kind::Footer {
                    status, icon, busy, ..
                } => {
                    let lit = highlighted == Some(index);
                    let button = row(id, index, parent.is_some(), metas, state, layout)
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .aria_description(status.clone())
                        .when(lit, |button| {
                            button.aria_active_descendant_of(focus, window)
                        })
                        .size(layout.control_sm)
                        .px_0()
                        .justify_center()
                        .rounded(theme.radius.control)
                        .when(!disabled && !busy, |button| {
                            button
                                .pointer_cursor(theme)
                                .hover(|button| button.bg(theme.ghost_hover()))
                                .when(lit && nav::keyboard_input(window, cx), |button| {
                                    button.bg(theme.accent)
                                })
                        })
                        .when(disabled && !busy, |button| {
                            button.opacity(crate::theme::DISABLED_OPACITY)
                        })
                        .map(|button| {
                            if busy {
                                button.child(super::Spinner::new("checking").size(LEAD_SLOT))
                            } else {
                                button.child(super::icon(icon, theme.popover_foreground))
                            }
                        });
                    h_flex()
                        .flex_none()
                        .h(layout.control)
                        .pl(layout.space(2.0))
                        .pr(PANEL_INSET)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_caption(typography)
                                .text_color(if danger {
                                    theme.destructive
                                } else {
                                    theme.muted_foreground
                                })
                                .child(status),
                        )
                        .child(super::Tooltip::new("footer-tip", label, button))
                        .into_any_element()
                }
                Kind::Action(_) | Kind::Submenu(_) => {
                    position += 1;
                    let lit = highlighted == Some(index);
                    let open = submenu.is_some_and(|(parent, _)| parent == index);
                    let fg = match (disabled, danger) {
                        (true, _) => theme.popover_foreground,
                        (false, true) => theme.destructive,
                        (false, false) if lit || open => theme.accent_foreground,
                        (false, false) => theme.popover_foreground,
                    };
                    let has_detail = detail.is_some();
                    let two_line = description.is_some() || has_detail;
                    let sub = match item_kind {
                        Kind::Submenu(sub) => Some(sub),
                        _ => None,
                    };
                    let role = match (kind, &sub, checked, mark) {
                        (PopupKind::ListBox, _, _, _) => Role::ListBoxOption,
                        (_, Some(_), _, _) => Role::MenuItem,
                        (_, None, Some(_), Mark::Radio) => Role::MenuItemRadio,
                        (_, None, Some(_), _) => Role::MenuItemCheckBox,
                        (_, None, None, _) => Role::MenuItem,
                    };
                    let body = v_flex().flex_1().min_w_0().map(|body| {
                        if !children.is_empty() {
                            return body.children(children);
                        }
                        body.child(div().truncate().child(label.clone())).when_some(
                            description.clone().filter(|_| !has_detail),
                            |body, description| {
                                body.child(
                                    div()
                                        .truncate()
                                        .text_caption(typography)
                                        .text_color(if lit { fg } else { theme.muted_foreground })
                                        .child(description),
                                )
                            },
                        )
                    });
                    let trailing = |content: AnyElement| {
                        h_flex()
                            .flex_none()
                            .gap(layout.space(1.0))
                            .text_caption(typography)
                            .text_color(if lit { fg } else { theme.muted_foreground })
                            .child(content)
                    };
                    let dismiss = dismiss.map(|(label, dismiss)| {
                        let state = state.clone();
                        div()
                            .id(("dismiss", index))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(DISMISS_SIZE)
                            .rounded(theme.radius.control)
                            .when(lit, |button| {
                                button
                                    .role(Role::Button)
                                    .aria_label(label)
                                    .pointer_cursor(theme)
                                    .group("menu-dismiss")
                                    .hover(|button| button.bg(fg.opacity(0.16)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        run_dismiss(&dismiss, &state, window, cx);
                                    })
                                    .child(
                                        super::icon(Icon::X, theme.muted_foreground)
                                            .group_hover("menu-dismiss", |icon| {
                                                icon.text_color(fg)
                                            }),
                                    )
                            })
                    });
                    let (dismiss_over, dismiss_beside) = if end.is_some() {
                        (dismiss.filter(|_| lit), None)
                    } else {
                        (None, dismiss)
                    };
                    let end = end.map(|end| {
                        div()
                            .relative()
                            .flex_none()
                            .child(
                                trailing(end).when(dismiss_over.is_some(), |end| end.invisible()),
                            )
                            .children(dismiss_over.map(|dismiss| {
                                h_flex()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .right(px(-2.0))
                                    .child(dismiss)
                            }))
                    });
                    let keys = shortcut.clone().map(|keys| {
                        h_flex()
                            .flex_none()
                            .pl(layout.space(4.0))
                            .child(super::Kbd::new(keys).lit(lit || open))
                    });
                    let (body, end, keys) = match detail {
                        Some(detail) => {
                            let head = h_flex()
                                .h(typography.body_line)
                                .gap(layout.space(2.0))
                                .child(body)
                                .children(end)
                                .children(keys);
                            let body = v_flex().flex_1().min_w_0().child(head).child(detail);
                            (body, None, None)
                        }
                        None => (body, end, keys),
                    };
                    row(id, index, parent.is_some(), metas, state, layout)
                        .when(has_detail, |row| row.items_start())
                        .rounded(theme.radius.control)
                        .when(!disabled, |row| row.pointer_cursor(theme))
                        .role(role)
                        .aria_label(label.clone())
                        .when_some(description, |row, description| {
                            row.aria_description(description)
                        })
                        .aria_position_in_set(position)
                        .aria_size_of_set(count)
                        .when_some(shortcut.clone().or(key), |row, keys| {
                            row.aria_keyshortcuts(keys)
                        })
                        .when_some(checked, |row, on| match kind {
                            PopupKind::ListBox => row.aria_selected(on),
                            PopupKind::Menu => {
                                row.aria_toggled(if on { Toggled::True } else { Toggled::False })
                            }
                        })
                        .when(sub.is_some(), |row| row.aria_expanded(open))
                        .when(
                            lit && !(open && submenu.and_then(|(_, h)| h).is_some()),
                            |row| row.aria_active_descendant_of(focus, window),
                        )
                        .when(lit || open, |row| {
                            row.bg(if danger {
                                theme.destructive_fill()
                            } else {
                                theme.accent
                            })
                        })
                        .when(!two_line, |row| row.h(layout.control))
                        .when(two_line, |row| row.py(layout.space(1.0)))
                        .text_color(fg)
                        .when(disabled, |row| row.opacity(crate::theme::DISABLED_OPACITY))
                        .when(lead, |row| {
                            let slot = h_flex()
                                .flex_none()
                                .w(LEAD_SLOT)
                                .when(has_detail, |slot| slot.h(typography.body_line))
                                .justify_center();
                            row.child(match mark_slot {
                                Some(mark) => slot.child(mark),
                                None => slot.when(
                                    checks_lead && checked == Some(true) && mark != Mark::Switch,
                                    |slot| slot.child(Icon::Check),
                                ),
                            })
                        })
                        .when_some(start, |row, start| {
                            row.child(h_flex().flex_none().child(start))
                        })
                        .child(body)
                        .children(end)
                        .children(keys)
                        .when(gutter && !checks_lead && mark != Mark::Switch, |row| {
                            row.child(
                                div().flex_none().w(CHECK_SLOT).when(
                                    checked == Some(true) && mark != Mark::Switch,
                                    |gutter| gutter.child(Icon::Check),
                                ),
                            )
                        })
                        .when(mark == Mark::Switch, |row| {
                            row.child(switch_mark(checked == Some(true), theme))
                        })
                        .when(dismiss_beside.is_none() && dismissible, |row| {
                            row.child(div().flex_none().w(DISMISS_SIZE))
                        })
                        .children(dismiss_beside)
                        .when_some(sub, |row, sub| {
                            let sub_metas = metas[index].submenu.clone().unwrap_or_default();
                            let measured = state.clone();
                            row.relative()
                                .child(
                                    canvas(
                                        move |area, window, cx| {
                                            let previous = measured
                                                .read(cx)
                                                .submenu_rows
                                                .borrow_mut()
                                                .insert(index, area);
                                            if open && previous != Some(area) {
                                                window.request_animation_frame();
                                            }
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .child(trailing(Icon::ChevronRight.into_any_element()))
                                .when_some(submenu_row.filter(|_| open), |row, target| {
                                    let sub_highlight = submenu.and_then(|(_, h)| h);
                                    row.child(OpenSubmenu {
                                        label,
                                        items: sub,
                                        metas: sub_metas,
                                        state: state.clone(),
                                        index,
                                        highlighted: sub_highlight,
                                        row: target,
                                    })
                                })
                        })
                        .into_any_element()
                }
            }
        })
        .collect()
}

impl RenderOnce for OpenSubmenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let menu = self.state.read(cx);
        let placement = Placement::submenu();
        let index = self.index;
        let max_height = MENU_MAX_HEIGHT.min(window.viewport_size().height - WINDOW_MARGIN * 2.0);
        let scroll = &menu.submenu_scroll;
        let scrolled = scrolled(&self.items);
        let checked = checked(&self.items, &scrolled, theme.popover);
        let revealing = scroll.reveal_highlighted(
            self.highlighted,
            &scrolled,
            checked.as_ref(),
            theme.layout,
            window,
        );
        let checked = checked.filter(|checked| revealing != Some(checked.index));
        let [before, rest, after] = split(
            rows(
                self.items,
                &self.metas,
                ((self.highlighted, None), None),
                Some(self.index),
                PopupKind::Menu,
                &self.state,
                window,
                cx,
            ),
            &scrolled,
        );
        let panel = panel_shell(("submenu-panel", index), theme)
            .max_h(max_height)
            .role(Role::Menu)
            .aria_label(self.label)
            .child(menu.aim.watch(gpui::Axis::Horizontal))
            .children(before)
            .child(scrolling(
                ElementId::from(("submenu-rest", index)),
                max_height,
                false,
                rest,
                &scroll.handle,
                checked,
                theme,
            ))
            .children(after);
        let panel = div()
            .relative()
            .child(panel)
            .child(theme.surface_ring(theme.radius.panel));
        deferred(placement.anchored_to(self.row).child(panel)).with_priority(super::layer::POPUP)
    }
}

fn row(
    id: Option<ElementId>,
    index: usize,
    nested: bool,
    metas: &Rc<[Meta]>,
    state: &Entity<MenuState>,
    layout: Layout,
) -> Stateful<Div> {
    let hover_state = state.clone();
    let click_state = state.clone();
    let click_metas = metas.clone();
    h_flex()
        .id(id.unwrap_or_else(|| ("item", index).into()))
        .debug_selector(move || format!("menu-item-{index}"))
        .aria_disabled(!metas[index].navigable)
        .flex_none()
        .gap(layout.space(2.0))
        .px(layout.space(2.0))
        .when(nested && metas[index].navigable, |row| {
            row.on_hover(move |hovered, _, cx| {
                if !*hovered {
                    return;
                }
                hover_state.update(cx, |menu, cx| {
                    if let Some((parent, _)) = menu.submenu {
                        menu.submenu = Some((parent, Some(index)));
                        cx.notify();
                    }
                });
            })
        })
        .when(metas[index].navigable, |row| {
            row.on_click(move |event, window, cx| {
                let shift = event.modifiers().shift;
                activate(&click_metas, index, &click_state, false, shift, window, cx);
            })
        })
        .when(!nested, |row| {
            let open_state = state.clone();
            let opens = metas[index].submenu.is_some();
            let navigable = metas[index].navigable;
            let highlight = navigable.then_some(Highlight::at(index, metas[index].footer));
            row.on_mouse_move(move |event, window, cx| {
                let at = event.position;
                let menu = open_state.read(cx);
                let parent = (opens && navigable).then_some(index);
                if menu.highlighted == highlight && menu.submenu.map(|(parent, _)| parent) == parent
                {
                    menu.aim.start(at);
                    return;
                }
                let state = open_state.downgrade();
                let aim = menu.aim.clone();
                aim.select(window, cx, move |_, cx| {
                    let _ = state.update(cx, |menu, cx| {
                        menu.aim.start(at);
                        menu.highlighted = highlight;
                        menu.submenu = parent.map(|index| (index, None));
                        cx.notify();
                    });
                });
            })
        })
}

pub(super) fn popup_panel(
    id: &ElementId,
    items: Vec<MenuItem>,
    kind: PopupKind,
    max_height: Pixels,
    state: &Entity<MenuState>,
    window: &mut Window,
    cx: &App,
) -> Stateful<Div> {
    let max_height = max_height.min(window.viewport_size().height - WINDOW_MARGIN * 2.0);
    let theme = cx.theme();
    let menu = state.read(cx);
    let metas = metas(&items);
    let (highlighted, submenu) = current(&metas, menu);
    let submenu_row =
        submenu.and_then(|(parent, _)| menu.submenu_rows.borrow().get(&parent).copied());
    let focus = menu.focus.clone();
    let keys_state = state.clone();
    let keys_metas = metas.clone();
    let next_state = state.clone();
    let prev_state = state.clone();
    let rest_scroll = &menu.rest_scroll;
    let scrolled = scrolled(&items);
    let checked = checked(&items, &scrolled, theme.popover);
    let revealing = rest_scroll.reveal_highlighted(
        highlighted,
        &scrolled,
        checked.as_ref(),
        theme.layout,
        window,
    );
    let checked = checked.filter(|checked| revealing != Some(checked.index));
    let [before, rest, after] = split(
        rows(
            items,
            &metas,
            ((highlighted, submenu), submenu_row),
            None,
            kind,
            state,
            window,
            cx,
        ),
        &scrolled,
    );
    panel_shell((id.clone(), "panel"), theme)
        .debug_selector(|| "menu-panel".into())
        .max_h(max_height)
        .child(theme.surface_ring(theme.radius.panel))
        .role(match kind {
            PopupKind::Menu => Role::Menu,
            PopupKind::ListBox => Role::ListBox,
        })
        .track_focus(&focus)
        .on_key_down(move |event, window, cx| {
            key_down(&keys_metas, kind, &keys_state, event, window, cx)
        })
        .on_action(move |_: &FocusNext, window, cx| {
            close(&next_state, true, window, cx);
            cx.propagate();
        })
        .on_action(move |_: &FocusPrevious, window, cx| {
            close(&prev_state, true, window, cx);
            cx.propagate();
        })
        .children(before)
        .child(scrolling(
            ElementId::from((id.clone(), "rest")),
            max_height,
            false,
            rest,
            &rest_scroll.handle,
            checked,
            theme,
        ))
        .children(after)
}

pub(crate) fn popup(
    id: &ElementId,
    label: SharedString,
    items: Vec<MenuItem>,
    max_height: Pixels,
    state: &Entity<MenuState>,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    popup_panel(id, items, PopupKind::Menu, max_height, state, window, cx)
        .aria_label(label)
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Away {
    Above,
    Below,
}

fn away(handle: &ScrollHandle, index: usize) -> Option<Away> {
    let viewport = handle.bounds();
    let row = handle.bounds_for_item(index)?;
    // Wheel events can overshoot either end until GPUI clamps the offset in prepaint.
    let offset = handle
        .offset()
        .y
        .clamp(-handle.max_offset().y, Pixels::ZERO);
    if row.bottom() + offset <= viewport.top() {
        Some(Away::Above)
    } else if row.top() + offset >= viewport.bottom() {
        Some(Away::Below)
    } else {
        None
    }
}

fn scroll_to_checked(
    id: ElementId,
    away: Away,
    Checked {
        index,
        label,
        surface,
    }: Checked,
    handle: &ScrollHandle,
    theme: &Theme,
) -> Div {
    let handle = handle.clone();
    let layout = theme.layout;
    let size = layout.space(6.0);
    let (glyph, angle) = match away {
        Away::Above => (Icon::ArrowUp, 180.0),
        Away::Below => (Icon::ArrowDown, 0.0),
    };
    let button = div()
        .id(id)
        .debug_selector(|| "scroll-to-checked".into())
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Scroll to {label}")))
        .block_mouse_except_scroll()
        .pointer_cursor(theme)
        .flex()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .bg(theme.popover)
        .shadow(theme.popup_shadow())
        .child(theme.surface_ring(size / 2.0))
        .hover(|button| button.bg(theme.accent))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            handle.scroll_to_item(index);
            window.refresh();
        })
        .child(small_icon(glyph, theme.popover_foreground));
    div()
        .absolute()
        .left(PANEL_INSET)
        .right(PANEL_INSET)
        .map(|edge| match away {
            Away::Above => edge.top_0().pt(PANEL_INSET),
            Away::Below => edge.bottom_0().items_end().pb(PANEL_INSET),
        })
        .flex()
        .justify_center()
        .h(arrow_fade(layout))
        .bg(linear_gradient(
            angle,
            linear_color_stop(surface.opacity(0.8), 0.0),
            linear_color_stop(surface.opacity(0.0), 1.0),
        ))
        .child(button)
}

fn overflows(handle: &ScrollHandle) -> bool {
    handle.max_offset().y > Pixels::ZERO
}

fn scrolling(
    id: ElementId,
    height: Pixels,
    fixed: bool,
    rows: Vec<AnyElement>,
    handle: &ScrollHandle,
    checked: Option<Checked>,
    theme: &Theme,
) -> Div {
    let overflows = overflows(handle);
    let index = checked.as_ref().map(|checked| checked.index);
    let shown = index.and_then(|index| away(handle, index));
    let measured = handle.clone();
    div()
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .mx(-PANEL_INSET)
        .child(
            div()
                .id(id.clone())
                .flex()
                .flex_col()
                .min_h_0()
                .max_h(height)
                .when(fixed, |rest| rest.h(height))
                .pl(PANEL_INSET)
                .pr(if overflows {
                    Scrollbar::GUTTER + px(2.0)
                } else {
                    PANEL_INSET
                })
                .overflow_y_scroll()
                .track_scroll(handle)
                .children(rows),
        )
        .child(
            canvas(
                move |_, window, _| {
                    if self::overflows(&measured) != overflows
                        || index.and_then(|index| away(&measured, index)) != shown
                    {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_0(),
        )
        .children(shown.zip(checked).map(|(away, checked)| {
            scroll_to_checked((id.clone(), "checked").into(), away, checked, handle, theme)
        }))
        .child(Scrollbar::new((id, "scrollbar"), handle.clone()).persistent())
}

#[derive(IntoElement)]
pub struct MenuList {
    id: ElementId,
    label: SharedString,
    items: Vec<MenuItem>,
    height: Pixels,
}

impl MenuList {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        items: Vec<MenuItem>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            items,
            height: MENU_MAX_HEIGHT,
        }
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }
}

impl RenderOnce for MenuList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let typography = cx.theme().typography;
        let state = state(&self.id, false, window, cx);
        let theme = cx.theme().clone();
        let metas = metas(&self.items);
        let (highlighted, _) = current(&metas, state.read(cx));
        let focus = state.read(cx).focus.clone();
        let rest_scroll = &state.read(cx).rest_scroll;
        let keys_state = state.clone();
        let keys_metas = metas.clone();
        let leave_state = state.clone();
        let scrolled = scrolled(&self.items);
        let checked = checked(&self.items, &scrolled, theme.card);
        let revealing = rest_scroll.reveal_highlighted(
            highlighted,
            &scrolled,
            checked.as_ref(),
            theme.layout,
            window,
        );
        let checked = checked.filter(|checked| revealing != Some(checked.index));
        let [before, rest, after] = split(
            rows(
                self.items,
                &metas,
                ((highlighted, None), None),
                None,
                PopupKind::Menu,
                &state,
                window,
                cx,
            ),
            &scrolled,
        );
        div()
            .id(self.id.clone())
            .role(Role::Menu)
            .aria_label(self.label)
            .track_focus(&focus.tab_stop(true))
            .on_key_down(move |event, window, cx| {
                key_down(&keys_metas, PopupKind::Menu, &keys_state, event, window, cx)
            })
            .on_hover(move |hovered, _, cx| {
                if !hovered {
                    leave_state.update(cx, |menu, cx| {
                        menu.highlighted = None;
                        cx.notify();
                    });
                }
            })
            .flex()
            .flex_col()
            .p(PANEL_INSET)
            .rounded(theme.radius.panel)
            .bg(theme.card)
            .border_1()
            .border_color(theme.border)
            .text_size(typography.body)
            .line_height(typography.body_line)
            .text_color(theme.foreground)
            .children(before)
            .child(scrolling(
                ElementId::from((self.id, "rest")),
                self.height,
                true,
                rest,
                &rest_scroll.handle,
                checked,
                &theme,
            ))
            .children(after)
    }
}

pub fn divider(theme: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(1.0))
        .mx(-PANEL_INSET)
        .my(PANEL_INSET)
        .bg(theme.border.opacity(0.5))
}

pub(crate) fn trigger_handlers(
    state: &Entity<MenuState>,
    items: Option<ItemsBuilder>,
    initial: Option<usize>,
    beside: bool,
) -> (TriggerHandler, KeyHandler) {
    let initial = initial.map(Highlight::Row);
    let press_state = state.clone();
    let key_state = state.clone();
    let press = Rc::new(move |window: &mut Window, cx: &mut App| {
        if !press_state.read(cx).open {
            open(&press_state, initial, None, window, cx);
        } else if !beside {
            close(&press_state, true, window, cx);
        }
        cx.stop_propagation();
    });
    let keys = Rc::new(
        move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let from_end = match event.keystroke.key.as_str() {
                "enter" | "space" if event.is_held => return,
                "enter" | "space" => false,
                "right" if beside && !event.keystroke.modifiers.modified() => false,
                "down" if !beside => false,
                "up" if !beside => true,
                _ => return,
            };
            let highlight = initial.or_else(|| {
                items
                    .as_ref()
                    .and_then(|items| first_navigable(&items(window, cx), from_end))
            });
            open(&key_state, highlight, None, window, cx);
            cx.stop_propagation();
        },
    );
    (press, keys)
}

#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    trigger: Option<Button>,
    items: ItemsBuilder,
    on_open: Option<Handler>,
    placement: Placement,
    width: Option<Pixels>,
    max_height: Pixels,
    default_open: bool,
    beside: bool,
    state: Option<Entity<MenuState>>,
    refresh: Option<Duration>,
    toggle: bool,
}

impl DropdownMenu {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            trigger: None,
            items: Rc::new(|_, _| Vec::new()),
            on_open: None,
            placement: Placement::new(Side::Bottom, Align::Start),
            width: None,
            max_height: MENU_MAX_HEIGHT,
            default_open: false,
            beside: false,
            state: None,
            refresh: None,
            toggle: false,
        }
    }

    pub fn row(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
        cx: &App,
    ) -> Self {
        let id = id.into();
        let theme = cx.theme();
        let label = label.into();
        let value = value.into();
        let trigger = Button::new((id.clone(), "trigger"), format!("{label}: {value}"))
            .variant(super::button::Variant::Ghost)
            .w_full()
            .child(div().flex_1().min_w_0().truncate().child(label))
            .end_slot(
                h_flex()
                    .gap(theme.space(1.0))
                    .text_color(theme.muted_foreground)
                    .child(div().truncate().child(value))
                    .child(small_icon(Icon::ChevronRight, theme.muted_foreground)),
            );
        let mut menu = Self::new(id)
            .trigger(trigger)
            .max_height(SELECT_MAX_HEIGHT)
            .placement(Placement::submenu());
        menu.beside = true;
        menu
    }

    pub(crate) fn state(mut self, state: Entity<MenuState>) -> Self {
        self.state = Some(state);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.trigger = self.trigger.map(|trigger| trigger.disabled(disabled));
        self
    }

    pub fn trigger(mut self, trigger: Button) -> Self {
        self.trigger = Some(trigger);
        self
    }

    pub fn items(mut self, f: impl Fn(&mut Window, &mut App) -> Vec<MenuItem> + 'static) -> Self {
        self.items = Rc::new(f);
        self
    }

    pub fn on_open(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(f));
        self
    }

    pub fn refreshes_every(mut self, period: Duration) -> Self {
        self.refresh = Some(period);
        self
    }

    pub fn toggle(mut self, requested: bool) -> Self {
        self.toggle = requested;
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.placement.align = align;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = height;
        self
    }

    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }
}

fn open_on_hover(state: &Entity<MenuState>, window: &mut Window, cx: &mut App) {
    open(state, None, None, window, cx);
    state.update(cx, |menu, _| menu.hovered = true);
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self
            .state
            .clone()
            .unwrap_or_else(|| state(&self.id, self.default_open, window, cx));
        close_when_focus_leaves(&state, window, cx);
        if self.on_open.is_some() || state.read(cx).on_open.is_some() {
            state.update(cx, |menu, _| menu.on_open = self.on_open);
        }
        let trigger = self
            .trigger
            .unwrap_or_else(|| Button::new((self.id.clone(), "trigger"), "Menu"));
        let label = trigger.label().clone();
        let disabled = trigger.is_disabled();
        let open_now = state.read(cx).open;
        if open_now && (disabled || self.toggle) {
            close(&state, true, window, cx);
        } else if self.toggle && !disabled {
            let first = first_navigable(&(self.items)(window, cx), false);
            open(&state, first, None, window, cx);
        }
        let is_open = state.read(cx).open;
        let (press, keys) = trigger_handlers(&state, Some(self.items.clone()), None, self.beside);
        let trigger = if self.beside {
            let row = match state.read(cx).row.clone() {
                Some(row) => row,
                None => {
                    let row = cx.focus_handle();
                    state.update(cx, |menu, _| menu.row = Some(row.clone()));
                    row
                }
            };
            trigger.focus(row)
        } else {
            trigger
        };
        let mut trigger = trigger
            .trigger(is_open, press, keys)
            .attach(trigger_probe(&state).into_any_element());
        if is_open {
            if let Some(period) = self.refresh {
                window.use_keyed_state((self.id.clone(), "refresh"), cx, |_, cx| {
                    cx.spawn(async move |timer, cx| {
                        loop {
                            cx.background_executor().timer(period).await;
                            if timer
                                .update(cx, |_: &mut Task<()>, cx| cx.notify())
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                });
            }
            let mut items = (self.items)(window, cx);
            let id = self.id.clone();
            let has_preview = items.iter().any(|item| item.preview.is_some());
            let preview = state.read(cx).highlighted.and_then(|highlight| {
                let Highlight::Row(index) = highlight else {
                    return None;
                };
                let preview = items.get_mut(index)?.preview.take()?;
                let scroll = window
                    .use_keyed_state(
                        (id.clone(), format!("preview-scroll-{index}")),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone();
                Some((preview, scroll))
            });
            let (width, max_height) = (self.width, self.max_height);
            let beside = self.beside;
            let on_outside = dismiss(&state);
            let anchor = state.read(cx).trigger_bounds();
            let left = has_preview && anchor.center().x > window.viewport_size().width / 2.0;
            let mut placement = self.placement;
            if has_preview {
                placement.align = if left { Align::End } else { Align::Start };
            }
            trigger = trigger.attach(
                attach(placement, anchor, &state, on_outside, window, |window| {
                    let panel = popup(&id, label, items, max_height, &state, window, cx);
                    match width {
                        Some(width) => {
                            let panel = div().flex_none().w(width).child(panel);
                            let Some((preview, scroll)) = preview else {
                                return panel.into_any_element();
                            };
                            let theme = cx.theme();
                            let room = window.viewport_size();
                            let side = room.width >= width * 2.0 + WINDOW_MARGIN * 3.0;
                            let height = if side {
                                max_height
                            } else {
                                (room.height - max_height - WINDOW_MARGIN * 3.0).max(px(72.0))
                            };
                            let axis = if side {
                                gpui::Axis::Horizontal
                            } else {
                                gpui::Axis::Vertical
                            };
                            let details = panel_shell((id.clone(), "preview"), theme)
                                .child(state.read(cx).aim.watch(axis))
                                .w(width)
                                .max_h(height)
                                .child(theme.surface_ring(theme.radius.panel))
                                .child(scrolling(
                                    (id.clone(), "preview-scroll").into(),
                                    height,
                                    false,
                                    vec![preview(cx)],
                                    &scroll,
                                    None,
                                    theme,
                                ));
                            div()
                                .flex()
                                .items_start()
                                .when(!side, |d| d.flex_col())
                                .when(side && left, |d| d.flex_row_reverse())
                                .gap(theme.space(1.0))
                                .child(panel)
                                .child(details)
                                .into_any_element()
                        }
                        None if beside => {
                            let leave = state.clone();
                            div()
                                .relative()
                                .min_w(px(128.0))
                                .child(panel)
                                .when(state.read(cx).hovered, |panel| {
                                    panel.child(SafeTriangle::for_panel(&id, window, cx).hover(
                                        anchor,
                                        gpui::Axis::Horizontal,
                                        move |window, cx| {
                                            if leave.read(cx).open {
                                                close(&leave, true, window, cx);
                                            }
                                        },
                                    ))
                                })
                                .into_any_element()
                        }
                        None => div()
                            .min_w(state.read(cx).trigger_bounds().size.width.max(px(128.0)))
                            .child(panel)
                            .into_any_element(),
                    }
                })
                .into_any_element(),
            );
        }
        if !self.beside {
            return trigger.into_any_element();
        }
        let reveal = state.clone();
        div()
            .id((self.id, "row"))
            .when(!disabled, |row| {
                row.on_hover(move |hovered, window, cx| {
                    if !*hovered || reveal.read(cx).open {
                        return;
                    }
                    if let Some(aim) = SafeTriangle::active(window, cx) {
                        let next = reveal.downgrade();
                        aim.on_enter(move |window, cx| {
                            let at = window.mouse_position();
                            if let Some(next) = next.upgrade()
                                && !next.read(cx).open
                                && next.read(cx).trigger_bounds().contains(&at)
                            {
                                open_on_hover(&next, window, cx);
                            }
                        });
                    } else {
                        open_on_hover(&reveal, window, cx);
                    }
                })
            })
            .child(trigger)
            .into_any_element()
    }
}
