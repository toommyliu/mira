use gpui::{
    AnyElement, Div, EntityId, FontWeight, Hsla, IntoElement as _, ParentElement as _, Pixels,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, Tone, h_flex,
    primitives::{Align, HoverCard, Icon, Kbd, MenuItem, Placement, Side, Tab, icon},
    theme::tabular,
};

use super::super::{account_card::Glance, text_width};
use crate::tabs::presence::{MemberStatus, Standing};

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
        let news = unseen && standing.done;
        if news || standing.status == Some(MemberStatus::Working) {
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

fn ring(ink: Hsla) -> Div {
    dot(None).relative().child(
        icon(Icon::CircleDashed, ink)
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
            label(theme, standing, standing.label.into(), ink.label)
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
        match (ink.dot, self.glance.standing.status) {
            (Some(loud), _) => dot(Some(loud)),
            (None, Some(MemberStatus::Working)) => ring(theme.foreground.opacity(0.6)),
            (None, _) => dot(Some(theme.muted_foreground.opacity(0.35))),
        }
    }

    fn name(&self, theme: &Theme, ink: &Ink) -> Div {
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(theme.space(2.0))
            .child(self.mark(theme, ink))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_title(theme.typography)
                    .truncate()
                    .text_color(ink.name)
                    .child(self.title.clone()),
            )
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
            .pl(DOT + theme.space(2.0))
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
            .child(self.name(theme, &ink))
            .end_slot(end)
            .detail(self.line(theme, &ink))
            .hover_card(self.card())
    }

    pub(super) fn item(
        &self,
        theme: &Theme,
        keys: Option<SharedString>,
        select: impl Fn(&mut Window, &mut gpui::App) + 'static,
    ) -> MenuItem {
        let ink = self.ink(theme);
        let item = MenuItem::action(self.title.clone(), select)
            .description(self.glance.sentence())
            .child(
                h_flex()
                    .gap(theme.space(2.0))
                    .child(self.name(theme, &ink))
                    .child(self.status(theme, &ink)),
            )
            .child(
                h_flex()
                    .gap(theme.space(2.0))
                    .child(self.line(theme, &ink).flex_1().min_w_0())
                    .children(keys.clone().map(Kbd::hint)),
            );
        match keys {
            Some(keys) => item.key(keys),
            None => item,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tally {
    NeedYou(usize),
    Finished(usize),
    Open(usize),
}

impl Tally {
    pub(super) fn of(tabs: impl Iterator<Item = (Standing, bool)>) -> Self {
        let (mut open, mut need_you, mut finished) = (0, 0, 0);
        for (standing, unseen) in tabs {
            open += 1;
            need_you += usize::from(standing.needs_you());
            finished += usize::from(unseen && standing.done);
        }
        match (need_you, finished) {
            (0, 0) => Self::Open(open),
            (0, finished) => Self::Finished(finished),
            (need_you, _) => Self::NeedYou(need_you),
        }
    }

    pub(super) fn says(self) -> SharedString {
        match self {
            Self::NeedYou(1) => "1 needs you".into(),
            Self::NeedYou(tabs) => format!("{tabs} need you").into(),
            Self::Finished(tabs) => format!("{tabs} finished").into(),
            Self::Open(0) => "No tabs".into(),
            Self::Open(1) => "1 tab".into(),
            Self::Open(tabs) => format!("{tabs} tabs").into(),
        }
    }

    pub(super) fn dot(self, theme: &Theme) -> Option<Hsla> {
        match self {
            Self::NeedYou(_) => Some(theme.warning_dot()),
            Self::Finished(_) => Some(theme.foreground),
            Self::Open(_) => None,
        }
    }

    pub(super) fn widest(open: usize, window: &Window, theme: &Theme) -> Pixels {
        let says = [
            Self::NeedYou(1),
            Self::NeedYou(open),
            Self::Finished(open),
            Self::Open(open),
        ];
        says.into_iter()
            .map(|tally| {
                let (size, weight) = (theme.typography.body, FontWeight::MEDIUM);
                text_width(&tally.says(), size, weight, window, theme)
            })
            .fold(Pixels::ZERO, Pixels::max)
            .ceil()
            + DOT
    }
}
