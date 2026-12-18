use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use tokio::sync::oneshot;

use super::{
    Kind, Sha,
    bundled::{self, Recommended},
    github::{Account, GitHub, Locator},
    service::{self, Failure, Installed, Updated},
    skua,
    store::{self, Store},
};

pub(crate) const BUSY: &str = "Wait for the current package action to finish.";
type InstallResult = Result<Installed, Failure>;

pub(crate) struct Changed;
impl gpui::EventEmitter<Changed> for Packages {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    Preparing,
    Installing,
    Checking,
    Updating(PathBuf),
    Removing(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Current,
    Available(Sha),
    Failed(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) available: usize,
    pub(crate) failed: usize,
}

pub(crate) struct Packages {
    github: Account,
    resources: Option<PathBuf>,
    mira: Store,
    skua: Store,
    token: Option<String>,
    activity: Option<Activity>,
    pub(crate) install_notice: Option<InstallResult>,
    status: HashMap<PathBuf, Status>,
    queued_check: Option<bool>,
}

struct Shared(Entity<Packages>);

impl Global for Shared {}

pub(crate) fn init(root: PathBuf, skua: PathBuf, token_path: PathBuf, cx: &mut App) {
    init_account(root, skua, Account::new(token_path), cx);
}

fn init_account(root: PathBuf, skua: PathBuf, github: Account, cx: &mut App) {
    let trash: store::Trash = Arc::new(store::move_to_trash);
    let mira = Store::new(root, trash.clone(), Kind::Mira);
    let skua = Store::new(skua, trash, Kind::Skua);
    let packages = cx.new(|_| Packages::new(github, mira, skua));
    cx.set_global(Shared(packages));
}

#[cfg(test)]
pub(crate) fn init_against(api: String, root: PathBuf, skua: PathBuf, cx: &mut App) {
    init_account(root, skua, Account::against(api, PathBuf::new()), cx);
}

pub(crate) fn start(cx: &mut App) {
    let resources = bundled::resources();
    packages(cx).update(cx, |packages, cx| {
        packages.resources = resources;
        packages.activity = Some(Activity::Preparing);
        cx.notify();
        let stores = [packages.mira.clone(), packages.skua.clone()];
        let prepared = cx.background_spawn(async move { stores.iter().try_for_each(Store::sweep) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = prepared.await {
                tracing::warn!(%error, "couldn't clean up unfinished package downloads");
            }
            let _ = this.update(cx, |this, cx| {
                this.activity = None;
                cx.notify();
            });
            loop {
                let checking = this.update(cx, |this, cx| {
                    if crate::settings::check_updates(cx) {
                        this.check_when_idle(true, cx);
                    }
                });
                if checking.is_err() {
                    return;
                }
                cx.background_executor().timer(crate::updates::EVERY).await;
            }
        })
        .detach();
    });
}

pub(crate) fn packages(cx: &App) -> Entity<Packages> {
    cx.global::<Shared>().0.clone()
}

impl Packages {
    fn new(github: Account, mira: Store, skua: Store) -> Self {
        Self {
            token: github.token(),
            github,
            resources: None,
            mira,
            skua,
            activity: None,
            install_notice: None,
            status: HashMap::new(),
            queued_check: None,
        }
    }

    fn locate(&self, root: &Path) -> Option<(Store, String)> {
        let dir = root.file_name()?.to_str()?;
        [&self.mira, &self.skua]
            .into_iter()
            .find(|store| root.parent() == Some(store.root()))
            .map(|store| (store.clone(), dir.to_owned()))
    }

    pub(crate) fn skua_scripts(&self) -> PathBuf {
        self.skua.package(skua::FOLDER)
    }

    pub(crate) fn root(&self) -> &Path {
        self.mira.root()
    }

    pub(crate) fn activity(&self) -> Option<&Activity> {
        self.activity.as_ref()
    }

    pub(crate) fn status(&self, root: &Path) -> Option<&Status> {
        self.status.get(root)
    }

    #[cfg(any(test, feature = "storyboard"))]
    pub(crate) fn mark(&mut self, root: PathBuf, status: Status) {
        self.status.insert(root, status);
    }

    pub(crate) fn github(&self) -> Account {
        self.github.clone()
    }

    pub(crate) fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub(crate) fn set_token(&mut self, text: &str, cx: &mut Context<Self>) -> std::io::Result<()> {
        self.github.save_token(text)?;
        self.token = Some(text.trim().to_owned()).filter(|token| !token.is_empty());
        cx.notify();
        Ok(())
    }

    pub(crate) fn recommended(&self, cx: &App) -> Task<Vec<Recommended>> {
        let resources = self.resources.clone();
        let (mira, skua) = (self.mira.clone(), self.skua.clone());
        cx.background_spawn(async move {
            let mut packages = Vec::new();
            if !matches!(skua::receipt(&skua), Ok(Some(_))) {
                packages.push(skua::recommended());
            }
            if let Some(resources) = resources {
                packages.extend(bundled::recommended(&resources, &mira));
            }
            packages
        })
    }

    pub(crate) fn install(
        &mut self,
        locator: Locator,
        cx: &mut Context<Self>,
    ) -> (oneshot::Sender<()>, Task<InstallResult>) {
        let (store, locator) = if skua::is(&locator) {
            (self.skua.clone(), skua::locator())
        } else {
            (self.mira.clone(), locator)
        };
        let (cancel, cancelled) = oneshot::channel();
        let work = self.start_with(
            Activity::Installing,
            cx,
            async move |github| {
                tokio::select! {
                    biased;
                    Ok(()) = cancelled => Err(Failure::Cancelled),
                    result = service::install(&github, &store, &locator) => result.map(|installed| {
                        let root = crate::script_inputs::canonical(&installed.root);
                        (installed, root)
                    }),
                }
            },
            |(installed, root), cx| crate::script_inputs::installed(installed, root.clone(), cx),
        );
        let task = cx.spawn(async move |this, cx| {
            let (installed, _) = work.await?;
            let _ = this.update(cx, |this, cx| {
                this.status.remove(&installed.root);
                cx.emit(Changed);
            });
            Ok(installed)
        });
        (cancel, task)
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.activity = None;
        cx.notify();
        if let Some(quiet) = self.queued_check.take() {
            self.check_when_idle(quiet, cx);
        }
    }

    pub(crate) fn check(
        &mut self,
        quiet: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<Checked, String>> {
        let mira = self.mira.clone();
        let skua = self.skua.clone();
        let work = self.start(Activity::Checking, cx, async move |github| {
            let mut results = Vec::new();
            for (dir, receipt) in mira.receipts() {
                results.push((
                    mira.package(&dir),
                    service::check(&github, &mira, &receipt).await,
                ));
            }
            if let Some(receipt) = skua::receipt(&skua).transpose() {
                let result = match receipt {
                    Ok(receipt) => service::check(&github, &skua, &receipt).await,
                    Err(message) => Err(message),
                };
                results.push((skua.package(skua::FOLDER), result));
            }
            Ok::<_, String>(results)
        });
        cx.spawn(async move |this, cx| {
            let results = work.await?;
            this.update(cx, |this, cx| {
                let mut checked = Checked::default();
                for (root, result) in results {
                    match result {
                        Ok(Some(head)) => {
                            checked.available += 1;
                            this.status.insert(root, Status::Available(head.commit));
                        }
                        Ok(None) => {
                            this.status.insert(root, Status::Current);
                        }
                        Err(message) if quiet => {
                            tracing::info!(root = %root.display(), error = %message, "couldn't check a package for updates");
                        }
                        Err(message) => {
                            checked.failed += 1;
                            this.status.insert(root, Status::Failed(message));
                        }
                    }
                }
                cx.notify();
                checked
            })
            .map_err(|error| error.to_string())
        })
    }

    pub(crate) fn check_when_idle(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if self.activity.is_some() {
            self.queued_check = Some(self.queued_check.unwrap_or(true) && quiet);
            return;
        }
        let checked = self.check(quiet, cx);
        cx.spawn(async move |_, _| {
            if let Err(message) = checked.await {
                tracing::info!(error = %message, "couldn't check packages for updates");
            }
        })
        .detach();
    }

    pub(crate) fn update(
        &mut self,
        root: PathBuf,
        overwrite_edits: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<Updated, String>> {
        let Some((store, dir)) = self.locate(&root) else {
            return Task::ready(Err(NOT_INSTALLED.into()));
        };
        let work = self.start(Activity::Updating(root.clone()), cx, async move |github| {
            service::update(&github, &store, &dir, overwrite_edits).await
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let status = match &result {
                    Ok(Updated::Edited(_)) => return,
                    Ok(Updated::Replaced) => {
                        cx.emit(Changed);
                        Status::Current
                    }
                    Ok(Updated::Current) => Status::Current,
                    Err(message) => Status::Failed(message.clone()),
                };
                this.status.insert(root, status);
                cx.notify();
            });
            result
        })
    }

    pub(crate) fn uninstall(
        &mut self,
        root: PathBuf,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some((store, dir)) = self.locate(&root) else {
            return Task::ready(Err(NOT_INSTALLED.into()));
        };
        let work = self.start(Activity::Removing(root.clone()), cx, async move |_| {
            let canonical = crate::script_inputs::canonical(&store.package(&dir));
            store
                .uninstall(&dir)
                .map_err(|error| format!("Couldn't move it to the Trash: {error}."))?;
            Ok::<_, String>(canonical)
        });
        cx.spawn(async move |this, cx| {
            let canonical = work.await?;
            let _ = this.update(cx, |this, cx| {
                this.status.remove(&root);
                crate::script_inputs::uninstalled(&canonical, cx);
                cx.emit(Changed);
                cx.notify();
            });
            Ok(())
        })
    }

    fn start<T, E, F, Fut>(
        &mut self,
        activity: Activity,
        cx: &mut Context<Self>,
        work: F,
    ) -> Task<Result<T, E>>
    where
        T: Send + 'static,
        E: From<String> + Send + 'static,
        F: FnOnce(GitHub) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, E>>,
    {
        self.start_with(activity, cx, work, |_, _| Task::ready(()))
    }

    fn start_with<T, E, F, Fut>(
        &mut self,
        activity: Activity,
        cx: &mut Context<Self>,
        work: F,
        complete: impl FnOnce(&T, &mut Context<Self>) -> Task<()> + 'static,
    ) -> Task<Result<T, E>>
    where
        T: Send + 'static,
        E: From<String> + Send + 'static,
        F: FnOnce(GitHub) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, E>>,
    {
        if self.activity.is_some() {
            return Task::ready(Err(E::from(BUSY.to_owned())));
        }
        self.activity = Some(activity);
        cx.notify();
        let github = self.github();
        let (mut finish, done) = oneshot::channel();
        let work = cx.background_spawn(async move {
            let result = download(github, |github| async {
                tokio::select! {
                    biased;
                    _ = finish.closed() => Err(E::from("Cancelled.".to_owned())),
                    result = work(github) => result,
                }
            })
            .await;
            (finish, result)
        });
        cx.spawn(async move |this, cx| {
            let (finish, result) = work.await;
            if let Ok(value) = &result
                && let Ok(task) = this.update(cx, |_, cx| complete(value, cx))
            {
                task.await;
            }
            let _ = this.update(cx, |this, cx| this.finish(cx));
            let _ = finish.send(result);
        })
        .detach();
        cx.spawn(async move |_, _| {
            done.await
                .unwrap_or_else(|_| Err(E::from("Cancelled.".to_owned())))
        })
    }
}

async fn download<T, E: From<String>, Fut: Future<Output = Result<T, E>>>(
    account: Account,
    work: impl FnOnce(GitHub) -> Fut,
) -> Result<T, E> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| E::from(format!("Couldn't start the download: {error}.")))?;
    let result = runtime.block_on(async {
        let github = account
            .client()
            .map_err(|error| E::from(format!("{error}.")))?;
        work(github).await
    });
    runtime.shutdown_background();
    result
}

const NOT_INSTALLED: &str = "This package isn't installed anymore.";

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui::TestAppContext;

    use super::*;
    use crate::packages::{
        archive::tests::scratch,
        fake::{Fake, Reply},
        store::tests::{Bin, receipt, stage_files},
    };

    #[gpui::test]
    async fn package_actions_wait_for_startup_cleanup(cx: &mut TestAppContext) {
        let root = scratch("state");
        let (_bin, trash) = Bin::new(&root);
        let store = Store::new(root.join("packages"), trash.clone(), Kind::Mira);
        let skua = Store::new(root.join("skua"), trash, Kind::Skua);
        let fake = Fake::start();
        let packages = cx.new(|_| {
            Packages::new(
                Account::against(fake.url(), root.join("token")),
                store.clone(),
                skua,
            )
        });
        cx.update(|cx| {
            crate::settings::init(root.join("settings.json"), |_| {}, cx);
            cx.set_global(Shared(packages.clone()));
            start(cx);
        });
        let early = packages
            .update(cx, |packages, cx| {
                packages
                    .install(Locator::parse("github.com/o/r").unwrap(), cx)
                    .1
            })
            .await;
        assert_eq!(early, Err(Failure::Other(BUSY.into())));
        cx.run_until_parked();
        packages.read_with(cx, |packages, _| assert_eq!(packages.activity(), None));
        fs::remove_dir_all(root).unwrap();
    }

    #[gpui::test]
    async fn launch_checks_follow_the_check_automatically_switch(cx: &mut TestAppContext) {
        let newer = "c".repeat(40);
        for (automatic, expected) in [
            (false, None),
            (true, Some(Status::Available(Sha::parse(&newer).unwrap()))),
        ] {
            let root = scratch("state");
            let (_bin, trash) = Bin::new(&root);
            let store = Store::new(root.join("packages"), trash.clone(), Kind::Mira);
            let skua = Store::new(root.join("skua"), trash, Kind::Skua);
            let (staged, files) = stage_files(&store, &[("scripts/a.ts", "a")]);
            store.publish(staged, "o-r", &receipt(files)).unwrap();
            let fake = Fake::start();
            fake.route(
                "/repositories/7",
                Reply::json(r#"{"id":7,"name":"r","owner":{"login":"o"},"default_branch":"main"}"#),
            );
            fake.route(
                "/repos/o/r/branches/main",
                Reply::json(format!(
                    r#"{{"commit":{{"sha":"{newer}","commit":{{"tree":{{"sha":"{newer}"}}}}}}}}"#
                )),
            );
            fs::write(
                root.join("settings.json"),
                format!(r#"{{"skipUpdateChecks":{}}}"#, !automatic),
            )
            .unwrap();
            let packages = cx.new(|_| {
                Packages::new(
                    Account::against(fake.url(), root.join("token")),
                    store.clone(),
                    skua,
                )
            });
            cx.update(|cx| {
                crate::settings::init(root.join("settings.json"), |_| {}, cx);
                cx.set_global(Shared(packages.clone()));
                start(cx);
            });
            cx.run_until_parked();
            packages.read_with(cx, |packages, _| {
                assert_eq!(
                    packages.status(&store.package("o-r")),
                    expected.as_ref(),
                    "automatic: {automatic}"
                );
            });
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[gpui::test]
    async fn a_check_asked_for_while_busy_runs_once_the_work_ends(cx: &mut TestAppContext) {
        let root = scratch("state");
        let (_bin, trash) = Bin::new(&root);
        let store = Store::new(root.join("packages"), trash.clone(), Kind::Mira);
        let skua = Store::new(root.join("skua"), trash, Kind::Skua);
        let (staged, files) = stage_files(&store, &[("scripts/a.ts", "a")]);
        store
            .publish(staged, "o-r", &receipt(files.clone()))
            .unwrap();
        let (staged, _) = stage_files(&store, &[("scripts/a.ts", "a")]);
        let gone = super::store::Receipt {
            repository: 8,
            repo: "gone".into(),
            ..receipt(files)
        };
        store.publish(staged, "o-gone", &gone).unwrap();
        let fake = Fake::start();
        fake.route(
            "/repositories/7",
            Reply::json(r#"{"id":7,"name":"r","owner":{"login":"o"},"default_branch":"main"}"#),
        );
        let newer = "c".repeat(40);
        fake.route(
            "/repos/o/r/branches/main",
            Reply::json(format!(
                r#"{{"commit":{{"sha":"{newer}","commit":{{"tree":{{"sha":"{newer}"}}}}}}}}"#
            )),
        );
        let packages = cx.new(|_| {
            Packages::new(
                Account::against(fake.url(), root.join("token")),
                store.clone(),
                skua,
            )
        });
        let uninstall = packages.update(cx, |packages, cx| {
            let uninstall = packages.uninstall(store.package("o-gone"), cx);
            packages.check_when_idle(false, cx);
            uninstall
        });
        assert_eq!(uninstall.await, Ok(()));
        cx.run_until_parked();
        packages.read_with(cx, |packages, _| {
            assert_eq!(
                packages.status(&store.package("o-r")),
                Some(&Status::Available(Sha::parse(&newer).unwrap())),
                "the check runs after the uninstall instead of being dropped"
            );
        });
        fs::remove_dir_all(root).unwrap();
    }

    #[gpui::test]
    async fn uninstall_clears_update_status_and_skips_the_package_in_future_checks(
        cx: &mut TestAppContext,
    ) {
        let root = scratch("state");
        fs::create_dir_all(root.join("library")).unwrap();
        std::os::unix::fs::symlink(root.join("library"), root.join("packages")).unwrap();
        let (_bin, trash) = Bin::new(&root);
        let store = Store::new(root.join("packages"), trash.clone(), Kind::Mira);
        let skua = Store::new(root.join("skua"), trash, Kind::Skua);
        let (staged, files) = stage_files(&store, &[("package.json", "{}"), ("scripts/a.ts", "a")]);
        store.publish(staged, "o-r", &receipt(files)).unwrap();
        let installed = store.package("o-r");
        let script = installed.join("scripts/a.ts");
        cx.update(|cx| {
            crate::script_inputs::init(root.join("script-inputs.json"), cx);
            crate::script_inputs::edit(&script, cx, |inputs| {
                inputs.create("Daily", Default::default());
            });
        });
        cx.run_until_parked();
        let fake = Fake::start();
        let packages = cx.new(|_| {
            Packages::new(
                Account::against(fake.url(), root.join("token")),
                store,
                skua,
            )
        });
        let (uninstall, check) = packages.update(cx, |packages, cx| {
            packages.mark(
                installed.clone(),
                Status::Available(Sha::parse(&"c".repeat(40)).unwrap()),
            );
            let uninstall = packages.uninstall(installed.clone(), cx);
            assert_eq!(
                packages.activity(),
                Some(&Activity::Removing(installed.clone()))
            );
            (uninstall, packages.check(false, cx))
        });
        assert_eq!(check.await, Err(BUSY.into()));
        assert_eq!(uninstall.await, Ok(()));
        assert!(!installed.exists());
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "loose copy").unwrap();
        cx.read(|cx| {
            assert!(
                crate::script_inputs::inputs(&script, cx)
                    .unwrap()
                    .presets
                    .is_empty()
            )
        });
        packages.read_with(cx, |packages, _| {
            assert_eq!(packages.activity(), None);
            assert_eq!(packages.status(&installed), None);
        });
        assert_eq!(
            packages
                .update(cx, |packages, cx| packages.check(false, cx))
                .await,
            Ok(Checked::default())
        );
        assert!(fake.requests().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[gpui::test]
    async fn launch_checks_only_log_failures_but_manual_checks_report_them(
        cx: &mut TestAppContext,
    ) {
        let root = scratch("state");
        let (_bin, trash) = Bin::new(&root);
        let store = Store::new(root.join("packages"), trash.clone(), Kind::Mira);
        let skua = Store::new(root.join("skua"), trash, Kind::Skua);
        let (staged, files) = stage_files(&store, &[("scripts/a.ts", "a")]);
        store
            .publish(staged, "o-r", &receipt(files.clone()))
            .unwrap();
        let (staged, _) = stage_files(&store, &[("scripts/a.ts", "a")]);
        let gone = super::store::Receipt {
            repository: 8,
            repo: "gone".into(),
            ..receipt(files)
        };
        store.publish(staged, "o-gone", &gone).unwrap();
        let fake = Fake::start();
        fake.route(
            "/repositories/7",
            Reply::json(r#"{"id":7,"name":"r","owner":{"login":"o"},"default_branch":"main"}"#),
        );
        let newer = "c".repeat(40);
        fake.route(
            "/repos/o/r/branches/main",
            Reply::json(format!(
                r#"{{"commit":{{"sha":"{newer}","commit":{{"tree":{{"sha":"{newer}"}}}}}}}}"#
            )),
        );
        let packages = cx.new(|_| {
            Packages::new(
                Account::against(fake.url(), root.join("token")),
                store.clone(),
                skua,
            )
        });

        let quiet = packages
            .update(cx, |packages, cx| packages.check(true, cx))
            .await;
        assert_eq!(
            quiet,
            Ok(Checked {
                available: 1,
                failed: 0
            })
        );
        packages.read_with(cx, |packages, _| {
            assert_eq!(
                packages.status(&store.package("o-r")),
                Some(&Status::Available(Sha::parse(&newer).unwrap()))
            );
            assert_eq!(packages.status(&store.package("o-gone")), None);
            assert_eq!(packages.activity(), None);
        });

        let manual = packages
            .update(cx, |packages, cx| packages.check(false, cx))
            .await;
        assert_eq!(
            manual,
            Ok(Checked {
                available: 1,
                failed: 1
            })
        );
        packages.read_with(cx, |packages, _| {
            assert_eq!(
                packages.status(&store.package("o-gone")),
                Some(&Status::Failed(
                    "Couldn't find o/gone. If it's private, add a GitHub token in Settings.".into()
                ))
            );
        });

        let updated = packages
            .update(cx, |packages, cx| {
                packages.update(store.package("o-r"), false, cx)
            })
            .await;
        let Err(message) = updated else {
            panic!("the update can't download o/r, so it fails");
        };
        packages.read_with(cx, |packages, _| {
            assert_eq!(
                packages.status(&store.package("o-r")),
                Some(&Status::Failed(message))
            );
        });

        fake.route(
            "/repos/o/r/branches/main",
            Reply::json(format!(
                r#"{{"commit":{{"sha":"{}","commit":{{"tree":{{"sha":"{}"}}}}}}}}"#,
                "a".repeat(40),
                "b".repeat(40)
            )),
        );
        packages
            .update(cx, |packages, cx| packages.check(false, cx))
            .await
            .unwrap();
        packages.read_with(cx, |packages, _| {
            assert_eq!(
                packages.status(&store.package("o-r")),
                Some(&Status::Current)
            );
        });
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
pub(crate) mod skua_tests;
