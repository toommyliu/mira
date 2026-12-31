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
                         To set Tab mode, choose Edit login on the account page or right-click the tab.",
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
