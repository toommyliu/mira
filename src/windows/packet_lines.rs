use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Pixels, RenderOnce, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, div, point,
    prelude::FluentBuilder as _, px, uniform_list,
};
use mira_ui::{
    ActiveTheme as _, PointerCursor as _, Theme,
    components::{LOG_KEY_CONTEXT, LogDrag, LogLine, jump_to_latest},
    nav::{self, ActiveDescendant as _, Axis, Step},
    primitives::{ContextMenu, MenuItem, Scrollbar, text_field},
};

const ID: &str = "packet-lines";

fn key(part: impl Into<SharedString>) -> ElementId {
    ElementId::from((ElementId::from(ID), part.into()))
}
const FOLLOW_SLACK: Pixels = px(4.0);

pub(super) struct Row {
    pub(super) line: LogLine,
    pub(super) actions: bool,
}

type Rows = Rc<dyn Fn(usize, &mut App) -> Row>;
type Menu = Rc<dyn Fn(usize, &mut App) -> Vec<MenuItem>>;
type Handler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type PickHandler = Rc<dyn Fn(Pick, &mut Window, &mut App)>;
type CopyHandler = Rc<dyn Fn(&mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    Row(usize),
    Extend(usize),
    All,
}

impl Pick {
    fn to(index: usize, extend: bool) -> Self {
        if extend {
            Pick::Extend(index)
        } else {
            Pick::Row(index)
        }
    }
}

#[derive(IntoElement)]
pub(super) struct PacketLines {
    state: Rc<LinesState>,
    drag: Rc<LogDrag>,
    count: usize,
    dropped: u64,
    selected: Range<usize>,
    head: Option<usize>,
    single: Option<usize>,
    row: Rows,
    menu: Menu,
    on_select: PickHandler,
    on_copy: Option<CopyHandler>,
    on_activate: Option<Handler>,
}

impl PacketLines {
    pub(super) fn new(
        state: Rc<LinesState>,
        drag: Rc<LogDrag>,
        count: usize,
        row: impl Fn(usize, &mut App) -> Row + 'static,
        menu: impl Fn(usize, &mut App) -> Vec<MenuItem> + 'static,
        on_select: impl Fn(Pick, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            state,
            drag,
            count,
            dropped: 0,
            selected: 0..0,
            head: None,
            single: None,
            row: Rc::new(row),
            menu: Rc::new(menu),
            on_select: Rc::new(on_select),
            on_copy: None,
            on_activate: None,
        }
    }

    pub(super) fn dropped(mut self, dropped: u64) -> Self {
        self.dropped = dropped;
        self
    }

    pub(super) fn selected(
        mut self,
        selected: Range<usize>,
        head: Option<usize>,
        single: Option<usize>,
    ) -> Self {
        self.selected = selected;
        self.head = head;
        self.single = single;
        self
    }

    pub(super) fn on_copy(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_copy = Some(Rc::new(f));
        self
    }

    pub(super) fn on_activate(
        mut self,
        f: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_activate = Some(Rc::new(f));
        self
    }
}

#[derive(Clone, Copy, Default)]
struct Shown {
    dropped: u64,
    left_at: Option<u64>,
    held_tail_offset: Option<Pixels>,
}

#[derive(Default)]
pub(super) struct LinesState {
    scroll: UniformListScrollHandle,
    shown: Cell<Shown>,
    reveal: Cell<Option<u64>>,
    replay_on_click: Cell<Option<u64>>,
}

impl LinesState {
    pub(super) fn filter_changed(&self) {
        self.shown.set(Shown {
            left_at: None,
            ..self.shown.get()
        });
        self.reveal.set(None);
        self.replay_on_click.set(None);
    }
}

impl RenderOnce for PacketLines {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = self.state.scroll.clone();
        let before = self.state.shown.get();
        let base = scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        let held = self.drag.active();
        let slack = if held { Pixels::ZERO } else { FOLLOW_SLACK };
        let following =
            before.held_tail_offset == Some(offset.y) || -offset.y >= base.max_offset().y - slack;
        let total = self.dropped + self.count as u64;
        let left_at =
            (!following).then(|| before.left_at.filter(|at| *at <= total).unwrap_or(total));
        if following && self.count > 0 && !held {
            scroll.scroll_to_bottom();
        } else if self.dropped > before.dropped {
            let dropped = (self.dropped - before.dropped) as f32;
            base.set_offset(point(
                offset.x,
                (offset.y + LogLine::height() * dropped).min(px(0.0)),
            ));
        }
        self.state.shown.set(Shown {
            dropped: self.dropped,
            left_at,
            held_tail_offset: (held && following).then(|| base.offset().y),
        });
        if let Some(index) = self
            .state
            .reveal
            .take()
            .and_then(|line| line.checked_sub(self.dropped))
        {
            scroll.scroll_to_item(index as usize, ScrollStrategy::Nearest);
        }

        let focus = nav::focus_handle(key("focus"), window, cx);
        let ring = nav::keyboard_focused(&focus, window, cx);
        let theme = cx.theme().clone();
        let tracker = self.drag.uniform(base.clone(), self.count, self.head, {
            let picks = self.on_select.clone();
            move |index, window, cx| picks(Pick::Extend(index), window, cx)
        });
        let bar = Scrollbar::new(key("scrollbar"), base);
        let keys = keys(
            self.count,
            self.dropped,
            self.head,
            self.single,
            self.on_select.clone(),
            self.on_activate.clone(),
            self.state.clone(),
        );
        let PacketLines {
            state,
            drag,
            count,
            dropped,
            selected,
            head,
            single,
            row,
            menu,
            on_select,
            on_copy,
            on_activate,
        } = self;
        let select_all = on_select.clone();
        let pick_row: PickHandler = Rc::new({
            let select = on_select.clone();
            let focus = focus.clone();
            move |pick, window, cx| {
                window.focus(&focus, cx);
                select(pick, window, cx);
            }
        });
        let jump = left_at.map(|at| jump(&theme, total - at, scroll.clone()));
        let owner = focus.clone();
        let rows = uniform_list(key("rows"), count, move |range, window, cx| {
            let selected = selected.clone();
            let theme = cx.theme().clone();
            range
                .map(|index| {
                    let entry = row(index, cx);
                    let current = selected.contains(&index);
                    let picks = on_select.clone();
                    let press = pick_row.clone();
                    let keyboard = pick_row.clone();
                    let start = drag.clone();
                    let clicked = drag.clone();
                    let pressed = state.clone();
                    let released = state.clone();
                    let line_id = dropped + index as u64;
                    let on_activate = on_activate.clone();
                    let label = entry.line.text.clone();
                    let line = entry
                        .line
                        .row(&theme, current)
                        .id(index)
                        .debug_selector(move || format!("line-{index}"))
                        .role(Role::ListBoxOption)
                        .aria_label(label)
                        .aria_selected(current)
                        .aria_position_in_set(index + 1)
                        .aria_size_of_set(count)
                        .when(head == Some(index), |line| {
                            line.aria_active_descendant_of(&owner, window)
                        })
                        .pointer_cursor(&theme)
                        .when(entry.actions, |line| {
                            line.on_mouse_down(MouseButton::Right, move |_, window, cx| {
                                if !current {
                                    picks(Pick::Row(index), window, cx);
                                }
                            })
                        })
                        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                            pressed
                                .replay_on_click
                                .set((single == Some(index)).then_some(line_id));
                            start.begin(index, event.position.y);
                            press(Pick::to(index, event.modifiers.shift), window, cx);
                        })
                        .on_click(move |event, window, cx| {
                            if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                                keyboard(Pick::to(index, event.modifiers().shift), window, cx);
                            } else if event.click_count() >= 2
                                && !event.modifiers().shift
                                && single == Some(index)
                                && released.replay_on_click.get() == Some(line_id)
                                && !clicked.crossed_row()
                                && let Some(on_activate) = &on_activate
                            {
                                on_activate(index, window, cx);
                            }
                        });
                    if !entry.actions {
                        return div().child(line).into_any_element();
                    }
                    let menu = menu.clone();
                    ContextMenu::new(key(line_id.to_string()), "Packet actions")
                        .items(move |_, cx| menu(index, cx))
                        .child(line)
                        .into_any_element()
                })
                .collect()
        })
        .track_scroll(&scroll)
        .size_full();
        let lines = div()
            .id(ID)
            .key_context(LOG_KEY_CONTEXT)
            .role(Role::Log)
            .aria_label("Packets")
            .track_focus(&focus.tab_stop(true))
            .on_key_down(keys)
            .on_action(move |_: &text_field::SelectAll, window, cx| {
                select_all(Pick::All, window, cx);
            })
            .on_action(move |_: &text_field::Copy, _, cx| {
                if let Some(copy) = &on_copy {
                    copy(cx);
                }
            })
            .size_full()
            .child(rows);

        div()
            .relative()
            .size_full()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(lines)
            .child(bar)
            .child(tracker)
            .children(jump)
            .when(ring, |log| {
                log.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(theme.ring),
                )
            })
    }
}

fn jump(theme: &Theme, unseen: u64, scroll: UniformListScrollHandle) -> AnyElement {
    let label: SharedString = match unseen {
        0 => "Jump to latest".into(),
        1 => "1 new packet".into(),
        n => format!("{n} new packets").into(),
    };
    jump_to_latest(theme, key("jump"), label, move |window, _| {
        scroll.scroll_to_bottom();
        window.refresh();
    })
    .into_any_element()
}

fn keys(
    count: usize,
    dropped: u64,
    head: Option<usize>,
    single: Option<usize>,
    on_select: PickHandler,
    on_activate: Option<Handler>,
    state: Rc<LinesState>,
) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if event.keystroke.key == "enter" {
            if let (Some(index), Some(on_activate)) = (single, &on_activate) {
                on_activate(index, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let Some((step, extend)) = Step::extending(event, Axis::Vertical) else {
            return;
        };
        let next = match head {
            None if matches!(step, Step::Next | Step::Prev) => count.checked_sub(1),
            head => nav::step(head, count, step, false, |_| true),
        };
        let Some(next) = next else {
            return;
        };
        state.reveal.set(Some(dropped + next as u64));
        on_select(Pick::to(next, extend), window, cx);
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        Context, Render, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
    };

    use mira_ui::components::LogLevel;

    use super::*;

    struct Feed {
        open: bool,
        dropped: u64,
        lines: Vec<String>,
        selected: Option<usize>,
    }

    struct Lines(Rc<RefCell<Feed>>, Rc<LinesState>);

    impl Render for Lines {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let feed = self.0.borrow();
            let lines = feed.lines.clone();
            div().w(px(300.0)).h(px(120.0)).when(feed.open, |view| {
                view.child(
                    PacketLines::new(
                        self.1.clone(),
                        LogDrag::for_log(ID, window, cx),
                        lines.len(),
                        move |index, _| Row {
                            line: LogLine {
                                time: None,
                                tag: Some("in".into()),
                                level: LogLevel::Info,
                                text: lines[index].clone().into(),
                            },
                            actions: false,
                        },
                        |_, _| Vec::new(),
                        {
                            let feed = Rc::clone(&self.0);
                            move |pick, window, _| {
                                if let Pick::Row(index) | Pick::Extend(index) = pick {
                                    feed.borrow_mut().selected = Some(index);
                                }
                                window.refresh();
                            }
                        },
                    )
                    .dropped(feed.dropped)
                    .selected(
                        feed.selected.map_or(0..0, |index| index..index + 1),
                        feed.selected,
                        feed.selected,
                    ),
                )
            })
        }
    }

    #[gpui::test]
    fn the_log_follows_new_lines_until_scrolled_up_then_keeps_its_place_as_old_lines_drop(
        cx: &mut TestAppContext,
    ) {
        cx.update(mira_ui::init);
        let feed = Rc::new(RefCell::new(Feed {
            open: true,
            dropped: 0,
            lines: (0..40).map(|line| format!("line {line}")).collect(),
            selected: Some(39),
        }));
        let (view, cx) = cx.add_window_view(|_, _| Lines(Rc::clone(&feed), Rc::default()));
        let log = |change: &dyn Fn(&mut Feed), cx: &mut VisualTestContext| {
            change(&mut feed.borrow_mut());
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        };
        let shown = |cx: &mut VisualTestContext, index: usize| {
            cx.debug_bounds(Box::leak(format!("line-{index}").into_boxed_str()))
        };
        cx.run_until_parked();
        let last = shown(cx, 39).expect("the log follows the latest packet");
        cx.simulate_mouse_down(last.center(), MouseButton::Left, gpui::Modifiers::none());
        log(&|feed| feed.lines.push("line 40".into()), cx);
        assert_eq!(shown(cx, 39), Some(last), "the row moved under the pointer");
        cx.simulate_mouse_up(last.center(), MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(shown(cx, 40), Some(last), "a click interrupted tail-follow");

        cx.simulate_mouse_down(last.center(), MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_event(ScrollEvent {
            position: point(px(100.0), px(60.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(200.0))),
            ..Default::default()
        });
        cx.simulate_mouse_up(last.center(), MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        let top = (0..=40).find(|&index| shown(cx, index).is_some()).unwrap();
        let place = shown(cx, top + 2);
        assert!(top > 3 && shown(cx, 40).is_none());

        log(&|feed| feed.open = false, cx);
        assert!(shown(cx, top + 2).is_none());
        log(
            &|feed| {
                feed.open = true;
                feed.lines.drain(..3);
                feed.dropped += 3;
                feed.selected = Some(36);
                feed.lines
                    .extend((41..44).map(|line| format!("line {line}")));
            },
            cx,
        );
        assert_eq!(shown(cx, top - 1), place);
        assert!(shown(cx, 40).is_none());
    }

    #[gpui::test]
    fn home_reveals_the_first_line_while_the_log_follows(cx: &mut TestAppContext) {
        cx.update(mira_ui::init);
        let feed = Rc::new(RefCell::new(Feed {
            open: true,
            dropped: 0,
            lines: (0..40).map(|line| format!("line {line}")).collect(),
            selected: None,
        }));
        let (_, cx) = cx.add_window_view(|_, _| Lines(Rc::clone(&feed), Rc::default()));
        cx.run_until_parked();
        let last = cx.debug_bounds("line-39").expect("the log follows");
        cx.simulate_click(last.center(), gpui::Modifiers::default());
        cx.simulate_keystrokes("home");
        cx.run_until_parked();
        assert_eq!(feed.borrow().selected, Some(0));
        assert!(cx.debug_bounds("line-0").is_some());
    }

    #[gpui::test]
    fn a_selection_drag_can_scroll_back_from_the_packet_log_tail(cx: &mut TestAppContext) {
        use gpui::Modifiers;

        cx.update(mira_ui::init);
        let feed = Rc::new(RefCell::new(Feed {
            open: true,
            dropped: 0,
            lines: (0..40).map(|line| format!("line {line}")).collect(),
            selected: None,
        }));
        let (_, cx) = cx.add_window_view(|_, _| Lines(feed.clone(), Rc::default()));
        let last = cx.debug_bounds("line-39").unwrap().center();
        let above = point(last.x, px(-2.0));
        cx.simulate_mouse_down(last, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
        let edge = feed.borrow().selected.unwrap();
        for _ in 0..16 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(16));
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
        assert!(feed.borrow().selected.unwrap() < edge);
    }
}
