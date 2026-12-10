use std::rc::Rc;

use gpui::{
    App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, black, canvas, div,
    fill, point, px, size, white,
};

const QUIET: usize = 4;
const SIDE: f32 = 192.0;

#[derive(Clone, IntoElement)]
pub struct QrCode {
    label: SharedString,
    width: usize,
    dark: Rc<[bool]>,
}

impl QrCode {
    pub fn new(label: impl Into<SharedString>, text: &str) -> Option<Self> {
        let code = qrcode::QrCode::new(text).ok()?;
        Some(Self {
            label: label.into(),
            width: code.width(),
            dark: code
                .to_colors()
                .into_iter()
                .map(|color| color == qrcode::Color::Dark)
                .collect(),
        })
    }
}

impl RenderOnce for QrCode {
    #[expect(
        clippy::disallowed_methods,
        reason = "a camera reads the code only as black modules on white, whatever the theme"
    )]
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let modules = self.width + 2 * QUIET;
        let scale = window.scale_factor();
        let module = (SIDE * scale / modules as f32).floor() / scale;
        let (width, dark) = (self.width, self.dark);
        div()
            .id(self.label.clone())
            .role(Role::Image)
            .aria_label(self.label)
            .flex_none()
            .size(px(module * modules as f32))
            .rounded(px(8.0))
            .bg(white())
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, _| {
                        let snap = |at: Pixels| px((f32::from(at) * scale).round() / scale);
                        let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
                        for (y, row) in dark.chunks(width).enumerate() {
                            let mut x = 0;
                            while x < width {
                                let start = x;
                                while x < width && row[x] {
                                    x += 1;
                                }
                                if x > start {
                                    let at = point(
                                        px(module * (QUIET + start) as f32),
                                        px(module * (QUIET + y) as f32),
                                    );
                                    let run = size(px(module * (x - start) as f32), px(module));
                                    window.paint_quad(fill(Bounds::new(origin + at, run), black()));
                                }
                                x += 1;
                            }
                        }
                    },
                )
                .size_full(),
            )
    }
}
