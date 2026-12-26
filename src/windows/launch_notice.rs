use std::collections::HashSet;

use gpui::{App, BorrowAppContext as _, Global, SharedString};
use mira_ui::{Tone, primitives::Toast};

use crate::tabs::{queue::QueuedJobId, registry::TabRegistry};

#[derive(Default)]
pub(crate) struct LaunchNotice(Option<Notice>);

struct Notice {
    title: SharedString,
    body: Option<SharedString>,
    tone: Tone,
    restarted: HashSet<QueuedJobId>,
}

impl Global for LaunchNotice {}

impl LaunchNotice {
    pub(crate) fn restarting(
        accounts: usize,
        restarted: HashSet<QueuedJobId>,
        skipped: Option<String>,
        cx: &mut App,
    ) {
        let title = match accounts {
            0 => "No scripts restarted".into(),
            1 => "Restarting scripts on 1 account".into(),
            accounts => format!("Restarting scripts on {accounts} accounts").into(),
        };
        cx.set_global(Self(Some(Notice {
            title,
            body: skipped.map(Into::into),
            tone: Tone::Neutral,
            restarted,
        })));
    }

    pub(crate) fn failed(title: &'static str, body: Option<&'static str>, cx: &mut App) {
        cx.set_global(Self(Some(Notice {
            title: title.into(),
            body: body.map(Into::into),
            tone: Tone::Danger,
            restarted: HashSet::new(),
        })));
    }

    pub(super) fn toast(cx: &App) -> Option<Toast> {
        let notice = cx.try_global::<Self>()?.0.as_ref()?;
        let mut toast = Toast::new(notice.title.clone()).tone(notice.tone);
        if let Some(body) = &notice.body {
            toast = toast.body(body.clone());
        }
        if !notice.restarted.is_empty() {
            toast = toast.action("Stop", |_, cx| Self::stop(cx));
        }
        Some(toast)
    }

    pub(crate) fn dismiss(cx: &mut App) {
        Self::take(cx);
    }

    fn stop(cx: &mut App) {
        if let Some(notice) = Self::take(cx) {
            TabRegistry::stop_restored(&notice.restarted, cx);
        }
    }

    fn take(cx: &mut App) -> Option<Notice> {
        cx.try_global::<Self>()?.0.as_ref()?;
        cx.update_global::<Self, _>(|notice, _| notice.0.take())
    }
}
