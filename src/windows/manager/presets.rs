use std::rc::Rc;

use gpui::{
    App, FocusHandle, ParentElement as _, Pixels, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    Theme,
    primitives::{
        Align, Button, DropdownMenu, Icon, MenuItem,
        button::{Size, Variant},
        small_icon,
    },
};
use uuid::Uuid;

use crate::script_inputs::Preset;

const WIDTH: Pixels = px(200.0);
const NONE: &str = "No preset";
const MISSING: &str = "Missing preset";

pub(super) struct PresetMenu<'a> {
    pub(super) label: SharedString,
    pub(super) presets: &'a [Preset],
    pub(super) chosen: Option<Uuid>,
    pub(super) variant: Variant,
    pub(super) focus: Option<FocusHandle>,
}

pub(super) fn menu(
    id: impl Into<SharedString>,
    menu: PresetMenu,
    theme: &Theme,
    on_pick: impl Fn(Option<Uuid>, &mut Window, &mut App) + 'static,
) -> Option<DropdownMenu> {
    let PresetMenu {
        label,
        presets,
        chosen,
        variant,
        focus,
    } = menu;
    if presets.is_empty() && chosen.is_none() {
        return None;
    }
    let options: Vec<(Option<Uuid>, SharedString)> = [(None, NONE.into())]
        .into_iter()
        .chain(
            presets
                .iter()
                .map(|preset| (Some(preset.id), preset.name.clone().into())),
        )
        .collect();
    let named = options.iter().find(|(preset, _)| *preset == chosen);
    let (glyph, name, shown): (_, SharedString, SharedString) = match (named, chosen) {
        (None, _) => (Icon::TriangleAlert, MISSING.into(), MISSING.into()),
        (Some((_, name)), None) => (Icon::Bookmark, name.clone(), "Presets".into()),
        (Some((_, name)), Some(_)) => (Icon::Bookmark, name.clone(), name.clone()),
    };
    let id = id.into();
    let trigger = SharedString::from(format!("{id}-trigger"));
    let on_pick = Rc::new(on_pick);
    Some(
        DropdownMenu::new(id)
            .width(WIDTH)
            .align(Align::End)
            .trigger(
                Button::new(trigger, format!("{label}: {name}"))
                    .variant(variant)
                    .size(Size::Small)
                    .max_w_full()
                    .flex_initial()
                    .min_w_0()
                    .when_some(focus, Button::focus)
                    .start_slot(glyph)
                    .child(div().min_w_0().truncate().child(shown))
                    .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)),
            )
            .items(move |_, _| {
                options
                    .iter()
                    .map(|(preset, name)| {
                        let (on_pick, preset) = (on_pick.clone(), *preset);
                        MenuItem::radio(name.clone(), preset == chosen, move |window, cx| {
                            on_pick(preset, window, cx)
                        })
                    })
                    .collect()
            }),
    )
}
