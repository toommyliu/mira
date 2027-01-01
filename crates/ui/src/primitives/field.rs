use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};

use crate::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};

enum Arrangement {
    Stacked,
    Inline,
    Columns(Pixels),
}

#[derive(IntoElement)]
pub struct Field {
    label: SharedString,
    description: Option<SharedString>,
    error: Option<SharedString>,
    end: Option<AnyElement>,
    control: AnyElement,
    arrangement: Arrangement,
    disabled: bool,
}

impl Field {
    pub fn new(label: impl Into<SharedString>, control: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            description: None,
            error: None,
            end: None,
            control: control.into_any_element(),
            arrangement: Arrangement::Stacked,
            disabled: false,
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }

    pub fn error(mut self, error: Option<SharedString>) -> Self {
        self.error = error;
        self
    }

    pub fn inline(mut self) -> Self {
        self.arrangement = Arrangement::Inline;
        self
    }

    pub fn columns(mut self, label_width: Pixels) -> Self {
        self.arrangement = Arrangement::Columns(label_width);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let layout = theme.layout;
        let typography = theme.typography;
        let note = |text: SharedString, color| {
            div()
                .text_size(typography.secondary)
                .line_height(typography.secondary_line)
                .text_color(color)
                .child(text)
        };
        let label = h_flex()
            .justify_between()
            .gap(layout.space(2.0))
            .font_weight(FontWeight::MEDIUM)
            .map(|label| {
                if matches!(self.arrangement, Arrangement::Stacked) {
                    label
                        .text_caption(typography)
                        .text_color(theme.muted_foreground)
                } else {
                    label.text_body(typography).text_color(theme.foreground)
                }
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(self.disabled, |label| {
                        label.opacity(crate::theme::DISABLED_OPACITY)
                    })
                    .child(self.label),
            )
            .children(self.end);
        let message = match (self.error, self.description) {
            (Some(error), _) => Some(note(error, theme.destructive)),
            (None, Some(description)) => Some(note(description, theme.muted_foreground)),
            (None, None) => None,
        };
        if let Arrangement::Columns(width) = self.arrangement {
            return h_flex()
                .items_start()
                .gap(layout.space(4.0))
                .child(label.w(width).flex_none().min_h(layout.control))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(layout.space(1.5))
                        .child(self.control)
                        .children(message),
                );
        }

        let field = v_flex().gap(layout.space(1.0));
        let content = if matches!(self.arrangement, Arrangement::Inline) {
            field.child(
                h_flex()
                    .gap(layout.space(2.0))
                    .flex_wrap()
                    .child(label.flex_1().min_w(gpui::px(96.0)))
                    .child(div().flex_none().child(self.control)),
            )
        } else {
            field.child(label).child(self.control)
        };
        v_flex()
            .gap(layout.space(0.5))
            .child(content)
            .children(message)
    }
}
