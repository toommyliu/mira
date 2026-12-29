use gpui::App;
use mira_ui::primitives::Switch;

use super::{Row, Section};
use crate::settings::{self, Lab};

pub(super) fn sections(cx: &App) -> Vec<Section> {
    let mut section = Section::default();
    for lab in settings::available_labs(cx) {
        let row = match lab {
            Lab::LiteTabs => {
                const LABEL: &str = "Lite tabs";
                Row::new(
                    LABEL,
                    Some(
                        "Lite connects directly to the server without running Ruffle. \
                         Edit a saved account or right-click its tab to choose Tab mode.",
                    ),
                    Switch::new("lite-tabs", LABEL, settings::lite_tabs(cx))
                        .hide_label()
                        .on_toggle(|on, _, cx| settings::set_lite_tabs(on, cx)),
                )
            }
        };
        section.rows.push(row);
    }
    vec![section]
}
