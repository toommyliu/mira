use std::time::Instant;

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, h_flex,
    primitives::{Button, DropdownMenu, Icon, MenuItem, button::Size, icon},
    v_flex,
};

use super::{PlayerView, TabRequest, glance, redacted};
use crate::{automation::sign_in::ConnectionStatus, tabs::registry::TabPlayer};

impl PlayerView {
    fn choose_server(&self, cx: &Context<Self>) -> DropdownMenu {
        let this = cx.weak_entity();
        DropdownMenu::new("lite-server")
            .trigger(Button::new("choose-server", "Choose server").end_slot(Icon::ChevronDown))
            .max_height(px(320.0))
            .items(move |_, cx| {
                let servers = this
                    .read_with(cx, |tab, _| tab.servers.clone())
                    .unwrap_or_default();
                servers
                    .into_iter()
                    .map(|server| {
                        let view = this.clone();
                        MenuItem::action(server.clone(), move |_, cx| {
                            let _ = view.update(cx, |tab, cx| {
                                if matches!(
                                    tab.login_status(),
                                    Ok(Some(ConnectionStatus::ChooseServer))
                                ) {
                                    tab.log_in(Some(server.clone()), cx);
                                }
                            });
                        })
                    })
                    .collect()
            })
    }

    pub(super) fn lite_panel(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let summary = redacted::summary(self.summary(cx), cx);
        let glance = glance::Glance::open(&summary, None, Instant::now());
        let location = summary.place.and_then(|here| {
            let fields = [here.server, here.area, here.cell];
            let text = fields
                .iter()
                .filter_map(Option::as_deref)
                .collect::<Vec<_>>()
                .join(" · ");
            (!text.is_empty()).then(|| SharedString::from(text))
        });
        let choosing = matches!(
            self.login_status(),
            Ok(Some(ConnectionStatus::ChooseServer))
        );
        let inactive = self.tiled && !self.selected;
        let height = self.game_size.height;
        let show_action = !inactive && height >= px(110.0);
        v_flex()
            .id("lite-game")
            .track_focus(&self.focus)
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .gap(theme.space(1.0))
            .bg(theme.background)
            .text_color(theme.foreground)
            .when(height >= px(90.0), |panel| {
                panel.child(
                    h_flex()
                        .gap(theme.space(1.0))
                        .text_caption(theme.typography)
                        .text_color(theme.muted_foreground)
                        .child(icon(Icon::EyeOff, theme.muted_foreground).size(px(14.0)))
                        .child("Lite"),
                )
            })
            .child(
                div()
                    .w_full()
                    .text_center()
                    .truncate()
                    .px(theme.space(2.0))
                    .text_title(theme.typography)
                    .child(redacted::tab(self, cx)),
            )
            .when(height >= px(50.0), |panel| {
                panel.child(glance::state(theme, glance.standing))
            })
            .when_some(location.filter(|_| height >= px(120.0)), |panel, here| {
                panel.child(line(here, theme))
            })
            .when_some(
                glance
                    .line_detail()
                    .filter(|_| height >= px(160.0) && !choosing),
                |panel, detail| panel.child(line(detail, theme)),
            )
            .when(
                show_action && choosing && !self.servers.is_empty(),
                |panel| panel.child(div().mt(theme.space(2.0)).child(self.choose_server(cx))),
            )
            .when(
                show_action && (self.signed_out() || choosing && self.servers.is_empty()),
                |panel| {
                    panel.child(
                        div().mt(theme.space(2.0)).child(
                            Button::new("lite-login", "Log in")
                                .size(Size::Small)
                                .on_click(cx.listener(|tab, _, _, cx| {
                                    tab.log_in(None, cx);
                                })),
                        ),
                    )
                },
            )
            .when(self.tiled, |panel| {
                panel.on_click(cx.listener(|tab, event: &gpui::ClickEvent, _, cx| {
                    if event.standard_click() && event.click_count() == 2 {
                        cx.emit(TabRequest::ShowSingle);
                    } else if !tab.selected {
                        cx.emit(TabRequest::Select);
                    }
                }))
            })
    }
}

fn line(text: SharedString, theme: &Theme) -> Div {
    div()
        .w_full()
        .text_center()
        .px(theme.space(2.0))
        .truncate()
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{Account, account_settings},
        domain::{
            player::Identity,
            world::{Arrival, Location},
        },
        tabs::jobs::Queue,
    };
    use gpui::{AppContext as _, size};

    #[test]
    fn snapshot_lite_tab() {
        for (name, choosing) in [("lite-choose-server", true), ("lite-online", false)] {
            let dir = crate::test_support::scratch(name);
            let area = size(px(860.0), px(410.0));
            for written in mira_ui::snapshot(name, area, |window, cx| {
                account_settings::init(dir.join("characters"), cx);
                cx.new(|cx| {
                    let mut tab = PlayerView::detached(window, cx);
                    tab.session.lite = true;
                    tab.selected = true;
                    tab.game_size = area;
                    tab.adopt(
                        &Account {
                            name: "Walker".into(),
                            username: "Walker".into(),
                            password: String::new(),
                            server: None,
                            launch_in_lite: true,
                        },
                        Queue::default(),
                        cx,
                    );
                    tab.servers = vec!["Artix".into(), "Yorumi".into()];
                    if choosing {
                        tab.signed_in(ConnectionStatus::ChooseServer, cx);
                    } else {
                        tab.signed_in(
                            ConnectionStatus::Online {
                                server: Some("Artix".into()),
                                player: Identity {
                                    name: "Walker".into(),
                                    guild: None,
                                    level: Some(70),
                                    class: Some("Oracle".into()),
                                },
                            },
                            cx,
                        );
                        tab.bar.located(Some(Arrival {
                            joined: true,
                            identity: None,
                            location: Location {
                                map: "battleon".into(),
                                room: Some(12),
                                house: None,
                                cell: "Enter".into(),
                                pad: "Spawn".into(),
                            },
                        }));
                    }
                    tab
                })
            }) {
                assert!(written.exists());
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
