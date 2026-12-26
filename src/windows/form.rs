use gpui::{
    Div, FontWeight, Hsla, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, h_flex,
    theme::{DISABLED_OPACITY, Layout},
    v_flex,
};

use super::inputs_form::status_text;

pub(super) const LABEL_WIDTH: Pixels = px(96.0);

pub(super) fn note(text: impl Into<SharedString>, enabled: bool, theme: &Theme) -> Div {
    let typography = theme.typography;
    div()
        .text_caption(typography)
        .text_color(theme.muted_foreground)
        .when(!enabled, |note| note.opacity(DISABLED_OPACITY))
        .child(text.into())
}

pub(super) fn scroll_fade(theme: &Theme) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(theme.space(6.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(theme.background, 0.0),
            linear_color_stop(theme.background.opacity(0.0), 1.0),
        ))
}

pub(super) fn muted(theme: &Theme, text: impl Into<SharedString>) -> impl IntoElement {
    let typography = theme.typography;
    div()
        .text_size(typography.body)
        .line_height(typography.body_line)
        .text_color(theme.muted_foreground)
        .child(text.into())
}

pub(super) fn section(
    title: &'static str,
    subtitle: &'static str,
    status: Option<(SharedString, Hsla)>,
    controls: impl IntoElement,
    theme: &Theme,
) -> Div {
    let layout = theme.layout;
    let typography = theme.typography;
    let header = h_flex()
        .gap(layout.space(3.0))
        .min_h(layout.control)
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .gap(layout.space(2.5))
                .when_some(status, |row, (text, color)| {
                    row.child(
                        status_text(title, text)
                            .min_w_0()
                            .truncate()
                            .text_caption(typography)
                            .text_color(color),
                    )
                })
                .child(controls),
        );
    v_flex()
        .gap(layout.space(1.0))
        .child(header)
        .child(note(subtitle, true, theme))
}

pub(super) fn row_label(label: impl Into<SharedString>, enabled: bool) -> Div {
    div()
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .when(!enabled, |label| label.opacity(DISABLED_OPACITY))
        .child(label.into())
}

pub(super) fn row(
    layout: Layout,
    label: impl Into<SharedString>,
    enabled: bool,
    control: impl IntoElement,
) -> Div {
    h_flex()
        .gap(layout.space(2.0))
        .min_h(layout.control)
        .child(row_label(label, enabled).flex_none().w(LABEL_WIDTH))
        .child(div().flex_1().min_w_0().child(control))
}

pub(super) fn choices_row(
    layout: Layout,
    label: impl Into<SharedString>,
    enabled: bool,
    choices: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap_x(layout.space(2.0))
        .child(
            h_flex()
                .flex_none()
                .w(LABEL_WIDTH)
                .min_h(layout.control)
                .child(row_label(label, enabled)),
        )
        .child(div().flex_none().child(choices))
}

#[cfg(test)]
#[gpui::test]
fn each_section_has_its_own_status(cx: &mut gpui::TestAppContext) {
    struct Column;

    impl gpui::Render for Column {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let theme = Theme::light();
            let row = |name, status: &'static str| {
                section(
                    name,
                    "",
                    Some((status.into(), theme.muted_foreground)),
                    div(),
                    &theme,
                )
            };
            v_flex()
                .child(row("Drops", "Checking drops…"))
                .child(row("Boosts", "No boosts found"))
        }
    }

    cx.update(mira_ui::init);
    let (_, cx) = cx.add_window_view(|_, _| Column);
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
    assert!(tree.contains("Checking drops…"));
    assert!(tree.contains("No boosts found"));
}
