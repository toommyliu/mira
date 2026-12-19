use gpui::{
    App, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

use crate::{ActiveTheme as _, Tone, motion};

#[derive(IntoElement)]
pub struct SegmentedProgress {
    id: ElementId,
    label: SharedString,
    total: usize,
    parts: Vec<(usize, Tone)>,
}

impl SegmentedProgress {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, total: usize) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            total,
            parts: Vec::new(),
        }
    }

    pub fn part(mut self, count: usize, tone: Tone) -> Self {
        self.parts.push((count, tone));
        self
    }
}

impl RenderOnce for SegmentedProgress {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (empty, height) = (theme.muted, theme.layout.track);
        let counted: usize = self.parts.iter().map(|(count, _)| count).sum();
        let total = self.total.max(counted).max(1) as f32;
        let targets: Vec<(f32, Hsla)> = self
            .parts
            .into_iter()
            .map(|(count, tone)| {
                let color = match tone {
                    Tone::Success => theme.primary,
                    Tone::Attention => theme.warning,
                    Tone::Danger => theme.destructive,
                    Tone::Neutral | Tone::Accent | Tone::Warning => {
                        theme.muted_foreground.opacity(0.6)
                    }
                };
                (count as f32 / total, color)
            })
            .collect();
        let shares: Vec<f32> = window.with_element_namespace(self.id.clone(), |window| {
            targets
                .iter()
                .enumerate()
                .map(|(index, (target, _))| motion::follow_fraction(index, *target, window, cx))
                .collect()
        });
        let moving = shares
            .iter()
            .zip(&targets)
            .any(|(share, (target, _))| share != target);
        let segments: Vec<(f32, Hsla)> = shares
            .into_iter()
            .zip(targets)
            .filter(|(share, _)| *share > 0.0)
            .map(|(share, (_, color))| (share, color))
            .collect();
        let filled: f32 = segments.iter().map(|(share, _)| share).sum();
        let last = segments.len().saturating_sub(1);
        div()
            .id(self.id)
            .role(Role::Image)
            .aria_label(self.label)
            .relative()
            .w_full()
            .h(height)
            .rounded_full()
            .bg(empty)
            .when(moving, |track| {
                track.child(
                    motion::frame_if_visible()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(filled.min(1.0)))
                    .flex()
                    .gap(px(2.0))
                    .children(
                        segments
                            .into_iter()
                            .enumerate()
                            .map(|(index, (share, color))| {
                                div()
                                    .h_full()
                                    .flex_basis(px(0.0))
                                    .flex_grow(share / filled)
                                    .bg(color)
                                    .when(index == 0, |segment| segment.rounded_l_full())
                                    .when(index == last, |segment| segment.rounded_r_full())
                            }),
                    ),
            )
    }
}
