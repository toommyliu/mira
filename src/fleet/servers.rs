use std::{sync::Arc, time::Duration};

use gpui::{App, AppContext as _, Global, Task};

use crate::{moment::Moment, net, worker::AppIoRuntime};

const SERVERS_FRESH_FOR: Duration = Duration::from_secs(60);
const SERVERS_RECHECK_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(crate) enum ServerCheckStatus {
    Idle,
    Running,
    Done(Moment),
    Failed(Moment),
}

impl ServerCheckStatus {
    fn fresh_for(self, now: Moment) -> Duration {
        match self {
            Self::Done(at) => SERVERS_FRESH_FOR.saturating_sub(now.since(at)),
            _ => Duration::ZERO,
        }
    }

    fn needs_check(self, now: Moment) -> bool {
        self.ready(now) && self.fresh_for(now).is_zero()
    }

    fn ready(self, now: Moment) -> bool {
        match self {
            Self::Idle => true,
            Self::Running => false,
            Self::Done(at) | Self::Failed(at) => now.since(at) >= SERVERS_RECHECK_AFTER,
        }
    }
}

type ServerFetch = Box<dyn Fn(&App) -> Task<anyhow::Result<Vec<net::Server>>>>;

pub(crate) struct ServerDirectory {
    list: Vec<net::Server>,
    fetched_at: Option<Moment>,
    status: ServerCheckStatus,
    fetch: ServerFetch,
}

impl Global for ServerDirectory {}

impl ServerDirectory {
    pub(crate) fn new(io: Arc<AppIoRuntime>) -> Self {
        Self::with_fetch(Box::new(move |cx| {
            let io = io.clone();
            cx.background_spawn(async move { io.handle()?.block_on(net::servers()) })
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
        Self::sample_at(list, Moment::now())
    }

    #[cfg(test)]
    pub(crate) fn sample_at(list: Vec<net::Server>, checked: Moment) -> Self {
        Self {
            list,
            fetched_at: Some(checked),
            status: ServerCheckStatus::Done(checked),
            fetch: Box::new(|_| Task::ready(Ok(vec![]))),
        }
    }

    #[cfg(test)]
    pub(crate) fn sample_after_failure(list: Vec<net::Server>) -> Self {
        Self {
            status: ServerCheckStatus::Failed(Moment::ago(SERVERS_RECHECK_AFTER)),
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

    #[cfg(test)]
    pub(crate) fn fail(cx: &mut App) {
        cx.global_mut::<Self>().status =
            ServerCheckStatus::Failed(Moment::ago(SERVERS_RECHECK_AFTER));
    }

    pub(crate) fn fetched_at(cx: &App) -> Option<Moment> {
        cx.try_global::<Self>()?.fetched_at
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
                    .is_some_and(|at| Moment::now_in(cx).since(at) < SERVERS_FRESH_FOR)
            })
            .map_or(&[], |directory| &directory.list)
    }

    pub(crate) fn status(cx: &App) -> ServerCheckStatus {
        cx.try_global::<Self>()
            .map_or(ServerCheckStatus::Idle, |directory| directory.status)
    }

    pub(crate) fn ready(cx: &App) -> bool {
        Self::status(cx).ready(Moment::now_in(cx))
    }

    pub(crate) fn needs_check(cx: &App) -> bool {
        Self::status(cx).needs_check(Moment::now_in(cx))
    }

    pub(crate) fn fresh_for(cx: &App) -> Duration {
        Self::status(cx).fresh_for(Moment::now_in(cx))
    }

    pub(crate) fn refresh_if_stale(cx: &mut App) {
        if Self::needs_check(cx) {
            Self::refresh(cx);
        }
    }

    pub(crate) fn refresh(cx: &mut App) {
        let Some(directory) = cx
            .try_global::<Self>()
            .filter(|directory| directory.status.ready(Moment::now_in(cx)))
        else {
            return;
        };
        let checked = (directory.fetch)(cx);
        cx.global_mut::<Self>().status = ServerCheckStatus::Running;
        cx.spawn(async move |cx| {
            let checked = checked.await;
            cx.update(|cx| {
                let now = Moment::now_in(cx);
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
            let checked = Moment::ago(SERVERS_RECHECK_AFTER);
            directory.status = ServerCheckStatus::Done(checked);
            directory.fetched_at = Some(checked);
            cx.set_global(directory);
            ServerDirectory::refresh(cx);
            assert!(matches!(
                ServerDirectory::status(cx),
                ServerCheckStatus::Running
            ));
            assert_eq!(ServerDirectory::fresh_servers(cx)[0].name, "Twig");
            cx.global_mut::<ServerDirectory>().fetched_at = Some(Moment::ago(SERVERS_FRESH_FOR));
            assert!(ServerDirectory::fresh_servers(cx).is_empty());
        });
    }

    #[gpui::test]
    fn a_list_from_before_the_mac_slept_needs_checking_again(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut directory =
                ServerDirectory::sample(vec![net::Server::sample("Twig", 42, 100, 20)]);
            let checked = Moment::now();
            assert!(!ServerCheckStatus::Done(checked).needs_check(Moment::now()));
            let checked = checked.before_sleep(SERVERS_FRESH_FOR);
            directory.status = ServerCheckStatus::Done(checked);
            directory.fetched_at = Some(checked);
            cx.set_global(directory);
            assert!(ServerDirectory::needs_check(cx));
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
            assert!(!ServerDirectory::needs_check(cx));
        });
        assert_eq!(calls.get(), 1);
    }
}
