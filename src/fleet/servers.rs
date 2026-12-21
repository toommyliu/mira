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
    pub(crate) fn stale(self) -> bool {
        match self {
            Self::Idle | Self::Failed(_) => true,
            Self::Running => false,
            Self::Done(at) => at.elapsed() >= SERVERS_FRESH_FOR,
        }
    }

    pub(crate) fn ready(self) -> bool {
        match self {
            Self::Idle => true,
            Self::Running => false,
            Self::Done(at) | Self::Failed(at) => at.elapsed() >= SERVERS_RECHECK_AFTER,
        }
    }
}

type ServerFetch = Box<dyn Fn(&App) -> Task<anyhow::Result<Vec<net::Server>>>>;

pub(crate) struct ServerDirectory {
    list: Vec<net::Server>,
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
            status: ServerCheckStatus::Idle,
            fetch,
        }
    }

    #[cfg(test)]
    pub(crate) fn sample(list: Vec<net::Server>) -> Self {
        Self {
            list,
            status: ServerCheckStatus::Done(Instant::now()),
            fetch: Box::new(|_| Task::ready(Ok(vec![]))),
        }
    }

    pub(crate) fn servers(cx: &App) -> &[net::Server] {
        cx.try_global::<Self>()
            .map_or(&[], |directory| &directory.list)
    }

    pub(crate) fn status(cx: &App) -> ServerCheckStatus {
        cx.try_global::<Self>()
            .map_or(ServerCheckStatus::Idle, |directory| directory.status)
    }

    pub(crate) fn refresh(cx: &mut App) {
        let Some(directory) = cx
            .try_global::<Self>()
            .filter(|directory| directory.status.ready())
        else {
            return;
        };
        let checked = (directory.fetch)(cx);
        cx.global_mut::<Self>().status = ServerCheckStatus::Running;
        cx.spawn(async move |cx| {
            let checked = checked.await;
            cx.update(|cx| {
                let directory = cx.global_mut::<Self>();
                directory.status = match checked {
                    Ok(list) => {
                        directory.list = list;
                        ServerCheckStatus::Done(Instant::now())
                    }
                    Err(error) => {
                        tracing::warn!(error = format!("{error:#}"), "couldn't check the servers");
                        ServerCheckStatus::Failed(Instant::now())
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
            assert!(!ServerDirectory::status(cx).stale());
        });
        assert_eq!(calls.get(), 1);
    }
}
