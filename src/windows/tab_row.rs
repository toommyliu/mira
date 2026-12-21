use gpui::{
    ElementId, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, Tone, h_flex,
    primitives::{Align, HoverCard, Icon, Kbd, Placement, Side, Tab as TabItem, icon},
    theme::tabular,
    v_flex,
};

use super::account_card::Glance;
use crate::{
    settings::{TabFact, TabHeight, TabLine, TabRows},
    tabs::presence::MemberStatus,
};

pub(super) const TAB_LINE_GAP: Pixels = px(2.0);

pub(super) struct TabFace {
    pub(super) title: SharedString,
    pub(super) glance: Glance,
    pub(super) unseen: bool,
    pub(super) rows: TabRows,
    pub(super) height: TabHeight,
}

pub(super) fn shown_rows<'a>(
    rows: TabRows,
    height: TabHeight,
    glances: impl IntoIterator<Item = &'a Glance>,
) -> TabRows {
    if height == TabHeight::Same && glances.into_iter().all(|tab| tab.activity.is_none()) {
        rows.without_activity()
    } else {
        rows
    }
}

impl TabFace {
    pub(super) fn row(&self, theme: &Theme, active: bool, hint: Option<SharedString>) -> TabItem {
        let end = match hint {
            Some(hint) => Kbd::new(hint).into_any_element(),
            None => self.name_end(theme).into_any_element(),
        };
        let tab = TabItem::new(self.title.clone())
            .description(self.glance.sentence())
            .child(tab_title(theme, &self.title, active))
            .end_slot(end);
        let blank = match self.height {
            TabHeight::Fit => None,
            TabHeight::Same => Some(theme.typography.secondary_line),
        };
        let lines: Vec<gpui::Div> = self
            .rows
            .below_name()
            .filter_map(|line| {
                self.line(theme, line)
                    .or_else(|| blank.map(|height| div().h(height)))
            })
            .collect();
        if lines.is_empty() {
            return tab;
        }
        tab.detail(
            v_flex()
                .mt(theme.space(1.0))
                .gap(TAB_LINE_GAP)
                .children(lines),
        )
    }

    pub(super) fn tab(
        &self,
        card: impl Into<ElementId>,
        theme: &Theme,
        active: bool,
        hint: Option<SharedString>,
    ) -> TabItem {
        let tab = self.row(theme, active, hint);
        let Glance {
            status,
            note,
            activity,
            server,
            script,
            queued,
            error,
            ..
        } = &self.glance;
        if note.is_none()
            && server.is_none()
            && script.is_none()
            && activity.is_none()
            && error.is_none()
        {
            return tab;
        }
        let mut card = HoverCard::new(card, self.title.clone())
            .placement(Placement::new(Side::Right, Align::Start));
        if let Some(note) = note {
            let tone = match status {
                MemberStatus::NeedsYou => Tone::Attention,
                _ => Tone::Neutral,
            };
            card = card.row("Status", note.clone(), tone);
        }
        if let Some(server) = server {
            card = card.row("Server", server.clone(), Tone::Neutral);
        }
        if let Some(script) = script {
            card = card.path_row("Script", script.clone());
        }
        if let Some(activity) = activity {
            card = card.row("Activity", activity.clone(), Tone::Neutral);
        }
        match queued {
            0 => {}
            1 => card = card.row("Queue", "1 script waiting", Tone::Neutral),
            queued => card = card.row("Queue", format!("{queued} scripts waiting"), Tone::Neutral),
        }
        if let Some(error) = error {
            card = card.row("Error", error.clone(), Tone::Danger);
        }
        tab.hover_card(card)
    }

    fn fact(&self, theme: &Theme, fact: TabFact) -> Option<gpui::Div> {
        let glance = &self.glance;
        let text = |text: &SharedString, ink| {
            div()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(text.clone())
        };
        match fact {
            TabFact::Status => Some(tab_state(theme, glance, self.unseen)),
            TabFact::Script => glance
                .about
                .as_ref()
                .map(|about| text(about, voice(theme, glance, self.unseen).about)),
            TabFact::Activity => glance
                .activity
                .as_ref()
                .map(|message| text(message, theme.foreground)),
            TabFact::Time => glance.time.clone().map(|time| tab_figure(theme, time)),
            TabFact::Server => glance
                .server
                .as_ref()
                .map(|server| text(server, theme.muted_foreground)),
            TabFact::Queue => (glance.queued > 0)
                .then(|| tab_figure(theme, format!("{} queued", glance.queued).into())),
        }
    }

    fn name_end(&self, theme: &Theme) -> impl IntoElement + use<> {
        h_flex().gap(theme.space(1.5)).children(
            self.rows
                .on(TabLine::Name)
                .filter_map(|fact| self.fact(theme, fact)),
        )
    }

    fn line(&self, theme: &Theme, line: TabLine) -> Option<gpui::Div> {
        let facts: Vec<TabFact> = self.rows.on(line).collect();
        let last = facts.len().checked_sub(1).filter(|last| *last > 0);
        let typography = theme.typography;
        let floor = typography.secondary_line * 1.5;
        let mut start: Vec<gpui::Div> = Vec::new();
        let mut end = None;
        for (at, fact) in facts.into_iter().enumerate() {
            let ends = last == Some(at);
            let Some(mut drawn) = self.fact(theme, fact) else {
                continue;
            };
            let (gives, least) = match (fact, ends) {
                (TabFact::Script | TabFact::Activity | TabFact::Server, false) => (4000.0, floor),
                (TabFact::Script | TabFact::Activity | TabFact::Server, true) => (1000.0, floor),
                (TabFact::Status | TabFact::Time | TabFact::Queue, _) => (1.0, px(0.0)),
            };
            let style = drawn.style();
            style.flex_grow = Some(0.0);
            style.flex_shrink = Some(gives);
            let drawn = drawn.min_w(least);
            if ends {
                end = Some(drawn);
                continue;
            }
            if !start.is_empty() {
                start.push(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child("·"),
                );
            }
            start.push(drawn);
        }
        if start.is_empty() && end.is_none() {
            return None;
        }
        Some(
            h_flex()
                .h(typography.secondary_line)
                .gap(px(3.0))
                .text_caption(typography)
                .font_weight(gpui::FontWeight::NORMAL)
                .children(start)
                .when(end.is_some(), |line| {
                    line.child(div().flex_1().min_w(theme.space(1.0)))
                })
                .children(end),
        )
    }
}

fn tab_title(theme: &Theme, label: &SharedString, active: bool) -> impl IntoElement {
    let typography = theme.typography;
    div()
        .h(typography.body_line)
        .line_height(typography.body_line)
        .truncate()
        .when(active, |name| name.font_weight(gpui::FontWeight::MEDIUM))
        .child(label.clone())
}

struct Voice {
    mark: Option<Icon>,
    state: gpui::Hsla,
    about: gpui::Hsla,
}

fn voice(theme: &Theme, glance: &Glance, unseen: bool) -> Voice {
    let quiet = theme.muted_foreground;
    let (mark, state, about) = match glance.status {
        MemberStatus::Failed => (
            Some(Icon::CircleAlert),
            theme.destructive,
            theme.destructive,
        ),
        MemberStatus::NeedsYou => (Some(Icon::TriangleAlert), theme.warning, theme.warning),
        MemberStatus::Done if unseen => (Some(Icon::CircleCheck), theme.foreground, quiet),
        _ => (None, quiet, quiet),
    };
    Voice { mark, state, about }
}

pub(super) fn tab_state(theme: &Theme, glance: &Glance, unseen: bool) -> gpui::Div {
    let voice = voice(theme, glance, unseen);
    h_flex()
        .flex_none()
        .max_w_full()
        .gap(theme.space(1.0))
        .text_caption(theme.typography)
        .font_weight(gpui::FontWeight::NORMAL)
        .font_features(tabular())
        .text_color(voice.state)
        .children(
            voice
                .mark
                .map(|mark| icon(mark, voice.state).size(px(12.0))),
        )
        .child(div().truncate().child(glance.state.clone()))
}

fn tab_figure(theme: &Theme, figure: SharedString) -> gpui::Div {
    div()
        .flex_none()
        .text_caption(theme.typography)
        .font_weight(gpui::FontWeight::NORMAL)
        .font_features(tabular())
        .text_color(theme.muted_foreground)
        .truncate()
        .child(figure)
}
