mod bundle;
mod notes;
mod release;
mod relocate;

use std::{
    cell::RefCell,
    fmt,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use anyhow::Result;
use gpui::{App, AppContext as _, AsyncApp, Global, SharedString, Task, actions};
use objc2::MainThreadMarker;
use objc2_app_kit::NSAlertStyle;
use semver::Version;

use bundle::Staged;
pub(crate) use notes::{Note, Notes};
use release::Update;
pub(crate) use relocate::offer as offer_move;

use crate::{native_alert::alert, packages::packages, settings::Channel, worker::AppIoRuntime};

actions!(mira, [CheckForUpdates]);

const EVERY: Duration = Duration::from_secs(4 * 60 * 60);
const SPIN: Duration = Duration::from_secs(1);
const COOLDOWN: Duration = Duration::from_secs(30);
pub(crate) static CURRENT: LazyLock<Version> =
    LazyLock::new(|| Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version"));

pub(crate) fn channel(cx: &App) -> Channel {
    crate::settings::get(cx)
        .update_channel
        .unwrap_or_else(Channel::running)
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

pub(crate) fn version_label(version: &Version) -> impl fmt::Display + '_ {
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

#[derive(Clone)]
pub(crate) enum UpdateState {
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
        progress: f32,
    },
    Ready {
        update: Update,
        staged: Staged,
        error: Option<SharedString>,
    },
    Restarting(Version),
}

struct Check {
    manual: bool,
    waiters: Vec<async_channel::Sender<()>>,
}

pub(crate) struct UpdateController {
    io: Arc<AppIoRuntime>,
    state: UpdateState,
    generation: u64,
    offered: Option<Instant>,
    checking: RefCell<Option<Check>>,
}

impl Global for UpdateController {}

impl UpdateController {
    pub(crate) fn new(io: Arc<AppIoRuntime>) -> Self {
        let state = match bundle::locate() {
            Ok(_) => UpdateState::Idle,
            Err(reason) => UpdateState::Unavailable(reason.map(Into::into)),
        };
        Self {
            io,
            state,
            generation: 0,
            offered: None,
            checking: RefCell::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn preview(state: UpdateState) -> Self {
        Self {
            state,
            io: Arc::default(),
            generation: 0,
            offered: None,
            checking: RefCell::default(),
        }
    }

    pub(crate) fn state(cx: &App) -> Option<&UpdateState> {
        Some(&cx.try_global::<Self>()?.state)
    }

    pub(crate) fn offered_at(cx: &App) -> Option<Instant> {
        cx.try_global::<Self>()?.offered
    }

    pub(crate) fn set(cx: &mut App, state: UpdateState) {
        let offered = state.version().map(|_| {
            cx.global::<Self>()
                .offered
                .unwrap_or_else(|| cx.background_executor().now())
        });
        let controller = cx.global_mut::<Self>();
        controller.offered = offered;
        controller.state = state;
    }

    pub(crate) fn start(self, prepared: Task<()>, cx: &mut App) {
        cx.set_global(self);
        cx.on_action(|_: &CheckForUpdates, cx| {
            crate::packages::packages(cx)
                .update(cx, |packages, cx| packages.check_when_idle(false, cx));
            let generation = cx.global::<Self>().generation;
            let checking = UpdateController::check(true, cx);
            cx.spawn(async move |cx| {
                checking.await;
                if cx.update(|cx| cx.global::<Self>().generation == generation) {
                    announce(cx);
                }
            })
            .detach();
        });
        cx.on_app_quit(|cx| {
            if let Some(UpdateState::Ready { staged, .. }) = UpdateController::state(cx) {
                staged.discard();
            }
            async {}
        })
        .detach();

        cx.spawn(async move |cx| {
            loop {
                cx.update(|cx| {
                    if crate::settings::check_updates(cx) {
                        UpdateController::check(false, cx).detach();
                    }
                });
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            prepared.await;
            loop {
                cx.update(|cx| {
                    if crate::settings::check_updates(cx) {
                        packages(cx).update(cx, |packages, cx| packages.check_when_idle(true, cx));
                    }
                });
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
    }
}

const RUNNING_SCRIPTS_START_OVER: &str = "Running scripts on saved accounts will start over after the update. Scripts on other accounts will stop.";

pub(crate) fn dialog_warning(cx: &App) -> &'static str {
    if crate::settings::restart_scripts_at_launch(cx) {
        RUNNING_SCRIPTS_START_OVER
    } else {
        "Any running scripts will be interrupted. Make sure you're ready before continuing."
    }
}

fn alert_warning(cx: &App) -> String {
    let scripts = if crate::settings::restart_scripts_at_launch(cx) {
        RUNNING_SCRIPTS_START_OVER
    } else {
        "Any running scripts will be interrupted."
    };
    format!("Mira will restart to install it. {scripts}")
}

fn announce(cx: &AsyncApp) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let Some(state) = cx.update(|cx| UpdateController::state(cx).cloned()) else {
        return;
    };
    let installed = version_label(&CURRENT);
    let (style, message, detail, buttons): (_, String, Option<String>, &[&str]) = match &state {
        UpdateState::Current(_) => (
            NSAlertStyle::Informational,
            "You’re up to date!".into(),
            Some(format!(
                "Mira {installed} is currently the newest version available."
            )),
            &["OK"],
        ),
        UpdateState::Available { update, .. } => (
            NSAlertStyle::Informational,
            format!("Mira {} is available.", version_label(&update.version)),
            Some(format!("You’re running Mira {installed}.")),
            &["Download", "Later"],
        ),
        UpdateState::Downloading { update, .. } => (
            NSAlertStyle::Informational,
            format!(
                "Mira {} is already downloading.",
                version_label(&update.version)
            ),
            None,
            &["OK"],
        ),
        UpdateState::Ready { update, .. } => (
            NSAlertStyle::Informational,
            format!(
                "Mira {} is ready to install.",
                version_label(&update.version)
            ),
            Some(cx.update(|cx| alert_warning(cx))),
            &["Restart", "Later"],
        ),
        UpdateState::Failed(error) => (
            NSAlertStyle::Warning,
            "Could not check for updates.".into(),
            Some(error.to_string()),
            &["OK"],
        ),
        UpdateState::Unavailable(reason) => (
            NSAlertStyle::Informational,
            "Automatic updates are not available right now.".into(),
            Some(
                reason
                    .as_ref()
                    .map_or("This is a development build.".into(), ToString::to_string),
            ),
            &["OK"],
        ),
        UpdateState::Idle => (
            NSAlertStyle::Warning,
            "Could not check for updates.".into(),
            Some("Try again in a moment.".into()),
            &["OK"],
        ),
        UpdateState::Checking | UpdateState::Restarting(_) => return,
    };
    if !alert(main, style, &message, detail.as_deref(), buttons) {
        return;
    }
    cx.update(|cx| match state {
        UpdateState::Available { .. } => UpdateController::download(cx),
        UpdateState::Ready { .. } => UpdateController::restart(cx),
        _ => {}
    });
}

fn block_on<T>(io: &AppIoRuntime, work: impl Future<Output = Result<T>>) -> Result<T> {
    io.handle()?.block_on(work)
}

fn message(error: &anyhow::Error) -> SharedString {
    let message = format!("{error:#}");
    tracing::warn!(error = message, "Mira update failed");
    message.into()
}

impl UpdateState {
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
            staged: Staged::preview(version),
            error: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn downloading_preview(version: Version, progress: f32) -> Self {
        Self::Downloading {
            update: Update::preview(version),
            progress,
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
}

impl UpdateController {
    pub(crate) fn channel_changed(cx: &mut App) {
        match Self::state(cx) {
            Some(UpdateState::Unavailable(_) | UpdateState::Restarting(_)) | None => return,
            Some(UpdateState::Ready { staged, .. }) => staged.discard(),
            _ => {}
        }
        let controller = cx.global_mut::<Self>();
        controller.generation += 1;
        controller.checking.take();
        Self::set(cx, UpdateState::Idle);
        Self::check(false, cx).detach();
    }

    pub(crate) fn check(manual: bool, cx: &mut App) -> Task<()> {
        let Some(controller) = cx.try_global::<Self>() else {
            return Task::ready(());
        };
        if let Some(check) = controller.checking.borrow_mut().as_mut() {
            let (done, waiting) = async_channel::bounded(1);
            check.waiters.push(done);
            check.manual |= manual;
            return cx.background_spawn(async move {
                let _ = waiting.recv().await;
            });
        }
        let started = cx.background_executor().now();
        let generation = controller.generation;
        let checking = Some(Check {
            manual,
            waiters: Vec::new(),
        });
        let offered = match &controller.state {
            &UpdateState::Current(at) if started.duration_since(at) < COOLDOWN => {
                controller.checking.replace(checking);
                Self::set(cx, UpdateState::Checking);
                return cx.spawn(async move |cx| {
                    cx.background_executor().timer(SPIN).await;
                    cx.update(|cx| {
                        if cx.global::<Self>().generation != generation {
                            return;
                        }
                        cx.global::<Self>().checking.take();
                        if matches!(Self::state(cx), Some(UpdateState::Checking)) {
                            Self::set(cx, UpdateState::Current(at));
                        }
                    });
                });
            }
            UpdateState::Idle | UpdateState::Current(_) | UpdateState::Failed(_) => false,
            UpdateState::Available { .. } => true,
            _ => return Task::ready(()),
        };
        let io = controller.io.clone();
        let previous = controller.state.clone();
        controller.checking.replace(checking);
        if !offered {
            Self::set(cx, UpdateState::Checking);
        }
        let github = packages(cx).read(cx).github();
        let channel = channel(cx);
        let task = cx.background_spawn(async move {
            block_on(
                &io,
                release::latest(
                    &github.client()?,
                    &CURRENT,
                    channel,
                    bundle::packaged().as_deref(),
                ),
            )
        });
        cx.spawn(async move |cx| {
            let result = task.await;
            let executor = cx.background_executor().clone();
            if let Some(left) = (started + SPIN).checked_duration_since(executor.now()) {
                executor.timer(left).await;
            }
            cx.update(|cx| {
                if cx.global::<Self>().generation != generation {
                    return;
                }
                let controller = cx.global::<Self>();
                let manual = controller.checking.take().is_some_and(|check| check.manual);
                if !matches!(
                    controller.state,
                    UpdateState::Checking | UpdateState::Available { .. }
                ) {
                    return;
                }
                let state = match result {
                    Ok(Some(update)) => UpdateState::Available {
                        update,
                        error: None,
                    },
                    Ok(None) => UpdateState::Current(cx.background_executor().now()),
                    Err(error) if manual && !offered => UpdateState::Failed(message(&error)),
                    Err(error) => {
                        tracing::info!(
                            error = format!("{error:#}"),
                            "couldn't check for a Mira update"
                        );
                        if offered {
                            return;
                        }
                        previous
                    }
                };
                Self::set(cx, state)
            });
        })
    }

    pub(crate) fn download(cx: &mut App) {
        let Some(UpdateState::Available { update, .. }) = Self::state(cx) else {
            return;
        };
        let update = update.clone();
        let generation = cx.global::<Self>().generation;
        let io = cx.global::<Self>().io.clone();
        let github = packages(cx).read(cx).github();
        Self::set(
            cx,
            UpdateState::Downloading {
                update: update.clone(),
                progress: 0.0,
            },
        );
        let (report, progress) = async_channel::unbounded();
        let mut fetching = update.clone();
        let task = cx.background_spawn(async move {
            let mut shown = 0.0;
            let progress = move |fraction: f32| {
                if fraction == 0.0 || fraction - shown >= 0.01 || fraction >= 1.0 {
                    shown = fraction;
                    let _ = report.try_send(fraction);
                }
            };
            let result = block_on(&io, async {
                let target = bundle::locate().map_err(|reason| {
                    anyhow::anyhow!(reason.unwrap_or_else(|| "Mira isn’t packaged".into()))
                })?;
                fetching.stage(&github.client()?, &target, progress).await
            });
            (fetching, result)
        });
        cx.spawn(async move |cx| {
            while let Ok(progress) = progress.recv().await {
                cx.update(|cx| {
                    if cx.global::<Self>().generation != generation {
                        return;
                    }
                    Self::set(
                        cx,
                        UpdateState::Downloading {
                            update: update.clone(),
                            progress,
                        },
                    )
                });
            }
            let (update, result) = task.await;
            cx.update(|cx| {
                if cx.global::<Self>().generation != generation {
                    if let Ok(staged) = result {
                        staged.discard();
                    }
                    return;
                }
                let state = match result {
                    Ok(staged) => {
                        let io = cx.global::<Self>().io.clone();
                        let app = staged.app();
                        let version = staged.version.clone();
                        cx.background_spawn(async move {
                            if let Err(error) =
                                block_on(&io, crate::packages::dotnet::prefetch(&app, &version))
                            {
                                tracing::warn!(%error, "couldn’t prefetch .NET for the update");
                            }
                        })
                        .detach();
                        UpdateState::Ready {
                            update,
                            staged,
                            error: None,
                        }
                    }
                    Err(error) => UpdateState::Available {
                        update,
                        error: Some(message(&error)),
                    },
                };
                Self::set(cx, state)
            });
        })
        .detach();
    }

    pub(crate) fn restart(cx: &mut App) {
        let Some(UpdateState::Ready { update, staged, .. }) = Self::state(cx) else {
            return;
        };
        let (update, staged) = (update.clone(), staged.clone());
        Self::set(cx, UpdateState::Restarting(staged.version.clone()));
        let installing = staged.clone();
        let task = cx.background_spawn(async move {
            installing.install()?;
            if let Err(error) = bundle::reopen(&installing.target) {
                tracing::warn!(%error, "couldn't reopen Mira after installing the update");
            }
            anyhow::Ok(())
        });
        cx.spawn(async move |cx| {
            let result = task.await;
            cx.update(|cx| match result {
                Ok(()) => cx.quit(),
                Err(error) => Self::set(
                    cx,
                    UpdateState::Ready {
                        update,
                        staged,
                        error: Some(message(&error)),
                    },
                ),
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn package_checks_follow_the_automatic_update_setting(cx: &mut gpui::TestAppContext) {
        use crate::packages::{Locator, PackageHooks, PackageStatus, SkuaFixture};

        let fixture = SkuaFixture::new();
        fixture.scripts();
        fixture.init(PackageHooks::NONE, cx);
        let state = cx.read(packages);
        let locator = Locator::parse("auqw/Scripts").unwrap();
        let installed = state
            .update(cx, |p, cx| p.install(locator, cx).1)
            .await
            .unwrap();
        cx.update(|cx| {
            crate::settings::init(fixture.root.join("settings.json"), cx);
            let prepared = crate::packages::prepare(cx);
            UpdateController::preview(UpdateState::Unavailable(None)).start(prepared, cx);
        });
        cx.run_until_parked();
        let status = |cx: &gpui::TestAppContext| {
            state.read_with(cx, |p, _| p.status(&installed.root).cloned())
        };
        assert_eq!(status(cx), Some(PackageStatus::Current));
        fixture.newer_scripts();
        cx.update(|cx| crate::settings::set_check_updates(false, cx));
        let requests = fixture.requests();
        cx.executor().advance_clock(EVERY);
        cx.run_until_parked();
        assert_eq!(fixture.requests(), requests);
        cx.update(|cx| crate::settings::set_check_updates(true, cx));
        cx.executor().advance_clock(EVERY);
        cx.run_until_parked();
        assert!(matches!(status(cx), Some(PackageStatus::Available(_))));
    }

    #[gpui::test]
    async fn automatic_package_checks_start_disabled_and_stay_off(cx: &mut gpui::TestAppContext) {
        use crate::packages::{Locator, PackageHooks, SkuaFixture};

        let fixture = SkuaFixture::new();
        fixture.scripts();
        fixture.init(PackageHooks::NONE, cx);
        let state = cx.read(packages);
        let locator = Locator::parse("auqw/Scripts").unwrap();
        let installed = state
            .update(cx, |p, cx| p.install(locator, cx).1)
            .await
            .unwrap();
        let requests = fixture.requests();
        cx.update(|cx| {
            crate::settings::init(fixture.root.join("settings.json"), cx);
            crate::settings::set_check_updates(false, cx);
            let prepared = crate::packages::prepare(cx);
            UpdateController::preview(UpdateState::Unavailable(None)).start(prepared, cx);
        });
        cx.run_until_parked();
        assert_eq!(fixture.requests(), requests);
        assert_eq!(
            state.read_with(cx, |p, _| p.status(&installed.root).cloned()),
            None
        );
        cx.executor().advance_clock(EVERY);
        cx.run_until_parked();
        assert_eq!(fixture.requests(), requests);
    }

    #[gpui::test]
    async fn disabling_automatic_checks_during_preparation_skips_the_first_check(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::packages::{Locator, PackageHooks, SkuaFixture};

        let fixture = SkuaFixture::new();
        fixture.scripts();
        fixture.init(PackageHooks::NONE, cx);
        let state = cx.read(packages);
        let locator = Locator::parse("auqw/Scripts").unwrap();
        let installed = state
            .update(cx, |p, cx| p.install(locator, cx).1)
            .await
            .unwrap();
        let requests = fixture.requests();
        let (done, ready) = tokio::sync::oneshot::channel::<()>();
        cx.update(|cx| {
            crate::settings::init(fixture.root.join("settings.json"), cx);
            let prepared = cx.spawn(async move |_| {
                let _ = ready.await;
            });
            UpdateController::preview(UpdateState::Unavailable(None)).start(prepared, cx);
        });
        cx.run_until_parked();
        assert_eq!(fixture.requests(), requests);
        cx.update(|cx| crate::settings::set_check_updates(false, cx));
        let _ = done.send(());
        cx.run_until_parked();
        assert_eq!(fixture.requests(), requests);
        assert_eq!(
            state.read_with(cx, |p, _| p.status(&installed.root).cloned()),
            None
        );
    }

    #[gpui::test]
    async fn package_check_cadence_starts_after_preparation_finishes(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::packages::{Locator, PackageHooks, PackageStatus, SkuaFixture};

        let fixture = SkuaFixture::new();
        fixture.scripts();
        fixture.init(PackageHooks::NONE, cx);
        let state = cx.read(packages);
        let locator = Locator::parse("auqw/Scripts").unwrap();
        let installed = state
            .update(cx, |p, cx| p.install(locator, cx).1)
            .await
            .unwrap();
        let (done, ready) = tokio::sync::oneshot::channel::<()>();
        cx.update(|cx| {
            crate::settings::init(fixture.root.join("settings.json"), cx);
            let prepared = cx.spawn(async move |_| {
                let _ = ready.await;
            });
            UpdateController::preview(UpdateState::Unavailable(None)).start(prepared, cx);
        });
        let prep_time = Duration::from_secs(60 * 60);
        cx.executor().advance_clock(prep_time);
        cx.run_until_parked();
        assert_eq!(
            state.read_with(cx, |p, _| p.status(&installed.root).cloned()),
            None
        );

        let _ = done.send(());
        cx.run_until_parked();
        assert_eq!(
            state.read_with(cx, |p, _| p.status(&installed.root).cloned()),
            Some(PackageStatus::Current)
        );

        fixture.newer_scripts();
        let after_first = fixture.requests();
        cx.executor().advance_clock(EVERY - Duration::from_secs(60));
        cx.run_until_parked();
        assert_eq!(fixture.requests(), after_first);
        assert_eq!(
            state.read_with(cx, |p, _| p.status(&installed.root).cloned()),
            Some(PackageStatus::Current)
        );

        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        assert!(matches!(
            state.read_with(cx, |p, _| p.status(&installed.root).cloned()),
            Some(PackageStatus::Available(_))
        ));
    }

    #[gpui::test]
    fn the_restart_prompts_say_what_happens_to_running_scripts(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(folder.path().join("settings.json"), cx);
            assert_eq!(
                dialog_warning(cx),
                "Any running scripts will be interrupted. Make sure you're ready before continuing."
            );
            assert_eq!(
                alert_warning(cx),
                "Mira will restart to install it. Any running scripts will be interrupted."
            );
            crate::settings::set_restart_scripts_at_launch(true, cx);
            assert_eq!(
                dialog_warning(cx),
                "Running scripts on saved accounts will start over after the update. Scripts on other accounts will stop."
            );
            assert_eq!(
                alert_warning(cx),
                "Mira will restart to install it. Running scripts on saved accounts will start over after the update. Scripts on other accounts will stop."
            );
        });
    }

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
            cx.set_global(UpdateController::preview(UpdateState::Current(now)));
            now
        });
        cx.executor().advance_clock(COOLDOWN / 2);
        cx.update(|cx| UpdateController::check(true, cx).detach());
        assert!(cx.update(|cx| matches!(
            &cx.global::<UpdateController>().state,
            UpdateState::Checking
        )));
        cx.executor().advance_clock(SPIN);
        cx.run_until_parked();
        assert!(
            cx.update(
                |cx| matches!(&cx.global::<UpdateController>().state, &UpdateState::Current(at) if at == checked)
            )
        );
    }

    #[gpui::test]
    fn a_second_check_waits_for_the_one_already_running(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(UpdateController::preview(UpdateState::Current(
                cx.background_executor().now(),
            )))
        });
        cx.update(|cx| UpdateController::check(true, cx).detach());
        let second = cx.update(|cx| UpdateController::check(true, cx));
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
        assert!(cx.update(|cx| matches!(
            &cx.global::<UpdateController>().state,
            UpdateState::Current(_)
        )));
    }
}
