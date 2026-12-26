#![expect(
    clippy::disallowed_methods,
    reason = "Sortable is the one owner of gpui's drag and drop events"
)]

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, DispatchPhase, Div, ElementId,
    InteractiveElement as _, IntoElement, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels,
    Point, Render, RenderOnce, ScrollHandle, Size, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, anchored, canvas, deferred, div, point,
    prelude::FluentBuilder as _, px, size,
};

use super::layer;
use crate::{ActiveTheme as _, motion};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Flow {
    #[default]
    Column,
    Row,
    Wrap,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pose {
    Rest,
    Sorting { place: usize },
    Lifted,
}

const EDGE: Pixels = px(32.0);
const SCROLL_SPEED: f32 = 480.0;
const LONGEST_STEP: Duration = Duration::from_millis(50);
const BACKING_FADES: f32 = 0.15;
pub const LEAVES_AFTER: Pixels = px(32.0);

type ItemRenderer = Rc<dyn Fn((usize, Pose), &mut Window, &mut App) -> AnyElement>;
type MoveHandler = Rc<dyn Fn(&[usize], usize, &mut Window, &mut App)>;
type CarryHandler = Rc<dyn Fn(Carry, &mut Window, &mut App)>;
type HeldRenderer = Rc<dyn Fn(&Carried, &mut Window, &mut App) -> Option<AnyElement>>;
type ArriveHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Carried {
    pub rows: Vec<usize>,
    pub grabbed: usize,
    pub pointer: Point<Pixels>,
    pub grab: Point<Pixels>,
    pub sizes: Rc<[Size<Pixels>]>,
    pub away: bool,
}

impl Carried {
    pub fn guests(&self) -> Guests {
        Guests {
            sizes: self.sizes.clone(),
            grabbed: self.rank(),
            grab: self.grab,
        }
    }

    pub fn size(&self) -> Size<Pixels> {
        self.sizes[self.rank()]
    }

    fn rank(&self) -> usize {
        self.rows
            .iter()
            .position(|row| *row == self.grabbed)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Guests {
    pub sizes: Rc<[Size<Pixels>]>,
    pub grabbed: usize,
    pub grab: Point<Pixels>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Carry {
    Held(Carried),
    Dropped(Carried),
    Ended,
}

#[derive(Clone)]
struct Roaming {
    home: Bounds<Pixels>,
    held: HeldRenderer,
    on_carry: CarryHandler,
}

#[derive(IntoElement)]
pub struct Sortable {
    container: Stateful<Div>,
    flow: Flow,
    keys: Rc<[ElementId]>,
    item: ItemRenderer,
    on_move: MoveHandler,
    pinned: usize,
    picked: Rc<[usize]>,
    roaming: Option<Roaming>,
    hosting: Option<(Guests, ArriveHandler)>,
    scroll: Option<ScrollHandle>,
    after: Option<AnyElement>,
}

impl Sortable {
    pub fn new(
        container: Stateful<Div>,
        flow: Flow,
        keys: impl IntoIterator<Item = impl Into<ElementId>>,
        item: impl Fn((usize, Pose), &mut Window, &mut App) -> AnyElement + 'static,
        on_move: impl Fn(&[usize], usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            container,
            flow,
            keys: keys.into_iter().map(Into::into).collect(),
            item: Rc::new(item),
            on_move: Rc::new(on_move),
            pinned: 0,
            picked: Rc::default(),
            roaming: None,
            hosting: None,
            scroll: None,
            after: None,
        }
    }

    pub fn after(mut self, element: impl IntoElement) -> Self {
        self.after = Some(element.into_any_element());
        self
    }

    pub fn scrolls(mut self, handle: &ScrollHandle) -> Self {
        self.container = match self.flow {
            Flow::Row => self.container.overflow_x_scroll(),
            Flow::Column | Flow::Wrap => self.container.overflow_y_scroll(),
        }
        .track_scroll(handle);
        self.scroll = Some(handle.clone());
        self
    }

    pub fn pin_first(mut self, count: usize) -> Self {
        self.pinned = count;
        self
    }

    pub fn picked(mut self, rows: Rc<[usize]>) -> Self {
        self.picked = rows;
        self
    }

    // `held` returns None while something outside this window shows the held rows.
    pub fn roams(
        mut self,
        home: Bounds<Pixels>,
        held: impl Fn(&Carried, &mut Window, &mut App) -> Option<AnyElement> + 'static,
        on_carry: impl Fn(Carry, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.roaming = Some(Roaming {
            home,
            held: Rc::new(held),
            on_carry: Rc::new(on_carry),
        });
        self
    }

    pub fn hosts(
        mut self,
        guests: Option<Guests>,
        on_arrive: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.hosting = guests.map(|guests| (guests, Rc::new(on_arrive) as ArriveHandler));
        self
    }
}

#[derive(Default)]
struct State {
    flow: Flow,
    keys: Rc<[ElementId]>,
    pinned: usize,
    home: Option<Bounds<Pixels>>,
    slots: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    scroll: Option<ScrollHandle>,
    scrolled_at: Option<Instant>,
    generation: usize,
    drag: Option<Drag>,
    settle: Option<Rc<[Glide]>>,
    escape: Option<Subscription>,
}

struct Drag {
    key: ElementId,
    keys: Vec<ElementId>,
    grab: Point<Pixels>,
    start: Point<Pixels>,
    away: bool,
    guest: bool,
}

#[derive(Clone)]
struct Block {
    rows: Vec<(usize, Size<Pixels>)>,
    gap: Pixels,
    size: Size<Pixels>,
}

#[derive(Clone)]
struct Glide {
    row: usize,
    size: Size<Pixels>,
    from: Point<Pixels>,
    to: Point<Pixels>,
}

struct Aim {
    rows: Vec<usize>,
    grabbed: usize,
    block: Block,
    landing: Option<Landing>,
    shifts: Vec<Point<Pixels>>,
}

impl Aim {
    fn place(&self, row: usize) -> usize {
        let place = row - self.rows.iter().filter(|held| **held < row).count();
        match &self.landing {
            Some(landing) if place >= landing.to => place + self.rows.len(),
            _ => place,
        }
    }
}

struct Landing {
    to: usize,
    lifted: Point<Pixels>,
}

enum Release {
    Move(Vec<usize>, usize),
    Arrive(usize),
    Drop(Carried),
    PutBack,
}

impl State {
    fn aim(&self, pointer: Point<Pixels>) -> Option<Aim> {
        let drag = self.drag.as_ref()?;
        let rows: Vec<usize> = (self.pinned..self.keys.len())
            .filter(|&row| drag.keys.contains(&self.keys[row]))
            .collect();
        let rank = rows.iter().position(|&row| self.keys[row] == drag.key)?;
        let grabbed = rows[rank];
        let slots = self.slots.borrow();
        if rows.iter().any(|&row| slots[row].size == Size::default()) {
            return None;
        }
        let (block, ahead) = Block::of(self.flow, &slots, &rows, rank);
        let landing = (!drag.away).then(|| {
            let movable = &slots[self.pinned..];
            let lifted = pointer - drag.grab - ahead;
            let lifted = if self.is_free() {
                lifted
            } else {
                let viewport = self.scroll.as_ref().map(ScrollHandle::bounds);
                let area = reach(movable, viewport);
                lifted_origin(self.flow, area, slots[grabbed].origin, block.size, lifted)
            };
            let held = Bounds::new(lifted + ahead, slots[grabbed].size);
            let nearest = self.pinned + nearest(movable, held.center());
            let to = nearest
                .saturating_sub(rank)
                .clamp(self.pinned, slots.len() - rows.len());
            Landing { to, lifted }
        });
        let shifts = shifts(
            self.flow,
            &slots,
            &rows,
            landing.as_ref().map(|landing| landing.to),
        );
        Some(Aim {
            rows,
            grabbed,
            block,
            landing,
            shifts,
        })
    }

    fn start(
        &mut self,
        key: ElementId,
        picked: &[usize],
        grab: Point<Pixels>,
        start: Point<Pixels>,
        escape: Subscription,
    ) {
        let picks = picked.iter().filter_map(|&row| self.keys.get(row));
        let keys: Vec<ElementId> = if picks.clone().any(|pick| *pick == key) {
            picks.cloned().collect()
        } else {
            vec![key.clone()]
        };
        self.generation += 1;
        self.drag = Some(Drag {
            key,
            keys,
            grab,
            start,
            away: false,
            guest: false,
        });
        self.settle = None;
        self.escape = Some(escape);
    }

    fn is_hosting(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.guest)
    }

    fn is_free(&self) -> bool {
        self.home.is_some() || self.is_hosting()
    }

    fn host(&mut self, guests: Option<&Guests>, pointer: Point<Pixels>) {
        let Some(guests) = guests else {
            if self.is_hosting() {
                self.drag = None;
            }
            return;
        };
        if self.is_hosting() {
            return;
        }
        let own = self.keys.len() - guests.sizes.len();
        let mut slots = self.slots.borrow_mut();
        let above = own.checked_sub(1).map(|last| slots[last]);
        if let Some(mut above) = above.filter(|above| above.size != Size::default()) {
            let gap = gap(self.flow, &slots[..own]);
            for (slot, size) in slots[own..].iter_mut().zip(guests.sizes.iter()) {
                let origin = if self.flow == Flow::Row {
                    point(above.right() + gap, above.top())
                } else {
                    point(above.left(), above.bottom() + gap)
                };
                *slot = Bounds::new(origin, *size);
                above = *slot;
            }
        }
        self.drag = Some(Drag {
            key: self.keys[own + guests.grabbed].clone(),
            keys: self.keys[own..].to_vec(),
            grab: guests.grab,
            start: pointer,
            away: false,
            guest: true,
        });
        self.settle = None;
    }

    fn carried(&self, aim: &Aim, pointer: Point<Pixels>) -> Option<Carried> {
        let drag = self.drag.as_ref()?;
        Some(Carried {
            rows: aim.rows.clone(),
            grabbed: aim.grabbed,
            pointer,
            grab: drag.grab,
            sizes: aim.block.rows.iter().map(|(_, size)| *size).collect(),
            away: drag.away,
        })
    }

    fn follow(&mut self, pointer: Point<Pixels>) -> Option<Carry> {
        let home = self.home?;
        let drag = self.drag.as_mut().filter(|drag| !drag.guest)?;
        let reach = if drag.away {
            home
        } else {
            home.dilate(LEAVES_AFTER)
        };
        drag.away = !reach.contains(&pointer);
        let aim = self.aim(pointer)?;
        self.carried(&aim, pointer).map(Carry::Held)
    }

    fn autoscroll(&mut self, pointer: Point<Pixels>, now: Instant) -> bool {
        let drag = self.drag.as_ref().filter(|drag| !drag.away);
        let (Some(drag), Some(scroll)) = (drag, &self.scroll) else {
            self.scrolled_at = None;
            return false;
        };
        let vertical = self.flow != Flow::Row;
        let along = |at: Point<Pixels>| f32::from(if vertical { at.y } else { at.x });
        let viewport = scroll.bounds();
        let (start, end) = if vertical {
            (viewport.top(), viewport.bottom())
        } else {
            (viewport.left(), viewport.right())
        };
        let pull = edge_pull(
            along(pointer) - along(drag.start),
            along(pointer),
            f32::from(start),
            f32::from(end),
        );
        let elapsed = self
            .scrolled_at
            .map_or(Duration::ZERO, |then| now - then)
            .min(LONGEST_STEP);
        self.scrolled_at = (pull != 0.0).then_some(now);
        if pull == 0.0 {
            return false;
        }
        let offset = scroll.offset();
        let limit = -along(scroll.max_offset());
        let next = (along(offset) - pull * SCROLL_SPEED * elapsed.as_secs_f32()).clamp(limit, 0.0);
        scroll.set_offset(if vertical {
            point(offset.x, px(next))
        } else {
            point(px(next), offset.y)
        });
        if pull > 0.0 { next > limit } else { next < 0.0 }
    }

    fn finish(&mut self, pointer: Point<Pixels>, commit: bool) -> Option<Release> {
        let aim = self.aim(pointer);
        let dropped = aim
            .as_ref()
            .filter(|aim| commit && aim.landing.is_none())
            .and_then(|aim| self.carried(aim, pointer));
        let free = self.is_free();
        let drag = self.drag.take()?;
        self.escape = None;
        self.scrolled_at = None;
        let Some(aim) = aim else {
            return Some(Release::PutBack);
        };
        if let Some(carried) = dropped {
            return Some(Release::Drop(carried));
        }
        let landing = aim.landing.as_ref();
        let to = landing.filter(|_| commit).map(|landing| landing.to);
        let hand = pointer - drag.grab;
        let lifted = landing.filter(|_| !free).map(|landing| landing.lifted);
        let slots = self.slots.borrow();
        let mut offset = Point::default();
        let mut glides: Vec<Glide> = aim
            .block
            .rows
            .iter()
            .enumerate()
            .map(|(rank, &(row, size))| {
                let from = lifted.map_or(hand, |lifted| lifted + offset);
                let length = along(self.flow, point(size.width, size.height)) + aim.block.gap;
                offset += match self.flow {
                    Flow::Column => point(Pixels::ZERO, length),
                    Flow::Row => point(length, Pixels::ZERO),
                    Flow::Wrap => Point::default(),
                };
                let rest = slots[row].origin;
                Glide {
                    row: to.map_or(row, |to| to + rank),
                    size,
                    from,
                    to: to.map_or(rest, |_| rest + aim.shifts[row]),
                }
            })
            .collect();
        drop(slots);
        let rank = aim.rows.iter().position(|row| *row == aim.grabbed)?;
        let grabbed = glides.remove(rank);
        glides.push(grabbed);
        self.settle = Some(glides.into());
        let Some(to) = to else {
            return Some(Release::PutBack);
        };
        self.generation += 1;
        Some(if drag.guest {
            Release::Arrive(to)
        } else {
            Release::Move(aim.rows, to)
        })
    }
}

impl Block {
    fn of(
        flow: Flow,
        slots: &[Bounds<Pixels>],
        rows: &[usize],
        rank: usize,
    ) -> (Self, Point<Pixels>) {
        let sizes: Vec<_> = rows.iter().map(|&row| (row, slots[row].size)).collect();
        let gap = gap(flow, slots);
        let length = |rows: &[(usize, Size<Pixels>)]| {
            rows.iter().fold(Pixels::ZERO, |length, (_, size)| {
                length + along(flow, point(size.width, size.height)) + gap
            })
        };
        let whole = length(&sizes) - gap;
        let before = length(&sizes[..rank]);
        let grabbed = sizes[rank].1;
        let (size, ahead) = match flow {
            Flow::Column => (size(grabbed.width, whole), point(Pixels::ZERO, before)),
            Flow::Row => (size(whole, grabbed.height), point(before, Pixels::ZERO)),
            Flow::Wrap => (grabbed, Point::default()),
        };
        let block = Self {
            rows: sizes,
            gap,
            size,
        };
        (block, ahead)
    }
}

struct Dragged;

struct Hidden;

impl Render for Hidden {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl RenderOnce for Sortable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            mut container,
            flow,
            keys,
            item,
            on_move,
            pinned,
            picked,
            roaming,
            hosting,
            scroll,
            after,
        } = self;
        let own = keys.len();
        let (guests, on_arrive) = hosting.unzip();
        let keys: Rc<[ElementId]> = match &guests {
            Some(guests) => {
                let guests = (0..guests.sizes.len()).map(|rank| ("guest", rank).into());
                keys.iter().cloned().chain(guests).collect()
            }
            None => keys,
        };
        let id = container
            .interactivity()
            .element_id
            .clone()
            .expect("a Stateful div has an id");
        let state = window.use_keyed_state((id.clone(), "sortable"), cx, |_, _| State::default());
        let dragging = cx.has_active_drag();
        let pointer = window.mouse_position();
        let now = cx.background_executor().now();
        let on_carry = roaming.as_ref().map(|roaming| roaming.on_carry.clone());
        let (aim, carried, lost, ended, scrolling) = state.update(cx, |state, _| {
            state.flow = flow;
            state.keys = keys.clone();
            state.pinned = pinned;
            state.home = roaming.as_ref().map(|roaming| roaming.home);
            state.scroll = scroll;
            state
                .slots
                .borrow_mut()
                .resize(keys.len(), Bounds::default());
            state.host(guests.as_ref(), pointer);
            let mut ended = false;
            if !dragging && !state.is_hosting() {
                ended = state.finish(pointer, false).is_some();
            }
            let aim = state.aim(pointer);
            let lost = match (&aim, &state.drag) {
                (None, Some(drag)) if !drag.guest => {
                    ended = true;
                    state.drag = None;
                    state.escape = None;
                    true
                }
                _ => false,
            };
            let carried = aim
                .as_ref()
                .filter(|_| state.home.is_some())
                .and_then(|aim| state.carried(aim, pointer));
            (aim, carried, lost, ended, state.autoscroll(pointer, now))
        });
        if lost {
            cx.stop_active_drag(window);
        }
        if ended && let Some(on_carry) = on_carry.clone() {
            window.defer(cx, move |window, cx| on_carry(Carry::Ended, window, cx));
        }
        let (generation, settle, slots, hosting) = {
            let state = state.read(cx);
            (
                state.generation,
                state.settle.clone(),
                state.slots.clone(),
                state.is_hosting(),
            )
        };
        let free = roaming.is_some() || hosting;
        if scrolling || hosting && aim.is_none() {
            window.request_animation_frame();
        }

        let settled = settle.is_some();
        let settling = settle
            .filter(|glides| glides.iter().all(|glide| glide.row < keys.len()))
            .and_then(|glides| {
                let done = window.with_id(id.clone(), |window| {
                    motion::settle(("settle", generation), 1.0, window, cx)
                });
                let moves = glides.iter().any(|glide| glide.from != glide.to);
                (moves && done < 1.0).then_some((glides, done))
            });
        if settled && settling.is_none() {
            state.update(cx, |state, _| state.settle = None);
        }

        let pose = |row| match &aim {
            Some(aim) => Pose::Sorting {
                place: aim.place(row),
            },
            None => Pose::Rest,
        };
        let children: Vec<_> = window.with_id(id.clone(), |window| {
            window.with_id(generation, |window| {
                keys.iter()
                    .enumerate()
                    .map(|(index, key)| {
                        let guest = guests
                            .as_ref()
                            .zip(index.checked_sub(own))
                            .map(|(guests, rank)| guests.sizes[rank]);
                        let lifted = aim
                            .as_ref()
                            .filter(|aim| aim.rows.contains(&index))
                            .map(|_| slots.borrow()[index].size);
                        let gliding = settling.as_ref().and_then(|(glides, _)| {
                            let glide = glides.iter().find(|glide| glide.row == index)?;
                            Some(glide.size)
                        });
                        let hollow = guest.or(lifted).or(gliding);
                        let (x, y, content) = match hollow {
                            Some(size) => {
                                let gap = div().w(size.width).h(size.height);
                                (0.0, 0.0, gap.into_any_element())
                            }
                            None => {
                                let shift = aim
                                    .as_ref()
                                    .map_or(Point::default(), |aim| aim.shifts[index]);
                                let mut travel = |axis: &'static str, to: Pixels| {
                                    motion::travel((key.clone(), axis), f32::from(to), window, cx)
                                };
                                let (x, y) = (travel("x", shift.x), travel("y", shift.y));
                                (x, y, item((index, pose(index)), window, cx))
                            }
                        };
                        let measure = slots.clone();
                        let weak = state.downgrade();
                        let key = key.clone();
                        let (picked, on_carry) = (picked.clone(), on_carry.clone());
                        div()
                            .id(key.clone())
                            .flex_none()
                            .relative()
                            .child(div().relative().left(px(x)).top(px(y)).child(content))
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        if let Some(slot) = measure.borrow_mut().get_mut(index) {
                                            *slot = bounds;
                                        }
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            )
                            .when(index >= pinned && guest.is_none(), |slot| {
                                slot.on_drag(Dragged, move |_, grab, window, cx| {
                                    let owner = window.window_handle();
                                    let escape = cx.intercept_keystrokes({
                                        let (weak, on_carry) = (weak.clone(), on_carry.clone());
                                        move |event, window, cx| {
                                            if window.window_handle() != owner
                                                || event.keystroke.key != "escape"
                                            {
                                                return;
                                            }
                                            let pointer = window.mouse_position();
                                            let released = weak
                                                .update(cx, |state, _| state.finish(pointer, false))
                                                .ok()
                                                .flatten();
                                            if released.is_none() {
                                                return;
                                            }
                                            cx.stop_active_drag(window);
                                            cx.stop_propagation();
                                            if let Some(on_carry) = &on_carry {
                                                on_carry(Carry::Ended, window, cx);
                                            }
                                        }
                                    });
                                    let start = window.mouse_position();
                                    let held = weak.update(cx, |state, _| {
                                        state.start(key.clone(), &picked, grab, start, escape);
                                        state.follow(start)
                                    });
                                    if let (Some(held), Some(on_carry)) =
                                        (held.ok().flatten(), on_carry.clone())
                                    {
                                        window.defer(cx, move |window, cx| {
                                            on_carry(held, window, cx);
                                        });
                                    }
                                    cx.new(|_| Hidden)
                                })
                            })
                            .into_any_element()
                    })
                    .collect()
            })
        });

        let theme = cx.theme().clone();
        let raised = |shown: f32| {
            div()
                .absolute()
                .inset_0()
                .rounded(theme.radius.control)
                .bg(theme.popover)
                .shadow(theme.popup_shadow())
                .child(theme.surface_ring(theme.radius.control))
                .opacity(shown)
        };
        let mut floating: Vec<(Point<Pixels>, AnyElement)> = Vec::new();
        if let Some((glides, done)) = settling {
            let backing = ((1.0 - done) / BACKING_FADES).min(1.0);
            for glide in glides.iter() {
                let row = item((glide.row, Pose::Lifted), window, cx);
                let row = div()
                    .relative()
                    .w(glide.size.width)
                    .h(glide.size.height)
                    .child(raised(backing))
                    .child(row);
                let at = glide.to + (glide.from - glide.to) * (1.0 - done);
                floating.push((at, row.into_any_element()));
            }
        } else if let Some(roaming) = &roaming {
            let held = carried.filter(|_| !hosting).and_then(|carried| {
                let held = (roaming.held)(&carried, window, cx)?;
                Some((carried.pointer - carried.grab, held))
            });
            floating.extend(held);
        } else if let Some(aim) = aim.filter(|_| !free)
            && let Some(landing) = aim.landing
        {
            let rows = aim.block.rows.into_iter().map(|(row, size)| {
                let row = item((row, Pose::Lifted), window, cx);
                div().flex_none().w(size.width).h(size.height).child(row)
            });
            let block = div()
                .relative()
                .flex()
                .when(flow == Flow::Column, |block| block.flex_col())
                .gap(aim.block.gap)
                .w(aim.block.size.width)
                .h(aim.block.size.height)
                .child(raised(1.0))
                .children(rows);
            floating.push((landing.lifted, block.into_any_element()));
        }
        let floating = floating.into_iter().map(move |(origin, element)| {
            let at = anchored().position(origin);
            let at = if free { at } else { at.snap_to_window() };
            deferred(at.child(element)).with_priority(layer::DRAG)
        });

        let carrying = state.downgrade();
        let carried = on_carry.clone();
        let release = state.downgrade();
        let rows = container.children(children).children(after);
        rows.children(floating).child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        let Some(on_carry) = carried
                            .as_ref()
                            .filter(|_| phase == DispatchPhase::Capture && cx.has_active_drag())
                        else {
                            return;
                        };
                        let carry = carrying
                            .update(cx, |state, _| state.follow(event.position))
                            .ok()
                            .flatten();
                        if let Some(carry) = carry {
                            on_carry(carry, window, cx);
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let dragging = cx.has_active_drag();
                        let released = release
                            .update(cx, |state, _| {
                                state.follow(event.position);
                                state.finish(event.position, dragging || state.is_hosting())
                            })
                            .ok()
                            .flatten();
                        match released {
                            Some(Release::Move(rows, to)) => {
                                if rows.iter().zip(to..).any(|(&row, lands)| row != lands) {
                                    on_move(&rows, to, window, cx);
                                }
                                if let Some(on_carry) = &on_carry {
                                    on_carry(Carry::Ended, window, cx);
                                }
                            }
                            Some(Release::Arrive(to)) => {
                                if let Some(on_arrive) = &on_arrive {
                                    on_arrive(to, window, cx);
                                }
                            }
                            Some(Release::Drop(carried)) => {
                                if let Some(on_carry) = &on_carry {
                                    on_carry(Carry::Dropped(carried), window, cx);
                                }
                            }
                            Some(Release::PutBack) => {
                                if let Some(on_carry) = &on_carry {
                                    on_carry(Carry::Ended, window, cx);
                                }
                            }
                            None => {}
                        }
                    });
                },
            )
            .absolute(),
        )
    }
}

fn along(flow: Flow, at: Point<Pixels>) -> Pixels {
    if flow == Flow::Row { at.x } else { at.y }
}

fn gap(flow: Flow, slots: &[Bounds<Pixels>]) -> Pixels {
    match slots {
        [first, second, ..] => along(flow, second.origin) - along(flow, first.bottom_right()),
        _ => Pixels::ZERO,
    }
}

fn reach(slots: &[Bounds<Pixels>], viewport: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let slots = slots
        .iter()
        .copied()
        .reduce(|area, slot| area.union(&slot))
        .unwrap_or_default();
    viewport.map_or(slots, |viewport| slots.intersect(&viewport))
}

fn lifted_origin(
    flow: Flow,
    area: Bounds<Pixels>,
    rest: Point<Pixels>,
    size: Size<Pixels>,
    origin: Point<Pixels>,
) -> Point<Pixels> {
    let clamp = |value: Pixels, low: Pixels, high: Pixels| value.min(high.max(low)).max(low);
    let x = clamp(origin.x, area.left(), area.right() - size.width);
    let y = clamp(origin.y, area.top(), area.bottom() - size.height);
    match flow {
        Flow::Column => point(rest.x, y),
        Flow::Row => point(x, rest.y),
        Flow::Wrap => point(x, y),
    }
}

fn edge_pull(moved: f32, at: f32, start: f32, end: f32) -> f32 {
    let edge = f32::from(EDGE);
    if moved > 0.0 && at > end - edge {
        ((at - end + edge) / edge).min(1.0)
    } else if moved < 0.0 && at < start + edge {
        -((start + edge - at) / edge).min(1.0)
    } else {
        0.0
    }
}

fn nearest(slots: &[Bounds<Pixels>], center: Point<Pixels>) -> usize {
    let distance = |slot: &Bounds<Pixels>| {
        let offset = slot.center() - center;
        let (x, y) = (f32::from(offset.x), f32::from(offset.y));
        x * x + y * y
    };
    slots
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
        .map_or(0, |(index, _)| index)
}

fn shifts(
    flow: Flow,
    slots: &[Bounds<Pixels>],
    rows: &[usize],
    to: Option<usize>,
) -> Vec<Point<Pixels>> {
    let mut order: Vec<usize> = (0..slots.len()).filter(|row| !rows.contains(row)).collect();
    if let Some(to) = to {
        order.splice(to..to, rows.iter().copied());
    }
    let mut shifts = vec![Point::default(); slots.len()];
    if flow == Flow::Wrap {
        for (lands, row) in order.into_iter().enumerate() {
            shifts[row] = slots[lands].origin - slots[row].origin;
        }
        return shifts;
    }
    let gap = gap(flow, slots);
    let mut cursor = along(flow, slots[0].origin);
    for row in order {
        let start = along(flow, slots[row].origin);
        shifts[row] = if flow == Flow::Row {
            point(cursor - start, Pixels::ZERO)
        } else {
            point(Pixels::ZERO, cursor - start)
        };
        cursor += along(flow, slots[row].bottom_right()) - start + gap;
    }
    shifts
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, px, size};

    use super::{Flow, shifts};

    #[test]
    fn rows_of_different_heights_close_up_around_the_moved_row() {
        let rows = [10.0, 30.0, 10.0].iter().scan(0.0, |top, height| {
            let row = Bounds::new(point(px(0.0), px(*top)), size(px(100.0), px(*height)));
            *top += height + 2.0;
            Some(row)
        });
        let rows: Vec<_> = rows.collect();
        let moved = shifts(Flow::Column, &rows, &[2], Some(0));
        let tops: Vec<_> = rows
            .iter()
            .zip(&moved)
            .map(|(row, shift)| f32::from(row.top() + shift.y))
            .collect();
        assert_eq!(tops, [12.0, 24.0, 0.0]);
    }
}
