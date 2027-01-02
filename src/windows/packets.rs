use std::{
    ops::{Range, RangeInclusive},
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FocusHandle,
    Focusable as _, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, WeakEntity, Window, div, prelude::FluentBuilder as _, px, relative, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone,
    components::{Empty, LogDrag, LogLevel, LogLine},
    h_flex,
    primitives::{
        Align, Badge, Button, DropdownMenu, Icon, Input, InputEvent, List, ListItem, MenuItem,
        Numeric, Scrollbar, Select, Tab, Tabs, Toast,
        button::{Size, Variant},
        text_field::Find,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Client,
    client::CloseSession,
    clock, file_panel,
    inputs_form::status_text,
    notices::Notices,
    packet_lines::{LinesState, PacketLines, Pick, Row},
    packet_log::{Filter, Line, Packet, PacketLog, Visible},
    shown_tab::{self, Followed, ShownTab, TabBinding, TabTool, ToolTarget, watch_changes},
    single_window::Spec,
};
use crate::{
    automation::{
        settings::Automation,
        spammer::{self, SpammerStatus},
    },
    bridge::packets::Sender,
    domain::packets::{self as packet, Delivery, PacketProblem, PacketTarget},
    session::Command,
    tabs::registry::TabWindow as _,
};

const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 640.0;
const MIN_WIDTH: f32 = 560.0;
const MIN_HEIGHT: f32 = 420.0;
const DELAY_WIDTH: Pixels = px(60.0);
const TARGET_WIDTH: Pixels = px(88.0);
const SEARCH_WIDTH: Pixels = px(240.0);
const SEARCH_MIN_WIDTH: Pixels = px(120.0);
const TARGETS: [PacketTarget; 2] = [PacketTarget::Server, PacketTarget::Client];
const EXAMPLE: &str = "%xt%zm%cmd%{room}%…";
const COMMITS: &[&str] = &["Send", "Add", "Save"];
const PLACEHOLDERS: &str = "{room}, {map} and {player} fill in when the packet is sent.";

pub(super) fn open(client: Entity<Client>, target: ToolTarget, cx: &mut App) {
    shown_tab::open(
        Spec {
            name: "packets",
            title: "Packets",
            size: size(px(WIDTH), px(HEIGHT)),
            min_size: size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            root: |packets: &Packets| &packets.focus,
        },
        client,
        target,
        |client, target, window, cx| cx.new(|cx| Packets::new(client, target, window, cx)),
        cx,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Log,
    Send,
}

struct Notice {
    text: SharedString,
    tone: Tone,
}

impl Notice {
    fn new(text: impl Into<SharedString>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Selection {
    anchor: u64,
    head: u64,
}

impl Selection {
    fn one(id: u64) -> Self {
        Self {
            anchor: id,
            head: id,
        }
    }

    fn single(self) -> Option<u64> {
        (self.anchor == self.head).then_some(self.anchor)
    }

    fn ids(self) -> RangeInclusive<u64> {
        self.anchor.min(self.head)..=self.anchor.max(self.head)
    }
}

pub(super) struct Packets {
    client: Followed,
    focus: FocusHandle,
    tab: ToolTarget,
    shown: Option<ShownTab>,
    log: Option<Entity<PacketLog>>,
    _log_changes: Option<Subscription>,
    page: Page,
    filter: Filter,
    visible: Visible,
    log_lines: Rc<LinesState>,
    send_scroll: ScrollHandle,
    selection: Option<Selection>,
    inspected: Option<(u64, SharedString)>,
    inspector_scroll: ScrollHandle,
    times: bool,
    search: Entity<Input>,
    composer: Entity<Input>,
    target: PacketTarget,
    notice: Option<Notice>,
    notices: Notices,
    sending: Option<Task<()>>,
    adding: Entity<Input>,
    add_problem: Option<PacketProblem>,
    editing: Option<usize>,
    queued: Option<usize>,
    delay: Entity<Input>,
    _subscriptions: Vec<Subscription>,
}

impl TabTool for Packets {
    fn binding(&mut self) -> TabBinding<'_> {
        TabBinding {
            client: &mut self.client,
            target: &mut self.tab,
            shown: &mut self.shown,
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let switched = shown_tab::refresh(
            self,
            |automation, cx| {
                vec![
                    watch_changes(automation.watch_capture(), cx),
                    watch_changes(automation.watch_spammer(), cx),
                    watch_changes(automation.watch_spammer_status(), cx),
                ]
            },
            cx,
        );
        if !switched {
            return;
        }
        self.sending = None;
        self.log = self
            .shown
            .as_ref()
            .and_then(|shown| shown.view.upgrade())
            .map(|view| view.read(cx).packets.clone());
        self._log_changes = self.log.as_ref().map(|log| {
            cx.observe(log, |this, log, cx| {
                if let Some((id, _)) = &this.inspected
                    && *id < log.read(cx).dropped()
                {
                    this.inspected = None;
                }
                cx.notify();
            })
        });
        self.visible = Visible::default();
        self.log_lines = Rc::default();
        self.send_scroll = ScrollHandle::new();
        self.selection = None;
        self.inspected = None;
        self.queued = None;
        self.notice = None;
        self.cancel_edit(cx);
        self.revert_delay(cx);
    }
}

impl Packets {
    fn new(
        client: Entity<Client>,
        tab: ToolTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            Input::new("Search packets", cx)
                .placeholder("Search")
                .search()
        });
        let composer = cx.new(|cx| Input::new("Packet", cx).placeholder(EXAMPLE));
        let adding = cx.new(|cx| Input::new("Packet to queue", cx).placeholder(EXAMPLE));
        let delay = cx.new(|cx| {
            Input::new("Milliseconds between packets", cx)
                .numeric(Numeric {
                    min: spammer::DELAY_MS.0 as i64,
                    max: spammer::DELAY_MS.1 as i64,
                    step: 100,
                })
                .max_length(5)
        });
        let subscriptions = vec![
            cx.subscribe(&search, |this, input, event, cx| {
                if let InputEvent::Changed = event {
                    this.filter.query = input.read(cx).text().to_owned();
                    this.log_lines.filter_changed();
                    cx.notify();
                }
            }),
            cx.subscribe(&composer, |this, input, event, cx| match event {
                InputEvent::Changed => {
                    input.update(cx, |input, cx| input.set_invalid(false, cx));
                    this.notice = None;
                    cx.notify();
                }
                InputEvent::Submitted => this.send_composed(cx),
            }),
            cx.subscribe(&adding, |this, _, event, cx| match event {
                InputEvent::Changed => this.clear_add_problem(cx),
                InputEvent::Submitted => this.add_typed(cx),
            }),
            cx.subscribe(&delay, |this, _, event, cx| {
                if let InputEvent::Submitted = event {
                    this.commit_delay(cx);
                }
            }),
            cx.on_blur(&delay.focus_handle(cx), window, |this, _, cx| {
                this.commit_delay(cx)
            }),
            cx.on_release(|this, cx| {
                for client in Client::clients(cx).iter().chain([&*this.client]) {
                    for view in client.read(cx).views() {
                        view.read(cx).automation.set_capture(false);
                    }
                }
            }),
        ];
        let mut packets = Self {
            client: Followed::new(client, cx),
            focus: cx.focus_handle(),
            tab,
            shown: None,
            log: None,
            _log_changes: None,
            page: Page::Log,
            filter: Filter::default(),
            visible: Visible::default(),
            log_lines: Rc::default(),
            send_scroll: ScrollHandle::new(),
            selection: None,
            inspected: None,
            inspector_scroll: ScrollHandle::new(),
            times: true,
            search,
            composer,
            target: PacketTarget::Server,
            notice: None,
            notices: Notices::default(),
            sending: None,
            adding,
            add_problem: None,
            editing: None,
            queued: None,
            delay,
            _subscriptions: subscriptions,
        };
        packets.show(cx);
        packets
    }

    fn automation(&self) -> Option<&Automation> {
        self.shown.as_ref().and_then(ShownTab::active_automation)
    }

    fn toggle_capture(&self) {
        if let Some(automation) = self.automation() {
            automation.set_capture(!automation.capturing());
        }
    }

    fn toggle_queue(&self) {
        if let Some(automation) = self.automation() {
            automation.update_spammer(|settings| {
                settings.enabled = !settings.enabled && !settings.packets.is_empty();
            });
        }
    }

    fn packet(&self, id: u64, cx: &App) -> Option<Packet> {
        match self.log.as_ref()?.read(cx).line(id)? {
            Line::Packet(packet) => Some(packet.clone()),
            Line::Lost { .. } => None,
        }
    }

    fn send(&mut self, target: PacketTarget, text: String, cx: &mut Context<Self>) {
        let Some(view) = self.shown.as_ref().and_then(ShownTab::player) else {
            return;
        };
        let reply = view.read(cx).request(|sent| Command::SendPacket {
            target,
            packet: text,
            sent,
        });
        self.notice = None;
        self.sending = Some(cx.spawn(async move |this, cx| {
            let notice = match reply.recv().await {
                Ok(Ok(Delivery::Sent)) => Notice::new("Sent", Tone::Accent),
                Ok(Ok(Delivery::NotInGame)) => Notice::new("Not in game", Tone::Warning),
                Ok(Ok(Delivery::Refused(problem))) => Notice::new(problem.message(), Tone::Danger),
                Ok(Err(error)) => Notice::new(error.to_string(), Tone::Danger),
                Err(_) => Notice::new("The tab closed", Tone::Danger),
            };
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(notice);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn typed(input: &Entity<Input>, cx: &App) -> String {
        input.read(cx).text().trim().to_owned()
    }

    fn send_composed(&mut self, cx: &mut Context<Self>) {
        let text = Self::typed(&self.composer, cx);
        match packet::check(self.target, &text) {
            Ok(()) => self.send(self.target, text, cx),
            Err(PacketProblem::Empty) => {}
            Err(problem) => {
                self.composer
                    .update(cx, |input, cx| input.set_invalid(true, cx));
                self.notice = Some(Notice::new(problem.message(), Tone::Danger));
                cx.notify();
            }
        }
    }

    fn queue_composed(&mut self, cx: &mut Context<Self>) {
        let text = Self::typed(&self.composer, cx);
        match packet::check(self.target, &text) {
            Ok(()) => self.queue(self.target, text, cx),
            Err(PacketProblem::Empty) => {}
            Err(problem) => {
                self.notice = Some(Notice::new(problem.message(), Tone::Danger));
                cx.notify();
            }
        }
    }

    fn compose(
        &mut self,
        target: PacketTarget,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.automation().is_none() {
            return;
        }
        self.target = target;
        self.page = Page::Log;
        self.composer
            .update(cx, |input, cx| input.set_text(text, cx));
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    fn queue(&mut self, target: PacketTarget, text: String, cx: &mut Context<Self>) {
        let Some(automation) = self.automation() else {
            return;
        };
        let mut added = false;
        let settings = automation.update_spammer(|settings| {
            if settings.packets.is_empty() {
                settings.target = target;
            }
            if settings.target == target {
                settings.packets.push(text);
                added = true;
            }
        });
        self.notice = Some(if added {
            Notice::new("Added to the queue", Tone::Accent)
        } else {
            Notice::new(
                format!(
                    "The queue sends to the {}, not the {}",
                    target_label(settings.target).to_lowercase(),
                    target_label(target).to_lowercase()
                ),
                Tone::Warning,
            )
        });
        cx.notify();
    }

    fn clear_add_problem(&mut self, cx: &mut Context<Self>) {
        self.add_problem = None;
        self.adding
            .update(cx, |input, cx| input.set_invalid(false, cx));
        cx.notify();
    }

    fn add_typed(&mut self, cx: &mut Context<Self>) {
        let Some(automation) = self.automation().cloned() else {
            return;
        };
        let text = Self::typed(&self.adding, cx);
        match packet::check(automation.spammer().target, &text) {
            Ok(()) => {}
            Err(PacketProblem::Empty) => return,
            Err(problem) => {
                self.adding
                    .update(cx, |input, cx| input.set_invalid(true, cx));
                self.add_problem = Some(problem);
                cx.notify();
                return;
            }
        }
        let editing = self.editing.take();
        automation.update_spammer(|settings| match editing {
            Some(index) if index < settings.packets.len() => settings.packets[index] = text,
            _ => settings.packets.push(text),
        });
        self.adding.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }

    fn edit_queued(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self
            .automation()
            .and_then(|automation| automation.spammer().packets.get(index).cloned())
        else {
            return;
        };
        self.editing = Some(index);
        self.queued = Some(index);
        self.adding.update(cx, |input, cx| input.set_text(text, cx));
        window.focus(&self.adding.focus_handle(cx), cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.adding.update(cx, |input, cx| input.set_text("", cx));
        self.clear_add_problem(cx);
    }

    fn remove_queued(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(automation) = self.automation() else {
            return;
        };
        let left = automation
            .update_spammer(|settings| {
                if index < settings.packets.len() {
                    settings.packets.remove(index);
                }
            })
            .packets
            .len();
        self.queued = (left > 0).then(|| index.min(left - 1));
        match self.editing {
            Some(editing) if editing == index => self.cancel_edit(cx),
            Some(editing) if editing > index => self.editing = Some(editing - 1),
            _ => {}
        }
        cx.notify();
    }

    fn clear_queue(&mut self, cx: &mut Context<Self>) {
        let Some(automation) = self.automation() else {
            return;
        };
        automation.update_spammer(|settings| {
            settings.packets.clear();
            settings.enabled = false;
        });
        self.queued = None;
        if self.editing.is_some() {
            self.cancel_edit(cx);
        }
        cx.notify();
    }

    fn move_queued(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let Some(automation) = self.automation() else {
            return;
        };
        automation.update_spammer(|settings| {
            if from < settings.packets.len() && to < settings.packets.len() {
                let moved = settings.packets.remove(from);
                settings.packets.insert(to, moved);
            }
        });
        self.queued = Some(to);
        self.editing = self.editing.map(|editing| moved_index(editing, from, to));
        cx.notify();
    }

    fn commit_delay(&mut self, cx: &mut Context<Self>) {
        if let (Some(delay), Some(automation)) =
            (parse_delay(self.delay.read(cx).text()), self.automation())
        {
            automation.update_spammer(|settings| settings.delay = delay);
        }
        self.revert_delay(cx);
    }

    fn saved_delay(&self) -> String {
        self.automation()
            .map(|automation| automation.spammer().delay.as_millis().to_string())
            .unwrap_or_default()
    }

    fn revert_delay(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved_delay();
        self.delay.update(cx, |input, cx| {
            if input.text() != saved {
                input.set_text(saved, cx);
            }
        });
    }

    fn clear_log(&mut self, cx: &mut Context<Self>) {
        if let Some(log) = &self.log {
            log.update(cx, |log, cx| {
                log.clear();
                cx.notify();
            });
        }
        self.log_lines = Rc::default();
        self.selection = None;
        cx.notify();
    }

    fn set_direction(&mut self, from: Option<Sender>, cx: &mut Context<Self>) {
        if self.filter.from == from {
            return;
        }
        self.filter.from = from;
        self.log_lines.filter_changed();
        self.search.update(cx, |input, cx| {
            input.set_placeholder(
                match from {
                    None => "Search",
                    Some(Sender::Client) => "Search outbound packets",
                    Some(Sender::Server) => "Search inbound packets",
                },
                cx,
            )
        });
        cx.notify();
    }

    fn copy(&self, rows: Range<usize>, cx: &App) {
        let Some(log) = &self.log else {
            return;
        };
        let log = log.read(cx);
        let lines: Vec<_> = rows
            .filter_map(|index| log.line(self.visible.id(index)?))
            .map(|line| copied(line, self.times))
            .collect();
        if !lines.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        }
    }

    fn export(&mut self, window: &Window, cx: &mut Context<Self>) {
        let text = self.log.as_ref().map_or_else(String::new, |log| {
            log.read(cx)
                .lines()
                .map(|line| copied(line, true))
                .collect::<Vec<_>>()
                .join("\n")
        });
        let chosen = file_panel::save("packets.txt", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else {
                return;
            };
            let Err(error) = cx
                .background_spawn(async move { std::fs::write(&path, text) })
                .await
            else {
                return;
            };
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.save_failed(&error, window, cx);
                });
            });
        })
        .detach();
    }

    fn save_failed(&self, error: &std::io::Error, window: &mut Window, cx: &mut Context<Self>) {
        let toast = Toast::new("Couldn't save packets")
            .tone(Tone::Danger)
            .body(error.to_string());
        self.notices.show(None, toast, window, cx);
        cx.notify();
    }

    fn packet_actions(&self, this: &WeakEntity<Self>, packet: &Packet) -> Vec<MenuItem> {
        if self.automation().is_none() {
            return Vec::new();
        }
        let (target, replay) = replay(packet);
        let mut items = vec![
            MenuItem::action(
                match target {
                    PacketTarget::Server => "Send again",
                    PacketTarget::Client => "Send to client",
                },
                {
                    let this = this.clone();
                    let replay = replay.clone();
                    move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.send(target, replay.clone(), cx));
                    }
                },
            ),
            MenuItem::action("Edit and send…", {
                let this = this.clone();
                let replay = replay.clone();
                move |window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.compose(target, replay.clone(), window, cx)
                    });
                }
            }),
        ];
        if packet.from == Sender::Client {
            let this = this.clone();
            items.push(MenuItem::action("Add to queue", move |_, cx| {
                let _ = this.update(cx, |this, cx| this.queue(target, replay.clone(), cx));
            }));
        }
        items
    }

    fn line_menu(&self, this: WeakEntity<Self>, index: usize, cx: &App) -> Vec<MenuItem> {
        let copy = MenuItem::action("Copy", {
            let this = this.clone();
            move |_, cx| {
                if let Some(this) = this.upgrade() {
                    let this = this.read(cx);
                    this.copy(this.selected_rows(), cx);
                }
            }
        });
        if self
            .selection
            .is_some_and(|selection| selection.single().is_none())
        {
            return vec![copy];
        }
        let Some(packet) = self.visible.id(index).and_then(|id| self.packet(id, cx)) else {
            return Vec::new();
        };
        let mut items = vec![copy];
        items.extend(self.packet_actions(&this, &packet));
        let (label, from) = match self.filter.from {
            Some(_) => ("Show all packets", None),
            None => match packet.from {
                Sender::Client => ("Show only outbound", Some(Sender::Client)),
                Sender::Server => ("Show only inbound", Some(Sender::Server)),
            },
        };
        items.push(MenuItem::separator());
        items.push(MenuItem::action(label, move |_, cx| {
            let _ = this.update(cx, |this, cx| this.set_direction(from, cx));
        }));
        items
    }

    fn log_menu(&self, logged: bool, cx: &mut Context<Self>) -> DropdownMenu {
        let this = cx.weak_entity();
        let from = self.filter.from;
        let times = self.times;
        DropdownMenu::new("log-menu")
            .trigger(
                Button::icon("log-menu-trigger", Icon::Ellipsis, "Log options")
                    .variant(Variant::Ghost)
                    .pressed(from.is_some())
                    .hide_tooltip(),
            )
            .align(Align::End)
            .items(move |_, _| {
                let mut items = vec![MenuItem::header("Show")];
                items.extend(
                    [
                        ("All packets", None),
                        ("Outbound", Some(Sender::Client)),
                        ("Inbound", Some(Sender::Server)),
                    ]
                    .map(|(label, choice)| {
                        let this = this.clone();
                        MenuItem::radio(label, from == choice, move |_, cx| {
                            let _ = this.update(cx, |this, cx| this.set_direction(choice, cx));
                        })
                    }),
                );
                items.push(MenuItem::separator());
                items.push(
                    MenuItem::action("Show times", {
                        let this = this.clone();
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.times = !this.times;
                                cx.notify();
                            });
                        }
                    })
                    .checked(times),
                );
                items.push(MenuItem::separator());
                items.push(
                    MenuItem::action("Export packets…", {
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |this, cx| this.export(window, cx));
                        }
                    })
                    .disabled(!logged),
                );
                items
            })
    }

    fn log_page(
        &mut self,
        theme: &Theme,
        automation: &Automation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(log) = self.log.clone() else {
            return div();
        };
        self.visible.refresh(log.read(cx), &self.filter);
        let capturing = automation.capturing();
        let empty = log.read(cx).len() == 0;
        let capture = {
            let label = if capturing {
                "Stop capture"
            } else {
                "Start capture"
            };
            Button::new("capture", label)
                .variant(if capturing {
                    Variant::Ghost
                } else {
                    Variant::Secondary
                })
                .child(steady(label, &["Start capture", "Stop capture"]))
                .disabled(self.automation().is_none())
                .on_click(cx.listener(|this, _, _, _| this.toggle_capture()))
        };
        let toolbar = theme
            .toolbar()
            .child(
                div()
                    .w(SEARCH_WIDTH)
                    .min_w(SEARCH_MIN_WIDTH)
                    .child(self.search.clone()),
            )
            .child(div().flex_1())
            .child(capture)
            .child(
                Button::new("copy-lines", "Copy")
                    .variant(Variant::Ghost)
                    .disabled(self.visible.len() == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(0..this.visible.len(), cx))),
            )
            .child(
                Button::new("clear-lines", "Clear")
                    .variant(Variant::Ghost)
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| this.clear_log(cx))),
            )
            .child(self.log_menu(!empty, cx));
        let drag = LogDrag::for_log(("packets", log.entity_id()), window, cx);
        let lines = self.lines(empty, capturing, drag.clone(), cx);
        let side = window.viewport_size().width >= theme.layout.split_packets;
        let first = log.read(cx).dropped();
        let single = self
            .selection
            .and_then(Selection::single)
            .filter(|&id| id >= first);
        if !drag.active() && self.inspected.as_ref().map(|(id, _)| *id) != single {
            self.inspected = single.map(|id| {
                let text = self.packet(id, cx).map(|packet| readable(&packet.text));
                (id, text.unwrap_or_default())
            });
            self.inspector_scroll = ScrollHandle::new();
        }
        let panel = self.inspected.as_ref().and_then(|(id, text)| {
            let packet = self.packet(*id, cx)?;
            Some(self.packet_panel(theme, &packet, text.clone(), side, cx))
        });
        let trace = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(lines));
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .when(side, |body| body.flex_row())
                    .when(!side, |body| body.flex_col())
                    .flex_1()
                    .min_h_0()
                    .child(trace)
                    .children(panel),
            )
            .when(self.automation().is_some(), |body| {
                body.child(self.composer_bar(theme, cx))
            })
    }

    fn lines(
        &self,
        empty: bool,
        capturing: bool,
        drag: Rc<LogDrag>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.visible.len() == 0 {
            drag.end();
            let (title, body) = match (empty, capturing) {
                (true, _) if self.automation().is_none() => {
                    ("Player stopped", "No packets were captured.")
                }
                (true, false) => (
                    "Capture is off",
                    "Start capture to record this tab's packets.",
                ),
                (true, true) => ("Waiting for packets", "Packets show here as they're sent."),
                (false, _) => ("No packets match", "Change the search or show all packets."),
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Empty::new(title, body))
                .into_any_element();
        }
        let times = self.times;
        let head = self
            .selection
            .and_then(|selection| self.visible.index_of(selection.head));
        let single = self
            .selection
            .and_then(Selection::single)
            .and_then(|id| self.visible.index_of(id));
        let rows = cx.weak_entity();
        let menus = cx.weak_entity();
        let picks = cx.weak_entity();
        let copies = cx.weak_entity();
        let opens = cx.weak_entity();
        PacketLines::new(
            self.log_lines.clone(),
            drag,
            self.visible.len(),
            move |index, cx| {
                rows.upgrade()
                    .and_then(|this| {
                        let this = this.read(cx);
                        let id = this.visible.id(index)?;
                        let log = this.log.as_ref()?.read(cx);
                        Some(row(log.line(id)?, times))
                    })
                    .unwrap_or_else(|| Row {
                        line: LogLine {
                            time: None,
                            tag: None,
                            level: LogLevel::Info,
                            text: SharedString::default(),
                        },
                        actions: false,
                    })
            },
            move |index, cx| {
                menus
                    .upgrade()
                    .map(|this| this.read(cx).line_menu(menus.clone(), index, cx))
                    .unwrap_or_default()
            },
            move |pick, _, cx| {
                let _ = picks.update(cx, |this, cx| {
                    this.pick(pick, cx);
                    cx.notify();
                });
            },
        )
        .dropped(self.visible.dropped())
        .selected(self.selected_rows(), head, single)
        .on_copy(move |cx| {
            if let Some(this) = copies.upgrade() {
                let this = this.read(cx);
                this.copy(this.selected_rows(), cx);
            }
        })
        .on_activate(move |index, window, cx| {
            let _ = opens.update(cx, |this, cx| {
                if let Some(packet) = this.visible.id(index).and_then(|id| this.packet(id, cx)) {
                    let (target, text) = replay(&packet);
                    this.compose(target, text, window, cx);
                }
            });
        })
        .into_any_element()
    }

    fn pick(&mut self, pick: Pick, cx: &App) {
        let first = self.log.as_ref().map_or(0, |log| log.read(cx).dropped());
        let visible = &self.visible;
        self.selection = match pick {
            Pick::Row(index) => visible.id(index).map(Selection::one),
            Pick::Extend(index) => visible.id(index).map(|head| Selection {
                anchor: self
                    .selection
                    .filter(|selection| *selection.ids().end() >= first)
                    .map_or(head, |selection| selection.anchor),
                head,
            }),
            Pick::All => visible
                .id(0)
                .zip(visible.id(visible.len().saturating_sub(1)))
                .map(|(anchor, head)| Selection { anchor, head }),
        };
    }

    fn selected_rows(&self) -> Range<usize> {
        self.selection
            .map_or(0..0, |selection| self.visible.rows(selection.ids()))
    }

    fn packet_panel(
        &self,
        theme: &Theme,
        packet: &Packet,
        text: SharedString,
        side: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = theme.layout;
        let typography = theme.typography;
        let direction = match packet.from {
            Sender::Client => "Outbound",
            Sender::Server => "Inbound",
        };
        let copy = packet.text.clone();
        let this = cx.weak_entity();
        let menu_packet = packet.clone();
        let header = theme
            .toolbar()
            .child(div().flex_none().text_title(typography).child(direction))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_features(tabular())
                    .text_color(theme.muted_foreground)
                    .child(clock::time(packet.at.into())),
            )
            .child(
                Button::new("copy-packet", "Copy")
                    .size(Size::Small)
                    .variant(Variant::Ghost)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                    }),
            )
            .child(
                DropdownMenu::new("packet-menu")
                    .trigger(
                        Button::icon("packet-menu-trigger", Icon::Ellipsis, "Packet actions")
                            .size(Size::Small)
                            .variant(Variant::Ghost)
                            .hide_tooltip(),
                    )
                    .disabled(self.automation().is_none())
                    .align(Align::End)
                    .items(move |_, cx| {
                        this.upgrade()
                            .map(|packets| packets.read(cx).packet_actions(&this, &menu_packet))
                            .unwrap_or_default()
                    }),
            )
            .child(
                Button::icon("close-packet", Icon::X, "Close")
                    .size(Size::Small)
                    .variant(Variant::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selection = None;
                        cx.notify();
                    })),
            );
        v_flex()
            .flex_none()
            .min_h_0()
            .bg(theme.background)
            .border_color(theme.border)
            .map(|panel| {
                if side {
                    panel.w(theme.layout.inspector).border_l_1()
                } else {
                    panel.h(relative(0.4)).border_t_1()
                }
            })
            .child(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("packet-text")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.inspector_scroll)
                            .px(layout.space(3.0))
                            .py(layout.space(2.0))
                            .font_family(theme.mono_family.clone())
                            .text_size(typography.mono)
                            .line_height(px(17.0))
                            .child(text),
                    )
                    .child(
                        Scrollbar::new("packet-text-scrollbar", self.inspector_scroll.clone())
                            .persistent(),
                    ),
            )
    }

    fn composer_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this = cx.weak_entity();
        let empty = Self::typed(&self.composer, cx).is_empty();
        let target = target_select("send-target", self.target).on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.target = TARGETS[index];
                this.notice = None;
                this.composer
                    .update(cx, |input, cx| input.set_invalid(false, cx));
                cx.notify();
            });
        });
        composer(
            theme,
            div().child(self.composer.clone()),
            h_flex().child(
                Button::new("send-packet", "Send")
                    .variant(Variant::Primary)
                    .child(steady("Send", COMMITS))
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| this.send_composed(cx))),
            ),
            target,
            self.notice
                .as_ref()
                .map(|notice| (notice.text.clone(), tone_text(theme, notice.tone))),
            h_flex().child(
                Button::new("queue-packet", "Add to queue")
                    .size(Size::Small)
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| this.queue_composed(cx))),
            ),
        )
    }

    fn send_page(&mut self, theme: &Theme, automation: &Automation, cx: &mut Context<Self>) -> Div {
        let settings = automation.spammer();
        let toolbar = self.queue_toolbar(theme, automation, &settings, cx);
        let bar = self.queue_bar(theme, settings.target, cx);
        let list = if settings.packets.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Empty::new(
                    "No packets queued",
                    "Add a packet below, or right-click an outbound packet in the log.",
                ))
                .into_any_element()
        } else {
            self.queued_list(theme, settings.packets, cx)
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(list))
            .child(bar)
    }

    fn queue_toolbar(
        &self,
        theme: &Theme,
        automation: &Automation,
        settings: &spammer::Settings,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = queue_status(settings, automation.spammer_status(), theme);
        let delay = h_flex()
            .flex_none()
            .gap(theme.space(1.5))
            .child(div().w(DELAY_WIDTH).child(self.delay.clone()))
            .child(div().text_color(theme.muted_foreground).child("ms"))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.revert_delay(cx);
                }
            }));
        let enabled = settings.enabled;
        let run_label = if enabled { "Stop queue" } else { "Start queue" };
        theme
            .toolbar()
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child("Every"),
            )
            .child(delay)
            .child(h_flex().flex_1().min_w_0().justify_end().when_some(
                status,
                |slot, (status, color)| {
                    slot.child(
                        status_text("queue-status", status)
                            .min_w_0()
                            .truncate()
                            .text_caption(theme.typography)
                            .font_features(tabular())
                            .text_color(color),
                    )
                },
            ))
            .child(
                Button::new("send-queue", run_label)
                    .variant(if enabled {
                        Variant::Secondary
                    } else {
                        Variant::Primary
                    })
                    .child(steady(run_label, &["Start queue", "Stop queue"]))
                    .disabled(settings.packets.is_empty() && !enabled)
                    .on_click(cx.listener(|this, _, _, _| this.toggle_queue())),
            )
            .child(
                Button::new("queue-clear", "Clear")
                    .variant(Variant::Ghost)
                    .disabled(settings.packets.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.clear_queue(cx))),
            )
    }

    fn queued_list(
        &self,
        theme: &Theme,
        packets: Vec<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let typography = theme.typography;
        let packets: Rc<[String]> = packets.into();
        let (queued, editing) = (self.queued, self.editing);
        let quiet = theme.muted_foreground;
        let accent = theme.foreground;
        let mono = theme.mono_family.clone();
        let this = cx.weak_entity();
        let rows = {
            let this = this.clone();
            let packets = packets.clone();
            move |index: usize| {
                let item = ListItem::new(packets[index].clone())
                    .start_slot(
                        div()
                            .min_w(px(14.0))
                            .text_caption(typography)
                            .text_color(quiet)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(mono.clone())
                            .text_size(typography.mono)
                            .child(packets[index].clone()),
                    );
                if editing == Some(index) {
                    item.end_slot(div().text_color(accent).child("Editing"))
                } else if queued == Some(index) {
                    item.end_slot(row_actions(layout, &this, index))
                } else {
                    item
                }
            }
        };
        let picks = this.clone();
        let opens = this.clone();
        let moves = this.clone();
        let removes = this;
        div()
            .size_full()
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "backspace" | "delete") {
                    let _ = removes.update(cx, |this, cx| {
                        if let Some(index) = this.queued {
                            this.remove_queued(index, cx);
                        }
                    });
                }
            })
            .child(
                List::new("queued-packets", "Queued packets", packets.len(), rows)
                    .fill()
                    .flush()
                    .track_scroll(&self.send_scroll)
                    .selected(queued)
                    .on_select(move |index, _, cx| {
                        let _ = picks.update(cx, |this, cx| {
                            this.queued = Some(index);
                            cx.notify();
                        });
                    })
                    .on_activate(move |index, window, cx| {
                        let _ = opens.update(cx, |this, cx| this.edit_queued(index, window, cx));
                    })
                    .on_reorder(move |from, to, _, cx| {
                        let _ = moves.update(cx, |this, cx| this.move_queued(from, to, cx));
                    }),
            )
            .into_any_element()
    }

    fn queue_bar(&self, theme: &Theme, queue_target: PacketTarget, cx: &mut Context<Self>) -> Div {
        let empty = Self::typed(&self.adding, cx).is_empty();
        let field = div().child(self.adding.clone()).on_key_down(cx.listener(
            |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.editing.is_some() {
                    this.cancel_edit(cx);
                }
            },
        ));
        let editing = self.editing.is_some();
        let (id, label, variant) = if editing {
            ("queue-save", "Save", Variant::Primary)
        } else {
            ("queue-add", "Add", Variant::Secondary)
        };
        let commit = h_flex().child(
            Button::new(id, label)
                .variant(variant)
                .child(steady(label, COMMITS))
                .disabled(empty)
                .on_click(cx.listener(|this, _, _, cx| this.add_typed(cx))),
        );
        let actions = h_flex().when(editing, |actions| {
            actions.child(
                Button::new("queue-cancel", "Cancel")
                    .size(Size::Small)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))),
            )
        });
        let note = self
            .add_problem
            .map(|problem| (problem.message().into(), theme.destructive));
        let this = cx.weak_entity();
        let target = target_select("queue-target", queue_target).on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if queue_target != TARGETS[index]
                    && let Some(automation) = this.automation()
                {
                    automation.update_spammer(|settings| settings.target = TARGETS[index]);
                    this.clear_add_problem(cx);
                }
            });
        });
        composer(theme, field, commit, target, note, actions)
    }
}

fn row_actions(layout: mira_ui::theme::Layout, this: &WeakEntity<Packets>, index: usize) -> Div {
    let edits = this.clone();
    let removes = this.clone();
    h_flex()
        .my(px(-1.0))
        .gap(layout.space(0.5))
        .child(
            Button::new(("edit-queued", index), "Edit")
                .size(Size::XSmall)
                .variant(Variant::Ghost)
                .on_click(move |_, window, cx| {
                    let _ = edits.update(cx, |this, cx| this.edit_queued(index, window, cx));
                }),
        )
        .child(
            Button::new(("remove-queued", index), "Remove")
                .size(Size::XSmall)
                .variant(Variant::Ghost)
                .on_click(move |_, _, cx| {
                    let _ = removes.update(cx, |this, cx| this.remove_queued(index, cx));
                }),
        )
}

fn composer(
    theme: &Theme,
    field: Div,
    commit: Div,
    target: Select,
    note: Option<(SharedString, Hsla)>,
    actions: Div,
) -> Div {
    let layout = theme.layout;
    let (note, color) = note.unwrap_or_else(|| (PLACEHOLDERS.into(), theme.muted_foreground));
    theme
        .footer()
        .flex_col()
        .items_stretch()
        .child(
            h_flex()
                .gap(layout.space(2.0))
                .child(field.flex_1().min_w_0())
                .child(commit.flex_none()),
        )
        .child(
            h_flex()
                .gap(layout.space(2.0))
                .child(target.small())
                .child(
                    status_text("packet-status", note)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_caption(theme.typography)
                        .text_color(color),
                )
                .child(actions.flex_none()),
        )
}

fn target_select(id: &'static str, target: PacketTarget) -> Select {
    Select::new(
        id,
        "Send to",
        TARGETS.map(target_label),
        TARGETS.iter().position(|choice| *choice == target),
    )
    .width(TARGET_WIDTH)
}

fn steady(label: &'static str, labels: &[&'static str]) -> Div {
    v_flex().items_center().child(label).children(
        labels
            .iter()
            .map(|other| div().h_0().invisible().child(*other)),
    )
}

fn tone_text(theme: &Theme, tone: Tone) -> Hsla {
    theme.tone(tone).2
}

fn moved_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}

fn replay(packet: &Packet) -> (PacketTarget, String) {
    match packet.from {
        Sender::Client => (
            PacketTarget::Server,
            packet::with_room_placeholder(&packet.text),
        ),
        Sender::Server => (PacketTarget::Client, packet.text.to_string()),
    }
}

fn readable(text: &SharedString) -> SharedString {
    if !text.starts_with('{') {
        return text.clone();
    }
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|json| serde_json::to_string_pretty(&json).ok())
        .map_or_else(|| text.clone(), SharedString::from)
}

fn target_label(target: PacketTarget) -> &'static str {
    match target {
        PacketTarget::Server => "Server",
        PacketTarget::Client => "Client",
    }
}

fn parse_delay(text: &str) -> Option<Duration> {
    let ms: u64 = text.trim().parse().ok()?;
    Some(Duration::from_millis(
        ms.clamp(spammer::DELAY_MS.0, spammer::DELAY_MS.1),
    ))
}

fn queue_status(
    settings: &spammer::Settings,
    status: SpammerStatus,
    theme: &Theme,
) -> Option<(SharedString, Hsla)> {
    let (text, tone): (SharedString, Tone) = match status {
        SpammerStatus::Failed(reason) => (format!("Stopped: {reason}").into(), Tone::Danger),
        _ if !settings.enabled => return None,
        SpammerStatus::Sent { index, count } => (
            format!("Sent {} of {count}", index + 1).into(),
            Tone::Accent,
        ),
        SpammerStatus::NotInGame => ("Not in game".into(), Tone::Warning),
        SpammerStatus::Idle if settings.packets.is_empty() => {
            ("Nothing to send".into(), Tone::Warning)
        }
        SpammerStatus::Idle => ("Starting".into(), Tone::Neutral),
    };
    Some((text, tone_text(theme, tone)))
}

fn tag(from: Sender) -> &'static str {
    match from {
        Sender::Client => "out",
        Sender::Server => "in ",
    }
}

fn copied(line: &Line, times: bool) -> String {
    let (at, tag, text) = match line {
        Line::Packet(packet) => (packet.at, tag(packet.from), packet.text.as_str()),
        Line::Lost { at } => (*at, "lost", LOST),
    };
    if times {
        format!("{}  {tag:<4}  {text}", clock::time(at.into()))
    } else {
        format!("{tag:<4}  {text}")
    }
}

const LOST: &str = "Packets were dropped here because the log fell behind";

fn row(line: &Line, times: bool) -> Row {
    let (at, tag, level, text) = match line {
        Line::Packet(packet) => (
            packet.at,
            Some(tag(packet.from)),
            LogLevel::Info,
            packet.preview.clone(),
        ),
        Line::Lost { at } => (*at, None, LogLevel::Warn, LOST.into()),
    };
    Row {
        line: LogLine {
            time: times.then(|| clock::aligned_time(at.into()).into()),
            tag: tag.map(SharedString::new_static),
            level,
            text,
        },
        actions: matches!(line, Line::Packet(_)),
    }
}

impl Render for Packets {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let automation = self.shown.as_ref().map(|shown| shown.automation.clone());
        let pages = automation.as_ref().map(|automation| {
            let labels = [
                ("Log", 0),
                ("Send", automation.watch_spammer().borrow().packets.len()),
            ];
            let this = cx.weak_entity();
            Tabs::new("packets-pages", "Pages", labels.len(), move |index| {
                let (name, count) = labels[index];
                let tab = Tab::new(name);
                if count == 0 {
                    tab
                } else {
                    tab.end_slot(Badge::new(count.to_string()))
                }
            })
            .line()
            .selected(self.page as usize)
            .on_select(move |index, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.page = [Page::Log, Page::Send][index];
                    cx.notify();
                });
            })
        });
        let header = self.header("Packets", window, cx).children(pages);
        let body = match (&automation, self.page) {
            (Some(automation), Page::Log) => self.log_page(&theme, automation, window, cx),
            (Some(automation), Page::Send) if self.automation().is_some() => {
                self.send_page(&theme, automation, cx)
            }
            _ => shown_tab::unavailable(
                self.shown.as_ref(),
                "Open a tab to log and send its packets.",
            ),
        };
        let this = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(&theme)
            .key_context(FOCUS_SCOPE)
            .id("packets")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseSession, window, _| window.remove_window()))
            .on_action(cx.listener(Self::toggle_tab_menu))
            .when(automation.is_some() && self.log.is_some(), |root| {
                root.on_action(Find::route(move |cx| {
                    this.update(cx, |this, cx| {
                        if this.page != Page::Log {
                            this.page = Page::Log;
                            cx.notify();
                        }
                        this.search.clone()
                    })
                    .ok()
                }))
            })
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(header)
            .child(body)
            .children(self.notices.layer(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::windows::PlayerView;

    fn open(cx: &mut TestAppContext) -> (Entity<Packets>, Automation, &mut VisualTestContext) {
        let folder = crate::test_support::scratch("packets");
        cx.update(mira_ui::init);
        let automation = Automation::default();
        automation.update_spammer(|settings| {
            settings.packets = vec!["%xt%zm%a%{room}%".into(), "%xt%zm%b%{room}%".into()];
        });
        let shown = automation.clone();
        let (packets, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let client = Client::empty_for_tests(&folder, cx);
            let mut packets = Packets::new(client, ToolTarget::Selected, window, cx);
            packets.shown = Some(ShownTab::fake("Alt 1", shown));
            packets.page = Page::Send;
            packets.revert_delay(cx);
            packets
        });
        cx.run_until_parked();
        (packets, automation, cx)
    }

    #[gpui::test]
    fn player_failure_preserves_the_log_and_prevents_restarting_capture_or_the_queue(
        cx: &mut TestAppContext,
    ) {
        use crate::bridge::{Drained, Event};
        let (packets, _, cx) = open(cx);
        cx.simulate_accessibility_activation();
        let has_composer = |cx: &mut VisualTestContext| {
            let tree: serde_json::Value = serde_json::from_str(
                &cx.update(|window, _| window.debug_a11y_tree_json())
                    .unwrap(),
            )
            .unwrap();
            tree["nodes"]
                .as_object()
                .unwrap()
                .values()
                .any(|node| node["aria"]["label"] == "Add to queue")
        };
        let (outbox, inbox) = crate::automation::packets::pending();
        let capture = |text: &str| {
            outbox.send(
                &Drained {
                    events: vec![Event::SmartFoxDebug {
                        line: format!("[ RECEIVED ]: {text}"),
                    }],
                    lagged: false,
                },
                SystemTime::UNIX_EPOCH,
            );
        };
        let tab = cx.update(|window, cx| {
            let tab = cx.new(|cx| PlayerView::detached(window, cx));
            tab.update(cx, |tab, cx| {
                tab.packets = cx.new(|cx| PacketLog::new(inbox, tab.session.exit().clone(), cx))
            });
            tab.read(cx)
                .automation
                .update_spammer(|settings| settings.packets.push("test".into()));
            packets.update(cx, |packets, cx| {
                packets
                    .client
                    .update(cx, |client, cx| client.hold(tab.clone(), window, cx));
                packets.show(cx);
                packets.compose(PacketTarget::Server, "%xt%zm%a%{room}%".into(), window, cx);
                packets.toggle_capture();
                packets.toggle_queue();
            });
            tab
        });
        capture("shown");
        cx.run_until_parked();
        assert!(has_composer(cx));
        tab.update(cx, |tab, _| {
            assert!(tab.automation.capturing());
            assert!(tab.automation.spammer().enabled);
            capture("buffered");
            tab.session.exit().fail("Player stopped");
        });
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        packets.read_with(cx, |packets, cx| {
            assert_eq!(packets.log.as_ref().unwrap().read(cx).len(), 1);
            assert_eq!(packets.packet(0, cx).unwrap().text, "shown");
        });
        tab.update(cx, |tab, cx| tab.player_failed("Player stopped".into(), cx));
        cx.run_until_parked();
        assert!(!has_composer(cx));
        packets.update(cx, |packets, cx| {
            assert_eq!(packets.log.as_ref().unwrap().read(cx).len(), 1);
            assert_eq!(packets.packet(0, cx).unwrap().text, "shown");
            packets.toggle_capture();
            packets.toggle_queue();
            let automation = &tab.read(cx).automation;
            assert!(!automation.capturing());
            assert!(!automation.spammer().enabled);
        });
    }

    #[test]
    fn snapshot_toast_captures() {
        use crate::windows::toast_captures::{self, Raise};
        let dir = crate::test_support::scratch("packets-toasts");
        toast_captures::shoot(
            "packets",
            size(px(WIDTH), px(HEIGHT)),
            |raised, window, cx| {
                let client = Client::empty_for_tests(&dir, cx);
                cx.new(|cx| {
                    let mut packets = Packets::new(client, ToolTarget::Selected, window, cx);
                    packets.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
                    packets.log = Some(cx.new(|_| PacketLog::default()));
                    for raise in raised {
                        let Raise::Export { os_error } = raise else {
                            panic!("Packets never raises {raise:?}");
                        };
                        let error = std::io::Error::from_raw_os_error(*os_error);
                        packets.save_failed(&error, window, cx);
                    }
                    packets
                })
            },
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn snapshot_log_and_send_at_opening_and_minimum_size() {
        use crate::automation::packets::Captured;
        let dir = crate::test_support::scratch("packets-layout");
        let traffic = [
            (Sender::Client, "%xt%zm%moveToCell%84251%Enter%Spawn%"),
            (
                Sender::Server,
                r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"uotls","unm":"artix","o":{"sp":8,"tx":412,"ty":306}}}}"#,
            ),
            (Sender::Server, "%xt%server%-1%Battleon is busy right now.%"),
            (Sender::Client, "%xt%zm%gar%84251%aa>m:3%wvz%"),
            (
                Sender::Server,
                r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":[{"intHP":0,"intState":0,"MonMapID":"3"}]}}}"#,
            ),
            (Sender::Client, "%xt%zm%getQuests%84251%4567%"),
        ];
        let log_menu = (MIN_WIDTH - 26.0, 58.0);
        let target = (60.0, HEIGHT - 18.0);
        for (name, page, capturing, (w, h), click) in [
            ("packets-log", Page::Log, true, (WIDTH, HEIGHT), None),
            ("packets-log-range", Page::Log, true, (WIDTH, HEIGHT), None),
            (
                "packets-log-min",
                Page::Log,
                true,
                (MIN_WIDTH, MIN_HEIGHT),
                None,
            ),
            (
                "packets-log-menu-min",
                Page::Log,
                true,
                (MIN_WIDTH, MIN_HEIGHT),
                Some(log_menu),
            ),
            ("packets-log-off", Page::Log, false, (WIDTH, HEIGHT), None),
            (
                "packets-log-target",
                Page::Log,
                false,
                (WIDTH, HEIGHT),
                Some(target),
            ),
            ("packets-send", Page::Send, true, (WIDTH, HEIGHT), None),
            (
                "packets-send-editing",
                Page::Send,
                true,
                (WIDTH, HEIGHT),
                None,
            ),
            (
                "packets-send-min",
                Page::Send,
                true,
                (MIN_WIDTH, MIN_HEIGHT),
                None,
            ),
            (
                "packets-send-empty",
                Page::Send,
                false,
                (WIDTH, HEIGHT),
                None,
            ),
        ] {
            let build = |window: &mut Window, cx: &mut App| {
                let client = Client::empty_for_tests(&dir, cx);
                cx.new(|cx| {
                    let mut packets = Packets::new(client, ToolTarget::Selected, window, cx);
                    let automation = Automation::default();
                    automation.set_capture(capturing);
                    let mut log = PacketLog::default();
                    if capturing {
                        automation.update_spammer(|settings| {
                            settings.packets = vec![
                                "%xt%zm%gar%{room}%aa>m:3%wvz%".into(),
                                "%xt%zm%getQuests%{room}%4567%".into(),
                                "%xt%zm%acceptQuest%{room}%4567%".into(),
                            ];
                            settings.delay = Duration::from_millis(spammer::DELAY_MS.1);
                            settings.enabled = name == "packets-send";
                        });
                        let mut lines: Vec<_> = traffic
                            .iter()
                            .cycle()
                            .take(14)
                            .map(|&(from, text)| Captured::Packet {
                                at: SystemTime::UNIX_EPOCH,
                                from,
                                text: text.into(),
                            })
                            .collect();
                        lines.insert(
                            9,
                            Captured::Lost {
                                at: SystemTime::UNIX_EPOCH,
                            },
                        );
                        log.extend(lines);
                        packets.selection = Some(if name == "packets-log-range" {
                            Selection { anchor: 1, head: 4 }
                        } else {
                            Selection::one(1)
                        });
                        packets.queued = Some(1);
                    }
                    packets.shown = Some(ShownTab::fake("Battleon", automation));
                    packets.log = Some(cx.new(|_| log));
                    packets.page = page;
                    packets.revert_delay(cx);
                    if name == "packets-send-editing" {
                        packets.editing = Some(1);
                        packets.adding.update(cx, |input, cx| {
                            input.set_text("%xt%zm%getQuests%{room}%4567%", cx)
                        });
                    }
                    packets
                })
            };
            let interact = |cx: &mut gpui::HeadlessAppContext, window: gpui::AnyWindowHandle| {
                if let Some((x, y)) = click {
                    mira_ui::click(cx, window, gpui::MouseButton::Left, x, y);
                }
            };
            mira_ui::snapshot_with(name, size(px(w), px(h)), build, interact);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn press(cx: &mut VisualTestContext, keys: &str) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }

    fn text(input: &Entity<Input>, cx: &mut VisualTestContext) -> String {
        input.read_with(cx, |input, _| input.text().to_owned())
    }

    #[gpui::test]
    fn only_arrivals_since_the_last_filter_or_clear_count_as_new(cx: &mut TestAppContext) {
        use crate::automation::packets::Captured;
        use gpui::{ScrollDelta, ScrollEvent, point};
        let (packets, _, cx) = open(cx);
        cx.simulate_accessibility_activation();
        let batch = |count| {
            (0..count)
                .map(|i| Captured::Packet {
                    at: SystemTime::UNIX_EPOCH,
                    from: if i % 2 == 0 {
                        Sender::Server
                    } else {
                        Sender::Client
                    },
                    text: format!("packet {i}"),
                })
                .collect::<Vec<_>>()
        };
        let log = packets.update(cx, |packets, cx| {
            let mut log = PacketLog::default();
            log.extend(batch(200));
            let log = cx.new(|_| log);
            packets.log = Some(log.clone());
            packets.page = Page::Log;
            cx.notify();
            log
        });
        cx.run_until_parked();
        let row = cx.debug_bounds("line-198").unwrap();
        cx.simulate_event(ScrollEvent {
            position: row.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(10000.))),
            ..Default::default()
        });
        cx.run_until_parked();
        let tree = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, _| window.debug_a11y_tree_json().unwrap())
        };
        for from in [Some(Sender::Server), None] {
            packets.update(cx, |packets, cx| packets.set_direction(from, cx));
            assert!(tree(cx).contains("Jump to latest"));
        }
        packets.update(cx, |_, cx| {
            log.update(cx, |log, _| log.extend(batch(2)));
            cx.notify();
        });
        assert!(tree(cx).contains("2 new packets"));
        packets.update(cx, |packets, cx| {
            packets.clear_log(cx);
            log.update(cx, |log, _| log.extend(batch(1)));
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("line-0").is_some());
        assert!(cx.debug_bounds("log-jump").is_none());
    }

    #[gpui::test]
    fn evicting_a_packet_releases_its_inspector_while_sending(cx: &mut TestAppContext) {
        use crate::automation::packets::{Captured, MAX_LINES};
        let (packets, _, cx) = open(cx);
        let log = cx.update(|window, cx| {
            let tab = cx.new(|cx| PlayerView::detached(window, cx));
            let log = tab.read(cx).packets.clone();
            packets.update(cx, |packets, cx| {
                packets
                    .client
                    .update(cx, |client, cx| client.hold(tab, window, cx));
                packets.show(cx);
                packets.page = Page::Log;
                packets.selection = Some(Selection::one(0));
                cx.notify();
            });
            log
        });
        log.update(cx, |log, cx| {
            log.extend(vec![Captured::Packet {
                at: SystemTime::UNIX_EPOCH,
                from: Sender::Server,
                text: r#"{"cmd":"moveToArea"}"#.into(),
            }]);
            cx.notify();
        });
        cx.run_until_parked();
        packets.update(cx, |packets, cx| {
            assert!(packets.inspected.is_some());
            packets.page = Page::Send;
            cx.notify();
        });
        cx.run_until_parked();
        log.update(cx, |log, cx| {
            log.extend((0..MAX_LINES).map(|_| Captured::Lost {
                at: SystemTime::UNIX_EPOCH,
            }));
            cx.notify();
        });
        cx.run_until_parked();
        packets.read_with(cx, |packets, _| assert!(packets.inspected.is_none()));
    }

    #[gpui::test]
    fn returning_to_the_log_restores_the_packet_inspector_scroll(cx: &mut TestAppContext) {
        let (packets, _, cx) = open(cx);
        packets.update(cx, |packets, cx| {
            let mut log = PacketLog::default();
            log.extend(
                ["line\n".repeat(120), "next\n".repeat(120)]
                    .into_iter()
                    .map(|text| crate::automation::packets::Captured::Packet {
                        at: SystemTime::UNIX_EPOCH,
                        from: Sender::Server,
                        text,
                    }),
            );
            packets.log = Some(cx.new(|_| log));
            packets.selection = Some(Selection::one(0));
            packets.page = Page::Log;
            cx.notify();
        });
        cx.run_until_parked();
        let offset = gpui::point(px(0.0), px(-120.0));
        packets.update(cx, |packets, cx| {
            assert!(packets.inspector_scroll.max_offset().y >= -offset.y);
            packets.inspector_scroll.set_offset(offset);
            packets.page = Page::Send;
            cx.notify();
        });
        cx.run_until_parked();
        packets.update(cx, |packets, cx| {
            packets.page = Page::Log;
            cx.notify();
        });
        cx.run_until_parked();
        packets.update(cx, |packets, cx| {
            assert_eq!(packets.inspector_scroll.offset(), offset);
            packets.selection = Some(Selection::one(1));
            cx.notify();
        });
        cx.run_until_parked();
        packets.read_with(cx, |packets, _| {
            assert!(packets.inspector_scroll.max_offset().y >= -offset.y);
            assert_eq!(packets.inspector_scroll.offset(), gpui::Point::default());
        });
    }

    #[gpui::test]
    fn the_delay_applies_on_return_or_leaving_the_field_and_escape_reverts(
        cx: &mut TestAppContext,
    ) {
        let (packets, automation, cx) = open(cx);
        let (delay, focus) = packets.read_with(cx, |packets, _| {
            (packets.delay.clone(), packets.focus.clone())
        });
        cx.update(|window, cx| window.focus(&delay.focus_handle(cx), cx));
        press(cx, "cmd-a");
        cx.simulate_input("250");
        assert_eq!(automation.spammer().delay, Duration::from_secs(1));
        press(cx, "enter");
        assert_eq!(automation.spammer().delay, Duration::from_millis(250));

        press(cx, "cmd-a");
        cx.simulate_input("5");
        press(cx, "escape");
        assert_eq!(text(&delay, cx), "250");

        press(cx, "cmd-a");
        cx.simulate_input("5");
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.run_until_parked();
        assert_eq!(automation.spammer().delay, Duration::from_millis(10));
        assert_eq!(text(&delay, cx), "10");
    }

    #[gpui::test]
    fn editing_a_queued_packet_replaces_it_in_place_and_escape_cancels(cx: &mut TestAppContext) {
        let (packets, automation, cx) = open(cx);
        let adding = packets.read_with(cx, |packets, _| packets.adding.clone());
        cx.update(|window, cx| {
            packets.update(cx, |packets, cx| packets.edit_queued(1, window, cx))
        });
        press(cx, "cmd-a");
        cx.simulate_input("%xt%zm%c%{room}%");
        press(cx, "enter");
        assert_eq!(
            automation.spammer().packets,
            ["%xt%zm%a%{room}%", "%xt%zm%c%{room}%"]
        );

        cx.update(|window, cx| {
            packets.update(cx, |packets, cx| packets.edit_queued(0, window, cx))
        });
        cx.simulate_input("x");
        press(cx, "escape");
        assert_eq!(text(&adding, cx), "");
        press(cx, "enter");
        assert_eq!(
            automation.spammer().packets,
            ["%xt%zm%a%{room}%", "%xt%zm%c%{room}%"]
        );
    }

    #[gpui::test]
    fn clearing_the_queue_stops_it_and_drops_an_edit_but_keeps_a_new_packet_draft(
        cx: &mut TestAppContext,
    ) {
        let (packets, automation, cx) = open(cx);
        let adding = packets.read_with(cx, |packets, _| packets.adding.clone());
        automation.update_spammer(|settings| settings.enabled = true);
        cx.update(|window, cx| {
            packets.update(cx, |packets, cx| packets.edit_queued(1, window, cx))
        });
        packets.update(cx, |packets, cx| packets.clear_queue(cx));
        cx.run_until_parked();
        assert!(automation.spammer().packets.is_empty());
        assert_eq!(text(&adding, cx), "");

        cx.simulate_input("%xt%zm%c%{room}%");
        press(cx, "enter");
        let queue = automation.spammer();
        assert_eq!(queue.packets, ["%xt%zm%c%{room}%"]);
        assert!(!queue.enabled);

        cx.simulate_input("%xt%zm%d%");
        packets.update(cx, |packets, cx| packets.clear_queue(cx));
        cx.run_until_parked();
        assert!(automation.spammer().packets.is_empty());
        assert_eq!(text(&adding, cx), "%xt%zm%d%");
    }

    #[gpui::test]
    fn find_shows_the_log_and_types_into_its_search(cx: &mut TestAppContext) {
        let (packets, _, cx) = open(cx);
        let (focus, search) = packets.update(cx, |packets, cx| {
            packets.log = Some(cx.new(|_| PacketLog::default()));
            (packets.focus.clone(), packets.search.clone())
        });
        cx.update(|window, cx| window.focus(&focus, cx));
        press(cx, "cmd-f");
        cx.simulate_input("join");
        assert!(packets.read_with(cx, |packets, _| packets.page == Page::Log));
        assert_eq!(text(&search, cx), "join");

        packets.update(cx, |packets, cx| {
            packets.shown = None;
            packets.log = None;
            packets.page = Page::Send;
            cx.notify();
        });
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.run_until_parked();
        assert!(!cx.update(|window, cx| window.is_action_available(&Find, cx)));
        press(cx, "cmd-f");
        assert!(packets.read_with(cx, |packets, _| packets.page == Page::Send));
        assert!(cx.update(|window, _| focus.is_focused(window)));
    }

    #[gpui::test]
    fn copying_a_packet_selection_takes_the_shown_rows_in_order(cx: &mut TestAppContext) {
        use gpui::{Modifiers, MouseButton};

        let (packets, _, cx) = open(cx);
        let search = packets.update(cx, |packets, cx| {
            let mut log = PacketLog::default();
            log.extend(
                [
                    (Sender::Client, "%xt%zm%a%1%"),
                    (Sender::Server, "%xt%b%-1%"),
                    (Sender::Client, "%xt%zm%c%1%"),
                    (Sender::Server, "%xt%d%-1%"),
                    (Sender::Client, "%xt%zm%e%1%"),
                ]
                .map(
                    |(from, text)| crate::automation::packets::Captured::Packet {
                        at: SystemTime::UNIX_EPOCH,
                        from,
                        text: text.into(),
                    },
                ),
            );
            packets.log = Some(cx.new(|_| log));
            packets.times = false;
            packets.page = Page::Log;
            cx.notify();
            packets.search.clone()
        });
        cx.run_until_parked();
        let line = |cx: &mut VisualTestContext, index: usize| {
            cx.debug_bounds(Box::leak(format!("line-{index}").into_boxed_str()))
                .expect("the line is shown")
                .center()
        };
        let clipboard = |cx: &mut VisualTestContext| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        };
        let range = "in    %xt%b%-1%\nout   %xt%zm%c%1%\nin    %xt%d%-1%";

        let first = line(cx, 1);
        cx.simulate_click(first, Modifiers::default());
        let last = line(cx, 3);
        cx.simulate_click(last, Modifiers::shift());
        press(cx, "cmd-c");
        assert_eq!(clipboard(cx), range);

        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        let inside = line(cx, 2);
        cx.simulate_mouse_down(inside, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(inside, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        press(cx, "down");
        press(cx, "enter");
        assert_eq!(clipboard(cx), range);

        let previous = line(cx, 2);
        cx.simulate_click(previous, Modifiers::none());
        let selected = line(cx, 1);
        let next = line(cx, 2);
        for (drag, expected) in [(false, ""), (true, ""), (false, "%xt%b%-1%")] {
            cx.simulate_event(gpui::MouseDownEvent {
                position: selected,
                button: MouseButton::Left,
                click_count: 2,
                ..Default::default()
            });
            if drag {
                cx.simulate_mouse_move(next, MouseButton::Left, Modifiers::none());
                cx.simulate_mouse_move(selected, MouseButton::Left, Modifiers::none());
            }
            cx.simulate_event(gpui::MouseUpEvent {
                position: selected,
                button: MouseButton::Left,
                click_count: 2,
                ..Default::default()
            });
            packets.read_with(cx, |packets, cx| {
                assert_eq!(packets.composer.read(cx).text(), expected);
            });
        }

        search.update(cx, |input, cx| input.set_text("zm", cx));
        cx.run_until_parked();
        let shown = line(cx, 0);
        cx.simulate_click(shown, Modifiers::default());
        press(cx, "cmd-a cmd-c");
        assert_eq!(
            clipboard(cx),
            "out   %xt%zm%a%1%\nout   %xt%zm%c%1%\nout   %xt%zm%e%1%"
        );

        let shown = line(cx, 0);
        let last = line(cx, 2);
        cx.simulate_mouse_down(last, MouseButton::Left, Modifiers::none());
        assert_eq!(line(cx, 0), shown, "pressing a row moved the trace");
        cx.simulate_mouse_move(shown, MouseButton::Left, Modifiers::none());
        let middle = line(cx, 1);
        cx.simulate_mouse_move(middle, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(middle, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(shown, None, Modifiers::none());
        press(cx, "cmd-c");
        assert_eq!(clipboard(cx), "out   %xt%zm%c%1%\nout   %xt%zm%e%1%");
    }

    #[gpui::test]
    fn backspace_removes_the_selected_queued_packet(cx: &mut TestAppContext) {
        let (_, automation, cx) = open(cx);
        let row = cx.debug_bounds("row-0").expect("the first packet is shown");
        cx.simulate_click(row.center(), gpui::Modifiers::default());
        press(cx, "backspace");
        assert_eq!(automation.spammer().packets, ["%xt%zm%b%{room}%"]);
    }

    #[test]
    fn a_typed_delay_is_whole_milliseconds_held_in_range() {
        assert_eq!(parse_delay(" 250 "), Some(Duration::from_millis(250)));
        assert_eq!(parse_delay("9"), Some(Duration::from_millis(10)));
        assert_eq!(parse_delay("60001"), Some(Duration::from_millis(60_000)));
        assert_eq!(parse_delay(""), None);
    }

    #[test]
    fn moving_a_packet_keeps_the_edited_packet_under_edit() {
        let packets = ["a", "b", "c", "d"];
        for (from, to) in [(0, 3), (3, 0), (1, 2), (2, 1)] {
            let mut moved = packets.to_vec();
            let item = moved.remove(from);
            moved.insert(to, item);
            for (index, packet) in packets.iter().enumerate() {
                assert_eq!(moved[moved_index(index, from, to)], *packet);
            }
        }
    }
}
