use gpui::{App, Bounds, Context, Pixels, Subscription, Window};

use super::{Loading, PlayerView, UNFOCUSED_FRAME, input};
use crate::ruffle::{
    Surface,
    view::{ViewEvent, Viewport},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameRequest {
    Current,
    Pending { selected: bool },
}

// The last painted picture can outlive its stream. Only the stream can
// authorize a replacement or allow the game to receive pointer events.
#[derive(Default)]
pub(super) struct Display {
    picture: Option<Surface>,
    source: Source,
}

impl Display {
    pub(super) fn is_hidden(&self) -> bool {
        matches!(self.source, Source::Hidden)
    }

    pub(super) fn unavailable(&self) -> bool {
        self.picture.is_none() && matches!(self.source, Source::Unavailable(_))
    }

    pub(super) fn waiting(&self) -> bool {
        self.picture.is_none() && matches!(self.source, Source::Streaming(_))
    }
}

#[derive(Default)]
enum Source {
    #[default]
    Hidden,
    Streaming(Stream),
    Unavailable(Viewport),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameState {
    Waiting,
    Resizing,
    Presented,
}

struct Stream {
    slot: Viewport,
    frames: async_channel::Receiver<Surface>,
    next: Option<Surface>,
    state: FrameState,
    _task: gpui::Task<()>,
}

impl Stream {
    fn new(
        slot: Viewport,
        frames: async_channel::Receiver<Surface>,
        state: FrameState,
        window: &Window,
        cx: &mut Context<PlayerView>,
    ) -> Self {
        let incoming = frames.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                let received = incoming.recv().await;
                let update = cx.update(|window, cx| {
                    this.update(cx, |view, cx| {
                        let Source::Streaming(stream) = &mut view.display.source else {
                            return false;
                        };
                        if !stream.frames.same_channel(&incoming) {
                            return false;
                        }
                        let Ok(frame) = received else {
                            view.display.source = Source::Unavailable(slot);
                            window.refresh();
                            return false;
                        };
                        // Refresh just the window. Other tools observe this tab.
                        if stream.accept(frame, cx) {
                            window.refresh();
                        }
                        true
                    })
                });
                if !matches!(update, Ok(Ok(true))) {
                    break;
                }
            }
        });
        Self {
            slot,
            frames,
            next: None,
            state,
            _task: task,
        }
    }

    fn accept(&mut self, frame: Surface, cx: &App) -> bool {
        debug_assert_eq!(frame.layout.slot, self.slot);
        if !presentable(&frame, cx) {
            return false;
        }
        self.next = Some(frame);
        true
    }

    fn ready(&mut self, cx: &App) -> bool {
        // AppKit can deliver an entire zoom through synchronous draws before
        // the foreground executor runs. Pick up the first frame here too.
        self.state == FrameState::Presented
            || self.next.is_some()
            || self
                .frames
                .try_recv()
                .is_ok_and(|frame| self.accept(frame, cx))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.frames.close();
    }
}

pub(super) fn presentable(picture: &Surface, cx: &App) -> bool {
    picture.redacted || !crate::settings::redact(cx)
}

impl PlayerView {
    pub(super) fn picture(&self) -> Option<&Surface> {
        self.display.picture.as_ref()
    }

    pub(super) fn follow_redact(cx: &mut Context<Self>) -> Subscription {
        cx.observe_global::<crate::settings::PreferencesStore>(|this, cx| {
            if this
                .display
                .picture
                .as_ref()
                .is_some_and(|picture| !presentable(picture, cx))
            {
                this.display.picture = None;
                if let Source::Streaming(stream) = &mut this.display.source {
                    stream.state = FrameState::Waiting;
                }
            }
            if let Source::Streaming(stream) = &mut this.display.source
                && stream
                    .next
                    .as_ref()
                    .is_some_and(|frame| !presentable(frame, cx))
            {
                stream.next = None;
            }
        })
    }

    pub(super) fn present(
        &mut self,
        tiled: bool,
        active: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !tiled && !self.tiled && self.selected != active {
            self.display.picture = None;
        }
        if !tiled && !active {
            self.hide();
        }
        self.tiled = tiled;
        self.selected = active;
        self.throttle(window);
        cx.notify();
    }

    pub(super) fn throttle(&self, window: &Window) {
        let Some(player) = self.session.standard() else {
            return;
        };
        let focused = self.selected && window.is_window_active();
        self.automation.set_unfocused(!focused);
        player.send(ViewEvent::Throttle((!focused).then_some(UNFOCUSED_FRAME)));
    }

    pub(super) fn hide(&mut self) {
        if !matches!(self.display.source, Source::Hidden) {
            self.display.source = Source::Hidden;
            let Some(player) = self.session.standard() else {
                return;
            };
            player.hide();
            if self.hovered {
                player.send(ViewEvent::MouseLeave);
                self.hovered = false;
            }
        }
    }

    pub(super) fn clear_display(&mut self) {
        self.hide();
        self.display.picture = None;
    }

    pub(super) fn sync_minimal_state(&mut self) {
        if self.session.standard().is_none() {
            return;
        }
        if self.automation.minimal_rendering() {
            self.clear_display();
            self.covering_minimal = true;
        } else if self.covering_minimal
            && (self.status.is_err()
                || !matches!(self.loading, Loading::Done)
                || self.pointer_ready())
        {
            self.covering_minimal = false;
        }
    }

    pub(super) fn pointer_ready(&self) -> bool {
        self.display.picture.as_ref().is_some_and(|frame| {
            matches!(&self.display.source, Source::Streaming(stream)
                if stream.state == FrameState::Presented
                    || (stream.state == FrameState::Resizing && frame.layout.stage.is_some()))
        })
    }

    fn can_draw(&self) -> bool {
        !self.automation.minimal_rendering()
            && matches!(self.loading, Loading::Done)
            && self.status.is_ok()
    }

    // Staging a layout change must leave the visible image alone. During a
    // live resize the window has already moved, so use the latest completion
    // at its native size until its replacement arrives.
    pub(super) fn prepare(
        &mut self,
        area: Bounds<Pixels>,
        request: FrameRequest,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.standard().is_none() {
            return true;
        }
        let Some(slot) = input::viewport(area, window.scale_factor()) else {
            self.hide();
            return true;
        };
        if !self.can_draw() {
            self.clear_display();
            if let Some(player) = self.session.standard_mut() {
                player.resize(slot);
            }
            return true;
        }
        let current = request == FrameRequest::Current;
        // Inactive tiles may show their own exact-size preview until the
        // first fresh frame. It cannot receive game input.
        let preview = matches!(request, FrameRequest::Pending { selected: false })
            && self
                .display
                .picture
                .as_ref()
                .is_some_and(|frame| frame.layout.slot == slot);
        match &mut self.display.source {
            Source::Streaming(stream) if stream.slot == slot => {
                let ready = stream.ready(cx);
                if current {
                    self.take_frame();
                }
                return ready || preview;
            }
            Source::Unavailable(target) if *target == slot => {
                if current {
                    self.display.picture = None;
                }
                return true;
            }
            Source::Streaming(stream)
                if current
                    && stream.state == FrameState::Resizing
                    && self
                        .display
                        .picture
                        .as_ref()
                        .is_some_and(|picture| stream.slot.between(picture.layout.slot, slot)) =>
            {
                // AppKit can deliver sizes faster than Metal can draw. Finish
                // this step, then request the newest size on its redraw.
                if !stream.ready(cx) {
                    return false;
                }
                self.take_frame();
            }
            _ => {}
        }
        let state = if current
            && self.display.picture.is_some()
            && matches!(&self.display.source, Source::Streaming(stream) if stream.state != FrameState::Waiting)
        {
            FrameState::Resizing
        } else {
            FrameState::Waiting
        };
        let Some(player) = self.session.standard_mut() else {
            return true;
        };
        let frames = player.prepare_frame(slot);
        self.display.source = Source::Streaming(Stream::new(slot, frames, state, window, cx));
        preview
    }

    pub(super) fn seed_layout(&mut self, area: Bounds<Pixels>, window: &Window) {
        self.layout(area, window);
        if let Some(player) = self.session.standard_mut()
            && let Some(slot) = input::viewport(area, window.scale_factor())
        {
            player.resize(slot);
        }
    }

    pub(super) fn take_frame(&mut self) {
        if let Source::Streaming(stream) = &mut self.display.source
            && let Some(next) = stream.next.take()
        {
            self.display.picture = Some(next);
            stream.state = FrameState::Presented;
        }
    }

    pub(super) fn layout(&mut self, area: Bounds<Pixels>, window: &Window) {
        self.game_size = area.size;
        let bounds = self.picture().map_or(area, |frame| {
            input::frame_bounds(area, frame.layout, window.scale_factor())
        });
        // When an expansion times out, leave the tile where it was until
        // it can expand. Centering the preview first makes it move twice.
        if matches!(&self.display.source, Source::Streaming(stream) if stream.state == FrameState::Waiting)
            && self.player_bounds.size == bounds.size
            && self.player_bounds.intersect(&area) == self.player_bounds
        {
            return;
        }
        self.player_bounds = bounds;
    }
}
