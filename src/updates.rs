mod bundle;
mod release;
mod relocate;
mod view;

use std::{
    fmt,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task, actions};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSView};
use objc2_foundation::{NSString, ns_string};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use bundle::Staged;
use release::Update;
pub(crate) use release::download_pinned;
pub(crate) use relocate::offer as offer_move;
pub(crate) use view::{arrival, button, dot, footer};

use crate::packages::{
    github::{API, GitHub},
    packages,
    runner::Source,
};

actions!(mira, [CheckForUpdates]);

pub(crate) const EVERY: Duration = Duration::from_secs(4 * 60 * 60);
const SPIN: Duration = Duration::from_secs(1);
const COOLDOWN: Duration = Duration::from_secs(30);
pub(crate) static CURRENT: LazyLock<Version> =
    LazyLock::new(|| Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version"));

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Channel {
    #[default]
    Stable,
    Nightly,
}

impl Channel {
    pub(crate) const ALL: [Self; 2] = [Self::Stable, Self::Nightly];

    pub(crate) fn running() -> Self {
        Self::of(&CURRENT).unwrap_or_default()
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Stable => "Get new versions of Mira when they’re released.",
            Self::Nightly => "Get Mira changes early, up to a few times a day.",
        }
    }

    fn of(version: &Version) -> Option<Self> {
        if version.pre.is_empty() && version.build.is_empty() {
            return Some(Self::Stable);
        }
        nightly_parts(version).map(|_| Self::Nightly)
    }
}

fn nightly_parts(version: &Version) -> Option<(&str, &str)> {
    if !version.build.is_empty() {
        return None;
    }
    let (date, run) = version
        .pre
        .as_str()
        .strip_prefix("nightly.")?
        .split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    (date.len() == 8 && digits(date) && digits(run)).then_some((date, run))
}

fn version_label(version: &Version) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| match nightly_parts(version) {
        Some((_, run)) => write!(f, "Nightly #{run}"),
        None => write!(f, "{version}"),
    })
}

pub(crate) fn about_version() -> String {
    dated_label(&CURRENT)
}

fn dated_label(version: &Version) -> String {
    let label = version_label(version);
    if let Some((date, _)) = nightly_parts(version)
        && let Ok(day) = chrono::NaiveDate::parse_from_str(date, "%Y%m%d")
    {
        format!("{label} · {}", day.format("%b %-d, %Y"))
    } else {
        label.to_string()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Progress {
    App(f32),
    Support(f32),
}

impl Progress {
    fn fraction(self) -> f32 {
        match self {
            Self::App(fraction) | Self::Support(fraction) => fraction,
        }
    }
}

impl fmt::Display for Progress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::App(fraction) => write!(f, "Downloading… {:.0}%", fraction * 100.0),
            Self::Support(fraction) => write!(f, "C# support… {:.0}%", fraction * 100.0),
        }
    }
}

#[derive(Clone)]
pub(crate) enum Updates {
    Unavailable(Option<SharedString>),
    Idle,
    Checking,
    Current(Instant),
    Failed(SharedString),
    Available {
        update: Update,
        error: Option<SharedString>,
    },
    Downloading {
        update: Update,
        progress: Progress,
    },
    Ready {
        update: Update,
        staged: Arc<Staged>,
        error: Option<SharedString>,
    },
    Restarting(Version),
}

impl Global for Updates {}

#[derive(Default)]
struct UpdateChannel {
    generation: u64,
    cancel: Option<oneshot::Sender<()>>,
}

impl Global for UpdateChannel {}

impl UpdateChannel {
    fn begin_download(&mut self) -> oneshot::Receiver<()> {
        let (cancel, cancelled) = oneshot::channel();
        self.cancel = Some(cancel);
        cancelled
    }

    fn reset(&mut self) {
        self.generation += 1;
        self.cancel = None;
    }
}

async fn until_cancelled<T>(
    cancelled: oneshot::Receiver<()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = cancelled => None,
        result = work => Some(result),
    }
}

struct Offered(Option<Instant>);

impl Global for Offered {}

#[derive(Default)]
struct InFlight(Option<(Vec<async_channel::Sender<()>>, bool)>);

impl Global for InFlight {}

impl InFlight {
    fn join(manual: bool, cx: &mut App) -> Option<Task<()>> {
        let (done, waiting) = async_channel::bounded::<()>(1);
        let (waiters, asked) = cx.default_global::<Self>().0.as_mut()?;
        waiters.push(done);
        *asked |= manual;
        Some(cx.background_spawn(async move {
            let _ = waiting.recv().await;
        }))
    }

    fn begin(manual: bool, cx: &mut App) {
        cx.default_global::<Self>().0 = Some((Vec::new(), manual));
    }

    fn finish(cx: &mut App) -> bool {
        cx.default_global::<Self>()
            .0
            .take()
            .is_some_and(|(_, manual)| manual)
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.on_action(|_: &CheckForUpdates, cx| {
        crate::packages::packages(cx)
            .update(cx, |packages, cx| packages.check_when_idle(false, cx));
        let generation = cx.default_global::<UpdateChannel>().generation;
        let checking = Updates::check(true, cx);
        cx.spawn(async move |cx| {
            checking.await;
            if cx.update(|cx| cx.global::<UpdateChannel>().generation == generation) {
                announce(cx);
            }
        })
        .detach();
    });
    cx.observe_global::<Updates>(|cx| {
        let offered = cx.global::<Updates>().version().is_some();
        if offered
            != cx
                .try_global::<Offered>()
                .is_some_and(|since| since.0.is_some())
        {
            let now = cx.background_executor().now();
            cx.set_global(Offered(offered.then_some(now)));
        }
    })
    .detach();
    cx.set_global(match bundle::locate() {
        Ok(_) => Updates::Idle,
        Err(reason) => Updates::Unavailable(reason.map(Into::into)),
    });
    cx.on_app_quit(|cx| {
        cx.default_global::<UpdateChannel>().reset();
        cx.set_global(Updates::Idle);
        async {}
    })
    .detach();
}

pub(crate) fn start(cx: &mut App) {
    cx.subscribe(
        &packages(cx),
        |packages, _: &crate::packages::SkuaChanged, cx| {
            Updates::support_changed(packages.read(cx).runner(), cx);
        },
    )
    .detach();
    cx.spawn(async move |cx| {
        loop {
            cx.update(|cx| {
                if crate::settings::check_updates(cx) {
                    Updates::check(false, cx).detach();
                }
            });
            cx.background_executor().timer(EVERY).await;
        }
    })
    .detach();
}

fn announce(cx: &AsyncApp) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let Some(state) = cx.update(|cx| cx.try_global::<Updates>().cloned()) else {
        return;
    };
    let installed = version_label(&CURRENT);
    let (style, message, detail, buttons): (_, String, Option<String>, &[&str]) = match &state {
        Updates::Current(_) => (
            NSAlertStyle::Informational,
            "You’re up to date!".into(),
            Some(format!(
                "Mira {installed} is currently the newest version available."
            )),
            &["OK"],
        ),
        Updates::Available { update, .. } => (
            NSAlertStyle::Informational,
            format!("Mira {} is available.", version_label(&update.version)),
            Some(match update.support_size() {
                Some(bytes) => format!(
                    "You’re running Mira {installed}. Updating C# support adds {:.1} MB to the download.",
                    bytes as f64 / 1e6
                ),
                None => format!("You’re running Mira {installed}."),
            }),
            &["Download", "Later"],
        ),
        Updates::Downloading { update, progress } => (
            NSAlertStyle::Informational,
            format!(
                "Mira {} is already downloading.",
                version_label(&update.version)
            ),
            Some(progress.to_string()),
            &["OK"],
        ),
        Updates::Ready { update, .. } => (
            NSAlertStyle::Informational,
            format!(
                "Mira {} is ready to install.",
                version_label(&update.version)
            ),
            Some(
                "Mira will restart to install it. Any running scripts will be interrupted.".into(),
            ),
            &["Restart", "Later"],
        ),
        Updates::Failed(error) => (
            NSAlertStyle::Warning,
            "Could not check for updates.".into(),
            Some(error.to_string()),
            &["OK"],
        ),
        Updates::Unavailable(reason) => (
            NSAlertStyle::Informational,
            "Automatic updates are not available right now.".into(),
            Some(
                reason
                    .as_ref()
                    .map_or("This is a development build.".into(), ToString::to_string),
            ),
            &["OK"],
        ),
        Updates::Idle => (
            NSAlertStyle::Warning,
            "Could not check for updates.".into(),
            Some("Try again in a moment.".into()),
            &["OK"],
        ),
        Updates::Checking | Updates::Restarting(_) => return,
    };
    if !alert(main, style, &message, detail.as_deref(), buttons) {
        return;
    }
    cx.update(|cx| match state {
        Updates::Available { update, .. } => Updates::download(update.support_size(), cx),
        Updates::Ready { .. } => Updates::restart(cx),
        _ => {}
    });
}

fn alert(
    main: MainThreadMarker,
    style: NSAlertStyle,
    message: &str,
    detail: Option<&str>,
    buttons: &[&str],
) -> bool {
    let alert = NSAlert::new(main);
    alert.setAlertStyle(style);
    // Any accessory view, even an empty one, keeps AppKit from centering alerts with short text.
    alert.setAccessoryView(Some(&NSView::new(main)));
    alert.setMessageText(&NSString::from_str(message));
    if let Some(detail) = detail {
        alert.setInformativeText(&NSString::from_str(detail));
    }
    for (index, title) in buttons.iter().enumerate() {
        let button = alert.addButtonWithTitle(&NSString::from_str(title));
        if index > 0 && index == buttons.len() - 1 {
            button.setKeyEquivalent(ns_string!("\u{1b}"));
        }
    }
    alert.runModal() == NSAlertFirstButtonReturn
}

fn github(cx: &App) -> Result<GitHub> {
    let token = packages(cx).read(cx).token().map(str::to_owned);
    Ok(GitHub::at(API, token)?)
}

fn block_on<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(work)
}

fn message(error: &anyhow::Error) -> SharedString {
    let message = format!("{error:#}");
    tracing::warn!(error = message, "Mira update failed");
    message.into()
}

impl Updates {
    #[cfg(test)]
    pub(crate) fn available_preview(version: Version, error: Option<SharedString>) -> Self {
        Self::Available {
            update: Update::preview(version),
            error,
        }
    }

    #[cfg(test)]
    pub(crate) fn ready_preview(version: Version) -> Self {
        Self::Ready {
            update: Update::preview(version.clone()),
            staged: Arc::new(Staged::preview(version)),
            error: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn downloading_preview(version: Version, progress: f32) -> Self {
        Self::Downloading {
            update: Update::preview(version),
            progress: Progress::Support(progress),
        }
    }

    pub(crate) fn update(&self) -> Option<&Update> {
        match self {
            Self::Available { update, .. }
            | Self::Downloading { update, .. }
            | Self::Ready { update, .. } => Some(update),
            _ => None,
        }
    }

    pub(crate) fn version(&self) -> Option<&Version> {
        match self {
            Self::Available { update, .. }
            | Self::Downloading { update, .. }
            | Self::Ready { update, .. } => Some(&update.version),
            Self::Restarting(version) => Some(version),
            _ => None,
        }
    }

    pub(crate) fn channel_changed(cx: &mut App) {
        if matches!(
            cx.try_global::<Self>(),
            Some(Self::Unavailable(_) | Self::Restarting(_)) | None
        ) {
            return;
        }
        cx.default_global::<UpdateChannel>().reset();
        if let Self::Ready { staged, .. } = std::mem::replace(cx.global_mut::<Self>(), Self::Idle) {
            cx.background_spawn(async move { drop(staged) }).detach();
        }
        InFlight::finish(cx);
        Self::check(false, cx).detach();
    }

    pub(crate) fn check(manual: bool, cx: &mut App) -> Task<()> {
        if let Some(running) = InFlight::join(manual, cx) {
            return running;
        }
        let started = cx.background_executor().now();
        let generation = cx.default_global::<UpdateChannel>().generation;
        let offered = match cx.try_global::<Self>() {
            Some(&Self::Current(at)) if started.duration_since(at) < COOLDOWN => {
                cx.set_global(Self::Checking);
                InFlight::begin(manual, cx);
                return cx.spawn(async move |cx| {
                    cx.background_executor().timer(SPIN).await;
                    cx.update(|cx| {
                        if cx.global::<UpdateChannel>().generation != generation {
                            return;
                        }
                        InFlight::finish(cx);
                        if matches!(cx.try_global::<Self>(), Some(Self::Checking)) {
                            cx.set_global(Self::Current(at));
                        }
                    });
                });
            }
            Some(Self::Idle | Self::Current(_) | Self::Failed(_)) => false,
            Some(Self::Available { .. }) => true,
            _ => return Task::ready(()),
        };
        let github = match github(cx) {
            Ok(github) => github,
            Err(error) => {
                cx.set_global(Self::Failed(message(&error)));
                return Task::ready(());
            }
        };
        let previous = cx.try_global::<Self>().cloned();
        if !offered {
            cx.set_global(Self::Checking);
        }
        InFlight::begin(manual, cx);
        let channel = crate::settings::update_channel(cx);
        let source = packages(cx).read(cx).runner();
        let task = cx.background_spawn(async move {
            block_on(release::latest(&github, &CURRENT, channel, &source))
        });
        cx.spawn(async move |cx| {
            let result = task.await;
            let executor = cx.background_executor().clone();
            if let Some(left) = (started + SPIN).checked_duration_since(executor.now()) {
                executor.timer(left).await;
            }
            cx.update(|cx| {
                if cx.global::<UpdateChannel>().generation != generation {
                    return;
                }
                let manual = InFlight::finish(cx);
                if !matches!(
                    cx.try_global::<Self>(),
                    Some(Self::Checking | Self::Available { .. })
                ) {
                    return;
                }
                cx.set_global(match result {
                    Ok(Some(update)) => Self::Available {
                        update,
                        error: None,
                    },
                    Ok(None) => Self::Current(cx.background_executor().now()),
                    Err(error) if manual && !offered => Self::Failed(message(&error)),
                    Err(error) => {
                        tracing::info!(
                            error = format!("{error:#}"),
                            "couldn't check for a Mira update"
                        );
                        if offered {
                            return;
                        }
                        previous.unwrap_or(Self::Idle)
                    }
                })
            });
        })
    }

    fn support_changed(source: Source, cx: &mut App) {
        let Self::Available { update, .. } = cx.global::<Self>() else {
            return;
        };
        let offered = update.clone();
        let mut revised = offered.clone();
        let task =
            cx.background_spawn(async move { revised.refresh_support(&source).map(|_| revised) });
        cx.spawn(async move |cx| {
            let revised = task.await;
            if revised.as_ref().is_ok_and(|update| *update == offered) {
                return;
            }
            cx.update(|cx| {
                if let Self::Available { update, error } = cx.global_mut::<Self>()
                    && *update == offered
                {
                    match revised {
                        Ok(new) => {
                            *update = new;
                            *error = None;
                        }
                        Err(reason) => *error = Some(message(&reason)),
                    }
                }
            });
        })
        .detach();
    }

    fn download(accepted_support: Option<u64>, cx: &mut App) {
        let Some(Self::Available { update, .. }) = cx.try_global::<Self>() else {
            return;
        };
        if update.support_size() != accepted_support {
            cx.spawn(async move |cx| announce(cx)).detach();
            return;
        }
        let update = update.clone();
        let channel = cx.default_global::<UpdateChannel>();
        let generation = channel.generation;
        let cancelled = channel.begin_download();
        let github = github(cx);
        cx.set_global(Self::Downloading {
            update: update.clone(),
            progress: Progress::App(0.0),
        });
        let (report, progress) = async_channel::unbounded();
        let mut fetching = update;
        let source = packages(cx).read(cx).runner();
        let task = cx.background_spawn(async move {
            let mut shown = Progress::App(0.0);
            let report_progress = move |progress| {
                let changed = match (shown, progress) {
                    (Progress::App(last), Progress::App(now))
                    | (Progress::Support(last), Progress::Support(now)) => {
                        now - last >= 0.01 || now >= 1.0
                    }
                    _ => true,
                };
                if changed {
                    shown = progress;
                    let _ = report.try_send(progress);
                }
            };
            let result = block_on(async {
                let target = bundle::locate().map_err(|reason| {
                    anyhow::anyhow!(reason.unwrap_or_else(|| "Mira isn’t packaged".into()))
                })?;
                let staged = Staged::new(target, fetching.version.clone())?;
                until_cancelled(
                    cancelled,
                    fetch(&github?, &mut fetching, staged, &source, report_progress),
                )
                .await
                .unwrap_or(Ok(None))
            });
            match result {
                Ok(Some(staged)) => Self::Ready {
                    update: fetching,
                    staged: Arc::new(staged),
                    error: None,
                },
                result => Self::Available {
                    update: fetching,
                    error: result.err().as_ref().map(message),
                },
            }
        });
        cx.spawn(async move |cx| {
            while let Ok(progress) = progress.recv().await {
                cx.update(|cx| {
                    if cx.global::<UpdateChannel>().generation != generation {
                        return;
                    }
                    if let Self::Downloading {
                        progress: shown, ..
                    } = cx.global_mut::<Self>()
                    {
                        *shown = progress;
                    }
                });
            }
            let result = task.await;
            let revised = cx.update(|cx| {
                let channel = cx.global_mut::<UpdateChannel>();
                if channel.generation != generation {
                    cx.background_spawn(async move { drop(result) }).detach();
                    return false;
                }
                channel.cancel = None;
                let revised = matches!(result, Self::Available { error: None, .. });
                cx.set_global(result);
                revised
            });
            if revised {
                announce(cx);
            }
        })
        .detach();
    }

    pub(crate) fn restart(cx: &mut App) {
        let Some(Self::Ready { update, staged, .. }) = cx.try_global::<Self>() else {
            return;
        };
        let (mut update, staged) = (update.clone(), staged.clone());
        cx.set_global(Self::Restarting(staged.version.clone()));
        let source = packages(cx).read(cx).runner();
        let task = cx.background_spawn(async move {
            if let Err(error) = staged.check_support(&source, &mut update) {
                return Some(Self::Available {
                    update,
                    error: Some(message(&error)),
                });
            }
            if let Err(error) = staged.install() {
                return Some(Self::Ready {
                    update,
                    staged,
                    error: Some(message(&error)),
                });
            }
            if let Err(error) = bundle::reopen(&staged.target) {
                tracing::warn!(%error, "couldn't reopen Mira after installing the update");
            }
            None
        });
        cx.spawn(async move |cx| {
            let result = task.await;
            cx.update(|cx| match result {
                Some(retry) => cx.set_global(retry),
                None => cx.quit(),
            });
        })
        .detach();
    }
}

async fn fetch(
    github: &GitHub,
    update: &mut Update,
    staged: Staged,
    source: &Source,
    mut progress: impl FnMut(Progress),
) -> Result<Option<Staged>> {
    if update.refresh_support(source)? {
        return Ok(None);
    }
    let zip = staged.dir.join(release::ZIP);
    let app = update.size() as f32;
    let share = app / (app + update.support_size().unwrap_or_default() as f32);
    release::download(github, update, &zip, |fraction| {
        progress(Progress::App(share * fraction))
    })
    .await?;
    staged.unpack(&zip)?;
    if update.refresh_support(source)? {
        return Ok(None);
    }
    let Some(runner) = staged.support(source, update)? else {
        return Ok(Some(staged));
    };
    if update.support_size().is_none() {
        if runner.verified()?.is_none() {
            update.offer_repair();
            return Ok(None);
        }
    } else {
        progress(Progress::Support(share));
        let downloaded = runner
            .ensure_for(github, &staged.version, |fraction| {
                progress(Progress::Support(share + (1.0 - share) * fraction));
            })
            .await
            .context("Couldn’t update C# support")?;
        if !downloaded {
            progress(Progress::Support(1.0));
        }
    }
    Ok(Some(staged))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightly_labels_distinguish_builds_on_the_same_day() {
        let label = |version: &str| version_label(&Version::parse(version).unwrap()).to_string();
        assert_eq!(label("0.4.1-nightly.20261212.96"), "Nightly #96");
        assert_eq!(label("0.4.1-nightly.20261212.97"), "Nightly #97");
        assert_eq!(label("0.5.0"), "0.5.0");
        assert_eq!(label("0.5.0-beta.1"), "0.5.0-beta.1");
    }

    #[test]
    fn about_includes_the_build_date_only_for_nightlies() {
        let nightly = Version::parse("0.4.1-nightly.20261205.96").unwrap();
        assert_eq!(dated_label(&nightly), "Nightly #96 · Dec 5, 2026");
        assert_eq!(dated_label(&Version::new(0, 5, 0)), "0.5.0");
    }

    #[gpui::test]
    fn a_check_soon_after_one_spins_without_asking_github(cx: &mut gpui::TestAppContext) {
        let checked = cx.update(|cx| {
            let now = cx.background_executor().now();
            cx.set_global(Updates::Current(now));
            now
        });
        cx.executor().advance_clock(COOLDOWN / 2);
        cx.update(|cx| Updates::check(true, cx).detach());
        assert!(cx.update(|cx| matches!(cx.global::<Updates>(), Updates::Checking)));
        cx.executor().advance_clock(SPIN);
        cx.run_until_parked();
        assert!(
            cx.update(
                |cx| matches!(cx.global::<Updates>(), &Updates::Current(at) if at == checked)
            )
        );
    }

    #[gpui::test]
    fn a_second_check_waits_for_the_one_already_running(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Updates::Current(cx.background_executor().now())));
        cx.update(|cx| Updates::check(true, cx).detach());
        let second = cx.update(|cx| Updates::check(true, cx));
        let answered = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = answered.clone();
        cx.update(|cx| {
            cx.spawn(async move |_| {
                second.await;
                flag.set(true);
            })
            .detach()
        });
        cx.run_until_parked();
        assert!(!answered.get());
        cx.executor().advance_clock(SPIN);
        cx.run_until_parked();
        assert!(answered.get());
        assert!(cx.update(|cx| matches!(cx.global::<Updates>(), Updates::Current(_))));
    }
}
