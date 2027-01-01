use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let icon = match path {
            "icons/arrow-down.svg" => include_str!("../assets/icons/lucide/arrow-down.svg"),
            "icons/arrow-down-to-line.svg" => {
                include_str!("../assets/icons/lucide/arrow-down-to-line.svg")
            }
            "icons/arrow-left.svg" => include_str!("../assets/icons/lucide/arrow-left.svg"),
            "icons/arrow-right.svg" => include_str!("../assets/icons/lucide/arrow-right.svg"),
            "icons/arrow-up.svg" => include_str!("../assets/icons/lucide/arrow-up.svg"),
            "icons/arrow-up-right.svg" => include_str!("../assets/icons/lucide/arrow-up-right.svg"),
            "icons/bell.svg" => include_str!("../assets/icons/lucide/bell.svg"),
            "icons/bell-ring.svg" => include_str!("../assets/icons/lucide/bell-ring.svg"),
            "icons/bookmark.svg" => include_str!("../assets/icons/lucide/bookmark.svg"),
            "icons/check.svg" => include_str!("../assets/icons/lucide/check.svg"),
            "icons/spinner-track.svg" => include_str!("../assets/icons/spinner-track.svg"),
            "icons/spinner-arc.svg" => include_str!("../assets/icons/spinner-arc.svg"),
            "icons/flask-conical.svg" => include_str!("../assets/icons/lucide/flask-conical.svg"),
            "icons/grip-vertical.svg" => include_str!("../assets/icons/lucide/grip-vertical.svg"),
            "icons/log-in.svg" => include_str!("../assets/icons/lucide/log-in.svg"),
            "icons/login-key.svg" => include_str!("../assets/icons/login-key.svg"),
            "icons/server.svg" => include_str!("../assets/icons/lucide/server.svg"),
            "icons/chevron-down.svg" => include_str!("../assets/icons/lucide/chevron-down.svg"),
            "icons/chevron-right.svg" => include_str!("../assets/icons/lucide/chevron-right.svg"),
            "icons/chevron-up.svg" => include_str!("../assets/icons/lucide/chevron-up.svg"),
            "icons/circle-alert.svg" => include_str!("../assets/icons/lucide/circle-alert.svg"),
            "icons/circle-check.svg" => include_str!("../assets/icons/lucide/circle-check.svg"),
            "icons/ellipsis.svg" => include_str!("../assets/icons/lucide/ellipsis.svg"),
            "icons/download.svg" => include_str!("../assets/icons/lucide/download.svg"),
            "icons/eye.svg" => include_str!("../assets/icons/lucide/eye.svg"),
            "icons/eye-off.svg" => include_str!("../assets/icons/lucide/eye-off.svg"),
            "icons/info.svg" => include_str!("../assets/icons/lucide/info.svg"),
            "icons/keyboard.svg" => include_str!("../assets/icons/lucide/keyboard.svg"),
            "icons/layout-grid.svg" => include_str!("../assets/icons/lucide/layout-grid.svg"),
            "icons/minus.svg" => include_str!("../assets/icons/lucide/minus.svg"),
            "icons/monitor-smartphone.svg" => {
                include_str!("../assets/icons/lucide/monitor-smartphone.svg")
            }
            "icons/palette.svg" => include_str!("../assets/icons/lucide/palette.svg"),
            "icons/plus.svg" => include_str!("../assets/icons/lucide/plus.svg"),
            "icons/refresh-cw.svg" => include_str!("../assets/icons/lucide/refresh-cw.svg"),
            "icons/rotate-cw.svg" => include_str!("../assets/icons/lucide/rotate-cw.svg"),
            "icons/rotate-ccw.svg" => include_str!("../assets/icons/lucide/rotate-ccw.svg"),
            "icons/search.svg" => include_str!("../assets/icons/lucide/search.svg"),
            "icons/settings.svg" => include_str!("../assets/icons/lucide/settings.svg"),
            "icons/square-pen.svg" => {
                include_str!("../assets/icons/lucide/square-pen.svg")
            }
            "icons/square.svg" => include_str!("../assets/icons/lucide/square.svg"),
            "icons/triangle-alert.svg" => {
                include_str!("../assets/icons/lucide/triangle-alert.svg")
            }
            "icons/app-window.svg" => include_str!("../assets/icons/lucide/app-window.svg"),
            "icons/chevron-left.svg" => include_str!("../assets/icons/lucide/chevron-left.svg"),
            "icons/house.svg" => include_str!("../assets/icons/lucide/house.svg"),
            "icons/list-x.svg" => include_str!("../assets/icons/lucide/list-x.svg"),
            "icons/pause.svg" => include_str!("../assets/icons/lucide/pause.svg"),
            "icons/play.svg" => include_str!("../assets/icons/lucide/play.svg"),
            "icons/skip-forward.svg" => include_str!("../assets/icons/lucide/skip-forward.svg"),
            "icons/trash.svg" => include_str!("../assets/icons/lucide/trash.svg"),
            "icons/x.svg" => include_str!("../assets/icons/lucide/x.svg"),
            "icons/circle-dot.svg" => include_str!("../assets/icons/lucide/circle-dot.svg"),
            "icons/clock.svg" => include_str!("../assets/icons/lucide/clock.svg"),
            "icons/copy.svg" => include_str!("../assets/icons/lucide/copy.svg"),
            "icons/file-plus-2.svg" => include_str!("../assets/icons/lucide/file-plus-2.svg"),
            "icons/gallery-vertical-end.svg" => {
                include_str!("../assets/icons/lucide/gallery-vertical-end.svg")
            }
            "icons/pencil.svg" => include_str!("../assets/icons/lucide/pencil.svg"),
            "icons/loader-circle.svg" => include_str!("../assets/icons/lucide/loader-circle.svg"),
            "icons/circle.svg" => include_str!("../assets/icons/lucide/circle.svg"),
            "icons/circle-stop.svg" => include_str!("../assets/icons/lucide/circle-stop.svg"),
            "icons/sidebar.svg" => include_str!("../assets/icons/sidebar.svg"),
            "icons/sidebar-open.svg" => include_str!("../assets/icons/sidebar-open.svg"),
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(icon.as_bytes())))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
