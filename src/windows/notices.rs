use std::{cell::OnceCell, rc::Rc};

use gpui::{AnyElement, App, Entity, IntoElement, ParentElement as _, Styled as _, Window, div};
use mira_ui::{
    primitives::{Toast, ToastId, Toaster},
    theme::tabular,
};

#[derive(Clone, Default)]
pub(super) struct Notices(Rc<OnceCell<Entity<Toaster>>>);

impl Notices {
    pub(super) fn show(
        &self,
        id: Option<ToastId>,
        toast: Toast,
        window: &mut Window,
        cx: &mut App,
    ) -> ToastId {
        let stack = self.0.get_or_init(|| Toaster::new(window, cx));
        match id {
            Some(id) => Toaster::replace(stack, id, toast, cx),
            None => Toaster::push(stack, toast, cx),
        }
    }

    pub(super) fn stack(&self) -> Option<&Entity<Toaster>> {
        self.0.get()
    }

    pub(super) fn close(&self, id: ToastId, window: &mut Window, cx: &mut App) {
        if let Some(stack) = self.0.get() {
            Toaster::close(stack, id, window, cx);
        }
    }

    pub(super) fn layer(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let stack = self.0.get()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .font_features(tabular())
                .child(Toaster::layer(stack, window, cx))
                .into_any_element(),
        )
    }
}
