use gpui::{
    AnyElement, Div, EntityId, Hsla, IntoElement as _, ParentElement as _, Pixels, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, Tone, h_flex,
    primitives::{Align, HoverCard, Icon, Kbd, MenuItem, Placement, Side, Tab, icon},
    v_flex,
};

use super::super::glance::{self, Glance, Ink, dot};
use crate::tabs::presence::Standing;

const RING: Pixels = px(12.0);

pub(super) struct TabRow {
    pub(super) number: usize,
    pub(super) view: EntityId,
    pub(super) title: SharedString,
    pub(super) glance: Glance,
    pub(super) unseen: bool,
    pub(super) hint: Option<SharedString>,
}

fn ring(glyph: Icon, ink: Hsla) -> Div {
    dot(None).relative().child(
        icon(glyph, ink)
            .absolute()
            .inset((glance::DOT - RING) / 2.0)
            .size(RING),
    )
}

impl TabRow {
    fn ink(&self, theme: &Theme) -> Ink {
        Ink::of(theme, self.glance.standing, self.unseen)
    }

    fn mark(&self, theme: &Theme, ink: &Ink) -> Div {
        let ring = |glyph| ring(glyph, theme.foreground.opacity(0.6));
        match (ink.dot, self.glance.standing) {
            (Some(loud), _) => dot(Some(loud)),
            (None, Standing::Starting) => ring(Icon::CircleDashed),
            (None, Standing::Running) => ring(Icon::CircleDot),
            (None, _) => dot(Some(theme.muted_foreground.opacity(0.35))),
        }
    }

    fn name(&self, theme: &Theme, ink: &Ink) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .text_title(theme.typography)
            .truncate()
            .text_color(ink.name)
            .child(self.title.clone())
    }

    fn marked_name(&self, theme: &Theme, ink: &Ink) -> Div {
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(theme.space(2.0))
            .child(self.mark(theme, ink))
            .child(self.name(theme, ink))
    }

    fn line_under_name(&self, theme: &Theme, ink: &Ink) -> Div {
        self.glance
            .line(theme, ink)
            .pl(glance::DOT + theme.space(2.0))
    }

    fn card(&self) -> HoverCard {
        let glance = &self.glance;
        let detail = if glance.standing.needs_you() {
            "Reason"
        } else {
            "Activity"
        };
        let queue = match glance.queued {
            0 => None,
            queued => Some(format!("{queued} queued").into()),
        };
        let card = HoverCard::new(("tab-card", self.number), self.title.clone())
            .placement(Placement::new(Side::Right, Align::Start))
            .row("Status", glance.says.clone(), Tone::Neutral)
            .when_some(glance.path.clone(), |card, path| {
                card.path_row("Script", path)
            });
        [
            (detail, glance.detail.clone()),
            ("Queue", queue),
            ("Server", glance.server.clone()),
        ]
        .into_iter()
        .filter_map(|(fact, text)| Some((fact, text?)))
        .fold(card, |card, (fact, text)| {
            card.row(fact, text, Tone::Neutral)
        })
    }

    pub(super) fn tab(&self, theme: &Theme) -> Tab {
        let ink = self.ink(theme);
        let end: AnyElement = match &self.hint {
            Some(hint) => Kbd::new(hint.clone()).into_any_element(),
            None => self.glance.status(theme, &ink).into_any_element(),
        };
        Tab::new(self.title.clone())
            .description(self.glance.sentence())
            .child(self.marked_name(theme, &ink))
            .end_slot(end)
            .detail(self.line_under_name(theme, &ink))
            .hover_card(self.card())
    }

    pub(super) fn card_face(&self, theme: &Theme) -> Div {
        let ink = self.ink(theme);
        v_flex()
            .px(theme.space(2.0))
            .py(theme.space(1.5))
            .text_body(theme.typography)
            .child(
                h_flex()
                    .gap(theme.space(2.0))
                    .child(self.marked_name(theme, &ink))
                    .child(self.glance.status(theme, &ink)),
            )
            .child(self.line_under_name(theme, &ink))
    }

    pub(super) fn item(
        &self,
        theme: &Theme,
        active: bool,
        select: impl Fn(&mut Window, &mut gpui::App) + 'static,
        close: impl Fn(&mut Window, &mut gpui::App) + 'static,
    ) -> MenuItem {
        let ink = self.ink(theme);
        let item = MenuItem::action(self.title.clone(), select)
            .description(self.glance.sentence())
            .child(self.name(theme, &ink))
            .detail(self.glance.line(theme, &ink))
            .checked(active);
        let item = match (active, ink.dot) {
            (true, None) => item,
            (true, Some(loud)) => item.lead_slot(icon(Icon::Check, loud)),
            (false, _) => item.lead_slot(self.mark(theme, &ink)),
        };
        match &self.hint {
            Some(hint) => item.shortcut(hint.clone()),
            None => item
                .end_slot(self.glance.status(theme, &ink))
                .dismiss("Close tab", close),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tally {
    NeedYou(usize),
    Finished(usize),
}

impl Tally {
    pub(super) fn of(tabs: impl Iterator<Item = (Standing, bool)>) -> Option<Self> {
        let (mut need_you, mut finished) = (0, 0);
        for (standing, unseen) in tabs {
            need_you += usize::from(standing.needs_you());
            finished += usize::from(unseen && standing == Standing::Done);
        }
        match (need_you, finished) {
            (0, 0) => None,
            (0, finished) => Some(Self::Finished(finished)),
            (need_you, _) => Some(Self::NeedYou(need_you)),
        }
    }

    pub(super) fn says(self) -> SharedString {
        match self {
            Self::NeedYou(1) => "1 needs you".into(),
            Self::NeedYou(tabs) => format!("{tabs} need you").into(),
            Self::Finished(tabs) => format!("{tabs} done").into(),
        }
    }

    pub(super) fn dot(self, theme: &Theme) -> Div {
        dot(Some(match self {
            Self::NeedYou(_) => theme.warning_dot(),
            Self::Finished(_) => theme.foreground,
        }))
    }
}
