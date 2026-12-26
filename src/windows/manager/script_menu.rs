use std::path::{Path, PathBuf};

use gpui::{
    App, Context, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, KeyBinding,
    KeyDownEvent, NoAction, ParentElement as _, Pixels, Role, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use mira_ui::{
    ActiveTheme as _, h_flex,
    nav::{Axis, Step},
    primitives::{
        Button, InputEvent, Popover,
        button::{Size, Variant},
    },
    v_flex,
};

use super::{
    Manager,
    picker::{Edges, Listing, Picker, Rows},
    view::list_fade,
};

const CONTEXT: &str = "ManagerScripts";
const WIDTH: Pixels = px(340.0);
const HEIGHT: Pixels = px(320.0);

pub(super) fn bind_keys(cx: &mut App) {
    let search = format!("{CONTEXT} > Input");
    cx.bind_keys([KeyBinding::new("enter", NoAction, Some(&search))]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    New,
    Step(usize),
}

pub(super) struct ScriptMenu {
    pub(super) slot: Slot,
    picker: Picker,
    lit: Option<PathBuf>,
}

impl ScriptMenu {
    fn lit<'a>(&'a self, listing: &'a Listing) -> Option<&'a Path> {
        let lit = self.lit.as_deref();
        lit.filter(|_| listing.at(lit).is_some())
            .or_else(|| listing.first())
    }
}

impl Manager {
    pub(super) fn script_popover(
        &self,
        slot: Slot,
        trigger: Button,
        cx: &Context<Self>,
    ) -> Popover {
        let (content, changed) = (cx.weak_entity(), cx.weak_entity());
        let name = match slot {
            Slot::New => "scripts-new".into(),
            Slot::Step(key) => format!("scripts-{key}"),
        };
        Popover::new(gpui::SharedString::from(name))
            .trigger(trigger)
            .align(mira_ui::primitives::Align::Start)
            .width(WIDTH)
            .height(HEIGHT)
            .spans_trigger()
            .inset(px(0.0))
            .open(self.script_menu().is_some_and(|menu| menu.slot == slot))
            .on_open_change(move |open, _, cx| {
                let _ = changed.update(cx, |this, cx| this.set_script_menu(slot, open, cx));
            })
            .content(move |_, _, cx| {
                let panel = content.update(cx, |this, cx| this.script_menu_panel(cx));
                panel.ok().flatten().unwrap_or_else(div).into_any_element()
            })
    }

    pub(super) fn script_menu(&self) -> Option<&ScriptMenu> {
        self.setup_form.as_ref()?.menu.as_ref()
    }

    fn script_menu_mut(&mut self) -> Option<&mut ScriptMenu> {
        self.setup_form.as_mut()?.menu.as_mut()
    }

    fn set_script_menu(&mut self, slot: Slot, open: bool, cx: &mut Context<Self>) {
        cx.notify();
        if !open {
            if let Some(form) = &mut self.setup_form {
                form.menu.take_if(|menu| menu.slot == slot);
            }
            return;
        }
        let picker = Picker::new(
            |search| search.plain().placeholder("Search scripts"),
            Self::script_menu_searched,
            cx,
        );
        let Some(form) = &mut self.setup_form else {
            return;
        };
        let current = form.script_in(slot).map(Path::to_owned);
        if let Some(script) = &current {
            picker.reveal(script, cx);
        }
        form.menu = Some(ScriptMenu {
            slot,
            picker,
            lit: current,
        });
    }

    fn script_menu_searched(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        if let (InputEvent::Changed, Some(menu)) = (event, self.script_menu_mut()) {
            menu.lit = None;
            cx.notify();
        }
    }

    fn script_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self
            .script_menu_mut()
            .filter(|menu| menu.picker.search.focus_handle(cx).is_focused(window))
        else {
            return;
        };
        let listing = menu.picker.listing(cx);
        let lit = menu.lit(&listing).map(Path::to_owned);
        match event.keystroke.key.as_str() {
            "escape" => drop(self.close_script_menu()),
            "enter" | "space" if event.is_held => {}
            "enter" => {
                if let Some(script) = lit {
                    self.pick_menu_script(script, cx);
                }
            }
            _ => {
                let Some(step) = Step::from_key(event, Axis::Vertical) else {
                    return;
                };
                if let Some(next) = listing.step(lit.as_deref(), step) {
                    menu.picker.reveal(&next, cx);
                    menu.lit = Some(next);
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn light_menu_script(&mut self, script: PathBuf, cx: &mut Context<Self>) {
        if let Some(menu) = self.script_menu_mut() {
            menu.lit = Some(script);
            cx.notify();
        }
    }

    fn pick_menu_script(&mut self, script: PathBuf, cx: &mut Context<Self>) {
        if let Some(menu) = self.close_script_menu() {
            self.place_script(menu.slot, script, cx);
        }
    }

    fn close_script_menu(&mut self) -> Option<ScriptMenu> {
        self.setup_form.as_mut()?.menu.take()
    }

    fn script_menu_panel(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let theme = &cx.theme().clone();
        let form = self.setup_form.as_ref()?;
        let menu = form.menu.as_ref()?;
        let picker = &menu.picker;
        let listing = picker.listing(cx);
        let inset = theme.space(1.0);
        let rows = picker.rows(
            theme,
            Rows {
                lit: listing.at(menu.lit(&listing)),
                current: listing.at(form.script_in(menu.slot)),
                ring: false,
                checks: true,
                owners: vec![picker.search.focus_handle(cx)],
                manager: cx.weak_entity(),
                on_pick: Self::pick_menu_script,
                on_point: Some(Self::light_menu_script),
                listing,
            },
            Edges {
                top: inset,
                side: inset,
                bottom: inset,
            },
        );
        let file = Button::new("script-file", "Choose a file…")
            .variant(Variant::Ghost)
            .size(Size::Small)
            .rounded(theme.radius.small)
            .w_full()
            .child(div().flex_1().child("Choose a file…"))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(menu) = this.close_script_menu() {
                    cx.notify();
                    this.choose_file(window, cx, move |this, script, cx| {
                        this.place_script(menu.slot, script, cx)
                    });
                }
            }));
        Some(
            v_flex()
                .size_full()
                .key_context(CONTEXT)
                .font_weight(FontWeight::NORMAL)
                .on_key_down(cx.listener(Self::script_menu_key))
                .child(
                    h_flex()
                        .flex_none()
                        .h(theme.layout.control + theme.space(2.0))
                        .px(theme.space(3.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .child(picker.search.clone()),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("scripts")
                                .role(Role::ListBox)
                                .aria_label("Scripts")
                                .size_full()
                                .child(rows),
                        )
                        .child(list_fade(theme.popover, picker.scrolled()))
                        .child(picker.scrollbar()),
                )
                .child(
                    div()
                        .flex_none()
                        .p(inset)
                        .border_t_1()
                        .border_color(theme.border)
                        .child(file),
                ),
        )
    }
}
