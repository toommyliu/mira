use std::sync::LazyLock;

use gpui::{
    App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Tone, h_flex, motion,
    primitives::{
        Align, Button, Dialog, HoverCard, Icon, Placement, Side, Tooltip,
        button::{Size, Variant},
        icon,
    },
    v_flex,
};

use crate::{
    settings::Channel,
    updates::{CURRENT, Note, UpdateController, UpdateState, running_version, version_label},
};

static INSTALLED: LazyLock<SharedString> =
    LazyLock::new(|| format!("Mira {}", version_label(&CURRENT)).into());

fn installed_labels(_cx: &App) -> (SharedString, SharedString) {
    #[cfg(debug_assertions)]
    if running_version(_cx) != &*CURRENT {
        let version = running_version(_cx);
        return (
            format!("Mira {}", version_label(version)).into(),
            version.to_string().into(),
        );
    }
    (INSTALLED.clone(), env!("CARGO_PKG_VERSION").into())
}

fn failed_mark(cx: &App) -> impl IntoElement {
    div()
        .id("update-failed")
        .role(Role::Image)
        .aria_label("Check failed")
        .flex_none()
        .child(icon(Icon::TriangleAlert, cx.theme().warning).size(px(12.0)))
}

fn retry(error: &SharedString) -> SharedString {
    format!("{error}. Click to try again.").into()
}

fn footer_status(state: &UpdateState) -> String {
    match state {
        UpdateState::Unavailable(None) => "Development build".to_owned(),
        UpdateState::Unavailable(Some(_)) => "Updates unavailable".to_owned(),
        UpdateState::Idle => "Not checked yet".to_owned(),
        UpdateState::Checking => "Checking…".to_owned(),
        UpdateState::Current(_) => "Up to date".to_owned(),
        UpdateState::Failed(_) => "Couldn’t check".to_owned(),
        UpdateState::Available { error: Some(_), .. } => "Download failed".to_owned(),
        UpdateState::Available { .. } => "Update available".to_owned(),
        UpdateState::Downloading { progress, .. } => {
            format!("Downloading… {:.0}%", progress * 100.0)
        }
        UpdateState::Ready { error: Some(_), .. } => "Install failed".to_owned(),
        UpdateState::Ready { .. } => "Ready to restart".to_owned(),
        UpdateState::Restarting(_) => "Restarting…".to_owned(),
    }
}

pub(super) fn footer(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let fallback = UpdateState::Unavailable(None);
    let state = UpdateController::state(cx).unwrap_or(&fallback);
    let status = footer_status(state);
    let (installed, full_version) = installed_labels(cx);
    let failed = matches!(state, UpdateState::Failed(_));
    let action = match button(Placement::new(Side::Top, Align::Start), cx) {
        Some(update) => update.into_any_element(),
        None => {
            let button = Button::icon("check-updates", Icon::RefreshCw, "Check for updates")
                .variant(Variant::Ghost)
                .size(Size::Small)
                .busy(matches!(state, UpdateState::Checking))
                .disabled(matches!(state, UpdateState::Unavailable(_)))
                .on_click(|_, _, cx| UpdateController::check(true, cx).detach());
            match state {
                UpdateState::Unavailable(None) => button.hide_tooltip(),
                UpdateState::Unavailable(Some(reason)) => button.tooltip(reason.clone()),
                UpdateState::Failed(error) => button.tooltip(retry(error)),
                UpdateState::Checking => button.tooltip("Checking for updates…"),
                _ => button.tooltip("Check for updates"),
            }
            .into_any_element()
        }
    };
    h_flex()
        .debug_selector(|| "settings-update-footer".into())
        .flex_none()
        .items_end()
        .justify_between()
        .gap(theme.space(2.0))
        .m(theme.space(2.0))
        .pl(theme.space(2.0))
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .pb((theme.layout.control_sm - theme.typography.secondary_line) / 2.0)
                .child(
                    div()
                        .debug_selector(|| "settings-update-version".into())
                        .truncate()
                        .text_color(theme.foreground)
                        .child(installed)
                        .map(|label| match Channel::running(cx) {
                            Channel::Nightly => {
                                Tooltip::new("installed-version", full_version, label)
                                    .focusable("Installed version")
                                    .align_start()
                                    .into_any_element()
                            }
                            Channel::Stable => label.into_any_element(),
                        }),
                )
                .child(
                    h_flex()
                        .h(theme.typography.secondary_line)
                        .gap(theme.space(1.5))
                        .child(div().min_w_0().truncate().child(status))
                        .when(failed, |row| row.child(failed_mark(cx))),
                ),
        )
        .child(div().flex_none().child(action))
}

pub(super) fn dot(cx: &App) -> Option<Div> {
    let theme = cx.theme();
    let color = match UpdateController::state(cx)? {
        UpdateState::Available { error: None, .. } => theme.foreground,
        UpdateState::Available { error: Some(_), .. }
        | UpdateState::Ready { error: Some(_), .. } => theme.warning,
        _ => return None,
    };
    Some(
        div()
            .absolute()
            .top(px(3.0))
            .right(px(3.0))
            .size(px(6.0))
            .rounded_full()
            .bg(color),
    )
}

fn ready_badge(cx: &App) -> Option<Div> {
    let theme = cx.theme();
    matches!(
        UpdateController::state(cx),
        Some(UpdateState::Ready { error: None, .. })
    )
    .then(|| {
        div()
            .absolute()
            .right(px(1.0))
            .bottom(px(1.0))
            .size(px(10.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.foreground)
            .child(icon(Icon::Check, theme.background).size(px(8.0)))
    })
}

pub(super) fn button(placement: Placement, cx: &App) -> Option<impl IntoElement> {
    let state = UpdateController::state(cx)?;
    let version = state.version()?;
    let card = |title: String| {
        let card = HoverCard::new("update-card", title)
            .placement(placement)
            .row(
                "Version",
                format!(
                    "{} → {}",
                    version_label(running_version(cx)),
                    version_label(version)
                ),
                Tone::Neutral,
            );
        let Some(update) = state.update() else {
            return card;
        };
        let card = card.when_some(update.notes.summary.clone(), |card, text| card.body(text));
        let card = update
            .notes
            .items
            .iter()
            .fold(card, |card, note| match note {
                Note::Heading(text) => card.heading(text.clone()),
                Note::Item(lead, text) => card.note(lead.clone(), text.clone()),
            });
        card.when_some(update.notes.after.clone(), |card, text| {
            card.after_notes(text)
        })
        .link("Release notes", update.page.clone())
    };
    let with_error = |card: HoverCard, error: &Option<SharedString>| match error {
        Some(error) => card.row("Error", error.clone(), Tone::Attention),
        None => card,
    };
    let (button, card) = match state {
        UpdateState::Available { update, error } => (
            Button::icon("bar-update", Icon::Download, "Download update")
                .on_click(|_, _, cx| UpdateController::download(cx)),
            with_error(
                card(if error.is_some() {
                    "Download failed. Click to try again.".into()
                } else {
                    "Update available. Click to download.".into()
                }),
                error,
            )
            .row(
                "Size",
                format!("{:.1} MB", update.size() as f64 / 1e6),
                Tone::Neutral,
            ),
        ),
        UpdateState::Downloading { progress, .. } => (
            Button::icon("bar-update", Icon::Download, "Downloading update")
                .progress(*progress)
                .cursor_not_allowed(),
            card(format!("Downloading… {:.0}%", progress * 100.0)),
        ),
        UpdateState::Ready { error, .. } => (
            Button::icon("bar-update", Icon::RotateCw, "Restart to update"),
            with_error(
                card(if error.is_some() {
                    "Install failed. Click to try again.".into()
                } else {
                    "Ready to install. Click to restart.".into()
                }),
                error,
            ),
        ),
        _ => (
            Button::icon("bar-update", Icon::RotateCw, "Restarting").busy(true),
            card("Installing…".into()),
        ),
    };
    let button = button
        .variant(Variant::Ghost)
        .size(Size::Small)
        .hide_tooltip();
    let dot = dot(cx).or_else(|| ready_badge(cx));
    let button = match state {
        UpdateState::Ready { .. } => Restart(button).into_any_element(),
        _ => button.into_any_element(),
    };
    Some(Arriving(
        div()
            .debug_selector(|| "bar-update".into())
            .relative()
            .flex_none()
            .child(card.child(button))
            .children(dot),
    ))
}

pub(super) fn arrival(window: &mut Window, cx: &App) -> f32 {
    match UpdateController::offered_at(cx) {
        Some(since) => motion::settling(since, window, cx),
        _ => 1.0,
    }
}

#[derive(IntoElement)]
struct Arriving(Div);

impl RenderOnce for Arriving {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        motion::from_below(self.0, arrival(window, cx))
    }
}

#[derive(IntoElement)]
struct Restart(Button);

impl RenderOnce for Restart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::from("bar-restart");
        let asking = window.use_keyed_state(id.clone(), cx, |_, _| false);
        let open = *asking.read(cx);
        let version = UpdateController::state(cx)
            .and_then(UpdateState::version)
            .map(version_label);
        let set = move |to: bool| {
            let asking = asking.clone();
            move |cx: &mut App| {
                asking.update(cx, |asking, cx| {
                    *asking = to;
                    cx.notify();
                })
            }
        };
        let (ask, cancel, close, accept) = (set(true), set(false), set(false), set(false));
        div()
            .child(self.0.on_click(move |_, _, cx| {
                if crate::tabs::registry::TabRegistry::open_tabs(cx) == 0 {
                    UpdateController::restart(cx);
                } else {
                    ask(cx);
                }
            }))
            .child(
                Dialog::new(
                    (id, "dialog"),
                    open,
                    match version {
                        Some(version) => format!("Install Mira {version} and restart?"),
                        None => "Install the update and restart?".to_owned(),
                    },
                )
                .alert()
                .description(crate::updates::dialog_warning(cx))
                .action(
                    Button::new("restart-cancel", "Cancel")
                        .variant(Variant::Ghost)
                        .on_click(move |_, _, cx| cancel(cx)),
                )
                .action(
                    Button::new("restart-accept", "Restart")
                        .variant(Variant::Primary)
                        .on_click(move |_, _, cx| {
                            accept(cx);
                            UpdateController::restart(cx);
                        }),
                )
                .on_close(move |_, cx| close(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_updates_are_distinct_from_a_development_build() {
        let unavailable =
            UpdateState::Unavailable(Some("Move Mira to Applications to get updates.".into()));
        assert_eq!(footer_status(&unavailable), "Updates unavailable");
        assert_eq!(
            footer_status(&UpdateState::Unavailable(None)),
            "Development build"
        );
    }
}
