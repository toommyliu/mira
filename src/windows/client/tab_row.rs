use std::f32::consts::PI;

use gpui::{
    AnyElement, App, Div, ElementId, EntityId, FontWeight, Hsla, IntoElement, LineCap,
    ParentElement as _, PathBuilder, PathStyle, Pixels, Point, RenderOnce, SharedString,
    StrokeOptions, Styled, Window, canvas, div, point, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, Tone, h_flex,
    motion::{self, Blend},
    primitives::{Align, HoverCard, Icon, Kbd, MenuItem, Placement, Side, Tab, icon},
    theme::{mix, tabular},
    v_flex,
};

use super::super::account_card::Glance;
use crate::tabs::presence::Standing;

const DOT: Pixels = px(6.0);
const MARK: Pixels = px(8.0);
const RING_STROKE: Pixels = px(1.0);
const CORE: Pixels = px(2.0);
const ARCS: u8 = 8;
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

#[derive(Clone, Copy, PartialEq)]
struct Shape {
    stroke: f32,
    half_arc: f32,
    core: f32,
    ink: Hsla,
}

impl Shape {
    fn of(face: Face, ring_ink: Hsla) -> Self {
        let dashed = Self {
            stroke: RING_STROKE.into(),
            half_arc: 6.0_f32.to_radians(),
            core: 0.0,
            ink: ring_ink,
        };
        match face {
            Face::Starting => dashed,
            Face::Running => Self {
                half_arc: PI / f32::from(ARCS),
                core: CORE.into(),
                ..dashed
            },
            Face::Dot(ink) => Self {
                stroke: f32::from(MARK) / 2.0,
                ink,
                ..dashed
            },
        }
    }

    fn paint(self, center: Point<Pixels>, window: &mut Window) {
        self.paint_arcs(MARK, self.stroke, self.half_arc, center, window);
        if self.core > 0.0 {
            let whole = PI / f32::from(ARCS);
            self.paint_arcs(px(self.core), self.core / 2.0, whole, center, window);
        }
    }

    fn paint_arcs(
        self,
        across: Pixels,
        stroke: f32,
        half_arc: f32,
        center: Point<Pixels>,
        window: &mut Window,
    ) {
        let mut arcs = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
            line_width: stroke,
            line_cap: LineCap::Round,
            ..Default::default()
        }));
        let radius = (across - px(stroke)) / 2.0;
        let at = |angle: f32| center + point(radius * angle.cos(), radius * angle.sin());
        for arc in 0..ARCS {
            let middle = 2.0 * PI * f32::from(arc) / f32::from(ARCS);
            arcs.move_to(at(middle - half_arc));
            arcs.arc_to(
                point(radius, radius),
                px(0.0),
                false,
                true,
                at(middle + half_arc),
            );
        }
        if let Ok(arcs) = arcs.build() {
            window.paint_path(arcs, self.ink);
        }
    }
}

impl Blend for Shape {
    fn blend(self, to: Self, t: f32) -> Self {
        Self {
            stroke: self.stroke.blend(to.stroke, t),
            half_arc: self.half_arc.blend(to.half_arc, t),
            core: self.core.blend(to.core, t),
            ink: mix(self.ink, to.ink, t),
        }
    }
}

#[derive(Clone, Copy)]
enum Face {
    Starting,
    Running,
    Dot(Hsla),
}

#[derive(IntoElement)]
struct Mark {
    id: ElementId,
    face: Face,
}

impl RenderOnce for Mark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ring_ink = cx.theme().foreground.opacity(0.6);
        let resting = Shape::of(self.face, ring_ink);
        let moving = motion::morph(self.id, resting, window, cx);
        let mark = div().relative().flex_none().size(MARK).rounded_full();
        match (moving, self.face) {
            (None, Face::Dot(ink)) => mark.bg(ink),
            (None, Face::Running) => mark.border(RING_STROKE).border_color(ring_ink).child(
                div()
                    .absolute()
                    .inset((MARK - CORE) / 2.0 - RING_STROKE)
                    .rounded_full()
                    .bg(ring_ink),
            ),
            (moving, _) => {
                let shape = moving.unwrap_or(resting);
                mark.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| shape.paint(bounds.center(), window),
                    )
                    .size_full(),
                )
                .when(moving.is_some(), |mark| {
                    mark.child(motion::frame_if_visible().absolute().inset_0())
                })
            }
        }
    }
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

    fn mark(&self, theme: &Theme, ink: &Ink) -> Mark {
        Mark {
            id: ("mark", self.number).into(),
            face: match (ink.dot, self.glance.standing) {
                (Some(loud), _) => Face::Dot(loud),
                (None, Standing::Starting) => Face::Starting,
                (None, Standing::Running) => Face::Running,
                (None, _) => Face::Dot(theme.muted_foreground.opacity(0.35)),
            },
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
        self.line(theme, ink).pl(MARK + theme.space(2.0))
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
    ) -> MenuItem {
        let ink = self.ink(theme);
        let item = MenuItem::radio(self.title.clone(), active, select)
            .description(self.glance.sentence())
            .child(self.name(theme, &ink))
            .detail(self.line(theme, &ink));
        let item = match (active, ink.dot) {
            (true, None) => item.lead_slot(Icon::Check),
            (true, Some(loud)) => item.lead_slot(icon(Icon::Check, loud)),
            (false, _) => item.lead_slot(self.mark(theme, &ink)),
        };
        match &self.hint {
            Some(hint) => item.shortcut(hint.clone()),
            None => item.end_slot(self.status(theme, &ink)),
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
