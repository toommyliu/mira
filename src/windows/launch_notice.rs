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
    claimed: bool,
}

impl Global for LaunchNotice {}

fn scripts(count: usize) -> String {
    match count {
        1 => "1 script".to_owned(),
        _ => format!("{count} scripts"),
    }
}

impl LaunchNotice {
    pub(crate) fn restarting(
        accounts: usize,
        restarted: HashSet<QueuedJobId>,
        skipped: Option<String>,
        cx: &mut App,
    ) {
        let title = match accounts {
            0 => "No scripts restarted".into(),
            1 => format!("Restarting {} on 1 account", scripts(restarted.len())).into(),
            accounts => format!(
                "Restarting {} on {accounts} accounts",
                scripts(restarted.len())
            )
            .into(),
        };
        cx.set_global(Self(Some(Notice {
            title,
            body: skipped.map(Into::into),
            tone: Tone::Neutral,
            restarted,
            claimed: false,
        })));
    }

    pub(crate) fn failed(title: &'static str, body: Option<&'static str>, cx: &mut App) {
        cx.set_global(Self(Some(Notice {
            title: title.into(),
            body: body.map(Into::into),
            tone: Tone::Danger,
            restarted: HashSet::new(),
            claimed: false,
        })));
    }

    pub(super) fn is_live(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|notice| notice.0.is_some())
    }

    pub(super) fn claim(cx: &mut App) -> Option<Toast> {
        if cx.try_global::<Self>()?.0.as_ref()?.claimed {
            return None;
        }
        let notice = cx.global_mut::<Self>().0.as_mut()?;
        notice.claimed = true;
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
