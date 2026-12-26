use std::{cell::Cell, rc::Rc};

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div, px,
};
use mira_ui::primitives::{
    Button, DropdownMenu, Input, ListItem, MenuItem, MenuList, Menubar, Select, Switch, VirtualList,
};
use serde_json::Value;

fn tree(cx: &mut VisualTestContext) -> Value {
    cx.run_until_parked();
    let dump = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    serde_json::from_str(&dump).unwrap()
}

fn node<'a>(tree: &'a Value, name: &str) -> &'a Value {
    let mut matches = tree["nodes"]
        .as_object()
        .unwrap()
        .values()
        .filter(|node| node["aria"]["label"] == name);
    let result = matches.next().unwrap_or_else(|| panic!("missing {name}"));
    assert!(matches.next().is_none(), "ambiguous {name}");
    result
}

fn control<'a>(tree: &'a Value, name: &str) -> &'a Value {
    &node(tree, name)["aria"]
}

fn offers(control: &Value, action: &str) -> bool {
    control["on_action"]
        .as_array()
        .is_some_and(|actions| actions.iter().any(|a| a == action))
}

struct Controls {
    search: Entity<Input>,
    password: Entity<Input>,
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                Menubar::new("bar", "Game").menu(Button::new("windows", "Windows"), |_, _| {
                    vec![MenuItem::action("Scripts", |_, _| {})]
                }),
            )
            .child(
                DropdownMenu::new("tabs")
                    .trigger(Button::new("pin", "Pin to tab"))
                    .items(|_, _| vec![MenuItem::action("Second", |_, _| {})]),
            )
            .child(
                Select::new("quit", "Quit shortcut", ["Hold", "Double press"], Some(0))
                    .on_select(|_, _, _| {}),
            )
            .child(self.search.clone())
            .child(self.password.clone())
            .child(Switch::new("redact", "Redact", true).on_toggle(|_, _, _| {}))
            .child(
                Button::new("run", "Run")
                    .disabled(true)
                    .on_click(|_, _, _| {}),
            )
            .child(MenuList::new(
                "menu",
                "Actions",
                vec![
                    MenuItem::action("Edit inputs", |_, _| {}).disabled(true),
                    MenuItem::action("Load script", |_, _| {}),
                ],
            ))
    }
}

#[gpui::test]
fn advertised_actions_and_privacy(cx: &mut TestAppContext) {
    const SECRET: &str = "cu-test-canary";
    cx.update(mira_ui::init);
    let password = cx.new(|cx| {
        let mut input = Input::new("Token", cx).password();
        input.set_text(SECRET, cx);
        input
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Controls {
            search: cx.new(|cx| Input::new("Search scripts", cx).search()),
            password: password.clone(),
        }
    });
    cx.simulate_accessibility_activation();
    let initial = tree(cx);
    password.update(cx, |input, cx| input.reveal(true, cx));
    let revealed = tree(cx);
    for dump in [&initial, &revealed] {
        assert_eq!(control(dump, "Token")["role"], "PasswordInput");
    }
    assert_eq!(control(&initial, "Show Token")["role"], "Button");
    assert_eq!(control(&revealed, "Hide Token")["role"], "Button");
    let click = |label| offers(control(&initial, label), "Click");
    let quit = control(&initial, "Quit shortcut");
    let search = control(&initial, "Search scripts");
    let redact = control(&initial, "Redact");

    // The middle column records the unmodified UI at 257ca6f02.
    let checks = [
        ("Windows offers Click", false, click("Windows")),
        ("Pin to tab offers Click", false, click("Pin to tab")),
        ("Select offers Click", false, click("Quit shortcut")),
        (
            "Select exposes current choice",
            true,
            quit["value"] == "Hold",
        ),
        ("Search offers Focus", true, offers(search, "Focus")),
        ("Search offers SetValue", false, offers(search, "SetValue")),
        ("Enabled item offers Click", true, click("Load script")),
        ("Disabled item omits Click", false, !click("Edit inputs")),
        ("Disabled button omits Click", true, !click("Run")),
        (
            "Switch exposes state and Click",
            true,
            redact["toggled"] == "True" && click("Redact"),
        ),
        (
            "Hidden token stays private",
            true,
            !initial.to_string().contains(SECRET),
        ),
        (
            "Revealed token stays private",
            false,
            !revealed.to_string().contains(SECRET),
        ),
    ];
    let before = checks.iter().filter(|(_, pass, _)| *pass).count();
    let now = checks.iter().filter(|(_, _, pass)| *pass).count();
    println!(
        "Component checks out of {}: baseline {before}, current {now}",
        checks.len()
    );

    for (name, before, now) in checks {
        let result = match (before, now) {
            (true, true) => "pass",
            (false, true) => "fixed",
            (false, false) => "gap",
            (true, false) => "regression",
        };
        println!("{result:>10}  {name}");
    }
    assert_eq!(now, checks.len());
}

struct Rows {
    count: usize,
    selected: usize,
    builds: Rc<Cell<usize>>,
}

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let builds = self.builds.clone();
        VirtualList::new("scripts", "Scripts", self.count, move |i| {
            builds.set(builds.get() + 1);
            ListItem::new(format!("Script {i}"))
        })
        .height(px(240.))
        .selected(Some(self.selected))
        .on_select(|_, _, _| {})
    }
}

#[gpui::test]
fn virtual_list_cost_at_a_fixed_viewport(cx: &mut TestAppContext) {
    cx.update(mira_ui::init);
    let builds = Rc::new(Cell::new(0));
    let (list, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Rows {
            count: 100,
            selected: 0,
            builds: builds.clone(),
        }
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    for end in [false, true] {
        let measure = |count, cx: &mut VisualTestContext| {
            let selected = if end { count - 1 } else { 0 };
            builds.set(0);
            list.update(cx, |list, cx| {
                list.count = count;
                list.selected = selected;
                cx.notify();
            });
            let dump = tree(cx);
            let rows: Vec<_> = dump["nodes"]
                .as_object()
                .unwrap()
                .values()
                .map(|node| &node["aria"])
                .filter(|aria| aria["role"] == "ListBoxOption")
                .collect();
            let label = format!("Script {selected}");
            let selection: Vec<_> = rows
                .iter()
                .filter(|row| row["selected"] == true)
                .map(|row| row["label"].as_str().unwrap())
                .collect();
            assert_eq!(selection, [label.as_str()]);
            println!(
                "{count} items, selected {selected}: {} options, {} row builds",
                rows.len(),
                builds.get()
            );
            (rows.len(), builds.get())
        };
        assert_eq!(measure(100, cx), measure(10_000, cx));
    }
}

use gpui::accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId};
use mira_ui::primitives::{Dialog, InputEvent};

fn request(tree: &Value, label: &str, action: Action) -> ActionRequest {
    let node = node(tree, label);
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: NodeId(node["accesskit_id"].as_str().unwrap().parse().unwrap()),
        data: None,
    }
}

fn send(cx: &mut VisualTestContext, request: ActionRequest) {
    cx.update(|window, cx| window.simulate_a11y_action(request, cx));
}

struct Overlay {
    open: bool,
    search: Entity<Input>,
    changes: usize,
    selected: Vec<usize>,
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        div()
            .size_full()
            .child(self.search.clone())
            .child(Button::new("run", "Run").on_click(|_, _, _| panic!("covered button pressed")))
            .child(
                VirtualList::new("items", "Results", 12, |i| {
                    ListItem::new(format!("Row {i}"))
                })
                .height(px(213.))
                .on_select(|_, _, _| {}),
            )
            .child(
                Dialog::new("dialog", self.open, "Confirm")
                    .body(
                        Select::new("quit", "Quit shortcut", ["Hold", "Double press"], Some(0))
                            .on_select(move |index, _, cx| {
                                view.update(cx, |this, _| this.selected.push(index))
                                    .unwrap()
                            }),
                    )
                    .action(Button::new("cancel", "Cancel").on_click(|_, _, _| {})),
            )
    }
}

#[gpui::test]
fn search_edits_are_undoable_and_a_modal_blocks_stale_actions(cx: &mut TestAppContext) {
    cx.update(mira_ui::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let search = cx.new(|cx| Input::new("Search scripts", cx).search());
        cx.subscribe(&search, |this: &mut Overlay, _, event, _| match event {
            InputEvent::Changed => this.changes += 1,
            InputEvent::Submitted => panic!("SetValue submitted the form"),
        })
        .detach();
        Overlay {
            open: false,
            search,
            changes: 0,
            selected: vec![],
        }
    });
    cx.simulate_accessibility_activation();
    let initial = tree(cx);
    let focus = || request(&initial, "Search scripts", Action::Focus);
    let write = |value: &str| ActionRequest {
        data: Some(ActionData::Value(value.into())),
        ..request(&initial, "Search scripts", Action::SetValue)
    };
    let results = || request(&initial, "Results", Action::Focus);
    send(cx, results());
    let focused = tree(cx);
    assert_eq!(
        focused["nodes"][focused["gpui_focus"].as_str().unwrap()]["aria"]["label"],
        "Results"
    );
    send(cx, focus());
    send(cx, write("🦀 daily"));
    send(cx, write("🦀 daily"));
    assert_eq!(control(&tree(cx), "Search scripts")["value"], "🦀 daily");
    view.read_with(cx, |view, _| assert_eq!(view.changes, 1));
    cx.simulate_keystrokes("cmd-z");
    view.read_with(cx, |view, cx| {
        assert!(view.search.read(cx).text().is_empty())
    });

    view.update(cx, |view, cx| {
        view.open = true;
        cx.notify();
    });
    send(cx, request(&initial, "Run", Action::Click));
    send(cx, focus());
    send(cx, write("blocked"));
    send(cx, results());
    let modal = tree(cx);
    assert!(modal["nodes"].as_object().unwrap().values().any(|node| {
        let aria = &node["aria"];
        aria["role"] == "Dialog" && aria["label"] == "Confirm" && aria["modal"] == true
    }));
    let focused = &modal["nodes"][modal["gpui_focus"].as_str().unwrap()]["aria"]["label"];
    assert_ne!(focused, "Search scripts");
    assert_ne!(focused, "Results");
    view.read_with(cx, |view, cx| {
        assert!(view.search.read(cx).text().is_empty())
    });
    send(cx, request(&modal, "Quit shortcut", Action::Click));
    let menu = tree(cx);
    send(cx, request(&menu, "Double press", Action::Click));
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.selected, [1]));
}

struct Clipped {
    offset: f32,
    selections: usize,
}

impl Render for Clipped {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(180.))
            .child(div().relative().overflow_hidden().h(px(40.)).child(
                div().absolute().top(px(self.offset)).child(
                    Button::new("row", "Pick script").on_click(cx.listener(|this, _, _, _| {
                        this.selections += 1;
                    })),
                ),
            ))
            .child(Button::new("run", "Run").on_click(|_, _, _| {
                panic!("a clipped row activated the footer");
            }))
    }
}

#[gpui::test]
fn a_clipped_row_never_presses_the_footer(cx: &mut TestAppContext) {
    cx.update(mira_ui::init);
    let (view, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Clipped {
            offset: 0.,
            selections: 0,
        }
    });
    cx.simulate_accessibility_activation();
    let initial = tree(cx);
    for (offset, selections) in [(35., 1), (45., 1)] {
        view.update(cx, |view, cx| {
            view.offset = offset;
            cx.notify();
        });
        send(cx, request(&initial, "Pick script", Action::Click));
        view.read_with(cx, |view, _| assert_eq!(view.selections, selections));
    }
}
