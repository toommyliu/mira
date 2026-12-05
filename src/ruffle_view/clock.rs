use std::time::Duration;

use gpui::{Context, Task};

const TICK: Duration = Duration::from_secs(30);

pub(super) fn keep<T: 'static>(clock: &mut Option<Task<()>>, ticking: bool, cx: &mut Context<T>) {
    if !ticking {
        *clock = None;
    } else if clock.is_none() {
        *clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
    }
}
