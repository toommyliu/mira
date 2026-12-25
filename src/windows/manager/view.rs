use std::{
    cell::LazyCell,
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, Modifiers, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Toggled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone,
    components::Empty,
    h_flex,
    primitives::{
        Alert, Align, Button, ContextMenu, Dialog, DropdownMenu, Field, Flow, HoverCard, Icon,
        Marquee, MenuItem, Placement, Pose, Scrollbar, SegmentedProgress, Side, Signal, Sortable,
        Tab, Tabs, Tooltip,
        button::{Joined, Size, Variant},
        icon, small_icon, text_field,
    },
    theme::tabular,
    v_flex,
};

use super::{
    AddAccount, Ask, ClearSelection, Confirming, Form, Manager, NewSetup, Pick, PickServer,
    Problem, ServerCheckStatus, ServerDirectory, StartSetup, StepFocus, StepRef, View, join_names,
    plural,
    schedule::{CardRow, card_rows},
    server_note, shared,
};
use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        setups::{Setup, SetupId, Step},
    },
    fleet::view::{FleetSnapshot, SetupView},
    ruffle::net,
    schedules, script_inputs,
    tabs::{
        presence::{Presence, Standing},
        script_catalog,
        setup::{Conflicts, stoppable, waits},
    },
    windows::{
        account_card::{About, Card, CardAction, CardJob, CardLine, Mood, card, redacted_card},
        client::{CloseSession, bar_title, drag_area, window_bar},
        clock::Hours,
        redacted,
        scripts::{fit_path_to, home_relative},
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    Done,
    Working,
    Needs,
    Rest,
    Offline,
}

const RUN_FILTERS: [Filter; 4] = [Filter::Done, Filter::Working, Filter::Needs, Filter::Rest];

const ROSTER_FILTERS: [Filter; 3] = [Filter::Working, Filter::Needs, Filter::Offline];

impl Filter {
    pub(super) fn admits(self, standing: Standing) -> bool {
        match self {
            Filter::Done => standing == Standing::Done,
            Filter::Working => standing.working(),
            Filter::Needs => standing.needs_you(),
            Filter::Rest => matches!(standing, Standing::Idle | Standing::Offline),
            Filter::Offline => standing == Standing::Offline,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Filter::Done => "Done",
            Filter::Working => "Working",
            Filter::Needs => "Needs you",
            Filter::Rest => "Not started",
            Filter::Offline => "Offline",
        }
    }
}

fn count(standings: &[Standing], filter: Filter) -> usize {
    standings
        .iter()
        .filter(|standing| filter.admits(**standing))
        .count()
}

const CARD_GROUP: &str = "account-card";
const NO_SERVER: &str = "Choose a server";
const SCRIPT_MENU_WIDTH: gpui::Pixels = px(224.0);
const SCRIPT_PICKER_WIDTH: gpui::Pixels = px(260.0);
const CHECK_GUTTER: gpui::Pixels = px(32.0);
const REMOVE_SLOT: gpui::Pixels = px(18.0);
const SCRIPT_ROW_INSET: gpui::Pixels = px(24.0);
const SERVER_MENU_WIDTH: gpui::Pixels = px(280.0);
const BAR_ROOM: gpui::Pixels = px(64.0);
const NARROW_BAR: gpui::Pixels = px(640.0);
const TAB_CHROME: gpui::Pixels = px(28.0);
const TAB_LIST_INSET: gpui::Pixels = px(6.0);
const BUTTON_CHROME: gpui::Pixels = px(18.0);
const START_CHROME: gpui::Pixels = px(20.0);
const START_MENU: gpui::Pixels = px(27.0);
const START_KEYS: &str = "⌘⏎";
const SCRIPT_NAME_ROOM: gpui::Pixels = px(64.0);
const FILTER_MENU_WIDTH: gpui::Pixels = px(176.0);
const STEPS_MAX_HEIGHT: gpui::Pixels = px(156.0);

fn mood_color(theme: &Theme, mood: Mood) -> Hsla {
    match mood {
        Mood::Quiet => theme.muted_foreground,
        Mood::Plain => theme.foreground,
        Mood::Warning => theme.warning,
    }
}

fn fact_icon(theme: &Theme, glyph: Icon, label: &'static str) -> impl IntoElement + use<> {
    div()
        .id(label)
        .role(Role::Image)
        .aria_label(label)
        .flex_none()
        .child(icon(glyph, theme.muted_foreground).size(px(12.0)))
}

fn card_height(theme: &Theme) -> gpui::Pixels {
    let typography = theme.typography;
    theme.space(3.0) * 2.0
        + px(2.0)
        + theme.space(1.0)
        + typography.body_line
        + (typography.secondary_line + px(2.0)) * 3.0
}

fn attention(theme: &Theme) -> impl IntoElement + use<> {
    let label = "Something needs you";
    div()
        .id(label)
        .role(Role::Image)
        .aria_label(label)
        .flex_none()
        .flex()
        .items_center()
        .child(icon(Icon::TriangleAlert, theme.warning).size(px(12.0)))
}

fn server_items(
    servers: &[net::Server],
    current: Option<Option<&str>>,
    theme: &Theme,
    pick: &PickServer,
) -> Vec<MenuItem> {
    let item = |server: String| {
        let pick = pick.clone();
        let checked = current == Some(Some(server.as_str()));
        MenuItem::action(server.clone(), move |window, cx| {
            pick(Some(server.clone()), window, cx)
        })
        .checked(checked)
    };
    let mut items: Vec<MenuItem> = servers
        .iter()
        .map(|server| item(server.name.clone()).end_slot(server_stats(server, theme)))
        .collect();
    if let Some(saved) = current
        .flatten()
        .filter(|saved| !servers.iter().any(|server| server.name == *saved))
    {
        items.push(item(saved.to_owned()));
    }
    if items.is_empty() {
        items.push(MenuItem::action("No servers to show", |_, _| {}).disabled(true));
    }
    items
}

fn server_stats(server: &net::Server, theme: &Theme) -> Div {
    let layout = theme.layout;
    let typography = theme.typography;
    let (players, color) = if !server.online {
        (SharedString::from("Offline"), theme.muted_foreground)
    } else if server.players >= server.capacity {
        ("Full".into(), theme.foreground)
    } else {
        (server.players.to_string().into(), theme.muted_foreground)
    };
    let ping = server.ping.map(|ping| ping.as_millis());
    h_flex()
        .flex_none()
        .gap(layout.space(3.0))
        .ml(layout.space(4.0))
        .text_size(typography.secondary)
        .font_features(tabular())
        .text_color(theme.muted_foreground)
        .when(server.members, |stats| stats.child("Members"))
        .child(div().text_color(color).child(players))
        .child(
            div()
                .w(typography.secondary * 3.5)
                .flex()
                .justify_end()
                .whitespace_nowrap()
                .children(ping.map(|ping| format!("{ping} ms"))),
        )
        .child(Signal::new(
            format!("{} connection", server.name),
            match ping {
                _ if !server.online => 0,
                Some(0..100) => 3,
                Some(100..200) => 2,
                Some(_) => 1,
                None => 0,
            },
        ))
}

type ShownFilters = Rc<[(Option<Filter>, usize)]>;

fn filter_name(filter: Option<Filter>) -> &'static str {
    filter.map_or("All", Filter::name)
}

struct Measure<'a> {
    window: &'a Window,
    theme: &'a Theme,
}

impl Measure<'_> {
    fn text(&self, text: &str, size: gpui::Pixels, weight: FontWeight) -> gpui::Pixels {
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..gpui::font(self.theme.font_family.clone())
            },
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        self.window
            .text_system()
            .shape_line(text.to_owned().into(), size, &[run], None)
            .width
            .ceil()
    }

    fn label(&self, text: &str) -> gpui::Pixels {
        self.text(text, self.theme.typography.body, FontWeight::MEDIUM)
    }

    fn button(&self, label: &str) -> gpui::Pixels {
        self.label(label) + BUTTON_CHROME
    }

    fn tabs(&self, shown: &[(Option<Filter>, usize)]) -> gpui::Pixels {
        let typography = self.theme.typography;
        shown
            .iter()
            .map(|(filter, count)| {
                self.label(filter_name(*filter))
                    + self.text(&count.to_string(), typography.secondary, FontWeight::NORMAL)
                    + TAB_CHROME
            })
            .fold(TAB_LIST_INSET, |total, tab| total + tab)
    }

    fn filter_button(
        &self,
        shown: &[(Option<Filter>, usize)],
        current: Option<Filter>,
    ) -> gpui::Pixels {
        let total = shown.first().map_or(0, |(_, count)| *count);
        let label = current.map_or_else(
            || plural(total, "account"),
            |filter| filter.name().to_owned(),
        );
        self.text(&label, self.theme.typography.body, FontWeight::NORMAL) + px(36.0)
    }
}

#[derive(Clone, Copy)]
struct StartFit {
    compact: bool,
    named: bool,
    min_width: gpui::Pixels,
}

#[derive(Clone, Copy)]
enum Recents<'a> {
    Removable,
    Listed,
    Checked(&'a Path),
}

fn script_items(
    this: &WeakEntity<Manager>,
    scripts: &[PathBuf],
    header: &'static str,
    recents: Recents,
    window: &Window,
    cx: &App,
    run: Pick,
) -> Vec<MenuItem> {
    let theme = cx.theme();
    let room = match recents {
        Recents::Removable => SCRIPT_MENU_WIDTH - REMOVE_SLOT,
        Recents::Listed => SCRIPT_MENU_WIDTH - CHECK_GUTTER,
        Recents::Checked(_) => SCRIPT_PICKER_WIDTH - CHECK_GUTTER,
    } - SCRIPT_ROW_INSET;
    let item = |label: SharedString, script: Option<PathBuf>| {
        let this = this.clone();
        let run = run.clone();
        MenuItem::action(label, move |window, cx| {
            this.update(cx, |manager, cx| run(manager, script.clone(), window, cx))
                .ok();
        })
    };
    let mut listed: Vec<&Path> = scripts.iter().map(PathBuf::as_path).collect();
    if let Recents::Checked(current) = recents
        && !listed.contains(&current)
    {
        listed.insert(0, current);
    }
    let mut items = Vec::new();
    if !listed.is_empty() {
        items.push(MenuItem::header(header));
        items.extend(listed.into_iter().map(|script| {
            let folder = script.parent().map(home_relative).unwrap_or_default();
            let row = item(script_catalog::name(script, cx), Some(script.to_path_buf()))
                .description(fit_path_to(&folder, room, window, theme));
            match recents {
                Recents::Removable => {
                    let hidden = script.to_path_buf();
                    let refresh = this.clone();
                    row.dismiss("Remove from recent", move |_, cx| {
                        crate::settings::hide_recent_script(hidden.clone(), cx);
                        refresh.update(cx, |_, cx| cx.notify()).ok();
                    })
                }
                Recents::Listed => row,
                Recents::Checked(current) => row.checked(current == script),
            }
        }));
        items.push(MenuItem::separator());
    }
    items.push(item("Choose a file…".into(), None));
    items
}

fn add_script_menu(this: WeakEntity<Manager>, id: SetupId, scripts: Rc<[PathBuf]>) -> DropdownMenu {
    DropdownMenu::new("add-script")
        .width(SCRIPT_MENU_WIDTH)
        .max_height(px(360.0))
        .trigger(
            Button::new("add-script-trigger", "Add script")
                .variant(Variant::Outline)
                .size(Size::Small),
        )
        .items(move |window, cx| {
            let pick: Pick = Rc::new(move |manager, script, window, cx| match script {
                Some(script) => manager.add_script(id, script, cx),
                None => manager.choose_script(window, cx, move |manager, script, cx| {
                    manager.add_script(id, script, cx)
                }),
            });
            script_items(&this, &scripts, "Recent", Recents::Listed, window, cx, pick)
        })
}

struct StepRows {
    this: WeakEntity<Manager>,
    setup: SetupId,
    revision: u64,
    queue: Rc<[Step]>,
    focus: Vec<StepFocus>,
    scripts: Rc<[PathBuf]>,
}

impl StepRows {
    fn step(&self, index: usize) -> StepRef {
        StepRef {
            setup: self.setup,
            revision: self.revision,
            row: Some(self.focus[index].id),
            queue: self.queue.clone(),
            index,
        }
    }

    fn render(&self, index: usize, pose: Pose, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let layout = theme.layout;
        let typography = theme.typography;
        let count = self.queue.len();
        let row_id = self.focus[index].id;
        let interactive = pose != Pose::Lifted;
        let grip = (count > 1).then(|| {
            let grip = icon(Icon::GripVertical, theme.muted_foreground).size(px(12.0));
            div().flex_none().child(if pose == Pose::Rest {
                Tooltip::new(("step-grip", row_id), "Reorder (⌥↑ or ⌥↓)", grip).into_any_element()
            } else {
                grip.into_any_element()
            })
        });
        let number = div()
            .flex_none()
            .min_w(typography.secondary * 1.5)
            .text_size(typography.secondary)
            .font_features(tabular())
            .text_color(theme.muted_foreground)
            .child(format!("{}.", index + 1));
        if !interactive {
            return h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(layout.space(1.0))
                .px(layout.space(1.0))
                .py(px(2.0))
                .children(grip)
                .child(number)
                .child(self.lifted_script(index, cx))
                .children(self.lifted_preset(index, cx))
                .child(
                    h_flex()
                        .flex_none()
                        .w(layout.control_sm)
                        .h(layout.control_sm)
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::X, theme.foreground).size(px(14.0))),
                )
                .into_any_element();
        }
        let (this, setup, focus) = (self.this.clone(), self.setup, self.focus[index].clone());
        let keys = move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let keystroke = &event.keystroke;
            let delta = match keystroke.key.as_str() {
                "up" => -1,
                "down" => 1,
                _ => return,
            };
            if keystroke.modifiers != Modifiers::alt() || !focus.is_focused(window) {
                return;
            }
            cx.stop_propagation();
            this.update(cx, |manager, cx| {
                manager.move_focused_step(setup, row_id, delta, cx)
            })
            .ok();
        };
        let (this, step) = (self.this.clone(), self.step(index));
        h_flex()
            .id(("step", row_id))
            .debug_selector(move || format!("step-{index}"))
            .role(Role::ListItem)
            .aria_label(format!("Step {}", index + 1))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .when(count > 1, |row| {
                row.cursor_grab()
                    .aria_keyshortcuts("Alt+ArrowUp Alt+ArrowDown")
                    .capture_key_down(keys)
            })
            .w_full()
            .min_w_0()
            .items_center()
            .gap(layout.space(1.0))
            .px(layout.space(1.0))
            .py(px(2.0))
            .children(grip)
            .child(number)
            .child(self.script_picker(index, cx))
            .children(self.preset_picker(index, cx))
            .child(
                Button::icon(
                    ("remove-step", row_id),
                    Icon::X,
                    format!("Remove step {}", index + 1),
                )
                .size(Size::Small)
                .focus(self.focus[index].remove.clone())
                .on_click(move |_, window, cx| {
                    this.update(cx, |manager, cx| {
                        manager.remove_step(&step, Some(window), cx)
                    })
                    .ok();
                }),
            )
            .into_any_element()
    }

    fn lifted_script(&self, index: usize, cx: &App) -> Div {
        let theme = cx.theme();
        let layout = theme.layout;
        let typography = theme.typography;
        let script = &self.queue[index].script;
        h_flex()
            .min_w_0()
            .flex_shrink(1.0)
            .h(layout.control_sm)
            .pl(layout.space(2.0))
            .pr(layout.space(1.5))
            .gap(layout.space(1.5))
            .items_center()
            .rounded(theme.radius.control)
            .bg(theme.outline_fill())
            .border_1()
            .border_color(theme.border)
            .text_size(typography.body)
            .line_height(typography.body_line)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(script_catalog::name(script, cx)),
            )
            .child(small_icon(Icon::ChevronDown, theme.muted_foreground))
    }

    fn lifted_preset(&self, index: usize, cx: &App) -> Option<Div> {
        let Step { script, preset } = &self.queue[index];
        let inputs = script_inputs::inputs(script, cx);
        if preset.is_none() && inputs.is_none_or(|inputs| inputs.presets.is_empty()) {
            return None;
        }
        let theme = cx.theme();
        let layout = theme.layout;
        let typography = theme.typography;
        let name = match *preset {
            None => Some(SharedString::from("Current inputs")),
            Some(id) => inputs
                .and_then(|inputs| inputs.preset(id))
                .map(|preset| SharedString::from(preset.name.clone())),
        };
        let saved_name = preset.is_some() && name.is_some();
        let (glyph, label, color) = match name {
            Some(name) => (
                icon(Icon::Bookmark, theme.tone(Tone::Accent).0).size(px(14.0)),
                name,
                theme.foreground,
            ),
            None => (
                icon(Icon::TriangleAlert, theme.warning).size(px(14.0)),
                "Missing preset".into(),
                theme.warning,
            ),
        };
        Some(
            h_flex()
                .flex_none()
                .when(saved_name, |pill| pill.min_w_0().flex_shrink(1.0))
                .h(layout.control_sm)
                .px(layout.space(1.5))
                .gap(layout.space(1.5))
                .items_center()
                .text_size(typography.body)
                .line_height(typography.body_line)
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(glyph)
                .child(div().min_w_0().truncate().child(label))
                .child(small_icon(Icon::ChevronDown, theme.muted_foreground)),
        )
    }

    fn script_picker(&self, index: usize, cx: &App) -> DropdownMenu {
        let (this, step) = (self.this.clone(), self.step(index));
        let row_id = self.focus[index].id;
        let script = &self.queue[index].script;
        let scripts = self.scripts.clone();
        DropdownMenu::new(("step-script", row_id))
            .width(SCRIPT_PICKER_WIDTH)
            .max_height(px(360.0))
            .trigger(
                Button::new(
                    ("step-script-trigger", row_id),
                    script_catalog::name(script, cx),
                )
                .variant(Variant::Outline)
                .size(Size::Small)
                .focus(self.focus[index].script.clone())
                .min_w_0()
                .flex_shrink(1.0)
                .tooltip(home_relative(script))
                .end_slot(small_icon(Icon::ChevronDown, cx.theme().muted_foreground)),
            )
            .items(move |window, cx| {
                let picked = step.clone();
                let pick: Pick = Rc::new(move |manager, script, window, cx| match script {
                    Some(script) => manager.change_script(&picked, script, cx),
                    None => {
                        let picked = picked.clone();
                        manager.choose_script(window, cx, move |manager, script, cx| {
                            manager.change_script(&picked, script, cx)
                        })
                    }
                });
                script_items(
                    &this,
                    &scripts,
                    "Recent",
                    Recents::Checked(&step.step().script),
                    window,
                    cx,
                    pick,
                )
            })
    }

    fn preset_picker(&self, index: usize, cx: &App) -> Option<DropdownMenu> {
        let Step { script, preset } = &self.queue[index];
        let inputs = script_inputs::inputs(script, cx);
        if preset.is_none() && inputs.is_none_or(|inputs| inputs.presets.is_empty()) {
            return None;
        }
        let theme = cx.theme();
        let row_id = self.focus[index].id;
        let name = match *preset {
            None => Some("Current inputs".into()),
            Some(id) => inputs
                .and_then(|inputs| inputs.preset(id))
                .map(|preset| SharedString::from(preset.name.clone())),
        };
        let saved_name = preset.is_some() && name.is_some();
        let trigger = match name {
            Some(name) => Button::new(("step-preset-trigger", row_id), name.clone())
                .tooltip(name)
                .start_slot(icon(Icon::Bookmark, theme.tone(Tone::Accent).0)),
            None => Button::new(("step-preset-trigger", row_id), "Missing preset")
                .tooltip("Choose another preset")
                .text_color(theme.warning)
                .start_slot(icon(Icon::TriangleAlert, theme.warning)),
        };
        let (this, step) = (self.this.clone(), self.step(index));
        Some(
            DropdownMenu::new(("step-preset", row_id))
                .trigger(
                    trigger
                        .variant(Variant::Ghost)
                        .size(Size::Small)
                        .focus(self.focus[index].preset.clone())
                        .when(saved_name, |trigger| trigger.min_w_0().flex_shrink(1.0))
                        .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)),
                )
                .items(move |_, cx| {
                    let item = |label: String, preset| {
                        let this = this.clone();
                        let step = step.clone();
                        let checked = step.step().preset == preset;
                        MenuItem::action(label, move |_, cx| {
                            let to = Step {
                                preset,
                                ..step.step().clone()
                            };
                            this.update(cx, |manager, cx| manager.change_step(&step, to, cx))
                                .ok();
                        })
                        .checked(checked)
                    };
                    let mut items = vec![item("Current inputs".into(), None)];
                    if let Some(inputs) = script_inputs::inputs(&step.step().script, cx) {
                        items.extend(
                            inputs
                                .presets
                                .iter()
                                .map(|preset| item(preset.name.clone(), Some(preset.id))),
                        );
                    }
                    items
                }),
        )
    }
}

fn targets_item(
    this: &WeakEntity<Manager>,
    targets: &[Account],
    label: impl Into<SharedString>,
    run: impl Fn(&mut Manager, Vec<Account>, &mut Window, &mut Context<Manager>) + 'static,
) -> MenuItem {
    let this = this.clone();
    let targets = targets.to_vec();
    MenuItem::action(label, move |window, cx| {
        this.update(cx, |manager, cx| run(manager, targets.clone(), window, cx))
            .ok();
    })
}

fn run_pick(targets: Vec<Account>) -> Pick {
    Rc::new(move |manager, script, window, cx| match script {
        Some(script) => manager.run(targets.clone(), script, cx),
        None => {
            let targets = targets.clone();
            manager.choose_script(window, cx, move |manager, script, cx| {
                manager.run(targets, script, cx)
            })
        }
    })
}

type Items = Rc<dyn Fn(&mut Window, &mut App) -> Vec<MenuItem>>;

fn account_menu(
    this: WeakEntity<Manager>,
    account: Account,
    presence: Option<Presence>,
    scripts: Vec<PathBuf>,
    in_setup: bool,
) -> Items {
    Rc::new(move |window, cx| {
        let targets = [account.clone()];
        let act = |label: &'static str,
                   run: fn(&mut Manager, Vec<Account>, &mut Context<Manager>)| {
            targets_item(&this, &targets, label, move |manager, targets, _, cx| {
                run(manager, targets, cx)
            })
        };
        let open = presence.as_ref().is_some_and(Presence::opened);
        let mut items = Vec::new();
        if open {
            let shown = account.clone();
            items.push(targets_item(
                &this,
                &targets,
                "Show",
                move |manager, _, _, cx| manager.show_account(shown.clone(), cx),
            ));
        } else {
            items.push(act("Launch", Manager::launch));
        }
        items.push(
            MenuItem::submenu(
                "Run script",
                script_items(
                    &this,
                    &scripts,
                    "Recent",
                    Recents::Removable,
                    window,
                    cx,
                    run_pick(targets.to_vec()),
                ),
            )
            .disabled(presence.as_ref().is_some_and(Presence::broken)),
        );
        let busy = presence.as_ref().is_some_and(|presence| {
            presence.running().is_some() || waits(&account.id(), presence, cx)
        });
        if busy {
            items.push(act("Stop", Manager::stop));
        }
        if open {
            items.push(act("Close", Manager::close));
        }
        let edited = account.clone();
        items.extend([
            MenuItem::separator(),
            targets_item(
                &this,
                &targets,
                "Edit account…",
                move |manager, _, _, cx| manager.edit(Some(&edited), cx),
            ),
        ]);
        if !in_setup {
            let removed = account.clone();
            let mut remove = targets_item(
                &this,
                &targets,
                "Remove account…",
                move |manager, _, _, cx| {
                    manager.ask(
                        Ask::Remove {
                            account: removed.clone(),
                        },
                        cx,
                    )
                },
            )
            .danger();
            if let Some(blocked) = super::busy(&account.id(), "removing it", cx) {
                remove = remove.disabled(true).description(blocked);
            }
            items.push(remove);
        }
        items
    })
}

fn setup_menu(this: &WeakEntity<Manager>, id: SetupId) -> Vec<MenuItem> {
    let item = |label: &'static str,
                run: fn(&mut Manager, SetupId, &mut Window, &mut Context<Manager>)| {
        let this = this.clone();
        MenuItem::action(label, move |window, cx| {
            this.update(cx, |manager, cx| run(manager, id, window, cx))
                .ok();
        })
    };
    vec![
        item("Edit", Manager::edit_setup),
        item("Duplicate", Manager::duplicate_setup),
        MenuItem::separator(),
        item("Delete…", |manager, id, _, cx| manager.ask_delete(id, cx)).danger(),
    ]
}

struct Frame {
    fleet: Arc<FleetSnapshot>,
    cards: Rc<[(Account, Card)]>,
    scripts: Vec<PathBuf>,
}

struct SetupRow {
    id: SetupId,
    name: SharedString,
    needs_you: bool,
    script: Option<SharedString>,
    card: Vec<CardRow>,
    scheduled: bool,
}

impl Manager {
    pub(super) fn cards(
        &self,
        fleet: &FleetSnapshot,
        now: Instant,
        cx: &App,
    ) -> Vec<(Account, Card)> {
        let redact = redacted::on(cx);
        self.view_accounts(cx)
            .into_iter()
            .map(|account| {
                let presence = fleet
                    .presence(&account.id())
                    .cloned()
                    .unwrap_or(Presence::Closed(None));
                let card = if redact {
                    let alias = redacted::account_name(&account.id(), account.name.clone(), cx);
                    redacted_card(alias, &account, &redacted::presence(presence, cx), now)
                } else {
                    card(&account, &presence, now)
                };
                (account, card)
            })
            .collect()
    }

    fn frame(&self, cx: &App) -> Frame {
        let fleet = self.fleet.read(cx).snapshot().clone();
        let cards = self.cards(&fleet, Instant::now(), cx).into();
        Frame {
            fleet,
            cards,
            scripts: self.recent_scripts(cx),
        }
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let layout = cx.theme().layout;
        window_bar(window, cx)
            .child(bar_title("Manager", cx))
            .child(drag_area().flex_1().h_full())
            .when(AccountsStore::read(cx).open_error().is_none(), |bar| {
                bar.child(
                    div()
                        .min_w(px(120.0))
                        .w(px(200.0))
                        .mr(layout.space(1.5))
                        .child(self.search.clone()),
                )
            })
    }

    fn sidebar(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        hours: &LazyCell<Hours>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let typography = theme.typography;
        let setups = &fleet.setups;
        let tertiary = theme.muted_foreground;
        let needs_you = fleet
            .accounts
            .values()
            .any(|presence| presence.standing().needs_you());
        let all_theme = theme.clone();
        let all = Tabs::new("all-accounts", "Accounts", 1, move |_| {
            let tab = Tab::new("All accounts");
            if needs_you {
                tab.end_slot(attention(&all_theme))
            } else {
                tab
            }
        })
        .page_sidebar()
        .small()
        .selected(if self.view == View::All {
            0
        } else {
            usize::MAX
        })
        .on_select({
            let this = cx.weak_entity();
            move |_, window, cx| {
                this.update(cx, |manager, cx| manager.set_view(View::All, window, cx))
                    .ok();
            }
        });
        let selected = match &self.view {
            View::All => None,
            View::Setup(id) => setups.iter().position(|view| view.setup.id() == *id),
        };
        let now = schedules::now(cx);
        let rows: Rc<[SetupRow]> = setups
            .iter()
            .map(|view| {
                let setup = &view.setup;
                let planned = view.planned;
                SetupRow {
                    id: setup.id(),
                    name: redacted::setup(setup.id(), setup.name.clone(), cx),
                    needs_you: view.needs_you > 0,
                    script: view.summary.clone(),
                    card: planned
                        .as_ref()
                        .map(|planned| card_rows(planned, now, **hours))
                        .unwrap_or_default(),
                    scheduled: planned.is_some_and(|planned| planned.next.is_some()),
                }
            })
            .collect();
        let choices = rows.clone();
        let this = cx.weak_entity();
        let row_theme = theme.clone();
        let list = Tabs::new("setups", "Setups", setups.len(), move |index| {
            let theme = &row_theme;
            let row = &rows[index];
            let this = this.clone();
            let menu_setup = row.id;
            let description = row.script.clone().unwrap_or_else(|| "No script".into());
            let caption = div()
                .text_caption(typography)
                .text_color(tertiary)
                .child(Marquee::new(("setup-script", index), description.clone()));
            let scheduled = row.scheduled.then(|| {
                let name = row.name.clone();
                div()
                    .id("scheduled")
                    .role(Role::Image)
                    .aria_label("Scheduled")
                    .debug_selector(move || format!("scheduled-{name}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(icon(Icon::Clock, tertiary).size(px(12.0)))
            });
            let mark = row.needs_you.then(|| attention(theme));
            let tab = Tab::new(row.name.clone())
                .description(description)
                .child(div().truncate().child(row.name.clone()))
                .detail(caption)
                .menu(move |_, _| setup_menu(&this, menu_setup));
            let tab = if scheduled.is_some() || mark.is_some() {
                tab.end_slot(
                    h_flex()
                        .gap(theme.space(1.5))
                        .children(scheduled)
                        .children(mark),
                )
            } else {
                tab
            };
            if row.card.is_empty() {
                tab
            } else {
                tab.hover_card(row.card.iter().fold(
                    HoverCard::new(("setup-card", index), row.name.clone()),
                    |card, (label, text, tone)| card.row(*label, text.clone(), *tone),
                ))
            }
        })
        .page_sidebar()
        .small()
        .selected(selected.unwrap_or(usize::MAX))
        .on_select({
            let this = cx.weak_entity();
            move |index, window, cx| {
                let id = choices[index].id;
                this.update(cx, |manager, cx| {
                    manager.set_view(View::Setup(id), window, cx)
                })
                .ok();
            }
        });
        theme
            .sidebar_pane()
            .h_full()
            .child(all)
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .pl(layout.space(4.0))
                    .pr(layout.space(2.5))
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child("Setups")
                    .child(
                        Button::icon("new-setup", Icon::Plus, "New setup")
                            .size(Size::Small)
                            .tooltip("New setup (⌘N)")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.new_setup(window, cx)),
                            ),
                    ),
            )
            .when(!setups.is_empty(), |sidebar| {
                sidebar.child(
                    div()
                        .id("setups-list")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(list),
                )
            })
            .when(setups.is_empty() && !fleet.accounts.is_empty(), |sidebar| {
                sidebar.child(
                    div()
                        .px(layout.space(4.0))
                        .text_caption(typography)
                        .text_color(theme.muted_foreground)
                        .child("Setups run scripts on a group of accounts."),
                )
            })
            .child(drag_area().flex_1())
            .children(
                crate::windows::updates::button(Placement::new(Side::Right, Align::End), cx).map(
                    |update| {
                        h_flex()
                            .flex_none()
                            .justify_end()
                            .p(layout.space(2.0))
                            .child(update)
                    },
                ),
            )
    }

    fn shown_filters(&self, filters: &'static [Filter], standings: &[Standing]) -> ShownFilters {
        std::iter::once((None, standings.len()))
            .chain(
                filters
                    .iter()
                    .map(|filter| (Some(*filter), count(standings, *filter)))
                    .filter(|(filter, count)| *count > 0 || self.filter == *filter),
            )
            .collect()
    }

    fn filters(
        &self,
        theme: &Theme,
        shown: ShownFilters,
        standings: &[Standing],
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ink = theme.warning;
        let quiet = theme.muted_foreground;
        let selected = shown
            .iter()
            .position(|(filter, _)| *filter == self.filter)
            .unwrap_or(0);
        let tally = move |filter: Option<Filter>, count: usize| {
            div()
                .font_features(tabular())
                .text_color(if filter == Some(Filter::Needs) {
                    ink
                } else {
                    quiet
                })
                .child(count.to_string())
        };
        let this = cx.weak_entity();
        if compact {
            let (current, total) = (shown[selected].0, standings.len());
            let all = move |filter: Option<Filter>| filter.map_or("All accounts", Filter::name);
            return DropdownMenu::new("status-filter")
                .width(FILTER_MENU_WIDTH)
                .trigger(
                    Button::new(
                        "status-filter-trigger",
                        current.map_or_else(
                            || plural(total, "account"),
                            |filter| filter.name().to_owned(),
                        ),
                    )
                    .variant(Variant::Outline)
                    .shows_value(),
                )
                .items(move |_, _| {
                    shown
                        .iter()
                        .map(|(filter, count)| {
                            let this = this.clone();
                            let filter = *filter;
                            MenuItem::action(all(filter), move |_, cx| {
                                this.update(cx, |manager, cx| manager.set_filter(filter, cx))
                                    .ok();
                            })
                            .end_slot(tally(filter, *count))
                            .checked(filter == current)
                        })
                        .collect()
                })
                .into_any_element();
        }
        let tabs = shown.clone();
        Tabs::new("status-filter", "Show", shown.len(), move |index| {
            let (filter, count) = tabs[index];
            Tab::new(filter_name(filter)).end_slot(tally(filter, count))
        })
        .selected(selected)
        .on_select(move |index, _, cx| {
            let filter = shown[index].0;
            this.update(cx, |manager, cx| manager.set_filter(filter, cx))
                .ok();
        })
        .into_any_element()
    }

    fn filter_slot(&self, filters: AnyElement) -> Div {
        div()
            .flex_none()
            .debug_selector(|| "toolbar-filters".into())
            .child(filters)
    }

    fn header_row(&self, theme: &Theme) -> Div {
        let layout = theme.layout;
        h_flex()
            .flex_none()
            .min_h(layout.toolbar)
            .gap(layout.space(2.0))
            .px(layout.space(3.0))
            .pt(layout.space(2.0))
            .pb(layout.space(1.0))
    }

    fn roster_header(
        &self,
        theme: &Theme,
        standings: &[Standing],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let measure = Measure { window, theme };
        let shown = self.shown_filters(&ROSTER_FILTERS, standings);
        let add = measure.button("Add account") + px(16.0);
        let compact =
            self.toolbar_room(window, theme) < measure.tabs(&shown) + layout.space(2.0) + add;
        self.header_row(theme)
            .child(self.filter_slot(self.filters(theme, shown, standings, compact, cx)))
            .child(
                div()
                    .flex_none()
                    .ml_auto()
                    .debug_selector(|| "toolbar-end".into())
                    .child(
                        Button::new("add-account", "Add account")
                            .start_slot(icon(Icon::Plus, theme.secondary_foreground).size(px(14.0)))
                            .disabled(AccountsStore::read(cx).open_error().is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
                    ),
            )
    }

    fn toolbar_room(&self, window: &Window, theme: &Theme) -> gpui::Pixels {
        let layout = theme.layout;
        window.viewport_size().width - layout.sidebar - layout.space(3.0) * 2.0
    }

    fn watch_header(
        &self,
        theme: &Theme,
        view: &SetupView,
        standings: &[Standing],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let setup = &view.setup;
        let can_stop = view.running + view.waiting > 0;
        let layout = theme.layout;
        let measure = Measure { window, theme };
        let shown = self.shown_filters(&RUN_FILTERS, standings);
        let gap = layout.space(2.0);
        let min_width =
            measure.label("Start") + layout.space(1.0) + measure.label(START_KEYS) + START_CHROME;
        let commands = gap * 2.0
            + measure.button("Edit")
            + if can_stop {
                gap + measure.button("Stop")
            } else {
                px(0.0)
            }
            + START_MENU;
        let room = self.toolbar_room(window, theme) - commands;
        let compact = !standings.is_empty() && room - measure.tabs(&shown) < min_width;
        let filters = if standings.is_empty() {
            px(0.0)
        } else if compact {
            measure.filter_button(&shown, self.filter)
        } else {
            measure.tabs(&shown)
        };
        let named = view.summary.as_ref().is_some_and(|name| {
            let name = measure.label(name) + measure.label(" ");
            room - filters - min_width >= name.min(SCRIPT_NAME_ROOM)
        });
        let fit = StartFit {
            compact,
            named,
            min_width,
        };
        self.header_row(theme)
            .when(!standings.is_empty(), |row| {
                row.child(self.filter_slot(self.filters(theme, shown, standings, fit.compact, cx)))
            })
            .child(
                h_flex()
                    .ml_auto()
                    .min_w_0()
                    .gap(gap)
                    .debug_selector(|| "toolbar-end".into())
                    .child(
                        Button::new("edit-setup", "Edit")
                            .variant(Variant::Ghost)
                            .on_click(cx.listener({
                                let id = setup.id();
                                move |this, _, window, cx| this.edit_setup(id, window, cx)
                            })),
                    )
                    .when(can_stop, |row| {
                        row.child(
                            Button::new("stop-setup", "Stop")
                                .variant(Variant::Ghost)
                                .on_click(cx.listener(|this, _, _, cx| this.stop_setup(cx))),
                        )
                    })
                    .child(self.start_controls(theme, view, fit, cx)),
            )
    }

    fn start_controls(
        &self,
        theme: &Theme,
        view: &SetupView,
        fit: StartFit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let id = view.setup.id();
        let launch = view.setup.launch;
        let scheduled = view.planned.is_some();
        let missing = if view.members.is_empty() {
            Some("Edit the setup to choose its accounts")
        } else if view.setup.queue.is_empty() {
            Some("Edit the setup to choose a script")
        } else {
            None
        };
        let startable = missing.is_none();
        let menu = DropdownMenu::new("start-options")
            .width(SCRIPT_MENU_WIDTH)
            .max_height(px(360.0))
            .align(Align::End)
            .trigger(
                Button::icon("start-options-trigger", Icon::ChevronDown, "Start options")
                    .variant(Variant::Primary)
                    .joined(Joined::Previous),
            )
            .items(move |_, _| {
                let item =
                    |label: &'static str, run: fn(&mut Manager, SetupId, &mut Context<Manager>)| {
                        let this = this.clone();
                        MenuItem::action(label, move |_, cx| {
                            this.update(cx, |manager, cx| run(manager, id, cx)).ok();
                        })
                    };
                let toggle = |label, on, edit: fn(&mut Manager, SetupId, &mut Context<Manager>)| {
                    item(label, edit).checked(on).keep_open()
                };
                vec![
                    item("Add to queue", |manager, id, cx| {
                        manager.start_setup(id, Conflicts::Enqueue, cx)
                    })
                    .disabled(!startable),
                    MenuItem::separator(),
                    MenuItem::header("Window"),
                    toggle(
                        "Open in a new window",
                        launch.new_window,
                        |manager, id, cx| {
                            manager.set_launch(id, |launch| launch.new_window ^= true, cx)
                        },
                    ),
                    toggle("Show in grid view", launch.grid, |manager, id, cx| {
                        manager.set_launch(id, |launch| launch.grid ^= true, cx)
                    }),
                    MenuItem::separator(),
                    item(
                        if scheduled {
                            "Edit schedule…"
                        } else {
                            "Schedule…"
                        },
                        Manager::edit_schedule,
                    ),
                ]
            });
        let name = view.summary.clone();
        h_flex()
            .min_w_0()
            .flex_shrink(1000.0)
            .child(
                Button::new(
                    "start-setup",
                    name.as_ref()
                        .map_or_else(|| "Start".to_owned(), |name| format!("Start {name}")),
                )
                .variant(Variant::Primary)
                .joined(Joined::Next)
                .flex_shrink(1.0)
                .min_w(fit.min_width)
                .when_some(missing, Button::tooltip)
                .disabled(!startable)
                .child(match name.filter(|_| fit.named) {
                    Some(name) => h_flex()
                        .min_w_0()
                        .gap(theme.space(1.0))
                        .child(div().flex_none().child("Start"))
                        .child(div().min_w_0().truncate().child(name)),
                    None => div().truncate().child("Start"),
                })
                .end_slot(
                    div()
                        .text_color(theme.primary_foreground.opacity(0.6))
                        .child("⌘⏎"),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.start_setup(id, Conflicts::Ask, cx)),
                ),
            )
            .child(menu)
    }

    fn edit_header(
        &mut self,
        theme: &Theme,
        setup: &Setup,
        scripts: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let typography = theme.typography;
        let id = setup.id();
        self.follow_queue(id, cx);
        let editing = self.editing.as_ref();
        let label = |text: &'static str| {
            div()
                .text_caption(typography)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let scripts: Rc<[PathBuf]> = scripts.into();
        let steps = editing
            .filter(|editing| !editing.queue.is_empty())
            .map(|editing| {
                let rows = Rc::new(StepRows {
                    this: cx.weak_entity(),
                    setup: id,
                    revision: editing.queue_revision,
                    queue: editing.queue.clone(),
                    focus: editing.step_focus.clone(),
                    scripts: scripts.clone(),
                });
                let moved = rows.clone();
                let list = v_flex()
                    .id("setup-steps")
                    .role(Role::List)
                    .aria_label("Scripts")
                    .max_h(STEPS_MAX_HEIGHT)
                    .pr(Scrollbar::GUTTER);
                div()
                    .relative()
                    .mx(-layout.space(1.0))
                    .child(mira_ui::nav::pane_start(editing.steps_scroll.clone()))
                    .child(
                        Sortable::new(
                            list,
                            Flow::Column,
                            editing.step_focus.iter().map(|focus| &focus.script),
                            move |(index, pose), _, cx| rows.render(index, pose, cx),
                            move |rows, to, _, cx| {
                                let step = moved.step(rows[0]);
                                moved
                                    .this
                                    .update(cx, |manager, cx| manager.move_step(&step, to, cx))
                                    .ok();
                            },
                        )
                        .pin_first(usize::from(editing.queue.len() == 1))
                        .scrolls(&editing.steps_scroll),
                    )
                    .child(mira_ui::nav::pane_end())
                    .child(Scrollbar::new(
                        "setup-steps-scrollbar",
                        editing.steps_scroll.clone(),
                    ))
            });
        let members_menu = {
            let this = cx.weak_entity();
            let all: Vec<(Account, SharedString)> = AccountsStore::read(cx)
                .accounts()
                .iter()
                .map(|account| {
                    let name = redacted::account_name(&account.id(), account.name.clone(), cx);
                    (account.clone(), name)
                })
                .collect();
            let setup = setup.clone();
            DropdownMenu::new("setup-accounts")
                .width(px(220.0))
                .max_height(px(360.0))
                .align(Align::End)
                .trigger(
                    Button::new("setup-accounts-trigger", "Choose accounts")
                        .variant(Variant::Outline)
                        .size(Size::Small)
                        .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)),
                )
                .items(move |_, _| {
                    all.iter()
                        .map(|(account, name)| {
                            let this = this.clone();
                            let toggled = account.clone();
                            let id = setup.id();
                            MenuItem::action(name.clone(), move |_, cx| {
                                this.update(cx, |manager, cx| {
                                    manager.toggle_member(id, &toggled, cx)
                                })
                                .ok();
                            })
                            .checked(setup.has(&account.id()))
                            .keep_open()
                        })
                        .collect()
                })
        };
        let error = (!redacted::on(cx))
            .then(|| editing.and_then(|editing| editing.error.clone()))
            .flatten();
        v_flex()
            .flex_none()
            .child(
                self.header_row(theme)
                    .items_end()
                    .children(editing.map(|editing| {
                        v_flex()
                            .gap(layout.space(1.0))
                            .w(px(200.0))
                            .child(label("Name"))
                            .map(|field| {
                                if redacted::on(cx) {
                                    field.child(redacted::hidden(cx))
                                } else {
                                    field.child(editing.name.clone())
                                }
                            })
                    }))
                    .child(div().flex_1())
                    .child(members_menu)
                    .child(
                        Button::new("done-editing", "Done")
                            .variant(Variant::Primary)
                            .size(Size::Small)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish_edit(window, cx);
                            })),
                    ),
            )
            .children(error.map(|error| {
                div()
                    .px(layout.space(3.0))
                    .pb(layout.space(2.0))
                    .text_caption(typography)
                    .text_color(theme.destructive)
                    .child(error)
            }))
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(layout.space(1.0))
                    .px(layout.space(3.0))
                    .pb(layout.space(2.0))
                    .child(label("Scripts"))
                    .children(steps)
                    .child(h_flex().child(add_script_menu(cx.weak_entity(), id, scripts))),
            )
    }

    fn card(
        &self,
        theme: &Theme,
        account: &Account,
        card: Card,
        frame: &Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let typography = theme.typography;
        let id = account.id();
        let display_name = redacted::account_name(&id, account.name.clone(), cx);
        let checked = self.checked.contains(&id);
        let focused = self.cursor.as_ref() == Some(&id)
            && self.focus.is_focused(window)
            && mira_ui::nav::keyboard_input(window, cx);
        let presence = frame.fleet.presence(&id);
        let open = presence.is_some_and(Presence::opened);
        let items = account_menu(
            cx.weak_entity(),
            account.clone(),
            presence.cloned(),
            frame.scripts.clone(),
            self.setup(cx).is_some(),
        );
        let more_items = items.clone();
        let tint = theme
            .primary
            .opacity(if theme.dark_mode { 0.1 } else { 0.05 });
        let surface = if checked {
            theme.background.blend(tint)
        } else {
            theme.card
        };
        let more = DropdownMenu::new(SharedString::from(format!(
            "card-more-{}",
            account.username
        )))
        .align(Align::End)
        .trigger(
            Button::icon(
                SharedString::from(format!("card-more-trigger-{}", account.username)),
                Icon::Ellipsis,
                format!("Account actions for {display_name}"),
            )
            .size(Size::XSmall)
            .hide_tooltip(),
        )
        .items(move |window, cx| more_items(window, cx));
        let reveal = |slot: Div| {
            if focused {
                slot
            } else {
                slot.invisible()
                    .group_hover(CARD_GROUP, |slot| slot.visible())
            }
        };
        let fix = card.standing.needs_you();
        let mut actions = card.actions.iter().enumerate().map(|(at, &action)| {
            let target = account.clone();
            Button::new(
                SharedString::from(format!("card-action-{at}-{}", account.username)),
                action.label(),
            )
            .variant(if fix && at == 0 {
                Variant::Outline
            } else {
                Variant::Ghost
            })
            .size(Size::XSmall)
            .on_click(cx.listener(move |this, _, _, cx| this.perform(action, &target, cx)))
        });
        let pinned = fix.then(|| actions.next()).flatten();
        let quick: Vec<Button> = actions.collect();
        let text = |line: &CardLine| {
            div()
                .min_w_0()
                .truncate()
                .text_color(mood_color(theme, line.mood))
                .child(match &line.activity {
                    Some(message) => format!("{} · {message}", line.text).into(),
                    None => line.text.clone(),
                })
        };
        let aside = |text: SharedString| {
            div()
                .flex_none()
                .font_features(tabular())
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let shown = |id: &'static str, line: &CardLine, queue: Option<SharedString>| {
            let id = SharedString::from(format!("{id}-{}", account.username));
            h_flex()
                .gap(layout.space(2.0))
                .child(match (&line.detail, &line.path) {
                    (Some((title, message)), path) => HoverCard::new(id, title.clone())
                        .placement(Placement::new(Side::Bottom, Align::Start))
                        .when_some(path.clone(), |card, path| card.path_row("Script", path))
                        .row("Error", message.clone(), Tone::Attention)
                        .child({
                            let ink = mood_color(theme, line.mood);
                            text(line)
                                .border_b_1()
                                .border_dashed()
                                .border_color(ink.opacity(0.5))
                                .hover(move |style| style.border_color(ink))
                        })
                        .into_any_element(),
                    (None, Some(path)) => HoverCard::new(id, display_name.clone())
                        .placement(Placement::new(Side::Bottom, Align::Start))
                        .path_row("Script", path.clone())
                        .when_some(line.activity.clone(), |card, message| {
                            card.row("Activity", message, Tone::Neutral)
                        })
                        .child(text(line).id("script-name").aria_description(path.clone()))
                        .into_any_element(),
                    (None, None) => text(line).into_any_element(),
                })
                .when(line.path.is_none() && line.detail.is_none(), |row| {
                    row.child(div().flex_1())
                })
                .children(line.time.clone().map(aside))
                .children(queue.map(aside))
        };
        let blank =
            matches!(&card.job, CardJob::Line(line) if line.text.is_empty() && line.time.is_none());
        let names_script = !blank && card.about() == About::Script;
        let (job_queue, below_queue) = if names_script {
            (card.queue.clone(), None)
        } else {
            (None, card.queue.clone())
        };
        let job = match &card.job {
            CardJob::Loading(Some(percent)) => h_flex()
                .gap(layout.space(2.0))
                .child(
                    div().flex_1().child(
                        SegmentedProgress::new(
                            SharedString::from(format!("loading-{}", account.username)),
                            format!("Loading {display_name}, {percent}%"),
                            100,
                        )
                        .part(usize::from(*percent), Tone::Success),
                    ),
                )
                .child(aside(format!("{percent}%").into())),
            CardJob::Loading(None) => h_flex().child(aside("Loading".into())),
            CardJob::Line(line) => shown("card-line", line, job_queue),
        };
        let status = div()
            .flex_none()
            .text_caption(typography)
            .text_color(if fix {
                theme.warning
            } else {
                theme.muted_foreground
            })
            .map(|status| {
                if focused {
                    status.invisible()
                } else {
                    status.group_hover(CARD_GROUP, |status| status.invisible())
                }
            })
            .child(card.standing.label());
        let line = typography.secondary_line + px(2.0);
        let fact = |glyph: Icon, label: &'static str, body: Div| {
            h_flex()
                .min_w_0()
                .h(line)
                .gap(layout.space(1.5))
                .child(fact_icon(theme, glyph, label))
                .child(body)
        };
        let below = match (&card.held, below_queue) {
            (Some(held), queue) => Some(shown("card-held", held, queue).flex_1().min_w_0()),
            (None, Some(queue)) => Some(h_flex().child(aside(queue))),
            (None, None) => None,
        }
        .map(|script| fact(Icon::FileCode, "Script", script));
        let place = (!card.place.text.is_empty())
            .then(|| fact(Icon::MapPin, "Location", text(&card.place)));
        let who = card.who.clone().map(|who| {
            fact(
                Icon::User,
                "Character",
                div().min_w_0().truncate().child(who),
            )
        });
        let (place, last) = match who {
            None if below.is_some() => (None, place),
            who => (place, who),
        };
        let clicked = id.clone();
        let element = v_flex()
            .id(SharedString::from(format!("account-{}", account.username)))
            .group(CARD_GROUP)
            .relative()
            .h_full()
            .min_w_0()
            .min_h(card_height(theme))
            .gap(layout.space(1.0))
            .p(layout.space(3.0))
            .rounded(theme.radius.control)
            .border_1()
            .map(|card| {
                if checked {
                    card.border_color(theme.ring).bg(tint)
                } else {
                    card.border_color(theme.surface_edge()).bg(theme.card)
                }
            })
            .role(Role::CheckBox)
            .aria_label(display_name.clone())
            .aria_description(match &card.queue {
                Some(queue) => format!("{} · {queue}", card.state).into(),
                None => card.state.clone(),
            })
            .aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.toggle(clicked.clone(), cx);
            }))
            .child(
                h_flex()
                    .min_w_0()
                    .h(typography.body_line)
                    .gap(layout.space(2.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when(!open, |name| name.text_color(theme.muted_foreground))
                            .child(display_name.clone()),
                    )
                    .child(status),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .text_size(typography.secondary)
                    .line_height(line)
                    .flex_1()
                    .when(!blank, |facts| {
                        let (glyph, label) = match card.about() {
                            About::Script => (Icon::FileCode, "Script"),
                            About::Login => (Icon::LogIn, "Login"),
                        };
                        facts.child(fact(glyph, label, job.flex_1().min_w_0()))
                    })
                    .children(below)
                    .children(place)
                    .when(last.is_some() || pinned.is_some(), |facts| {
                        facts.child(
                            h_flex()
                                .min_w_0()
                                .h(line)
                                .gap(layout.space(2.0))
                                .when(last.is_none(), |row| row.mt_auto())
                                .child(div().flex_1().min_w_0().children(last))
                                .children(pinned),
                        )
                    }),
            )
            .child(
                reveal(
                    h_flex()
                        .absolute()
                        .top(layout.space(3.0))
                        .right(layout.space(2.0))
                        .gap(px(2.0))
                        .pl(layout.space(5.0))
                        .bg(gpui::linear_gradient(
                            90.0,
                            gpui::linear_color_stop(surface.opacity(0.0), 0.0),
                            gpui::linear_color_stop(surface, 0.4),
                        )),
                )
                .children(quick)
                .child(more),
            )
            .when(focused, |card| {
                card.child(theme.ring_around(theme.ring, theme.radius.control, px(1.0)))
            });
        ContextMenu::new(
            SharedString::from(format!("account-menu-{}", account.username)),
            "Account actions",
        )
        .items(move |window, cx| items(window, cx))
        .child(element)
        .into_any_element()
    }

    fn perform(&mut self, action: CardAction, target: &Account, cx: &mut Context<Self>) {
        match action {
            CardAction::EditLogin => self.edit(Some(target), cx),
            CardAction::Restart => self.restart(target, cx),
            CardAction::LogIn | CardAction::Launch => self.launch(vec![target.clone()], cx),
            CardAction::Show => self.show_account(target.clone(), cx),
            CardAction::Stop => self.stop(vec![target.clone()], cx),
        }
    }

    fn selection_bar(
        &self,
        theme: &Theme,
        selected: Vec<Account>,
        frame: &Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let narrow = window.viewport_size().width - layout.sidebar < NARROW_BAR;
        let separator = || {
            div()
                .flex_none()
                .mx(layout.space(1.0))
                .w(px(1.0))
                .h(px(16.0))
                .bg(theme.border)
        };
        let presence = |account: &Account| frame.fleet.presence(&account.id());
        let bulk = |id: &'static str,
                    label: &'static str,
                    run: fn(&mut Manager, Vec<Account>, &mut Context<Manager>),
                    cx: &mut Context<Self>| {
            let targets = selected.clone();
            Button::new(id, label)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .on_click(cx.listener(move |this, _, _, cx| run(this, targets.clone(), cx)))
        };
        let menu_button = |id: &'static str, label: &'static str| {
            Button::new(id, label)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground))
        };
        let this = cx.weak_entity();
        let run = run_pick(selected.clone());
        let scripts = frame.scripts.clone();
        let runnable = selected
            .iter()
            .any(|account| !presence(account).is_some_and(Presence::broken));
        let run_menu = DropdownMenu::new("run-selected")
            .width(SCRIPT_MENU_WIDTH)
            .max_height(px(320.0))
            .trigger(menu_button("run-selected-trigger", "Run script"))
            .disabled(!runnable)
            .items(move |window, cx| {
                script_items(
                    &this,
                    &scripts,
                    "Recent",
                    Recents::Removable,
                    window,
                    cx,
                    run.clone(),
                )
            });
        let launchable = selected
            .iter()
            .any(|account| !presence(account).is_some_and(Presence::opened));
        let stoppable_any = !stoppable(
            selected
                .iter()
                .filter_map(|account| Some((account.id(), presence(account)?))),
            cx,
        )
        .is_empty();
        let closable = selected
            .iter()
            .any(|account| presence(account).is_some_and(Presence::opened));
        let ids: HashSet<AccountId> = selected.iter().map(Account::id).collect();
        let current = shared(&selected, |account| &account.server);
        let servers = ServerDirectory::servers(cx).to_vec();
        let this = cx.weak_entity();
        let server_items: Items = Rc::new(move |_, cx| {
            let this = this.clone();
            let ids = ids.clone();
            let pick: PickServer = Rc::new(move |server, _, cx| {
                this.update(cx, |manager, cx| {
                    manager.set_servers(ids.clone(), server, cx)
                })
                .ok();
            });
            server_items(
                &servers,
                current.as_ref().map(Option::as_deref),
                cx.theme(),
                &pick,
            )
        });
        let add_items: Option<Items> = (self.view == View::All).then(|| {
            let setups: Vec<(SetupId, SharedString)> = AccountsStore::read(cx)
                .setups()
                .iter()
                .map(|setup| {
                    (
                        setup.id(),
                        redacted::setup(setup.id(), setup.name.clone(), cx),
                    )
                })
                .collect();
            let this = cx.weak_entity();
            let targets = selected.clone();
            Rc::new(move |_: &mut Window, _: &mut App| {
                let mut items: Vec<MenuItem> = setups
                    .iter()
                    .map(|(id, name)| {
                        let id = *id;
                        targets_item(
                            &this,
                            &targets,
                            name.clone(),
                            move |manager, targets, _, cx| manager.add_to_setup(id, targets, cx),
                        )
                    })
                    .collect();
                if !items.is_empty() {
                    items.push(MenuItem::separator());
                }
                items.push(targets_item(
                    &this,
                    &targets,
                    "New setup",
                    |manager, targets, window, cx| manager.new_setup_from(targets, window, cx),
                ));
                items
            }) as Items
        });
        let settings: Vec<AnyElement> = if narrow {
            let add = add_items.clone();
            vec![
                DropdownMenu::new("selected-more")
                    .width(px(200.0))
                    .align(Align::End)
                    .trigger(menu_button("selected-more-trigger", "More"))
                    .items(move |window, cx| {
                        let mut items =
                            vec![MenuItem::submenu("Login server", server_items(window, cx))];
                        if let Some(add) = &add {
                            items.push(MenuItem::submenu("Add to setup", add(window, cx)));
                        }
                        items
                    })
                    .into_any_element(),
            ]
        } else {
            let mut menus = vec![
                DropdownMenu::new("selected-server")
                    .width(SERVER_MENU_WIDTH)
                    .max_height(px(360.0))
                    .trigger(menu_button("selected-server-trigger", "Login server"))
                    .items(move |window, cx| server_items(window, cx))
                    .into_any_element(),
            ];
            if let Some(add) = add_items {
                menus.push(
                    DropdownMenu::new("add-to-setup")
                        .width(px(200.0))
                        .max_height(px(320.0))
                        .trigger(menu_button("add-to-setup-trigger", "Add to setup"))
                        .items(move |window, cx| add(window, cx))
                        .into_any_element(),
                );
            }
            menus
        };
        h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .justify_center()
            .px(layout.space(3.0))
            .pt(layout.space(6.0))
            .pb(layout.space(3.0))
            .bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(theme.background.opacity(0.0), 0.0),
                gpui::linear_color_stop(theme.background, 0.45),
            ))
            .child(
                theme
                    .floating_bar()
                    .id("selection-bar")
                    .role(Role::Toolbar)
                    .aria_label("Selected accounts")
                    .max_w_full()
                    .child(
                        div()
                            .pr(px(2.0))
                            .font_weight(FontWeight::MEDIUM)
                            .font_features(tabular())
                            .whitespace_nowrap()
                            .child(format!("{} selected", selected.len())),
                    )
                    .child(
                        Button::icon("clear-selection", Icon::X, "Clear selection")
                            .size(Size::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.clear_selection(cx))),
                    )
                    .child(separator())
                    .when(launchable, |bar| {
                        bar.child(bulk("launch-selected", "Launch", Manager::launch, cx))
                    })
                    .child(run_menu)
                    .when(stoppable_any, |bar| {
                        bar.child(bulk("stop-selected", "Stop", Manager::stop, cx))
                    })
                    .when(closable, |bar| {
                        bar.child(bulk("close-selected", "Close", Manager::close, cx))
                    })
                    .child(separator())
                    .children(settings),
            )
    }

    fn empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div().flex().flex_1().items_center().justify_center().child(
            Empty::new("No accounts yet", "Add an account to launch it from here.").action(
                Button::new("add-first-account", "Add account")
                    .variant(Variant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
            ),
        )
    }

    fn form(&self, theme: &Theme, form: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let typography = theme.typography;
        let (username, password, other) = match form.error.clone() {
            Some(Problem::Username(message)) => (Some(message), None, None),
            Some(Problem::Password(message)) => (None, Some(message), None),
            Some(Problem::Other(message)) => (None, None, Some(message)),
            None => (None, None, None),
        };
        let this = cx.weak_entity();
        let pick: PickServer = Rc::new(move |server, _, cx| {
            this.update(cx, |manager, cx| {
                if let Some(form) = &mut manager.form {
                    form.server = server;
                }
                cx.notify();
            })
            .ok();
        });
        let servers = ServerDirectory::servers(cx).to_vec();
        let current = form.server.clone();
        let stats = current.as_deref().and_then(|name| {
            servers
                .iter()
                .find(|server| server.name == name)
                .map(|server| server_stats(server, theme))
        });
        let server = DropdownMenu::new("account-server")
            .max_height(px(320.0))
            .trigger(
                Button::new(
                    "account-server-trigger",
                    current.clone().unwrap_or_else(|| NO_SERVER.into()),
                )
                .variant(Variant::Outline)
                .w_full()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(layout.space(1.5))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(current.is_none(), |label| {
                                    label
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.muted_foreground)
                                })
                                .child(current.clone().unwrap_or_else(|| NO_SERVER.into())),
                        )
                        .child(div().flex_1())
                        .children(stats)
                        .child(small_icon(Icon::ChevronDown, theme.muted_foreground)),
                ),
            )
            .items(move |_, cx| {
                server_items(&servers, Some(current.as_deref()), cx.theme(), &pick)
            });
        let checking = matches!(
            ServerDirectory::status(cx),
            ServerCheckStatus::Idle | ServerCheckStatus::Running
        );
        let refresh = Button::icon("refresh-servers", Icon::RefreshCw, "Refresh servers")
            .variant(Variant::Ghost)
            .size(Size::XSmall)
            .icon_size(px(14.0))
            .busy(checking)
            .disabled(!checking && !ServerDirectory::status(cx).ready())
            .on_click(cx.listener(|_, _, _, cx| ServerDirectory::refresh(cx)));
        let body =
            v_flex()
                .gap(layout.space(4.0))
                .child(
                    h_flex()
                        .items_start()
                        .gap(layout.space(3.0))
                        .child(
                            div().flex_1().min_w_0().child(
                                Field::new("Username", form.username.clone()).error(username),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Field::new("Password", form.password.clone()).error(password),
                            ),
                        ),
                )
                .child(
                    Field::new("Display name", form.name.clone()).end_slot(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child("Optional"),
                    ),
                )
                .child(
                    Field::new("Login server", server).end_slot(
                        h_flex()
                            .h(typography.secondary_line)
                            .gap(layout.space(1.5))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(theme.muted_foreground)
                                    .child(server_note(ServerDirectory::status(cx))),
                            )
                            .child(refresh),
                    ),
                )
                .children(other.map(|error| {
                    div()
                        .text_size(typography.secondary)
                        .text_color(theme.destructive)
                        .child(error)
                }));
        let close = cx.listener(|this, _: &(), _, cx| this.close_form(cx));
        let redact = redacted::on(cx);
        Dialog::new(
            "account-form",
            form.open,
            if form.editing.is_some() {
                "Edit account"
            } else {
                "Add account"
            },
        )
        .body(if redact { redacted::hidden(cx) } else { body })
        .action(
            Button::new("cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
        )
        .action(
            Button::new("save", "Save")
                .variant(Variant::Primary)
                .disabled(redact)
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
        )
        .on_close(move |window, cx| close(&(), window, cx))
    }

    fn confirmation(
        &self,
        confirm: &Confirming,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dismiss = cx.listener(|this, _: &(), _, cx| this.dismiss(cx));
        let cancel = || {
            Button::new("confirm-cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                .into_any_element()
        };
        let confirmed = |id: &'static str, label: &'static str, variant: Variant| {
            Button::new(id, label)
                .variant(variant)
                .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
                .into_any_element()
        };
        let beside = |id: &'static str, label: &'static str, conflicts: Conflicts| {
            Button::new(id, label)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.start_beside(conflicts.clone(), cx)),
                )
                .into_any_element()
        };
        let (title, description, actions): (String, String, Vec<AnyElement>) = match &confirm.ask {
            Ask::Start { setup, name, busy } => (
                format!("Start {}?", redacted::setup(*setup, name.clone(), cx)),
                match busy
                    .members()
                    .map(|(id, name)| redacted::account_name(id, name.to_owned(), cx).to_string())
                    .collect::<Vec<_>>()
                    .as_slice()
                {
                    [one] => format!(
                        "{one} already has a script running or waiting. Replace stops it and \
                         clears the account's queue."
                    ),
                    many => format!(
                        "{} already have scripts running or waiting. Replace stops them and \
                         clears the accounts' queues.",
                        join_names(many)
                    ),
                },
                vec![
                    beside("confirm-skip", "Skip busy", Conflicts::Skip),
                    beside("confirm-enqueue", "Add to queue", Conflicts::Enqueue),
                    confirmed("confirm-replace", "Replace", Variant::Primary),
                ],
            ),
            Ask::Run {
                script, conflicts, ..
            } => {
                let one = conflicts.len() == 1;
                (
                    format!("Run {}?", script_catalog::name(script, cx)),
                    match conflicts.as_slice() {
                        [one] => format!(
                            "{} {}.",
                            redacted::account_name(&one.account, one.name.clone(), cx),
                            one.running
                        ),
                        many => format!(
                            "{} already have scripts running or waiting.",
                            join_names(
                                &many
                                    .iter()
                                    .map(|conflict| {
                                        redacted::account_name(
                                            &conflict.account,
                                            conflict.name.clone(),
                                            cx,
                                        )
                                        .to_string()
                                    })
                                    .collect::<Vec<_>>()
                            )
                        ),
                    },
                    vec![
                        cancel(),
                        confirmed(
                            "confirm-replace",
                            if one {
                                "Replace script"
                            } else {
                                "Replace scripts"
                            },
                            Variant::Primary,
                        ),
                    ],
                )
            }
            Ask::Stop { prompt, .. } => {
                let (title, description) = prompt.text(cx);
                (
                    title,
                    description,
                    vec![
                        cancel(),
                        confirmed(
                            "confirm-stop",
                            if prompt.many() {
                                "Stop scripts"
                            } else {
                                "Stop script"
                            },
                            Variant::Danger,
                        ),
                    ],
                )
            }
            Ask::Close { targets, running } => (
                match targets.as_slice() {
                    [one] => format!(
                        "Close {}?",
                        redacted::account_name(&one.id(), one.name.clone(), cx)
                    ),
                    many => format!("Close {} accounts?", many.len()),
                },
                match (targets.len(), running) {
                    (1, _) => "This stops its running script and logs it out.".to_owned(),
                    (_, 1) => "This stops 1 running script and logs them all out.".to_owned(),
                    (_, count) => {
                        format!("This stops {count} running scripts and logs them all out.")
                    }
                },
                vec![
                    cancel(),
                    confirmed(
                        "confirm-close",
                        if targets.len() == 1 {
                            "Close account"
                        } else {
                            "Close accounts"
                        },
                        Variant::Danger,
                    ),
                ],
            ),
            Ask::ChangeScript { .. } => (
                "Change script?".to_owned(),
                "This step stops using its preset. You can still use the preset in Scripts."
                    .to_owned(),
                vec![
                    cancel(),
                    confirmed("confirm-change-script", "Change script", Variant::Primary),
                ],
            ),
            Ask::Remove { account } => {
                let name = redacted::account_name(&account.id(), account.name.clone(), cx);
                (
                    format!("Remove {name}?"),
                    format!(
                        "This deletes the saved login and settings for {name} and takes it out of any \
                     setups."
                    ),
                    vec![
                        cancel(),
                        confirmed("confirm-remove", "Remove account", Variant::Danger),
                    ],
                )
            }
            Ask::Delete { setup, name, .. } => {
                let name = redacted::setup(*setup, name.clone(), cx);
                (
                    format!("Delete {name}?"),
                    format!("The accounts in {name} stay in Mira. Only the setup is deleted."),
                    vec![
                        cancel(),
                        confirmed("confirm-delete", "Delete setup", Variant::Danger),
                    ],
                )
            }
        };
        actions
            .into_iter()
            .fold(
                Dialog::new("confirm", confirm.open, title)
                    .alert()
                    .when(!description.is_empty(), |dialog| {
                        dialog.description(description)
                    })
                    .when(matches!(confirm.ask, Ask::Start { .. }), |dialog| {
                        dialog.footer_start_slot(cancel())
                    }),
                |dialog, action| dialog.action(action),
            )
            .on_close(move |window, cx| dismiss(&(), window, cx))
    }
}

impl Render for Manager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.window(window, cx).into_any_element();
        let Some(warning) = crate::windows::settings::save_warning(cx) else {
            return content;
        };
        v_flex()
            .size_full()
            .window_surface(cx.theme())
            .child(div().flex_1().min_h_0().child(content))
            .child(warning)
            .into_any_element()
    }
}

impl Manager {
    fn window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let hours: LazyCell<Hours> = LazyCell::new(Hours::of_this_mac);
        self.leave_missing_setup(cx);
        let frame = self.frame(cx);
        let selected_setup = match self.view {
            View::All => None,
            View::Setup(id) => frame.fleet.setup(id),
        };
        let setup = selected_setup.map(|view| &view.setup);
        let editing = setup.as_ref().is_some_and(|setup| {
            self.editing
                .as_ref()
                .is_some_and(|editing| editing.setup == setup.id())
        });
        let standings: Vec<Standing> = frame.cards.iter().map(|(_, card)| card.standing).collect();
        self.keep_clock(frame.fleet.timed, cx);
        self.columns = theme.account_columns(window.viewport_size().width - layout.sidebar);
        mira_ui::nav::set_scroll_root(&self.grid_scroll, window, cx);
        let title_bar = self.title_bar(window, cx);
        let loaded = AccountsStore::read(cx).open_error().is_none();
        let sidebar = loaded.then(|| self.sidebar(&theme, &frame.fleet, &hours, cx));
        let selected = if self.checked.is_empty() {
            Vec::new()
        } else {
            self.checked_accounts(cx)
        };
        let content = match AccountsStore::read(cx).open_error() {
            Some(error) => {
                let path = AccountsStore::read(cx).path().to_owned();
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        Empty::new("Couldn't load your accounts", error.clone())
                            .action(
                                Button::new("accounts-retry", "Try again")
                                    .variant(Variant::Primary)
                                    .on_click(cx.listener(|_, _, _, cx| AccountsStore::reload(cx))),
                            )
                            .action(
                                Button::new("accounts-show", "Show in Finder")
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            ),
                    )
                    .into_any_element()
            }
            None if AccountsStore::read(cx).accounts().is_empty() => {
                self.empty(cx).into_any_element()
            }
            None => {
                let header = match selected_setup {
                    Some(view) if editing => self
                        .edit_header(&theme, &view.setup, &frame.scripts, cx)
                        .into_any_element(),
                    Some(view) => self
                        .watch_header(&theme, view, &standings, window, cx)
                        .into_any_element(),
                    None => self
                        .roster_header(&theme, &standings, window, cx)
                        .into_any_element(),
                };
                let query = self.search.read(cx).text().to_owned();
                let shown: Vec<AnyElement> = frame
                    .cards
                    .iter()
                    .filter(|(account, card)| {
                        self.filter
                            .is_none_or(|filter| filter.admits(card.standing))
                            && card.matches(account, &query)
                    })
                    .map(|(account, card)| {
                        self.card(&theme, account, card.clone(), &frame, window, cx)
                    })
                    .collect();
                let grid = if shown.is_empty() {
                    let unfilled = selected_setup
                        .filter(|view| view.members.is_empty())
                        .map(|view| &view.setup);
                    let empty = match (query.trim(), unfilled) {
                        ("", Some(_)) if editing => {
                            Empty::new("No accounts in this setup", "Choose accounts to add some.")
                        }
                        ("", Some(setup)) => Empty::new(
                            "No accounts in this setup",
                            "Edit the setup to choose its accounts.",
                        )
                        .action(
                            Button::new("edit-empty-setup", "Edit").on_click(cx.listener({
                                let id = setup.id();
                                move |this, _, window, cx| this.edit_setup(id, window, cx)
                            })),
                        ),
                        ("", None) => {
                            Empty::new("No accounts here", "No account has this status right now.")
                        }
                        _ => Empty::new("No accounts match", "Try a different search."),
                    };
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(empty)
                        .into_any_element()
                } else {
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("accounts-grid")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&self.grid_scroll)
                                .grid()
                                .grid_cols(self.columns as u16)
                                .content_start()
                                .gap(layout.space(2.0))
                                .px(layout.space(3.0))
                                .pt(layout.space(1.0))
                                .pb(if selected.is_empty() {
                                    layout.space(3.0)
                                } else {
                                    BAR_ROOM
                                })
                                .children(shown),
                        )
                        .child(Scrollbar::new(
                            "accounts-scrollbar",
                            self.grid_scroll.clone(),
                        ))
                        .into_any_element()
                };
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(header)
                    .children(self.notice.as_ref().map(|notice| {
                        div()
                            .flex_none()
                            .px(layout.space(3.0))
                            .pb(layout.space(2.0))
                            .child(Alert::new("notice", Tone::Danger, notice.text.clone()))
                    }))
                    .child(grid)
                    .when(!selected.is_empty(), |content| {
                        content.child(self.selection_bar(&theme, selected, &frame, window, cx))
                    })
                    .into_any_element()
            }
        };
        let form = self.form.as_ref().map(|form| self.form(&theme, form, cx));
        let schedule = self
            .schedule
            .as_ref()
            .map(|form| self.schedule_dialog(&theme, form, *hours, cx));
        let confirmation = self
            .confirm
            .as_ref()
            .map(|confirm| self.confirmation(confirm, cx));
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(&theme)
            .key_context(format!("{FOCUS_SCOPE} {}", super::CONTEXT).as_str())
            .id("manager")
            .role(Role::Group)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .when(loaded && !self.dialog_open(), |root| {
                root.on_action(cx.listener(|this, _: &AddAccount, _, cx| this.edit(None, cx)))
                    .on_action(
                        cx.listener(|this, _: &NewSetup, window, cx| this.new_setup(window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &StartSetup, _, cx| this.start_current(cx)))
                    .on_action(
                        cx.listener(|this, _: &text_field::SelectAll, _, cx| this.select_shown(cx)),
                    )
                    .on_action(cx.listener(|this, _: &ClearSelection, window, cx| {
                        if this.editing.is_some() {
                            this.finish_edit(window, cx);
                        } else {
                            this.clear_selection(cx);
                        }
                    }))
                    .on_action(text_field::Find::in_search(&self.search))
            })
            .on_key_down(cx.listener(Self::key_down))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(title_bar)
            .children(schedules::paused_by(cx).map(|problem| {
                let recovery = match problem {
                    script_inputs::RecoveryProblem::Unsupported => {
                        "Update Mira to read saved inputs."
                    }
                    _ => "Open View → Client, then View → Scripts to recover saved inputs.",
                };
                let message = format!("{recovery} {}", schedules::RECOVERY_WARNING);
                div()
                    .flex_none()
                    .px(layout.space(3.0))
                    .pb(layout.space(2.0))
                    .child(
                        Alert::new("paused-schedules", Tone::Warning, "Schedules paused")
                            .body(message),
                    )
            }))
            .children(schedules::unsaved(cx).map(|warning| {
                div()
                    .flex_none()
                    .px(layout.space(3.0))
                    .pb(layout.space(2.0))
                    .child(Alert::new("unsaved-schedules", Tone::Danger, warning))
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(sidebar)
                    .child(content),
            )
            .children(
                self.dotnet
                    .as_ref()
                    .and_then(|notice| notice.layer(window, cx)),
            )
            .children(form)
            .children(schedule)
            .children(confirmation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{
        jobs::ScriptPhase,
        presence::{
            Login,
            fixtures::{online, signing_in},
        },
    };

    #[test]
    fn filters_count_the_accounts_they_name() {
        let standings = [
            online("a.ts", ScriptPhase::Finished),
            online("a.ts", ScriptPhase::Running),
            online("a.ts", ScriptPhase::Queued),
            online("a.ts", ScriptPhase::NeedsInput),
            online("a.ts", ScriptPhase::Failed("Bank is full".into())),
            online("a.ts", ScriptPhase::Loaded),
            signing_in(Login::LoggedOut),
            Presence::Closed(None),
        ]
        .map(|presence| presence.standing());
        let counts = |filters: &[Filter]| -> Vec<_> {
            filters
                .iter()
                .map(|filter| (filter.name(), count(&standings, *filter)))
                .collect()
        };
        assert_eq!(
            counts(&RUN_FILTERS),
            [
                ("Done", 1),
                ("Working", 2),
                ("Needs you", 2),
                ("Not started", 3)
            ]
        );
        assert_eq!(
            counts(&ROSTER_FILTERS),
            [("Working", 2), ("Needs you", 2), ("Offline", 2)]
        );
    }
}
