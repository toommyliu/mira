use std::path::PathBuf;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, h_flex,
    primitives::{Button, Dialog, DialogBackdrop, DialogFocus, button::Variant},
};

use super::inputs_form::{self, InputsForm, Submitted, reveal_item};
use crate::{
    script_inputs::{self, Values},
    tabs::{
        inspector,
        queue::QueuedJobId,
        script::{Purpose, Script},
        script_catalog,
    },
};

pub(super) enum InputsEvent {
    Start(Values),
    Closed,
}

impl EventEmitter<InputsEvent> for InputsDialog {}

pub(super) struct InputsDialog {
    script: PathBuf,
    purpose: Purpose,
    path_changed: bool,
    running: bool,
    pub(super) running_preset: Option<String>,
    form: Entity<InputsForm>,
    open: bool,
    scroll: ScrollHandle,
    cursor: Option<usize>,
    focus: Option<FocusHandle>,
    reveal: Option<usize>,
    pub(super) over: Option<DialogBackdrop>,
    pub(super) dialog_focus: DialogFocus,
    _watch: [Subscription; 2],
}

impl InputsDialog {
    pub(super) fn new(
        script: PathBuf,
        (read, unread): inspector::Inspected,
        purpose: Purpose,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = cx.new(|cx| {
            InputsForm::saved(
                inputs_form::ScriptFile::new(&script, None),
                read,
                unread,
                cx,
            )
        });
        let watch = [
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe(&form, |this, _, _: &Submitted, cx| this.accept(cx)),
        ];
        let mut dialog = Self {
            script,
            purpose,
            path_changed: false,
            running: false,
            running_preset: None,
            form,
            open: true,
            scroll: ScrollHandle::new(),
            cursor: None,
            focus: None,
            reveal: None,
            over: None,
            dialog_focus: DialogFocus::new(cx),
            _watch: watch,
        };
        dialog.focus_first(cx);
        dialog
    }

    pub(super) fn script(&self) -> &PathBuf {
        &self.script
    }

    pub(super) fn open(&self) -> bool {
        self.open
    }

    pub(super) fn job(&self) -> Option<QueuedJobId> {
        match self.purpose {
            Purpose::Start(job) => Some(job),
            Purpose::Fill | Purpose::Edit => None,
        }
    }

    pub(super) fn ask_to_start(&mut self, job: QueuedJobId, cx: &mut Context<Self>) {
        self.purpose = Purpose::Start(job);
        self.running_preset = None;
        cx.notify();
    }

    pub(super) fn run_changed(&mut self, script: &Script, cx: &mut Context<Self>) {
        if self.purpose != Purpose::Edit {
            return;
        }
        let running = script.status().live && script.entry() == Some(&self.script);
        let preset = script.jobs.preset().filter(|_| running).and_then(|id| {
            script_inputs::inputs(&self.script, cx)?
                .preset(id)
                .map(|p| &p.name)
        });
        if running != self.running || preset != self.running_preset.as_ref() {
            self.running = running;
            self.running_preset = preset.cloned();
            cx.notify();
        }
    }

    fn focus_first(&mut self, cx: &mut Context<Self>) {
        let form = self.form.read(cx);
        let field = form.errored(cx).first().copied().or_else(|| {
            form.definition().and_then(|definition| {
                (0..definition.fields().len()).find(|&field| form.text(field).is_some())
            })
        });
        self.reveal = field;
        self.focus = field.and_then(|field| form.focus_handle(field, cx));
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.step(1, cx) {
            return;
        }
        match self.purpose {
            Purpose::Start(_) if script_inputs::unreadable(&self.script, cx) => {}
            Purpose::Start(_) => {
                let form = self.form.read(cx);
                if !form.current() {
                    self.path_changed = true;
                    cx.notify();
                    return;
                }
                let Some(values) = form.ready_values(cx) else {
                    return;
                };
                cx.emit(InputsEvent::Start(values));
                self.close(cx);
            }
            Purpose::Fill | Purpose::Edit => self.close(cx),
        }
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.reveal = None;
        cx.emit(InputsEvent::Closed);
        cx.notify();
    }

    fn field_row(&self, field: usize, cx: &gpui::App) -> usize {
        let recovery = cx
            .global::<script_inputs::ScriptInputStore>()
            .open_error()
            .is_some();
        usize::from(recovery) + self.form.read(cx).item_of(field, cx)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let form = self.form.read(cx);
        let Some(field) = form.step(self.cursor, by, cx) else {
            return false;
        };
        let item = self.field_row(field, cx);
        let focus = form.focus_handle(field, cx);
        let margin = cx.theme().space(1.0);
        reveal_item(&self.scroll, item, margin, margin);
        self.cursor = Some(field);
        self.focus = focus;
        cx.notify();
        true
    }

    fn description(&self) -> Option<&'static str> {
        if self.path_changed {
            return Some("This script points to a different file. Close and reopen its inputs.");
        }
        match self.purpose {
            Purpose::Fill => Some("Fill in the inputs before this script runs."),
            Purpose::Start(_) => Some("Fill in the inputs to run this script."),
            Purpose::Edit if self.running => {
                Some("Changes apply to the next run. Presets stay the same.")
            }
            Purpose::Edit => None,
        }
    }
}

impl Render for InputsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(focus) = self.focus.take() {
            window.defer(cx, move |window, cx| {
                window.defer(cx, move |window, cx| window.focus(&focus, cx));
            });
        }
        let theme = cx.theme().clone();
        let body = inputs_form::elements(&self.form, &theme, cx);
        let reveal = self.reveal.map(|field| {
            let item = self.field_row(field, cx);
            let margin = theme.space(1.0);
            let scroll = self.scroll.clone();
            let this = cx.weak_entity();
            canvas(
                move |_, window, cx| {
                    if reveal_item(&scroll, item, margin, margin) {
                        window.request_animation_frame();
                    } else {
                        let _ = this.update(cx, |dialog, _| dialog.reveal = None);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_0()
        });
        let errors = self.form.read(cx).errored(cx).len();
        let title: SharedString = script_catalog::name(&self.script, cx);
        let start = self.job().is_some();
        let blocked = start && script_inputs::unreadable(&self.script, cx);
        let steps = (errors > 0).then(|| {
            let step = cx.listener(|this, by: &isize, _, cx| {
                this.step(*by, cx);
            });
            h_flex()
                .id("script-inputs-errors")
                .role(gpui::Role::Toolbar)
                .aria_label("Input errors")
                .gap(theme.space(0.5))
                .children(inputs_form::error_steps(errors, &theme, step))
        });
        let dialog = Dialog::new(
            SharedString::from(format!("script-inputs-{}", cx.entity_id())),
            self.open,
            title,
        )
        .when_some(
            self.running_preset
                .as_ref()
                .map(|name| {
                    format!("Running {name}. Edits change the saved inputs for the next run.")
                })
                .or_else(|| self.description().map(str::to_owned)),
            Dialog::description,
        )
        .when_some(
            inputs_form::presets::control(&self.form, false, cx),
            Dialog::header_end_slot,
        )
        .max_height((window.viewport_size().height * 0.6).min(px(480.0)))
        .scroll(self.scroll.clone())
        .when_some(self.over, Dialog::over)
        .focus(self.dialog_focus.clone())
        .when_some(inputs_form::global_alert(cx), Dialog::body);
        let dialog = body
            .into_iter()
            .chain(reveal.map(IntoElement::into_any_element))
            .fold(dialog, Dialog::body);
        div().child(
            dialog
                .when_some(steps, Dialog::footer_start_slot)
                .when(start, |dialog| {
                    dialog.action(
                        Button::new("script-inputs-cancel", "Cancel")
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                })
                .action(
                    Button::new("script-inputs-accept", if start { "Run" } else { "Done" })
                        .variant(Variant::Primary)
                        .disabled(blocked)
                        .on_click(cx.listener(|this, _, _, cx| this.accept(cx))),
                )
                .on_close({
                    let this = cx.weak_entity();
                    move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.close(cx));
                    }
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use gpui::{
        Focusable as _, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext, px,
    };
    use mira_ui::FOCUS_SCOPE;
    use serde_json::json;

    use super::*;
    use crate::{
        scripting::{self, catalog::file_name},
        tabs::inspector::InputRead,
        test_support::held,
    };

    const HUNT: &str = r#"export const inputs = {
        kills: { type: "number", label: "Kills", integer: true, min: 1, default: 5 },
        monster: { type: "string", label: "Monster", required: true },
    };"#;

    struct Host {
        focus: FocusHandle,
        dialog: Entity<InputsDialog>,
        events: Vec<&'static str>,
        started: Option<Values>,
        _events: Subscription,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme();
            div()
                .key_context(FOCUS_SCOPE)
                .track_focus(&self.focus)
                .size_full()
                .bg(theme.background)
                .text_color(theme.foreground)
                .font_family(theme.font_family.clone())
                .text_size(theme.typography.body)
                .child(self.dialog.clone())
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder = std::env::temp_dir().join(format!(
            "mira-inputs-dialog-{name}-{:x}",
            u64::from_ne_bytes(random)
        ));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn read(script: &Path) -> InputRead {
        let text = fs::read_to_string(script).unwrap();
        Ok(script_inputs::extract(&file_name(script), script, &text).unwrap())
    }

    fn values(value: serde_json::Value) -> Values {
        value.as_object().unwrap().clone()
    }

    fn host<'a>(
        cx: &'a mut TestAppContext,
        folder: &Path,
        source: &str,
        purpose: Purpose,
    ) -> (&'a mut VisualTestContext, Entity<Host>, std::path::PathBuf) {
        let script = folder.join("hunt.ts");
        fs::write(&script, source).unwrap();
        cx.update(mira_ui::init);
        let inputs = folder.join("inputs");
        let window = cx.open_window(gpui::size(px(960.0), px(588.0)), |window, cx| {
            script_inputs::init(inputs, cx);
            window.activate_window();
            shown(
                (read(&script), None),
                script.clone(),
                purpose,
                false,
                window,
                cx,
            )
        });
        let host = window.root(cx).unwrap();
        let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
        cx.run_until_parked();
        (cx, host, script)
    }

    fn press(cx: &mut VisualTestContext, key: &'static str) {
        cx.simulate_keystrokes(key);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
        cx.run_until_parked();
    }

    fn form(host: &Entity<Host>, cx: &mut VisualTestContext) -> Entity<InputsForm> {
        host.read_with(cx, |host, cx| host.dialog.read(cx).form.clone())
    }

    fn text(
        host: &Entity<Host>,
        field: usize,
        cx: &mut VisualTestContext,
    ) -> Entity<mira_ui::primitives::Input> {
        form(host, cx).read_with(cx, |form, _| form.text(field).expect("a text field"))
    }

    fn focused(input: &Entity<mira_ui::primitives::Input>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| input.focus_handle(cx).is_focused(window))
    }

    fn state(host: &Entity<Host>, cx: &mut VisualTestContext) -> (bool, Vec<&'static str>) {
        host.read_with(cx, |host, cx| {
            (host.dialog.read(cx).open(), host.events.clone())
        })
    }

    #[gpui::test]
    fn start_steps_through_what_needs_filling_in_then_starts(cx: &mut TestAppContext) {
        let folder = scratch("start");
        let (cx, host, script) = host(
            cx,
            &folder,
            include_str!("../../examples/inputs.ts"),
            Purpose::Start(QueuedJobId::next()),
        );
        let offset = text(&host, 4, cx);
        assert!(
            focused(&offset, cx),
            "the first input to fill in takes focus"
        );

        press(cx, "enter");
        assert_eq!(
            state(&host, cx),
            (true, vec![]),
            "Return steps to an error instead of starting"
        );
        assert!(focused(&offset, cx));

        offset.update(cx, |input, cx| input.set_text("3", cx));
        cx.run_until_parked();
        press(cx, "enter");
        assert_eq!(
            state(&host, cx),
            (true, vec![]),
            "Room still needs choosing"
        );
        let room = form(&host, cx)
            .read_with(cx, |form, cx| form.focus_handle(8, cx))
            .unwrap();
        assert!(cx.update(|window, _| room.is_focused(window)));

        for _ in 0..2 {
            cx.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held: true,
                prefer_character_input: false,
            });
            cx.run_until_parked();
        }
        assert_eq!(
            form(&host, cx).read_with(cx, |form, cx| form.errored(cx)),
            vec![8],
            "a Return held from the field before doesn't choose a room"
        );

        press(cx, "enter");
        press(cx, "down");
        press(cx, "enter");
        cx.update(|window, cx| window.focus(&offset.focus_handle(cx), cx));
        press(cx, "enter");
        assert_eq!(state(&host, cx), (false, vec!["start", "closed"]));
        let saved = cx.update(|_, cx| script_inputs::values(&script, cx).unwrap());
        assert_eq!(saved["offset"], json!(3));
        assert_eq!(saved["room"], json!("Private"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn fixing_an_input_moves_return_to_the_next_invalid_field(cx: &mut TestAppContext) {
        let folder = scratch("next-error");
        let source = r#"export const inputs = {
            map: { type: "string", label: "Map", required: true },
            cell: { type: "string", label: "Cell", required: true },
            pad: { type: "string", label: "Pad", required: true },
            monster: { type: "string", label: "Monster", required: true },
        };"#;
        let (cx, host, _) = host(cx, &folder, source, Purpose::Start(QueuedJobId::next()));
        cx.simulate_input("battleon");
        press(cx, "enter");
        assert!(focused(&text(&host, 1, cx), cx));
        for field in [3, 2, 1] {
            host.update(cx, |host, cx| {
                host.dialog.update(cx, |dialog, cx| dialog.step(-1, cx))
            });
            cx.run_until_parked();
            assert!(focused(&text(&host, field, cx), cx));
        }
        for (field, value) in [(1, "Enter"), (2, "Spawn"), (3, "Frogzard")] {
            assert!(
                focused(&text(&host, field, cx), cx),
                "expected field {field}"
            );
            cx.simulate_input(value);
            press(cx, "enter");
        }
        assert_eq!(state(&host, cx), (false, vec!["start", "closed"]));
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn opens_scrolled_to_the_first_field_to_fix(cx: &mut TestAppContext) {
        let folder = scratch("reveal");
        let fields = (0..12)
            .map(|index| {
                format!("n{index}: {{ type: \"number\", label: \"N{index}\", default: 1 }},")
            })
            .collect::<String>();
        let source = format!(
            "export const inputs = {{ {fields} last: {{ type: \"string\", label: \"Last\", required: true }} }};"
        );
        let (cx, host, _) = host(cx, &folder, &source, Purpose::Edit);
        assert!(focused(&text(&host, 12, cx), cx));
        let (viewport, item) = host.read_with(cx, |host, cx| {
            let dialog = host.dialog.read(cx);
            let item = dialog.form.read(cx).item_of(12, cx);
            (
                dialog.scroll.bounds(),
                dialog.scroll.bounds_for_item(item).unwrap(),
            )
        });
        let offset = host.read_with(cx, |host, cx| host.dialog.read(cx).scroll.offset());
        assert!(
            item.top() + offset.y >= viewport.top()
                && item.bottom() + offset.y <= viewport.bottom(),
            "{item:?} shows in {viewport:?} at {offset:?}"
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn recovery_banner_does_not_hide_the_focused_field(cx: &mut TestAppContext) {
        let folder = scratch("reveal-recovery");
        fs::write(folder.join("inputs"), "{").unwrap();
        let switches = (0..12)
            .map(|i| format!("s{i}: {{type: 'boolean', label: 'Option {i}', default: true}},"))
            .collect::<String>();
        let source = format!(
            "export const inputs = {{ {switches} name: {{type: 'string', label: 'Name', required: true}}, extra: {{type: 'string', label: 'Extra'}} }};"
        );
        let (cx, host, _) = host(cx, &folder, &source, Purpose::Edit);
        assert!(focused(&text(&host, 12, cx), cx));
        host.read_with(cx, |host, cx| {
            let scroll = &host.dialog.read(cx).scroll;
            let field = scroll.bounds_for_item(13).unwrap();
            assert!(field.top() + scroll.offset().y >= scroll.bounds().top());
            assert!(field.bottom() + scroll.offset().y <= scroll.bounds().bottom());
        });
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn opens_with_focus_on_a_dropdown_to_fix(cx: &mut TestAppContext) {
        let folder = scratch("dropdown");
        let source = r#"export const inputs = {
            monster: { type: "string", label: "Monster", default: "Frogzard" },
            room: { type: "select", label: "Room", options: ["Public", "Private"] },
        };"#;
        let (cx, host, script) = host(cx, &folder, source, Purpose::Edit);
        let room = form(&host, cx)
            .read_with(cx, |form, cx| form.focus_handle(1, cx))
            .expect("the dropdown takes focus");
        assert!(cx.update(|window, _| room.is_focused(window)));
        press(cx, "enter");
        press(cx, "enter");
        assert_eq!(
            cx.update(|_, cx| script_inputs::values(&script, cx).unwrap()),
            values(json!({ "monster": "Frogzard", "room": "Public" }))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_switch_and_choices_to_fix_take_focus(cx: &mut TestAppContext) {
        let folder = scratch("toggles");
        let source = r#"export const inputs = {
            monster: { type: "string", label: "Monster", default: "Frogzard" },
            loot: { type: "boolean", label: "Loot", default: true },
            buy: { type: "select", label: "Buy", options: ["Sword", "Helm"], multiple: true, default: ["Helm"] },
        };"#;
        let script = folder.join("hunt.ts");
        fs::write(&script, source).unwrap();
        script_inputs::write_inputs(
            &folder.join("inputs"),
            &script,
            json!({"loot": "yes", "buy": ["Axe"]}),
        );
        let (cx, host, script) = host(cx, &folder, source, Purpose::Edit);
        let focused_field = |field: usize, cx: &mut VisualTestContext| {
            let handle = form(&host, cx)
                .read_with(cx, |form, cx| form.focus_handle(field, cx))
                .expect("the field takes focus");
            cx.update(|window, _| handle.is_focused(window))
        };
        let errored =
            |cx: &mut VisualTestContext| form(&host, cx).read_with(cx, |form, cx| form.errored(cx));
        assert_eq!(errored(cx), vec![1, 2]);
        assert!(focused_field(1, cx), "the switch to fix takes focus");

        press(cx, "space");
        assert_eq!(errored(cx), vec![2]);
        host.update(cx, |host, cx| {
            host.dialog.update(cx, |dialog, cx| dialog.step(1, cx))
        });
        cx.run_until_parked();
        assert!(focused_field(2, cx), "stepping focuses the first choice");

        press(cx, "space");
        assert_eq!(errored(cx), Vec::<usize>::new());
        assert_eq!(
            cx.update(|_, cx| script_inputs::values(&script, cx).unwrap()),
            values(json!({ "monster": "Frogzard", "loot": false, "buy": ["Sword", "Helm"] }))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_field_taller_than_the_dialog_opens_at_its_input(cx: &mut TestAppContext) {
        let folder = scratch("tall");
        let description = "Long. ".repeat(400);
        let source = format!(
            "export const inputs = {{ loot: {{ type: \"boolean\", label: \"Loot\" }}, note: {{ type: \"string\", label: \"Note\", description: \"{description}\" }} }};"
        );
        let (cx, host, _) = host(cx, &folder, &source, Purpose::Edit);
        assert!(focused(&text(&host, 1, cx), cx));
        let (viewport, row, offset) = host.read_with(cx, |host, cx| {
            let scroll = &host.dialog.read(cx).scroll;
            (
                scroll.bounds(),
                scroll.bounds_for_item(1).unwrap(),
                scroll.offset(),
            )
        });
        assert!(
            row.size.height > viewport.size.height,
            "{row:?} is taller than {viewport:?}"
        );
        assert!(
            row.top() + offset.y >= viewport.top(),
            "the input at the top of {row:?} shows in {viewport:?} at {offset:?}"
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn opening_reaches_the_field_to_fix_when_a_warning_appears_first(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = scratch("reveal-shift");
        let numbers = |prefix: &str| {
            (0..12)
                .map(|index| {
                    format!(
                        "{prefix}{index}: {{ type: \"number\", label: \"{prefix}{index}\", default: 1 }},"
                    )
                })
                .collect::<String>()
        };
        let source = format!(
            "export const inputs = {{ {} last: {{ type: \"string\", label: \"Last\", required: true }}, {} }};",
            numbers("n"),
            numbers("t"),
        );
        cx.update(|cx| cx.set_reduce_motion(true));
        let (cx, host, _) = host(cx, &folder, &source, Purpose::Edit);
        let settle = |cx: &mut VisualTestContext| {
            for _ in 0..8 {
                if cx.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
                    return;
                }
                cx.run_until_parked();
            }
            panic!("the dialog kept asking for frames");
        };
        settle(cx);
        let laid_out = |item: usize, cx: &mut VisualTestContext| {
            host.read_with(cx, |host, cx| {
                let scroll = &host.dialog.read(cx).scroll;
                (
                    scroll.bounds(),
                    scroll.bounds_for_item(item).unwrap(),
                    scroll.offset().y,
                )
            })
        };
        let (viewport, last, _) = laid_out(12, cx);
        let (_, next, _) = laid_out(13, cx);
        let offset = viewport.bottom() - px(8.0) - next.bottom();
        assert!(
            last.top() + offset >= viewport.top(),
            "Last shows before the warning"
        );
        host.update(cx, |host, cx| {
            host.dialog.update(cx, |dialog, _| {
                dialog.scroll.set_offset(gpui::point(px(0.0), offset));
                dialog.reveal = Some(12);
            })
        });
        fs::set_permissions(folder.join("inputs"), fs::Permissions::from_mode(0o555)).unwrap();
        cx.update(|_, cx| {
            script_inputs::save(&folder.join("other.ts"), values(json!({ "kills": 1 })), cx)
        });
        cx.run_until_parked();
        fs::set_permissions(folder.join("inputs"), fs::Permissions::from_mode(0o755)).unwrap();
        settle(cx);

        let (viewport, last, offset) = laid_out(13, cx);
        assert!(
            last.top() + offset >= viewport.top() && last.bottom() + offset <= viewport.bottom(),
            "Last, below the new warning, shows: {last:?} in {viewport:?} at {offset:?}"
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn return_adds_typed_entries_to_a_list_and_starts_once_the_field_is_empty(
        cx: &mut TestAppContext,
    ) {
        let folder = scratch("entries");
        let (cx, host, _) = host(
            cx,
            &folder,
            r#"export const inputs = { maps: { type: "string", label: "Maps", multiple: true, required: true } };"#,
            Purpose::Start(QueuedJobId::next()),
        );
        let maps = text(&host, 0, cx);
        assert!(focused(&maps, cx));
        for typed in ["lair, battleon, lair", "  ", "yulgar"] {
            maps.update(cx, |input, cx| input.set_text(typed, cx));
            cx.run_until_parked();
            press(cx, "enter");
            assert_eq!(state(&host, cx), (true, vec![]), "{typed}");
            assert_eq!(maps.read_with(cx, |input, _| input.text().to_owned()), "");
        }
        press(cx, "enter");
        assert_eq!(state(&host, cx), (false, vec!["start", "closed"]));
        assert_eq!(
            host.read_with(cx, |host, _| host.started.clone()),
            Some(values(json!({ "maps": ["lair", "battleon", "yulgar"] })))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn start_explains_when_the_script_points_to_another_file(cx: &mut TestAppContext) {
        use std::os::unix::fs::symlink;

        let folder = scratch("retargeted");
        let entry = folder.join("hunt.ts");
        let other = folder.join("other.ts");
        symlink(folder.join("original.ts"), &entry).unwrap();
        let (cx, host, _) = host(cx, &folder, HUNT, Purpose::Start(QueuedJobId::next()));
        cx.simulate_accessibility_activation();
        fs::write(&other, HUNT).unwrap();
        fs::remove_file(&entry).unwrap();
        symlink(&other, entry).unwrap();
        cx.simulate_input("Frogzard");
        press(cx, "enter");

        assert_eq!(state(&host, cx), (true, vec![]));
        let dialog = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
        assert!(dialog.contains("points to a different file"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn escape_closes_and_keeps_what_was_saved(cx: &mut TestAppContext) {
        let folder = scratch("escape");
        let (cx, host, script) = host(cx, &folder, HUNT, Purpose::Edit);
        assert!(
            focused(&text(&host, 1, cx), cx),
            "the first field to fix takes focus"
        );
        let kills = text(&host, 0, cx);

        held(cx, "enter");
        assert_eq!(
            state(&host, cx),
            (true, vec![]),
            "a Return held from before doesn't answer"
        );

        text(&host, 1, cx).update(cx, |input, cx| input.set_text("Frogzard", cx));
        kills.update(cx, |input, cx| input.set_text("7", cx));
        cx.run_until_parked();
        press(cx, "escape");
        assert_eq!(state(&host, cx), (false, vec!["closed"]));
        assert_eq!(
            cx.update(|_, cx| script_inputs::values(&script, cx).unwrap()),
            values(json!({ "kills": 7, "monster": "Frogzard" }))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn start_runs_what_the_form_shows_when_saving_fails(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = scratch("unwritable");
        let (cx, host, script) = host(cx, &folder, HUNT, Purpose::Start(QueuedJobId::next()));
        fs::set_permissions(folder.join("inputs"), fs::Permissions::from_mode(0o555)).unwrap();
        text(&host, 1, cx).update(cx, |input, cx| input.set_text("Frogzard", cx));
        cx.run_until_parked();
        press(cx, "enter");
        fs::set_permissions(folder.join("inputs"), fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(state(&host, cx), (false, vec!["start", "closed"]));
        assert_eq!(
            host.read_with(cx, |host, _| host.started.clone()),
            Some(values(json!({ "kills": 5, "monster": "Frogzard" })))
        );
        assert!(cx.update(|_, cx| script_inputs::unsaved(&script, cx)));
        assert_eq!(
            cx.update(|_, cx| script_inputs::values(&script, cx).unwrap()),
            values(json!({ "kills": 5, "monster": "Frogzard" })),
            "inputs that failed to save still apply"
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn start_waits_for_unreadable_inputs_to_start_fresh(cx: &mut TestAppContext) {
        let folder = scratch("unreadable");
        let script = folder.join("hunt.ts");
        fs::write(&script, "").unwrap();
        let file = script_inputs::write_inputs(&folder.join("inputs"), &script, json!({}));
        fs::write(file, "{").unwrap();
        let (cx, host, script) = host(
            cx,
            &folder,
            r#"export const inputs = { kills: { type: "number", label: "Kills", default: 5 } };"#,
            Purpose::Start(QueuedJobId::next()),
        );
        let kills = text(&host, 0, cx);
        assert!(focused(&kills, cx));
        press(cx, "enter");
        assert_eq!(state(&host, cx), (true, vec![]));

        cx.update(|_, cx| script_inputs::Recovery::shown(&script, cx).run(&script, cx));
        cx.run_until_parked();
        press(cx, "enter");
        assert_eq!(state(&host, cx), (false, vec!["start", "closed"]));
        assert_eq!(
            cx.update(|_, cx| script_inputs::values(&script, cx).unwrap()),
            values(json!({ "kills": 5 }))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    fn snapshot(
        name: &str,
        width: f32,
        height: f32,
        source: &'static str,
        saved: Option<&'static str>,
        purpose: Purpose,
        running: bool,
    ) {
        let folder = scratch(name);
        let script = folder.join("hunt.ts");
        fs::write(&script, source).unwrap();
        if let Some(saved) = saved {
            let file = script_inputs::write_inputs(&folder.join("inputs"), &script, json!({}));
            fs::write(file, saved).unwrap();
        }
        let inputs = folder.join("inputs");
        mira_ui::snapshot(
            &format!("script-inputs-{name}"),
            gpui::size(px(width), px(height)),
            move |window, cx| {
                script_inputs::init(inputs.clone(), cx);
                let script = script.clone();
                cx.new(|cx| shown((read(&script), None), script, purpose, running, window, cx))
            },
        );
        fs::remove_dir_all(folder).unwrap();
    }

    fn shown(
        inspected: inspector::Inspected,
        script: PathBuf,
        purpose: Purpose,
        running: bool,
        window: &mut Window,
        cx: &mut Context<Host>,
    ) -> Host {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let dialog = cx.new(|cx| {
            let mut dialog = InputsDialog::new(script, inspected, purpose, cx);
            dialog.running = running;
            dialog
        });
        let subscription = cx.subscribe(&dialog, |host, _, event: &InputsEvent, _| {
            host.events.push(match event {
                InputsEvent::Start(values) => {
                    host.started = Some(values.clone());
                    "start"
                }
                InputsEvent::Closed => "closed",
            })
        });
        Host {
            focus,
            dialog,
            events: Vec::new(),
            started: None,
            _events: subscription,
        }
    }

    #[test]
    fn snapshot_script_inputs_dialog_recovery() {
        for name in ["retry", "unsupported", "conflict"] {
            let folder = scratch(name);
            let script = folder.join("hunt.ts");
            fs::write(&script, HUNT).unwrap();
            let inputs = folder.join("inputs");
            match name {
                "retry" => fs::write(&inputs, "blocked").unwrap(),
                "unsupported" => {
                    let file = script_inputs::write_inputs(&inputs, &script, json!({}));
                    fs::write(file, r#"{"version":2}"#).unwrap();
                }
                _ => {
                    let file = script_inputs::write_inputs(&inputs, &script, json!({"kills":7}));
                    fs::rename(&file, file.with_extension("conflict-example.json")).unwrap();
                    script_inputs::write_inputs(&inputs, &script, json!({"kills":9}));
                }
            }
            mira_ui::snapshot(
                &format!("script-inputs-{name}"),
                gpui::size(px(920.), px(566.)),
                move |window, cx| {
                    script_inputs::init(inputs.clone(), cx);
                    let script = script.clone();
                    cx.new(|cx| {
                        shown(
                            (read(&script), None),
                            script,
                            Purpose::Start(QueuedJobId::next()),
                            false,
                            window,
                            cx,
                        )
                    })
                },
            );
            fs::remove_dir_all(folder).unwrap();
        }
    }

    fn other_copy_saves(inputs: &Path, script: &Path) {
        script_inputs::write_inputs(inputs, script, json!({"monster":"Slime"}));
    }

    #[gpui::test]
    fn reload_replaces_the_visible_draft(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let (cx, host, script) = host(cx, folder.path(), HUNT, Purpose::Edit);
        other_copy_saves(&folder.path().join("inputs"), &script);
        let monster = text(&host, 1, cx);
        monster.update(cx, |input, cx| input.set_text("Frogzard", cx));
        cx.run_until_parked();
        assert!(cx.update(|_, cx| script_inputs::unsaved(&script, cx)));
        let kills = text(&host, 0, cx);
        kills.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        for key in ["shift-tab", "shift-tab", "space"] {
            press(cx, key);
        }
        assert!(!cx.update(|_, cx| script_inputs::unsaved(&script, cx)));
        assert_eq!(
            monster.read_with(cx, |input, _| input.text().to_owned()),
            "Slime"
        );
        assert_eq!(kills.read_with(cx, |input, _| input.text().to_owned()), "5");
    }

    #[gpui::test]
    fn preset_menu_stays_inside_the_dialog(cx: &mut TestAppContext) {
        cx.update(mira_ui::init);
        let dialog_width = cx.read(|cx| cx.theme().layout.overlay_max_width);
        let window_width = px(920.0);
        let dialog_left = (window_width - dialog_width) / 2.0;
        let dialog_right = dialog_left + dialog_width;
        for filename in ["hunt.ts", "farm-legion-tokens-daily.ts"] {
            let folder = tempfile::tempdir().unwrap();
            let script = folder.path().join(filename);
            fs::write(&script, HUNT).unwrap();
            let inputs = folder.path().join("inputs");
            let window = cx.open_window(gpui::size(window_width, px(566.0)), |window, cx| {
                script_inputs::init(inputs, cx);
                script_inputs::edit(&script, cx, |i| {
                    i.create("A", values(json!({"kills": 5, "monster": "Frogzard"})));
                    i.create(
                        "Daily restock",
                        values(json!({"kills": 10, "monster": "Slime"})),
                    );
                    i.selected_preset_id = Some(i.presets[0].id);
                });
                window.activate_window();
                shown(
                    (read(&script), None),
                    script.clone(),
                    Purpose::Edit,
                    false,
                    window,
                    cx,
                )
            });
            let vcx = VisualTestContext::from_window(window.into(), cx).into_mut();
            vcx.run_until_parked();
            for key in ["shift-tab", "enter"] {
                press(vcx, key);
            }
            let menu = vcx.debug_bounds("menu-panel").unwrap();
            assert!(
                menu.left() >= dialog_left && menu.right() <= dialog_right,
                "{filename}: menu {menu:?} extended outside dialog [{dialog_left:?}, {dialog_right:?}]"
            );
        }
    }

    #[test]
    fn snapshot_script_inputs_dialog_presets() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("hunt.ts");
        fs::write(&script, HUNT).unwrap();
        let inputs = folder.path().join("inputs");
        mira_ui::snapshot_with(
            "script-inputs-presets",
            gpui::size(px(920.0), px(566.0)),
            move |window, cx| {
                script_inputs::init(inputs.clone(), cx);
                script_inputs::edit(&script, cx, |i| {
                    if !i.presets.is_empty() {
                        return;
                    }
                    i.create("A", values(json!({"kills": 5, "monster": "Frogzard"})));
                    i.create(
                        "Daily restock",
                        values(json!({"kills": 10, "monster": "Slime"})),
                    );
                    i.selected_preset_id = Some(i.presets[0].id);
                });
                cx.new(|cx| {
                    shown(
                        (read(&script), None),
                        script.clone(),
                        Purpose::Edit,
                        false,
                        window,
                        cx,
                    )
                })
            },
            |cx, window| {
                mira_ui::press_keys(cx, window, &["shift-tab", "enter"]);
            },
        );
    }

    #[test]
    fn snapshot_script_inputs_dialog_reload() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("hunt.ts");
        fs::write(&script, HUNT).unwrap();
        mira_ui::snapshot(
            "script-inputs-reload",
            gpui::size(px(920.), px(566.)),
            |window, cx| {
                let inputs = folder.path().join(uuid::Uuid::new_v4().to_string());
                script_inputs::init(inputs.clone(), cx);
                other_copy_saves(&inputs, &script);
                script_inputs::edit(&script, cx, |i| {
                    i.create(
                        "Daily hunt with a long name",
                        values(json!({"kills": 7, "monster": "Frogzard"})),
                    );
                });
                cx.new(|cx| {
                    shown(
                        (read(&script), None),
                        script.clone(),
                        Purpose::Edit,
                        false,
                        window,
                        cx,
                    )
                })
            },
        );
    }

    #[test]
    fn snapshot_script_inputs_dialog_unsaved() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = scratch("unsaved");
        let script = folder.join("hunt.ts");
        fs::write(&script, HUNT).unwrap();
        fs::create_dir(folder.join("inputs")).unwrap();
        fs::set_permissions(folder.join("inputs"), fs::Permissions::from_mode(0o555)).unwrap();
        let inputs = folder.join("inputs");
        mira_ui::snapshot(
            "script-inputs-unsaved",
            gpui::size(px(960.0), px(588.0)),
            move |window, cx| {
                script_inputs::init(inputs.clone(), cx);
                let edited = values(json!({ "kills": 7, "monster": "Frogzard" }));
                script_inputs::save(&script, edited, cx);
                let script = script.clone();
                cx.new(|cx| {
                    shown(
                        (read(&script), None),
                        script,
                        Purpose::Edit,
                        false,
                        window,
                        cx,
                    )
                })
            },
        );
        fs::set_permissions(folder.join("inputs"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn snapshot_script_inputs_dialog_skua() {
        let folder = scratch("skua");
        for (name, options) in [
            (
                "script-inputs-skua-empty",
                scripting::SkuaDescribed::Inputs(None),
            ),
            (
                "script-inputs-skua-unread",
                scripting::SkuaDescribed::Unread(
                    "The inventory isn't available until the character signs in.".into(),
                ),
            ),
        ] {
            mira_ui::snapshot(name, gpui::size(px(920.0), px(566.0)), |window, cx| {
                script_inputs::init(folder.join("inputs"), cx);
                let inspected = inspector::skua_read(Ok(options.clone()));
                cx.new(|cx| {
                    shown(
                        inspected,
                        folder.join("Daily.cs"),
                        Purpose::Edit,
                        false,
                        window,
                        cx,
                    )
                })
            });
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn snapshot_script_inputs_dialog() {
        let example = include_str!("../../examples/inputs.ts");
        snapshot("fill", 960.0, 588.0, example, None, Purpose::Fill, false);
        snapshot(
            "fill-tall",
            960.0,
            1200.0,
            example,
            None,
            Purpose::Fill,
            false,
        );
        snapshot(
            "start-min",
            920.0,
            566.0,
            example,
            None,
            Purpose::Start(QueuedJobId::next()),
            false,
        );
        snapshot(
            "unreadable",
            960.0,
            588.0,
            HUNT,
            Some("{ \"oops\": "),
            Purpose::Start(QueuedJobId::next()),
            false,
        );
        snapshot(
            "edit-running",
            960.0,
            588.0,
            HUNT,
            None,
            Purpose::Edit,
            true,
        );
        snapshot(
            "broken",
            960.0,
            588.0,
            r#"export const inputs = { kills: { type: "nope", label: "Kills" } };"#,
            None,
            Purpose::Edit,
            false,
        );
        snapshot(
            "no-inputs",
            960.0,
            588.0,
            "export default function* () {}",
            None,
            Purpose::Edit,
            false,
        );
    }
}
