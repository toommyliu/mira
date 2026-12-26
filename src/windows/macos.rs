use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, Window};
use mira_ui::{ActiveTheme as _, Theme};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::{
    NSColor, NSView, NSViewLayerContentsPlacement, NSWindow,
    NSWindowDidChangeOcclusionStateNotification, NSWindowOcclusionState,
};
use objc2_foundation::{NSNotificationCenter, NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink, CAFrameRateRange};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the window has no AppKit view")]
    NoAppKitView,
}

struct Signals {
    on_frame: Rc<dyn Fn(Instant)>,
    on_visible: Rc<dyn Fn(bool)>,
}

pub(super) struct NativeView {
    view: Retained<NSView>,
    signals: Option<Signals>,
    frame_clock: Option<Retained<CADisplayLink>>,
    occlusion_observer: Option<Retained<Callback>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MiraCallback"]
    #[ivars = Box<dyn Fn(&AnyObject)>]
    pub(super) struct Callback;

    impl Callback {
        #[unsafe(method(call:))]
        fn call(&self, sender: &AnyObject) {
            (self.ivars())(sender);
        }
    }
);

impl Callback {
    pub(super) fn new(callback: impl Fn(&AnyObject) + 'static) -> Retained<Callback> {
        unsafe { msg_send![super(Callback::alloc().set_ivars(Box::new(callback))), init] }
    }
}

fn is_visible(window: &NSWindow) -> bool {
    window
        .occlusionState()
        .contains(NSWindowOcclusionState::Visible)
}

pub(super) fn view_of(window: &Window) -> Result<Retained<NSView>, Error> {
    let handle = HasWindowHandle::window_handle(window).map_err(|_| Error::NoAppKitView)?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err(Error::NoAppKitView);
    };
    unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }.ok_or(Error::NoAppKitView)
}

pub(super) fn anchor_content_during_resize(window: &mut Window, cx: &mut App) {
    let Ok(view) = view_of(window) else {
        return;
    };
    // AppKit otherwise stretches the previous frame between resize and redraw.
    view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    resize_background(window, cx);
    window
        .observe_global::<Theme>(cx, resize_background)
        .detach();
}

// Newly exposed edges show the window background until Metal presents the next frame.
fn resize_background(window: &mut Window, cx: &mut App) {
    if let Some(native) = view_of(window).ok().and_then(|view| view.window()) {
        let color = cx.theme().background.to_rgb();
        native.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            color.r.into(),
            color.g.into(),
            color.b.into(),
            1.0,
        )));
    }
}

impl NativeView {
    pub(super) fn attach(window: &Window) -> Result<NativeView, Error> {
        Ok(NativeView {
            view: view_of(window)?,
            signals: None,
            frame_clock: None,
            occlusion_observer: None,
        })
    }

    pub(super) fn connect(
        &mut self,
        on_frame: impl Fn(Instant) + 'static,
        on_visible: impl Fn(bool) + 'static,
    ) {
        self.signals = Some(Signals {
            on_frame: Rc::new(on_frame),
            on_visible: Rc::new(on_visible),
        });
        self.listen();
    }

    pub(super) fn move_to(&mut self, window: &Window) -> Result<(), Error> {
        let view = view_of(window)?;
        let running = self
            .frame_clock
            .as_ref()
            .is_some_and(|clock| !clock.isPaused());
        self.detach();
        self.view = view;
        self.listen();
        self.set_frame_clock(running);
        Ok(())
    }

    fn listen(&mut self) {
        let Some(Signals {
            on_frame,
            on_visible,
        }) = &self.signals
        else {
            return;
        };
        let (on_frame, on_visible) = (on_frame.clone(), on_visible.clone());
        self.connect_frames(move |shown_at| on_frame(shown_at));
        self.connect_visibility(move |visible| on_visible(visible));
    }

    pub(super) fn detach(&mut self) {
        if let Some(clock) = self.frame_clock.take() {
            clock.invalidate();
        }
        if let Some(observer) = self.occlusion_observer.take() {
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(&observer) };
        }
    }

    fn connect_frames(&mut self, on_frame: impl Fn(Instant) + 'static) {
        let target = Callback::new(move |sender| {
            if let Some(clock) = sender.downcast_ref::<CADisplayLink>() {
                let ahead = clock.targetTimestamp() - CACurrentMediaTime();
                on_frame(Instant::now() + Duration::from_secs_f64(ahead.max(0.0)));
            }
        });
        let clock = unsafe {
            self.view
                .displayLinkWithTarget_selector(&target, sel!(call:))
        };
        clock.setPaused(true);
        clock.setPreferredFrameRateRange(CAFrameRateRange {
            minimum: 60.0,
            maximum: 72.0,
            preferred: 72.0,
        });
        unsafe {
            clock.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes);
        }
        self.frame_clock = Some(clock);
    }

    fn connect_visibility(&mut self, on_change: impl Fn(bool) + 'static) {
        let Some(window) = self.view.window() else {
            return;
        };
        on_change(is_visible(&window));
        let observer = Callback::new({
            let window = window.clone();
            move |_| on_change(is_visible(&window))
        });
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(call:),
                Some(NSWindowDidChangeOcclusionStateNotification),
                Some(&window),
            );
        }
        self.occlusion_observer = Some(observer);
    }

    pub(super) fn set_frame_clock(&self, enabled: bool) {
        if let Some(clock) = &self.frame_clock {
            clock.setPaused(!enabled);
        }
    }

    pub(super) fn input_view(&self) -> Retained<NSView> {
        self.view.clone()
    }
}

#[cfg(test)]
impl NativeView {
    pub(super) fn detached() -> NativeView {
        use objc2::{MainThreadMarker, MainThreadOnly};
        use objc2_foundation::NSRect;
        // SAFETY: Tests run off the main thread, and this view never joins a window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        NativeView {
            view: NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO),
            signals: None,
            frame_clock: None,
            occlusion_observer: None,
        }
    }
}

impl Drop for NativeView {
    fn drop(&mut self) {
        self.detach();
    }
}
