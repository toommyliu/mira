use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Div, Entity, EntityId, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, PlatformInput, Point,
    Render, Size, Styled as _, Task, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds,
    WindowHandle, WindowKind, WindowOptions, canvas, div, point, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, Tone, motion,
    primitives::{Badge, Carried, Carry, Guests, LEAVES_AFTER, MenuItem, Pick},
};

use super::{Client, tab_row::TabRow, window_options};
use crate::{
    tabs::{
        launches::{Attention, Launch},
        presence::Home,
        registry::{TabRegistry, TabWindow as _, TabsChanged, WindowEffect},
    },
    windows::{PlayerView, desktop, redacted, tools},
};

const CASCADE: Pixels = px(24.0);
const CARD_MARGIN: Pixels = px(24.0);
pub(super) const CARD_OUTSTAYS: Duration = Duration::from_millis(100);

const PEEK_LINGERS: Duration = Duration::from_millis(700);
const OUTSIDE: Point<Pixels> = Point {
    x: px(-1.0),
    y: px(-1.0),
};

pub(super) struct Carrying {
    corner: Point<Pixels>,
    spot: Spot,
    card: Option<WindowHandle<Card>>,
    drawn: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Home,
    Desktop,
    Over(WindowHandle<Client>),
    Docked(WindowHandle<Client>),
}

impl Spot {
    fn window(self) -> Option<WindowHandle<Client>> {
        match self {
            Self::Home | Self::Desktop => None,
            Self::Over(window) | Self::Docked(window) => Some(window),
        }
    }

    fn is_docked(self) -> bool {
        matches!(self, Self::Docked(_))
    }
}

pub(super) struct Visit {
    pub(super) guests: Guests,
    pub(super) moving: Moving,
}

pub(super) struct Peek {
    open: bool,
    _closing: Option<Task<()>>,
}

pub(super) struct Moving {
    pub(super) from: WindowHandle<Client>,
    pub(super) tabs: Vec<EntityId>,
    pub(super) front: EntityId,
}

struct Moved {
    view: Entity<PlayerView>,
    unseen: bool,
    launch: Option<Launch>,
}

impl Client {
    pub(super) fn picked_rows(&self) -> Rc<[usize]> {
        if self.picked.is_empty() {
            return Rc::default();
        }
        let rows: Rc<[usize]> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(row, session)| {
                *row == self.active || self.picked.contains(&session.view.entity_id())
            })
            .map(|(row, _)| row)
            .collect();
        if rows.len() > 1 { rows } else { Rc::default() }
    }

    pub(super) fn chosen_with(&self, tab: EntityId) -> Vec<EntityId> {
        let picked: Vec<EntityId> = self
            .picked_rows()
            .iter()
            .map(|&row| self.sessions[row].view.entity_id())
            .collect();
        if picked.contains(&tab) {
            picked
        } else {
            vec![tab]
        }
    }

    pub(super) fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.asking() {
            return;
        }
        let tab = |row: usize| Some(self.sessions.get(row)?.view.entity_id());
        match pick {
            Pick::Toggle(row) => {
                let Some(tab) = tab(row).filter(|_| row != self.active) else {
                    return;
                };
                if !self.picked.insert(tab) {
                    self.picked.remove(&tab);
                }
            }
            Pick::Extend(row) => {
                self.picked = (self.active.min(row)..=self.active.max(row))
                    .filter_map(tab)
                    .collect();
            }
            Pick::Clear => self.picked.clear(),
        }
        cx.notify();
    }

    pub(super) fn sidebar_bounds(&self, window: &Window, cx: &App) -> Bounds<Pixels> {
        let mut bounds = Bounds::new(Point::default(), window.viewport_size());
        bounds.size.width = self.sidebar.full_width(window, cx.theme());
        bounds
    }

    pub(super) fn lists(&self, rows: &[TabRow]) -> bool {
        let listed = self.sessions.iter().map(|tab| tab.view.entity_id());
        rows.iter().map(|row| row.view).eq(listed)
    }

    pub(super) fn carry(&mut self, carry: Carry, window: &mut Window, cx: &mut Context<Self>) {
        match carry {
            Carry::Held(carried) => {
                self.carry_on(&carried, window, cx);
            }
            Carry::Dropped(carried) => self.drop_off(&carried, window, cx),
            Carry::Ended => {
                let card = self
                    .carrying
                    .as_mut()
                    .and_then(|carrying| carrying.card.take());
                Card::close_behind(card, window, cx);
                self.put_down(cx);
            }
        }
    }

    fn carry_on(
        &mut self,
        carried: &Carried,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Point<Pixels> {
        let pointer = desktop::frame(window).origin + carried.pointer;
        let before = self
            .carrying
            .as_ref()
            .map_or(Spot::Home, |carrying| carrying.spot);
        let (spot, at) = if carried.away {
            Self::spot(pointer, before, cx)
        } else {
            (Spot::Home, OUTSIDE)
        };
        let left = before.window();
        if let Some(left) = left.filter(|left| spot.window() != Some(*left)) {
            Self::see_off(left, cx);
        }
        if before != spot
            && let Some(to) = spot.window()
        {
            let visit = spot.is_docked().then(|| self.visit(carried, cx)).flatten();
            let _ = to.update(cx, |client, _, cx| client.welcome(visit, cx));
        }
        let moved = self.hold_card(carried, pointer - carried.grab, spot, cx);
        if let Some(to) = spot.window() {
            let peeks = to.read(cx).is_ok_and(|client| client.peek.is_some());
            if spot.is_docked() || before != spot || moved && peeks {
                Self::point_at(to, at, cx);
            }
        }
        at
    }

    fn spot(pointer: Point<Pixels>, before: Spot, cx: &mut Context<Self>) -> (Spot, Point<Pixels>) {
        let source = cx.entity_id();
        let others: Vec<_> = Self::live(cx)
            .filter(|game| game.client.entity_id() != source)
            .map(|game| game.handle)
            .collect();
        others
            .into_iter()
            .find_map(|to| {
                to.update(cx, |client, window, cx| {
                    client.spot_in(to, pointer, before, window, cx)
                })
                .ok()?
            })
            .unwrap_or((Spot::Desktop, OUTSIDE))
    }

    fn spot_in(
        &self,
        to: WindowHandle<Self>,
        pointer: Point<Pixels>,
        before: Spot,
        window: &Window,
        cx: &App,
    ) -> Option<(Spot, Point<Pixels>)> {
        if self.asking() {
            return None;
        }
        let frame = desktop::frame(window);
        let within = pointer - frame.origin;
        let list = self.sidebar_bounds(window, cx);
        let reach = if before == Spot::Docked(to) {
            list.dilate(LEAVES_AFTER)
        } else {
            list
        };
        let docks = reach.contains(&within);
        let over = frame.contains(&pointer);
        if !(over || docks) || over && !desktop::is_uncovered_at(window, pointer) {
            return None;
        }
        if !docks {
            return Some((Spot::Over(to), OUTSIDE));
        }
        Some((Spot::Docked(to), within))
    }

    // GPUI draws an inactive window at 30 fps until pointer moves reach it.
    fn point_at(window: WindowHandle<Self>, at: Point<Pixels>, cx: &mut App) {
        cx.defer(move |cx| {
            let _ = AnyWindowHandle::from(window).update(cx, |_, window, cx| {
                let event = MouseMoveEvent {
                    position: at,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: window.modifiers(),
                };
                window.dispatch_event(PlatformInput::MouseMove(event), cx);
            });
        });
    }

    fn visit(&self, carried: &Carried, cx: &Context<Self>) -> Option<Visit> {
        Some(Visit {
            guests: carried.guests(),
            moving: self.moving_held(carried, cx)?,
        })
    }

    fn moving_held(&self, carried: &Carried, cx: &Context<Self>) -> Option<Moving> {
        let held = carried.rows.iter();
        let tabs = held.filter_map(|&row| Some(self.sessions.get(row)?.view.entity_id()));
        self.moving(tabs.collect(), cx)
    }

    fn moving(&self, tabs: Vec<EntityId>, cx: &Context<Self>) -> Option<Moving> {
        let active = self.sessions.get(self.active)?.view.entity_id();
        let front = if tabs.contains(&active) {
            active
        } else {
            *tabs.first()?
        };
        let source = cx.entity_id();
        let from = Self::live(cx)
            .find(|game| game.client.entity_id() == source)?
            .handle;
        Some(Moving { from, tabs, front })
    }

    pub(super) fn welcome(&mut self, visit: Option<Visit>, cx: &mut Context<Self>) {
        if !self.sidebar.open {
            self.peek = Some(Peek {
                open: true,
                _closing: None,
            });
        }
        self.visit = visit;
        cx.notify();
    }

    fn see_off(window: WindowHandle<Self>, cx: &mut App) {
        let _ = window.update(cx, |client, _, cx| {
            client.visit = None;
            if let Some(peek) = &mut client.peek {
                peek.open = false;
            }
            cx.notify();
        });
        Self::point_at(window, OUTSIDE, cx);
    }

    pub(super) fn arrive(&mut self, at: usize, window: &Window, cx: &mut Context<Self>) {
        let to = window.window_handle().downcast::<Self>();
        let (Some(visit), Some(to)) = (self.visit.take(), to) else {
            return;
        };
        if self.peek.is_some() {
            let closing = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PEEK_LINGERS).await;
                let _ = this.update(cx, |client, cx| {
                    if let Some(peek) = &mut client.peek {
                        peek.open = false;
                    }
                    cx.notify();
                });
            });
            self.peek = Some(Peek {
                open: true,
                _closing: Some(closing),
            });
        }
        cx.notify();
        cx.defer(move |cx| {
            visit.moving.land(to, at, cx);
        });
    }

    pub(super) fn peeked(&mut self, window: &mut Window, cx: &mut App) -> Option<f32> {
        let open = self.peek.as_ref()?.open || self.carrying.is_some();
        let shown = motion::settle("sidebar-peek", if open { 1.0 } else { 0.0 }, window, cx);
        if !open && shown == 0.0 {
            self.peek = None;
        }
        self.peek.as_ref().map(|_| shown)
    }

    fn hold_card(
        &mut self,
        carried: &Carried,
        corner: Point<Pixels>,
        spot: Spot,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(carrying) = &mut self.carrying else {
            self.carrying = Some(Carrying {
                corner,
                spot,
                card: None,
                drawn: false,
            });
            self.open_card(carried, corner, cx);
            return true;
        };
        let moved = carrying.corner != corner;
        carrying.corner = corner;
        carrying.spot = spot;
        if let Some(card) = carrying.card.filter(|_| moved) {
            let _ = card.update(cx, |_, window, cx| {
                desktop::place(window, Card::around(corner), cx);
            });
        }
        moved
    }

    fn open_card(&self, carried: &Carried, corner: Point<Pixels>, cx: &mut Context<Self>) {
        if carried.grabbed >= self.sessions.len() {
            return;
        }
        let card = Card {
            row: self.row(carried.grabbed, Instant::now(), cx),
            count: carried.rows.len(),
            slot: carried.size(),
        };
        let opening = card.open(corner, cx);
        cx.spawn(async move |this, cx| {
            let card = match opening.await {
                Ok(card) => card,
                Err(error) => {
                    tracing::warn!(%error, "couldn't show the dragged tab");
                    return;
                }
            };
            let held = this.update(cx, |this, _| {
                let carrying = this.carrying.as_mut()?;
                if carrying.card.is_some() {
                    return None;
                }
                carrying.card = Some(card);
                Some(carrying.corner)
            });
            let _ = card.update(cx, |_, window, cx| {
                let Some(corner) = held.ok().flatten() else {
                    window.remove_window();
                    return;
                };
                desktop::float_at(window, Card::around(corner), cx);
                after_a_frame(window, move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(carrying) = &mut this.carrying {
                            carrying.drawn = true;
                            cx.notify();
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(super) fn card_is_drawn(&self) -> bool {
        self.carrying
            .as_ref()
            .is_some_and(|carrying| carrying.drawn)
    }

    pub(super) fn missed_release() -> impl IntoElement {
        canvas(
            |_, _, _| {},
            |_, _, window, _| {
                window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
                    let let_go = phase.capture() && event.pressed_button.is_none();
                    if !let_go || !cx.stop_active_drag(window) {
                        return;
                    }
                    cx.defer(|cx| {
                        let games: Vec<_> = Self::live(cx).map(|game| game.handle).collect();
                        for game in games {
                            let _ = game.update(cx, |client, _, cx| {
                                client.put_down(cx);
                                cx.notify();
                            });
                        }
                    });
                });
            },
        )
        .absolute()
    }

    pub(super) fn abandon_drag(&mut self, cx: &mut App) {
        if self.carrying.is_some() {
            cx.windows().into_iter().find_map(|window| {
                let stop = window.update(cx, |_, window, cx| cx.stop_active_drag(window));
                stop.ok()
            });
            self.put_down(cx);
        }
    }

    pub(super) fn put_down(&mut self, cx: &mut App) {
        let Some(carrying) = self.carrying.take() else {
            return;
        };
        if let Some(over) = carrying.spot.window() {
            Self::see_off(over, cx);
        }
        Card::close(carrying.card, cx);
    }

    fn drop_off(&mut self, carried: &Carried, window: &Window, cx: &mut Context<Self>) {
        let at = self.carry_on(carried, window, cx);
        let Some(Carrying {
            corner, spot, card, ..
        }) = self.carrying.take()
        else {
            return;
        };
        if let Spot::Docked(to) = spot {
            cx.defer(move |cx| Self::drop_into(to, at, card, cx));
            return;
        }
        if let Some(over) = spot.window() {
            Self::see_off(over, cx);
        }
        let Some(moving) = self.moving_held(carried, cx) else {
            Card::close(card, cx);
            return;
        };
        let slot = self.tab_scroll.bounds_for_item(carried.guests().grabbed);
        let corner = corner - slot.unwrap_or_default().origin;
        cx.defer(move |cx| moving.tear_off(Some(corner), card, cx));
    }

    fn drop_into(
        to: WindowHandle<Self>,
        at: Point<Pixels>,
        card: Option<WindowHandle<Card>>,
        cx: &mut App,
    ) {
        let _ = AnyWindowHandle::from(to).update(cx, |_, window, cx| {
            // A fast drop can come before any frame has put the guests in the list.
            window.draw(cx).clear(cx);
            let event = MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: window.modifiers(),
                click_count: 1,
            };
            window.dispatch_event(PlatformInput::MouseUp(event), cx);
        });
        let _ = to.update(cx, |client, window, cx| {
            client.arrive(usize::MAX, window, cx);
            Card::close_behind(card, window, cx);
        });
    }

    pub(super) fn can_move_out(&self) -> bool {
        !self.asking() && self.sessions.len() > self.picked_rows().len().max(1)
    }

    pub(super) fn move_out(&mut self, cx: &mut Context<Self>) {
        let Some(front) = self
            .sessions
            .get(self.active)
            .map(|tab| tab.view.entity_id())
        else {
            return;
        };
        if let Some(moving) = self.moving(self.chosen_with(front), cx) {
            cx.defer(move |cx| moving.tear_off(None, None, cx));
        }
    }

    fn release(
        &mut self,
        tabs: &[EntityId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Moved> {
        if self.asking() {
            return Vec::new();
        }
        let leaves = |tab: &super::GameTab<PlayerView>| tabs.contains(&tab.view.entity_id());
        let before = self.sessions.iter().take(self.active);
        let active = before.filter(|tab| !leaves(tab)).count();
        let (leaving, staying): (Vec<_>, Vec<_>) = std::mem::take(&mut self.sessions)
            .into_iter()
            .partition(leaves);
        self.sessions = staying;
        self.active = active.min(self.sessions.len().saturating_sub(1));
        self.picked.clear();
        let moved = leaving
            .into_iter()
            .map(|tab| {
                let account = tab.account(cx);
                let launches = &mut self.group.launches.queue;
                Moved {
                    launch: account.and_then(|account| launches.take(&account)),
                    view: tab.view,
                    unseen: tab.unseen,
                }
            })
            .collect();
        cx.emit(TabsChanged);
        self.show(window, cx);
        moved
    }

    fn receive(
        &mut self,
        moved: Vec<Moved>,
        at: usize,
        front: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = at.min(self.sessions.len());
        for (offset, tab) in moved.into_iter().enumerate() {
            tab.view.update(cx, |view, cx| view.move_to(window, cx));
            let mut session = self.session(tab.view, window, cx);
            session.unseen = tab.unseen;
            self.sessions.insert(at + offset, session);
            if let Some(launch) = tab.launch {
                self.group.launches.queue.join(launch);
                if self.group.launches.pacing.is_none() {
                    self.pace_launches(window, cx);
                }
            }
        }
        self.active = self
            .sessions
            .iter()
            .position(|tab| tab.view.entity_id() == front)
            .unwrap_or(at);
        self.picked.clear();
        cx.emit(TabsChanged);
        self.show(window, cx);
    }

    fn vacated(&self) -> bool {
        self.sessions.is_empty() && self.group.launches.queue.is_empty()
    }

    pub(super) fn window_name(&self, home: &Home, cx: &App) -> String {
        match (home.setup(), self.sessions.get(self.active)) {
            (Some(_), _) => redacted::home(home, cx).into(),
            (None, None) => "Empty window".into(),
            (None, Some(tab)) => {
                let name = redacted::tab(tab.view.read(cx), cx);
                match self.sessions.len() - 1 {
                    0 => name.into(),
                    others => format!("{name} and {others} more"),
                }
            }
        }
    }
}

impl Moving {
    fn land(self, to: WindowHandle<Client>, at: usize, cx: &mut App) -> bool {
        let Self { from, tabs, front } = self;
        let (Ok(source), Ok(target)) = (from.entity(cx), to.entity(cx)) else {
            return false;
        };
        if target.read(cx).asking() {
            return false;
        }
        let moved = from.update(cx, |client, window, cx| client.release(&tabs, window, cx));
        let Some(moved) = moved.ok().filter(|moved| !moved.is_empty()) else {
            return false;
        };
        let landed = to.update(cx, |client, window, cx| {
            client.receive(moved, at, front, window, cx);
        });
        if let Err(error) = landed {
            tracing::error!(%error, "couldn't move the tabs");
        }
        let vacated = source.read(cx).vacated();
        tools::follow(source.entity_id(), &target, &tabs, cx);
        if vacated {
            Client::apply(from, WindowEffect::Close, cx);
        }
        Client::apply(to, WindowEffect::Activate, cx);
        true
    }

    fn tear_off(
        self,
        corner: Option<Point<Pixels>>,
        card: Option<WindowHandle<Card>>,
        cx: &mut App,
    ) {
        let measured = self.from.update(cx, |client, window, _| {
            let all = client.sessions.len() == self.tabs.len();
            (all, window.is_fullscreen(), desktop::frame(window))
        });
        let Ok((all, full_screen, frame)) = measured else {
            Card::close(card, cx);
            return;
        };
        if all {
            if let Some(corner) = corner.filter(|_| !full_screen) {
                let _ = self
                    .from
                    .update(cx, |_, window, cx| desktop::place(window, corner, cx));
            }
            Card::close(card, cx);
            return;
        }
        let Some(resources) = TabRegistry::resources(cx).cloned() else {
            Card::close(card, cx);
            return;
        };
        let mut options = window_options(&Home::Shared, Attention::Background, cx);
        let standard = options.window_bounds.map(|bounds| bounds.get_bounds());
        if let Some(standard) = standard
            && (corner.is_some() || !full_screen)
        {
            let corner = corner.unwrap_or(frame.origin + point(CASCADE, CASCADE));
            let size = if full_screen {
                standard.size
            } else {
                frame.size
            };
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(corner, size)));
            options.display_id = cx.primary_display().map(|display| display.id());
        }
        let opening = Client::create(options, false, resources, cx);
        cx.spawn(async move |cx| {
            let opened = opening.await;
            cx.update(|cx| {
                let enrolled = opened.and_then(|window| {
                    Client::enroll(Home::Shared, window, false, cx)?;
                    Ok(window)
                });
                match enrolled {
                    Ok(window) => {
                        if !self.land(window, 0, cx) {
                            Client::apply(window, WindowEffect::Close, cx);
                        }
                    }
                    Err(error) => tracing::error!(%error, "couldn't open a window for the tabs"),
                }
                Card::close(card, cx);
            });
        })
        .detach();
    }
}

pub(super) fn move_menu(
    client: &WeakEntity<Client>,
    tabs: &[EntityId],
    cx: &App,
) -> Option<MenuItem> {
    let source = client.upgrade()?;
    let go = |to: Option<WindowHandle<Client>>| {
        let (source, tabs) = (client.clone(), tabs.to_vec());
        move |_: &mut Window, cx: &mut App| {
            let moving = source.update(cx, |client, cx| client.moving(tabs.clone(), cx));
            let Some(moving) = moving.ok().flatten() else {
                return;
            };
            cx.defer(move |cx| match to {
                Some(window) => {
                    moving.land(window, usize::MAX, cx);
                }
                None => moving.tear_off(None, None, cx),
            });
        }
    };
    let mut places = Vec::new();
    if tabs.len() < source.read(cx).sessions.len() {
        places.push(MenuItem::action("New window", go(None)));
    }
    let others: Vec<MenuItem> = Client::live(cx)
        .filter(|game| game.client != source && !game.client.read(cx).asking())
        .map(|game| {
            let name = game.client.read(cx).window_name(game.home, cx);
            MenuItem::action(name, go(Some(game.handle)))
        })
        .collect();
    if !places.is_empty() && !others.is_empty() {
        places.push(MenuItem::separator());
    }
    places.extend(others);
    let label = match tabs.len() {
        1 => "Move tab to".into(),
        count => format!("Move {count} tabs to"),
    };
    (!places.is_empty()).then(|| MenuItem::submenu(label, places))
}

// Runs once the window has shown the frame it draws next.
fn after_a_frame(window: &Window, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    window.on_next_frame(move |window, _| window.on_next_frame(then));
}

pub(super) fn held_tabs(row: &TabRow, count: usize, theme: &Theme) -> Div {
    let radius = theme.radius.control;
    let plate = div()
        .absolute()
        .inset_0()
        .rounded(radius)
        .bg(theme.popover)
        .shadow(theme.popup_shadow())
        .child(theme.surface_ring(radius));
    let badge = (count > 1).then(|| {
        div()
            .absolute()
            .top(px(-10.0))
            .right(px(-10.0))
            .rounded_full()
            .bg(theme.popover)
            .child(Badge::new(count.to_string()).tone(Tone::Accent))
    });
    div()
        .relative()
        .child(plate)
        .child(div().relative().child(row.card_face(theme)))
        .children(badge)
}

pub(super) struct Card {
    pub(super) row: TabRow,
    pub(super) count: usize,
    pub(super) slot: Size<Pixels>,
}

impl Card {
    pub(super) fn room(slot: Size<Pixels>) -> Size<Pixels> {
        slot + Size::new(CARD_MARGIN * 2.0, CARD_MARGIN * 2.0)
    }

    pub(super) fn around(corner: Point<Pixels>) -> Point<Pixels> {
        corner - point(CARD_MARGIN, CARD_MARGIN)
    }

    fn close(card: Option<WindowHandle<Self>>, cx: &mut App) {
        if let Some(card) = card {
            let _ = card.update(cx, |_, window, _| window.remove_window());
        }
    }

    // A covered window draws no frames, so the timer makes sure the card still goes away.
    fn close_behind(card: Option<WindowHandle<Self>>, window: &Window, cx: &mut App) {
        if card.is_none() {
            return;
        }
        after_a_frame(window, move |_, cx| Self::close(card, cx));
        cx.spawn(async move |cx| {
            cx.background_executor().timer(CARD_OUTSTAYS).await;
            cx.update(|cx| Self::close(card, cx));
        })
        .detach();
    }

    fn open(self, corner: Point<Pixels>, cx: &mut App) -> Task<anyhow::Result<WindowHandle<Self>>> {
        let bounds = Bounds::new(Self::around(corner), Self::room(self.slot));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: cx.primary_display().map(|display| display.id()),
            window_background: WindowBackgroundAppearance::Transparent,
            kind: WindowKind::PopUp,
            titlebar: None,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            focus: false,
            show: false,
            inactive_frame_interval: None,
            ..Default::default()
        };
        cx.open_window(options, move |_, cx| cx.new(|_| self))
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .window_text(theme)
            .size_full()
            .p(CARD_MARGIN)
            .child(held_tabs(&self.row, self.count, theme).size_full())
    }
}
