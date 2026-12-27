use ruffle_core::backend::ui::{
    DialogResultFuture, FileFilter, FontDefinition, FullscreenError, LanguageIdentifier,
    MouseCursor, MultiDialogResultFuture, NullUiBackend, UiBackend,
};
use ruffle_core::{Player, font::FontQuery};
use std::{any::Any, cell::Cell};
use url::Url;

use crate::ruffle::Output;

pub(crate) struct Ui {
    clipboard: arboard::Clipboard,
    outputs: async_channel::Sender<Output>,
    window_full_screen: bool,
    text_field_focused: Cell<bool>,
    rest: NullUiBackend,
}

impl Ui {
    pub(crate) fn new(
        clipboard: arboard::Clipboard,
        outputs: async_channel::Sender<Output>,
        window_full_screen: bool,
    ) -> Ui {
        Ui {
            clipboard,
            outputs,
            window_full_screen,
            text_field_focused: Cell::new(false),
            rest: NullUiBackend::new(),
        }
    }

    fn text_field_focus(&self, focused: bool) {
        if self.text_field_focused.replace(focused) != focused {
            let _ = self.outputs.try_send(Output::TextFieldFocused(focused));
        }
    }

    pub(crate) fn follow_window(player: &mut Player, full: bool) {
        if let Some(ui) = (player.ui_mut() as &mut dyn Any).downcast_mut::<Ui>() {
            ui.window_full_screen = full;
        }
        player.set_fullscreen(full);
    }
}

impl UiBackend for Ui {
    fn clipboard_content(&mut self) -> String {
        self.clipboard.get_text().unwrap_or_default()
    }

    fn set_clipboard_content(&mut self, content: String) {
        let _ = self.clipboard.set_text(content);
    }

    fn mouse_visible(&self) -> bool {
        self.rest.mouse_visible()
    }

    fn set_mouse_visible(&mut self, visible: bool) {
        self.rest.set_mouse_visible(visible);
    }

    fn set_mouse_cursor(&mut self, cursor: MouseCursor) {
        let _ = self.outputs.try_send(Output::Cursor(cursor));
    }

    fn set_fullscreen(&mut self, is_full: bool) -> Result<(), FullscreenError> {
        if is_full != self.window_full_screen {
            let _ = self.outputs.try_send(Output::FullScreen(is_full));
        }
        Ok(())
    }

    fn display_root_movie_download_failed_message(&self, invalid_swf: bool, fetch_error: String) {
        self.rest
            .display_root_movie_download_failed_message(invalid_swf, fetch_error);
    }

    fn message(&self, message: &str) {
        self.rest.message(message);
    }

    fn open_virtual_keyboard(&self) {
        self.text_field_focus(true);
    }

    fn close_virtual_keyboard(&self) {
        self.text_field_focus(false);
    }

    fn language(&self) -> LanguageIdentifier {
        self.rest.language()
    }

    fn display_unsupported_video(&self, url: Url) {
        self.rest.display_unsupported_video(url);
    }

    fn load_device_font(&self, query: &FontQuery, register: &mut dyn FnMut(FontDefinition)) {
        self.rest.load_device_font(query, register);
    }

    fn sort_device_fonts(
        &self,
        query: &FontQuery,
        register: &mut dyn FnMut(FontDefinition),
    ) -> Vec<FontQuery> {
        self.rest.sort_device_fonts(query, register)
    }

    fn display_file_open_dialog(&mut self, filters: Vec<FileFilter>) -> Option<DialogResultFuture> {
        self.rest.display_file_open_dialog(filters)
    }

    fn display_file_open_dialog_multiple(
        &mut self,
        filters: Vec<FileFilter>,
    ) -> Option<MultiDialogResultFuture> {
        self.rest.display_file_open_dialog_multiple(filters)
    }

    fn display_file_save_dialog(
        &mut self,
        file_name: String,
        title: String,
    ) -> Option<DialogResultFuture> {
        self.rest.display_file_save_dialog(file_name, title)
    }

    fn close_file_dialog(&mut self) {
        self.rest.close_file_dialog();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_games_own_full_screen_changes_request_the_window() {
        let (outputs, requests) = async_channel::unbounded();
        let player = ruffle_core::PlayerBuilder::new()
            .with_ui(Ui::new(arboard::Clipboard::new().unwrap(), outputs, false))
            .build();
        let mut player = player.lock().unwrap();
        let sent = || match requests.try_recv() {
            Ok(Output::FullScreen(full)) => Some(full),
            Ok(_) => panic!("unexpected player output"),
            Err(_) => None,
        };
        Ui::follow_window(&mut player, true);
        assert_eq!(sent(), None);
        Ui::follow_window(&mut player, false);
        assert_eq!(sent(), None);
        player.set_fullscreen(true);
        assert_eq!(sent(), Some(true));
        Ui::follow_window(&mut player, true);
        assert_eq!(sent(), None);
        player.set_fullscreen(false);
        assert_eq!(sent(), Some(false));
        assert!(!player.is_fullscreen());
    }
}
