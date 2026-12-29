use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, Global, Task};
use reqwest::header::HeaderValue;

use crate::{ruffle::net, worker::AppIoRuntime};

const SERVERS_FRESH_FOR: Duration = Duration::from_secs(60);
const SERVERS_RECHECK_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(crate) enum ServerCheckStatus {
    Idle,
    Running,
    Done(Instant),
    Failed(Instant),
}

impl ServerCheckStatus {
    pub(crate) fn fresh_for(self, now: Instant) -> Duration {
        match self {
            Self::Done(at) => (at + SERVERS_FRESH_FOR).saturating_duration_since(now),
            _ => Duration::ZERO,
        }
    }

    pub(crate) fn needs_check(self, now: Instant) -> bool {
        self.ready(now) && self.fresh_for(now).is_zero()
    }

    fn ready(self, now: Instant) -> bool {
        match self {
            Self::Idle => true,
            Self::Running => false,
            Self::Done(at) | Self::Failed(at) => now >= at + SERVERS_RECHECK_AFTER,
        }
    }
}

type ServerFetch = Box<dyn Fn(&App) -> Task<anyhow::Result<Vec<net::Server>>>>;

pub(crate) struct ServerDirectory {
    list: Vec<net::Server>,
    fetched_at: Option<Instant>,
    status: ServerCheckStatus,
    fetch: ServerFetch,
}

impl Global for ServerDirectory {}

impl ServerDirectory {
    pub(crate) fn new(io: Arc<AppIoRuntime>, device: HeaderValue) -> Self {
        Self::with_fetch(Box::new(move |cx| {
            let io = io.clone();
            let device = device.clone();
            cx.background_spawn(async move { io.handle()?.block_on(net::servers(device)) })
        }))
    }

    fn with_fetch(fetch: ServerFetch) -> Self {
        Self {
            list: vec![],
            fetched_at: None,
            status: ServerCheckStatus::Idle,
            fetch,
        }
    }

    #[cfg(test)]
    pub(crate) fn sample(list: Vec<net::Server>) -> Self {
        let now = Instant::now();
        Self {
            list,
            fetched_at: Some(now),
            status: ServerCheckStatus::Done(now),
            fetch: Box::new(|_| Task::ready(Ok(vec![]))),
        }
    }

    #[cfg(test)]
    pub(crate) fn sample_after_failure(list: Vec<net::Server>, cx: &App) -> Self {
        Self {
            status: ServerCheckStatus::Failed(
                cx.background_executor().now() - SERVERS_RECHECK_AFTER,
            ),
            ..Self::with_fetch(Box::new(move |cx| {
                let list = list.clone();
                let executor = cx.background_executor().clone();
                cx.background_spawn(async move {
                    executor.timer(Duration::from_secs(1)).await;
                    Ok(list)
                })
            }))
        }
    }

    pub(crate) fn servers(cx: &App) -> &[net::Server] {
        cx.try_global::<Self>()
            .map_or(&[], |directory| &directory.list)
    }

    pub(crate) fn fresh_servers(cx: &App) -> &[net::Server] {
        cx.try_global::<Self>()
            .filter(|directory| {
                directory
                    .fetched_at
                    .is_some_and(|at| cx.background_executor().now() < at + SERVERS_FRESH_FOR)
            })
            .map_or(&[], |directory| &directory.list)
    }

    pub(crate) fn status(cx: &App) -> ServerCheckStatus {
        cx.try_global::<Self>()
            .map_or(ServerCheckStatus::Idle, |directory| directory.status)
    }

    pub(crate) fn ready(cx: &App) -> bool {
        Self::status(cx).ready(cx.background_executor().now())
    }

    pub(crate) fn refresh_if_stale(cx: &mut App) {
        if Self::status(cx).needs_check(cx.background_executor().now()) {
            Self::refresh(cx);
        }
    }

    pub(crate) fn refresh(cx: &mut App) {
        let Some(directory) = cx
            .try_global::<Self>()
            .filter(|directory| directory.status.ready(cx.background_executor().now()))
        else {
            return;
        };
        let checked = (directory.fetch)(cx);
        cx.global_mut::<Self>().status = ServerCheckStatus::Running;
        cx.spawn(async move |cx| {
            let checked = checked.await;
            cx.update(|cx| {
                let now = cx.background_executor().now();
                let directory = cx.global_mut::<Self>();
                directory.status = match checked {
                    Ok(list) => {
                        directory.list = list;
                        directory.fetched_at = Some(now);
                        ServerCheckStatus::Done(now)
                    }
                    Err(error) => {
                        tracing::warn!(error = format!("{error:#}"), "couldn't check the servers");
                        ServerCheckStatus::Failed(now)
                    }
                };
            });
            cx.background_executor().timer(SERVERS_RECHECK_AFTER).await;
            cx.update(|cx| {
                cx.global_mut::<Self>();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn refreshing_keeps_the_last_list_for_validation_until_it_expires(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut directory =
                ServerDirectory::sample(vec![net::Server::sample("Twig", 42, 100, 20)]);
            let checked = cx.background_executor().now() - SERVERS_RECHECK_AFTER;
            directory.status = ServerCheckStatus::Done(checked);
            directory.fetched_at = Some(checked);
            cx.set_global(directory);
            ServerDirectory::refresh(cx);
            assert!(matches!(
                ServerDirectory::status(cx),
                ServerCheckStatus::Running
            ));
            assert_eq!(ServerDirectory::fresh_servers(cx)[0].name, "Twig");
            cx.global_mut::<ServerDirectory>().fetched_at =
                Some(cx.background_executor().now() - SERVERS_FRESH_FOR);
            assert!(ServerDirectory::fresh_servers(cx).is_empty());
        });
    }

    #[gpui::test]
    fn simultaneous_refreshes_share_one_check(cx: &mut gpui::TestAppContext) {
        let calls = Rc::new(Cell::new(0));
        cx.update(|cx| {
            let calls = calls.clone();
            cx.set_global(ServerDirectory::with_fetch(Box::new(move |_| {
                calls.set(calls.get() + 1);
                Task::ready(Ok(vec![net::Server::sample("Twig", 42, 100, 20)]))
            })));
            ServerDirectory::refresh(cx);
            ServerDirectory::refresh(cx);
            assert!(matches!(
                ServerDirectory::status(cx),
                ServerCheckStatus::Running
            ));
        });
        cx.run_until_parked();
        cx.update(|cx| {
            ServerDirectory::refresh(cx);
            assert_eq!(ServerDirectory::servers(cx)[0].name, "Twig");
            assert!(!ServerDirectory::status(cx).needs_check(cx.background_executor().now()));
        });
        assert_eq!(calls.get(), 1);
    }
}
