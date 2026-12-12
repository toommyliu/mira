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

use super::{CURRENT, Channel, Offered, Updates, version_label};

static INSTALLED: LazyLock<SharedString> =
    LazyLock::new(|| format!("Mira {}", version_label(&CURRENT)).into());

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

pub(crate) fn footer(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let fallback = Updates::Unavailable(None);
    let state = cx.try_global::<Updates>().unwrap_or(&fallback);
    let status = match state {
        Updates::Unavailable(None) => "Development build".to_owned(),
        Updates::Unavailable(Some(_)) => "Updates unavailable".to_owned(),
        Updates::Idle => "Not checked yet".to_owned(),
        Updates::Checking => "Checking…".to_owned(),
        Updates::Current(_) => "Up to date".to_owned(),
        Updates::Failed(_) => "Couldn’t check".to_owned(),
        Updates::Available { error: Some(_), .. } => "Download failed".to_owned(),
        Updates::Available { .. } => "Update available".to_owned(),
        Updates::Downloading { progress, .. } => progress.to_string(),
        Updates::Ready { error: Some(_), .. } => "Install failed".to_owned(),
        Updates::Ready { .. } => "Ready to restart".to_owned(),
        Updates::Restarting(_) => "Restarting…".to_owned(),
    };
    let failed = matches!(state, Updates::Failed(_));
    let action = match button(Placement::new(Side::Top, Align::Start), cx) {
        Some(update) => update.into_any_element(),
        None => {
            let button = Button::icon("check-updates", Icon::RefreshCw, "Check for updates")
                .variant(Variant::Ghost)
                .size(Size::Small)
                .icon_size(px(14.0))
                .busy(matches!(state, Updates::Checking))
                .disabled(matches!(state, Updates::Unavailable(_)))
                .on_click(|_, _, cx| Updates::check(true, cx).detach());
            match state {
                Updates::Unavailable(None) => button.hide_tooltip(),
                Updates::Unavailable(Some(reason)) => button.tooltip(reason.clone()),
                Updates::Failed(error) => button.tooltip(retry(error)),
                Updates::Checking => button.tooltip("Checking for updates…"),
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
                .child(
                    div()
                        .debug_selector(|| "settings-update-version".into())
                        .truncate()
                        .text_color(theme.foreground)
                        .child(INSTALLED.clone())
                        .map(|label| match Channel::running() {
                            Channel::Nightly => {
                                Tooltip::new("installed-version", env!("CARGO_PKG_VERSION"), label)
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

#[derive(Debug, PartialEq)]
enum Note {
    Heading(String),
    Item(Option<String>, String),
}

#[derive(Debug, Default, PartialEq)]
struct Notes {
    summary: Vec<String>,
    items: Vec<Note>,
    after: Vec<String>,
}

fn parse_notes(text: &str) -> Notes {
    let mut notes = Notes::default();
    for line in text
        .lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with("<details"))
        .filter(|line| !line.is_empty())
    {
        if let Some(heading) = line.strip_prefix('#') {
            notes.items.push(Note::Heading(
                heading.trim_start_matches('#').trim().to_owned(),
            ));
            continue;
        }
        let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) else {
            match notes.items.is_empty() {
                true => notes.summary.push(line.to_owned()),
                false => notes.after.push(line.to_owned()),
            }
            continue;
        };
        notes.items.push(
            match item
                .strip_prefix("**")
                .and_then(|rest| rest.split_once("**"))
            {
                Some((lead, text)) => Note::Item(Some(lead.to_owned()), text.trim().to_owned()),
                None => Note::Item(None, item.to_owned()),
            },
        );
    }
    notes
}

fn with_notes(card: HoverCard, text: &str) -> HoverCard {
    let notes = parse_notes(text);
    let card = match notes.summary.is_empty() {
        true => card,
        false => card.body(notes.summary.join(" ")),
    };
    let card = notes.items.into_iter().fold(card, |card, note| match note {
        Note::Heading(text) => card.heading(text),
        Note::Item(lead, text) => card.note(lead.map(Into::into), text),
    });
    match notes.after.is_empty() {
        true => card,
        false => card.after_notes(notes.after.join(" ")),
    }
}

pub(crate) fn dot(cx: &App) -> Option<Div> {
    let theme = cx.theme();
    let color = match cx.try_global::<Updates>()? {
        Updates::Available { error: None, .. } => theme.foreground,
        Updates::Available { error: Some(_), .. } | Updates::Ready { error: Some(_), .. } => {
            theme.warning
        }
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
        cx.try_global::<Updates>(),
        Some(Updates::Ready { error: None, .. })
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

pub(crate) fn button(placement: Placement, cx: &App) -> Option<impl IntoElement> {
    let state = cx.try_global::<Updates>()?;
    let version = state.version()?;
    let card = |title: String| {
        let card = HoverCard::new("update-card", title)
            .placement(placement)
            .row(
                "Version",
                format!("{} → {}", version_label(&CURRENT), version_label(version)),
                Tone::Neutral,
            );
        let Some(update) = state.update() else {
            return card;
        };
        let card = match update.notes.as_deref() {
            Some(notes) => with_notes(card, notes),
            None => card,
        };
        card.link("Release notes", update.page.clone())
    };
    let with_error = |card: HoverCard, error: &Option<SharedString>| match error {
        Some(error) => card.row("Error", error.clone(), Tone::Attention),
        None => card,
    };
    let (button, card) = match state {
        Updates::Available { update, error } => (
            Button::icon("bar-update", Icon::Download, "Download update").on_click({
                let support = update.support_size();
                move |_, _, cx| Updates::download(support, cx)
            }),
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
                match update.support_size() {
                    Some(bytes) => format!(
                        "{:.1} MB + {:.1} MB for C#",
                        update.size() as f64 / 1e6,
                        bytes as f64 / 1e6
                    ),
                    None => format!("{:.1} MB", update.size() as f64 / 1e6),
                },
                Tone::Neutral,
            ),
        ),
        Updates::Downloading { progress, .. } => {
            let status = progress.to_string();
            (
                Button::icon("bar-update", Icon::Download, status.clone())
                    .progress(progress.fraction())
                    .cursor_not_allowed(),
                card(status),
            )
        }
        Updates::Ready { error, .. } => (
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
        .icon_size(px(14.0))
        .hide_tooltip();
    let dot = dot(cx).or_else(|| ready_badge(cx));
    let button = match state {
        Updates::Ready { .. } => Restart::new("bar-restart", button).into_any_element(),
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

pub(crate) fn arrival(window: &mut Window, cx: &App) -> f32 {
    match cx.try_global::<Offered>() {
        Some(&Offered(Some(since))) => motion::settling(since, window, cx),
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
struct Restart {
    id: ElementId,
    button: Button,
}

impl Restart {
    fn new(id: impl Into<ElementId>, button: Button) -> Self {
        Self {
            id: id.into(),
            button,
        }
    }
}

impl RenderOnce for Restart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let asking = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let open = *asking.read(cx);
        let version = cx
            .try_global::<Updates>()
            .and_then(Updates::version)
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
            .child(self.button.on_click(move |_, _, cx| {
                if crate::ruffle_view::open_tabs(cx) == 0 {
                    Updates::restart(cx);
                } else {
                    ask(cx);
                }
            }))
            .child(
                Dialog::new(
                    (self.id, "dialog"),
                    open,
                    match version {
                        Some(version) => format!("Install Mira {version} and restart?"),
                        None => "Install the update and restart?".to_owned(),
                    },
                )
                .alert()
                .description(
                    "Any running scripts will be interrupted. Make sure you're ready before continuing.",
                )
                .action(
                    Button::new("restart-cancel", "Cancel").on_click(move |_, _, cx| cancel(cx)),
                )
                .action(
                    Button::new("restart-accept", "Restart")
                        .variant(Variant::Primary)
                        .on_click(move |_, _, cx| {
                            accept(cx);
                            Updates::restart(cx);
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
    fn notes_keep_their_sections_and_stop_at_the_full_changelog() {
        let mut text = String::from(
            "Faster updates.\n\n### New\n- **Sidebar.** Click to download.\n\n## Bugfixes and improvements\n- Fixes a crash.\n",
        );
        for index in 0..10 {
            text.push_str(&format!("- Extra {index}\n"));
        }
        text.push_str("\nThanks for testing.\n");
        text.push_str("\n<details>\n<summary>Full changelog</summary>\n\n- feat: everything (abc)\n</details>\n");
        let notes = parse_notes(&text);
        assert_eq!(notes.summary, ["Faster updates."]);
        assert_eq!(
            notes.items[..4],
            [
                Note::Heading("New".to_owned()),
                Note::Item(Some("Sidebar.".to_owned()), "Click to download.".to_owned()),
                Note::Heading("Bugfixes and improvements".to_owned()),
                Note::Item(None, "Fixes a crash.".to_owned()),
            ]
        );
        assert_eq!(notes.items.len(), 14);
        assert_eq!(notes.after, ["Thanks for testing."]);
        assert!(
            notes
                .items
                .iter()
                .all(|note| !matches!(note, Note::Item(_, text) if text.contains("feat:")))
        );
    }
}
