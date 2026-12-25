use gpui::{
    AnyElement, Div, EntityId, FontWeight, Hsla, IntoElement as _, ParentElement as _, Pixels,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, Tone, h_flex,
    primitives::{Align, HoverCard, Icon, Kbd, MenuItem, Placement, Side, Tab, icon},
    theme::tabular,
    v_flex,
};

use super::super::account_card::Glance;
use crate::tabs::presence::Standing;

const DOT: Pixels = px(6.0);
const RING: Pixels = px(12.0);
const SCRIPT_FLOOR: Pixels = px(36.0);
const SHORT_SCRIPT: usize = 8;

pub(super) struct TabRow {
    pub(super) number: usize,
    pub(super) view: EntityId,
    pub(super) title: SharedString,
    pub(super) glance: Glance,
    pub(super) unseen: bool,
    pub(super) hint: Option<SharedString>,
}

struct Ink {
    dot: Option<Hsla>,
    name: Hsla,
    label: Hsla,
    line: Hsla,
    detail: Hsla,
}

impl Ink {
    fn of(theme: &Theme, standing: Standing, unseen: bool) -> Self {
        let (ink, quiet) = (theme.foreground, theme.muted_foreground);
        if standing.needs_you() {
            return Self {
                dot: Some(theme.warning_dot()),
                name: ink,
                label: theme.warning,
                line: quiet,
                detail: ink,
            };
        }
        let news = unseen && standing == Standing::Done;
        if news || standing.working() {
            return Self {
                dot: news.then_some(ink),
                name: ink,
                label: quiet,
                line: quiet,
                detail: quiet,
            };
        }
        let faint = theme.faint_foreground();
        Self {
            dot: None,
            name: quiet,
            label: faint,
            line: faint,
            detail: faint,
        }
    }
}

pub(super) fn dot(ink: Option<Hsla>) -> Div {
    div()
        .flex_none()
        .size(DOT)
        .rounded_full()
        .when_some(ink, |dot, ink| dot.bg(ink))
}

fn ring(glyph: Icon, ink: Hsla) -> Div {
    dot(None).relative().child(
        icon(glyph, ink)
            .absolute()
            .inset((DOT - RING) / 2.0)
            .size(RING),
    )
}

fn label(theme: &Theme, standing: Standing, text: SharedString, ink: Hsla) -> Div {
    div()
        .flex_none()
        .text_caption(theme.typography)
        .font_features(tabular())
        .font_weight(if standing.needs_you() {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(ink)
        .child(text)
}

pub(in crate::windows) fn state(theme: &Theme, standing: Standing) -> Div {
    let ink = Ink::of(theme, standing, false);
    h_flex()
        .min_w_0()
        .gap(theme.space(1.5))
        .when(ink.dot.is_some(), |state| state.child(dot(ink.dot)))
        .child(
            label(theme, standing, standing.label().into(), ink.label)
                .flex_initial()
                .min_w_0()
                .truncate(),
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
        self.line(theme, ink).pl(DOT + theme.space(2.0))
    }

    fn status(&self, theme: &Theme, ink: &Ink) -> Div {
        label(theme, self.glance.standing, self.glance.label(), ink.label)
    }

    fn line(&self, theme: &Theme, ink: &Ink) -> Div {
        let text = |text: SharedString, ink| {
            div()
                .flex_initial()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(text)
        };
        let detail = self.glance.first_detail_line();
        let script = match (&self.glance.script, &detail) {
            (None, Some(_)) => None,
            (Some(script), _) => Some(script.clone()),
            (None, None) => Some("No script".into()),
        };
        let script = script.map(|script| {
            let short = script.chars().count() <= SHORT_SCRIPT;
            let mut drawn = text(script, ink.line);
            match (&detail, short) {
                (None, _) => drawn,
                (Some(_), true) => drawn.flex_none(),
                (Some(_), false) => {
                    drawn.style().flex_shrink = Some(9999.0);
                    drawn.min_w(SCRIPT_FLOOR)
                }
            }
        });
        let both = script.is_some() && detail.is_some();
        h_flex()
            .h(theme.typography.secondary_line)
            .gap(px(3.0))
            .text_caption(theme.typography)
            .font_weight(FontWeight::NORMAL)
            .font_features(tabular())
            .children(script)
            .when(both, |line| {
                line.child(div().flex_none().text_color(ink.line).child("·"))
            })
            .children(detail.map(|detail| text(detail, ink.detail)))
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
            1 => Some("1 script waiting".into()),
            queued => Some(format!("{queued} scripts waiting").into()),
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
            None => self.status(theme, &ink).into_any_element(),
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
                    .child(self.status(theme, &ink)),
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
            .detail(self.line(theme, &ink))
            .checked(active);
        let item = match (active, ink.dot) {
            (true, None) => item,
            (true, Some(loud)) => item.lead_slot(icon(Icon::Check, loud)),
            (false, _) => item.lead_slot(self.mark(theme, &ink)),
        };
        match &self.hint {
            Some(hint) => item.shortcut(hint.clone()),
            None => item
                .end_slot(self.status(theme, &ink))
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
            Self::Finished(tabs) => format!("{tabs} finished").into(),
        }
    }

    pub(super) fn dot(self, theme: &Theme) -> Div {
        dot(Some(match self {
            Self::NeedYou(_) => theme.warning_dot(),
            Self::Finished(_) => theme.foreground,
        }))
    }
}
