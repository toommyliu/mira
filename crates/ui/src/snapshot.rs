use std::{path::PathBuf, sync::Arc};

use gpui::{
    AnyWindowHandle, App, Entity, HeadlessAppContext, InputEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformHeadlessRenderer, Render, Size,
    Window, point, px,
};
use gpui_platform_apple::metal_renderer::MetalHeadlessRenderer;
use mira_platform::AppleTextSystem;

use crate::{Assets, Theme};

pub fn snapshot<V: Render + 'static>(
    name: &str,
    size: Size<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> Entity<V>,
) -> Vec<PathBuf> {
    snapshot_after(name, size, &[], build)
}

pub fn snapshot_after<V: Render + 'static>(
    name: &str,
    size: Size<Pixels>,
    keys: &[&'static str],
    build: impl Fn(&mut Window, &mut App) -> Entity<V>,
) -> Vec<PathBuf> {
    snapshot_with(name, size, build, |cx, window| press_keys(cx, window, keys))
}

pub fn snapshot_with<V: Render + 'static>(
    name: &str,
    size: Size<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> Entity<V>,
    interact: impl Fn(&mut HeadlessAppContext, AnyWindowHandle),
) -> Vec<PathBuf> {
    let dir = snapshot_dir();
    std::fs::create_dir_all(&dir).expect("create the snapshot folder");
    let mut cx = headless();
    cx.update(|cx| cx.set_reduce_motion(true));
    [("dark", Theme::dark()), ("light", Theme::light())]
        .into_iter()
        .map(|(appearance, theme)| {
            let window = open(&mut cx, size, theme, &build);
            interact(&mut cx, window);
            cx.update_window(window, |_, window, _| window.refresh())
                .expect("redraw the window");
            cx.run_until_parked();
            let image = cx.capture_screenshot(window).expect("render the window");
            let path = dir.join(format!("{name}-{appearance}.png"));
            image.save(&path).expect("write the snapshot");
            cx.update_window(window, |_, window, cx| {
                cx.stop_active_drag(window);
                window.remove_window();
            })
            .expect("close the window");
            path
        })
        .collect()
}

pub fn move_pointer(cx: &mut HeadlessAppContext, window: AnyWindowHandle, x: f32, y: f32) {
    let event = MouseMoveEvent {
        position: point(px(x), px(y)),
        ..Default::default()
    };
    send(cx, window, event);
}

pub fn hover(cx: &mut HeadlessAppContext, window: AnyWindowHandle, x: f32, y: f32) {
    for nudge in [0.0, 1.0] {
        move_pointer(cx, window, x + nudge, y);
    }
}

pub fn mouse_down(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    button: MouseButton,
    x: f32,
    y: f32,
) {
    let event = MouseDownEvent {
        button,
        position: point(px(x), px(y)),
        click_count: 1,
        ..Default::default()
    };
    send(cx, window, event);
}

pub fn click(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    button: MouseButton,
    x: f32,
    y: f32,
) {
    mouse_down(cx, window, button, x, y);
    let event = MouseUpEvent {
        button,
        position: point(px(x), px(y)),
        click_count: 1,
        ..Default::default()
    };
    send(cx, window, event);
}

fn send(cx: &mut HeadlessAppContext, window: AnyWindowHandle, event: impl InputEvent) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(event.to_platform_input(), cx);
        window.refresh();
    })
    .expect("send the pointer event");
    cx.run_until_parked();
}

pub fn press_keys(cx: &mut HeadlessAppContext, window: AnyWindowHandle, keys: &[&'static str]) {
    for key in keys {
        let keystroke =
            Keystroke::parse(key).unwrap_or_else(|_| panic!("{key} is not a keystroke"));
        cx.update_window(window, |_, window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        })
        .expect("press the key");
        cx.run_until_parked();
    }
}

pub(crate) fn headless() -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(Assets),
        || {
            Ok(Some(
                Box::new(MetalHeadlessRenderer::new()?) as Box<dyn PlatformHeadlessRenderer>
            ))
        },
    );
    cx.update(crate::init);
    cx
}

pub(crate) fn open<V: Render + 'static>(
    cx: &mut HeadlessAppContext,
    size: Size<Pixels>,
    theme: Theme,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> AnyWindowHandle {
    cx.update(|cx| cx.set_global(theme.clone()));
    let window = cx
        .open_window(size, |window, cx| {
            let root = build(window, cx);
            cx.set_global(theme);
            root
        })
        .expect("open a headless window")
        .into();
    cx.run_until_parked();
    cx.update_window(window, |_, window, _| window.activate_window())
        .expect("activate the window");
    window
}

pub(crate) fn snapshot_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("find the test binary");
    exe.ancestors()
        .find(|dir| dir.ends_with("deps") || dir.ends_with("build"))
        .and_then(|dir| dir.parent()?.parent())
        .expect("the test binary sits under <target>/<profile>/deps or <target>/<profile>/build")
        .join("snapshots")
}
