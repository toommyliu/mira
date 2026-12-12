use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::future::LocalBoxFuture;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use tokio::sync::{oneshot, watch};

use super::{
    Kind, Sha, SkuaInstall,
    bundled::{self, Recommended},
    github::{API, GitHub, Locator, Transfer},
    runner,
    service::{self, Failure, Installed, Updated},
    skua,
    store::{self, Store},
    token,
};

const BUSY: &str = "Wait for the current package action to finish.";
type InstallResult = Result<Installed, Failure>;
type SkuaRequest = watch::Receiver<Option<InstallResult>>;
type Installation = LocalBoxFuture<'static, InstallResult>;

struct ScriptUpdate {
    overwrite_edits: bool,
    result: oneshot::Sender<Result<Updated, String>>,
}

enum SkuaDialog {
    Active(gpui::AnyWeakEntity, SkuaRequest),
    Cancelled(SkuaInstall),
}

struct SkuaSetup {
    progress: watch::Sender<Transfer>,
    update: watch::Sender<()>,
    support: watch::Sender<Option<InstallResult>>,
    collection: watch::Sender<Option<InstallResult>>,
}

impl SkuaSetup {
    fn explicit(&self) -> bool {
        !self.collection.is_closed() || !self.support.is_closed()
    }

    async fn cancelled(&self, managed: bool) {
        loop {
            self.collection.closed().await;
            self.support.closed().await;
            if managed {
                self.update.closed().await;
            }
            if !self.explicit() && (!managed || self.update.is_closed()) {
                return;
            }
        }
    }
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SupportStatus {
    Checking,
    Legacy,
    Missing(u64),
    Damaged(u64),
    Ready,
    Unavailable(String),
}

impl SupportStatus {
    fn inspect(source: runner::Source) -> anyhow::Result<Self> {
        let Some(runner) = source.load()? else {
            return Ok(Self::Legacy);
        };
        Ok(if runner.ready()?.is_some() {
            Self::Ready
        } else if runner.repairable()? {
            Self::Damaged(runner.download_size())
        } else {
            Self::Missing(runner.download_size())
        })
    }

    pub(crate) fn can_install(&self) -> bool {
        !matches!(self, Self::Checking | Self::Unavailable(_))
    }

    pub(crate) fn action(&self) -> Option<&'static str> {
        match self {
            Self::Missing(_) => Some("Finish Skua setup"),
            Self::Damaged(_) => Some("Repair C# support"),
            Self::Checking | Self::Ready | Self::Legacy | Self::Unavailable(_) => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Recommendations {
    pub(crate) bundled: Vec<Recommended>,
    pub(crate) scripts_installed: bool,
}

pub(crate) struct Packages {
    api: String,
    resources: Option<PathBuf>,
    mira: Store,
    skua: Store,
    token_path: PathBuf,
    token: Option<String>,
    activity: Option<Activity>,
    skua_install: Option<Arc<SkuaSetup>>,
    skua_update: Option<ScriptUpdate>,
    skua_dialog: Option<SkuaDialog>,
    skua_notice: Option<(InstallResult, bool)>,
    status: HashMap<PathBuf, Status>,
    support: SupportStatus,
    support_check: Option<Task<()>>,
    support_error: Option<String>,
    queued_check: Option<bool>,
}

#[derive(Clone, Copy)]
pub(crate) struct SkuaChanged;

impl gpui::EventEmitter<SkuaChanged> for Packages {}

pub(crate) struct SkuaFinished {
    support: Option<InstallResult>,
    pub(crate) collection: Option<InstallResult>,
    pub(crate) scripts: bool,
}

impl SkuaFinished {
    pub(crate) fn result(&self, target: SkuaInstall) -> Option<&InstallResult> {
        match target {
            SkuaInstall::Collection => self.collection.as_ref(),
            SkuaInstall::Support => self.support.as_ref(),
        }
    }
}

impl gpui::EventEmitter<SkuaFinished> for Packages {}

struct Shared(Entity<Packages>);

impl Global for Shared {}

pub(crate) fn init(root: PathBuf, skua: PathBuf, token_path: PathBuf, cx: &mut App) {
    let token = token::load(&token_path).unwrap_or_else(|error| {
        tracing::warn!(%error, path = %token_path.display(), "couldn't read the GitHub token");
        None
    });
    let trash: store::Trash = Arc::new(store::move_to_trash);
    let mira = Store::new(root, trash.clone(), Kind::Mira);
    let skua = Store::new(skua, trash, Kind::Skua);
    let packages = cx.new(|_| Packages::new(API.into(), mira, skua, token_path, token));
    cx.set_global(Shared(packages));
}

#[cfg(test)]
pub(crate) fn init_against(api: String, root: PathBuf, skua: PathBuf, cx: &mut App) {
    let trash: store::Trash = Arc::new(store::move_to_trash);
    let mira = Store::new(root, trash.clone(), Kind::Mira);
    let skua = Store::new(skua, trash, Kind::Skua);
    let packages = cx.new(|_| Packages::new(api, mira, skua, PathBuf::new(), None));
    cx.set_global(Shared(packages));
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
    fn new(
        api: String,
        mira: Store,
        skua: Store,
        token_path: PathBuf,
        token: Option<String>,
    ) -> Self {
        Self {
            api,
            resources: None,
            mira,
            skua,
            token_path,
            token,
            activity: None,
            skua_install: None,
            skua_update: None,
            skua_dialog: None,
            skua_notice: None,
            status: HashMap::new(),
            support: SupportStatus::Checking,
            support_check: None,
            support_error: None,
            queued_check: None,
        }
    }

    pub(crate) fn runner(&self) -> runner::Source {
        runner::Source {
            resources: self.resources.clone(),
            trash: self.skua.trash.clone(),
            data: self
                .token_path
                .parent()
                .map(Path::to_owned)
                .unwrap_or_default(),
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
        if matches!(self.activity, Some(Activity::Updating(_)))
            && self
                .skua_install
                .as_ref()
                .is_some_and(|setup| setup.update.is_closed())
        {
            return Some(&Activity::Installing);
        }
        self.activity.as_ref()
    }

    pub(crate) fn status(&self, root: &Path) -> Option<&Status> {
        self.status.get(root)
    }

    pub(crate) fn support(&self) -> &SupportStatus {
        &self.support
    }

    pub(crate) fn support_error(&self) -> Option<&str> {
        match &self.support {
            SupportStatus::Unavailable(message) => Some(message),
            _ => self.support_error.as_deref(),
        }
    }

    pub(crate) fn refresh_support(&mut self, cx: &mut Context<Self>) {
        if self.skua_install.is_some() || self.support_check.is_some() {
            return;
        }
        let source = self.runner();
        let check = cx.background_spawn(async move {
            SupportStatus::inspect(source)
                .unwrap_or_else(|error| SupportStatus::Unavailable(format!("{error:#}")))
        });
        self.support_check = Some(cx.spawn(async move |this, cx| {
            let status = check.await;
            let _ = this.update(cx, |this, cx| {
                this.support_check = None;
                if status == SupportStatus::Ready {
                    this.support_error = None;
                }
                this.support = status;
                cx.notify();
            });
        }));
    }

    fn progress(&self) -> Option<watch::Receiver<Transfer>> {
        self.skua_install
            .as_ref()
            .map(|setup| setup.progress.subscribe())
    }

    pub(crate) fn start_skua(
        &mut self,
        target: SkuaInstall,
        owner: gpui::AnyWeakEntity,
        cx: &mut Context<Self>,
    ) -> Option<watch::Receiver<Transfer>> {
        if self.activity.is_some() || !self.support.can_install() {
            return None;
        }
        let request = self.request_skua(target, cx)?;
        self.skua_dialog = Some(SkuaDialog::Active(owner, request));
        self.progress()
    }

    pub(crate) fn cancel_skua(&mut self, target: SkuaInstall) {
        self.skua_dialog = Some(SkuaDialog::Cancelled(target));
    }

    pub(crate) fn take_skua_notice(&mut self) -> Option<(InstallResult, bool)> {
        self.skua_notice.take()
    }

    fn record_support(
        &mut self,
        result: &Result<service::Support, String>,
        cx: &mut Context<Self>,
    ) {
        let was_failed = self.support_error.is_some();
        self.support_error = result.as_ref().err().cloned();
        if let Ok(support) = result {
            self.support = if support.managed() {
                SupportStatus::Ready
            } else {
                SupportStatus::Legacy
            };
        }
        if result
            .as_ref()
            .is_ok_and(|support| support.changed || was_failed)
        {
            cx.emit(SkuaChanged);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn mark_support(&mut self, status: SupportStatus, error: Option<String>) {
        self.support_check = None;
        self.support = status;
        self.support_error = error;
    }

    #[cfg(any(test, feature = "storyboard"))]
    pub(crate) fn mark(&mut self, root: PathBuf, status: Status) {
        self.status.insert(root, status);
    }

    pub(crate) fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub(crate) fn set_token(&mut self, text: &str, cx: &mut Context<Self>) -> std::io::Result<()> {
        token::save(&self.token_path, text)?;
        self.token = Some(text.trim().to_owned()).filter(|token| !token.is_empty());
        cx.notify();
        Ok(())
    }

    pub(crate) fn recommended(&self, cx: &App) -> Task<Recommendations> {
        let resources = self.resources.clone();
        let (mira, skua) = (self.mira.clone(), self.skua.clone());
        cx.background_spawn(async move {
            Recommendations {
                bundled: resources
                    .map(|resources| bundled::recommended(&resources, &mira))
                    .unwrap_or_default(),
                scripts_installed: matches!(skua::receipt(&skua), Ok(Some(_))),
            }
        })
    }

    pub(crate) fn install_link(
        &mut self,
        link: &str,
        branch: &str,
        cx: &mut Context<Self>,
    ) -> Installation {
        match Locator::parse(link, branch) {
            Ok(locator) => self.install(locator, cx),
            Err(message) => Box::pin(std::future::ready(Err(Failure::Other(message)))),
        }
    }

    pub(crate) fn install(&mut self, locator: Locator, cx: &mut Context<Self>) -> Installation {
        if skua::is(&locator) {
            return self.install_skua(SkuaInstall::Collection, cx);
        }
        let store = self.mira.clone();
        let work = self.start(Activity::Installing, cx, async move |github| {
            service::install(&github, &store, &locator).await
        });
        Box::pin(cx.spawn(async move |_, cx| {
            let installed = work.await?;
            cx.update(|cx| crate::script_inputs::installed(&installed, cx));
            Ok(installed)
        }))
    }

    pub(crate) fn install_skua(
        &mut self,
        target: SkuaInstall,
        cx: &mut Context<Self>,
    ) -> Installation {
        let Some(mut result) = self.request_skua(target, cx) else {
            return Box::pin(std::future::ready(Err(Failure::Other(BUSY.into()))));
        };
        Box::pin(async move {
            result
                .wait_for(Option::is_some)
                .await
                .map_err(|_| "Cancelled.".to_owned())?
                .clone()
                .unwrap()
        })
    }

    fn request_skua(&mut self, target: SkuaInstall, cx: &mut Context<Self>) -> Option<SkuaRequest> {
        if target == SkuaInstall::Collection && matches!(self.activity, Some(Activity::Updating(_)))
        {
            return None;
        }
        let setup = self.setup(cx)?;
        Some(match target {
            SkuaInstall::Collection => setup.collection.subscribe(),
            SkuaInstall::Support => setup.support.subscribe(),
        })
    }

    fn setup(&mut self, cx: &mut Context<Self>) -> Option<Arc<SkuaSetup>> {
        if let Some(setup) = &self.skua_install {
            return Some(setup.clone());
        }
        if self.activity.is_some() {
            return None;
        }
        self.support_check = None;
        let setup = Arc::new(SkuaSetup {
            progress: watch::Sender::new(Transfer::default()),
            support: watch::Sender::new(None),
            collection: watch::Sender::new(None),
            update: watch::Sender::new(()),
        });
        self.skua_install = Some(setup.clone());
        self.activity = Some(Activity::Installing);
        cx.notify();
        let subscriptions = setup.clone();
        let store = self.skua.clone();
        let source = self.runner();
        let api = self.api.clone();
        let token = self.token.clone();
        cx.spawn(async move |this, cx| {
            let previous = if setup.collection.is_closed() && setup.update.is_closed() {
                None
            } else {
                let store = store.clone();
                Some(cx.background_spawn(async move { skua::receipt(&store) }).await)
            };
            if let Some(Err(error)) = &previous && setup.support.is_closed() {
                setup.progress.send_modify(Transfer::start_scripts);
                setup.collection.send_replace(Some(Err(error.clone().into())));
                let _ = this.update(cx, |this, cx| {
                    if let Some(update) = this.skua_update.take()
                        && !update.result.is_closed()
                    {
                        this.record_update(this.skua_scripts(), &Err(error.clone()), cx);
                        let _ = update.result.send(Err(error.clone()));
                    }
                    this.finish(cx);
                });
                return;
            }
            let prepare = async |cx: &mut gpui::AsyncApp| {
                loop {
                    let demand = setup.clone();
                    let source = source.clone();
                    let work = download(api.clone(), token.clone(), async move |github| {
                        let github = github.with_progress(demand.progress.clone());
                        service::ensure_support(&github, source, |managed| demand.cancelled(managed)).await
                    });
                    let result = cx.background_spawn(work).await.transpose();
                    if let Some(support) = &result {
                        if setup.explicit() || !setup.update.is_closed() || support.as_ref().is_ok_and(|s| s.changed) {
                            let _ = this.update(cx, |this, cx| this.record_support(support, cx));
                            setup.support.send_replace(Some(service::Support::result(support)));
                        }
                        return result;
                    }
                    if !setup.explicit() {
                        return None;
                    }
                }
            };
            let support = prepare(cx).await;
            if !setup.collection.is_closed() && let Some(support) = support.clone() {
                let collection = match (previous, support) {
                    (Some(Err(message)), _) | (_, Err(message)) => Err(Failure::Other(message)),
                    (previous, Ok(support)) => {
                        setup.progress.send_modify(Transfer::start_scripts);
                        let demand = setup.clone();
                        let store = store.clone();
                        cx.background_spawn(download(api.clone(), token.clone(), async move |github| {
                            tokio::select! {
                                biased;
                                _ = demand.collection.closed() => Ok(None),
                                result = async {
                                    let previous = previous.unwrap_or_else(|| skua::receipt(&store))?;
                                    let github = github.with_progress(demand.progress.clone());
                                    service::install_collection(&github, &store, previous, &support).await.map(Some)
                                } => result,
                            }
                        })).await
                    }
                };
                let collection = collection.and_then(|install| {
                    let Some(collection) = install else { return Ok(None) };
                    let _ = this.update(cx, |this, cx| {
                        if collection.fresh {
                            this.status.remove(&collection.installed.root);
                        }
                        if let Err(message) = &collection.support {
                            this.support_error = Some(message.clone());
                            if collection.fresh {
                                cx.emit(SkuaChanged);
                            }
                        }
                        crate::script_inputs::installed(&collection.installed, cx);
                    });
                    collection.result().map(Some)
                });
                setup.collection.send_replace(collection.transpose());
            }
            let update = this.update(cx, |this, _| this.skua_update.take());
            if let Ok(Some(ScriptUpdate { overwrite_edits, result })) = update {
                let skipped = support.is_none();
                let demand = setup.clone();
                let outcome = cx.background_spawn(download(api.clone(), token.clone(), async move |github| {
                    tokio::select! {
                        biased;
                        _ = demand.update.closed() => Err("Cancelled.".into()),
                        update = service::update_components(&github, &store, skua::FOLDER, overwrite_edits, support) => update,
                    }
                })).await;
                if !result.is_closed() {
                    let _ = this.update(cx, |this, cx| this.record_update(this.skua_scripts(), &outcome, cx));
                }
                if skipped && !setup.support.is_closed() {
                    prepare(cx).await;
                }
                let _ = result.send(outcome.and_then(service::Update::result));
            }
            let _ = this.update(cx, |this, cx| this.finish(cx));
        }).detach();
        Some(subscriptions)
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.activity = None;
        if let Some(setup) = self.skua_install.take() {
            let support = setup.support.borrow().clone();
            let collection = setup.collection.borrow().clone();
            if self.support_error.is_some()
                || support.is_none()
                || matches!(collection, Some(Err(Failure::Other(_))))
            {
                self.refresh_support(cx);
            }
            let scripts = setup.progress.borrow().scripts && self.support_error().is_none();
            let finished = SkuaFinished {
                support,
                collection,
                scripts,
            };
            let notice = match self.skua_dialog.take() {
                Some(SkuaDialog::Active(owner, request)) if !owner.is_upgradable() => {
                    request.borrow().clone()
                }
                Some(SkuaDialog::Cancelled(target)) => finished
                    .result(target)
                    .filter(|result| result.is_ok())
                    .cloned(),
                _ => None,
            };
            if let Some(result) = notice {
                self.skua_notice = Some((result, scripts));
            }
            cx.emit(finished);
        }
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
        if store.kind() == Kind::Skua {
            if dir != skua::FOLDER {
                return Task::ready(Err(NOT_INSTALLED.into()));
            }
            if matches!(self.activity, Some(Activity::Updating(_))) {
                return Task::ready(Err(BUSY.into()));
            }
            let Some(setup) = self.setup(cx) else {
                return Task::ready(Err(BUSY.into()));
            };
            let demand = setup.update.subscribe();
            cx.spawn(async move |this, cx| {
                setup.update.closed().await;
                let _ = this.update(cx, |this, cx| {
                    if this
                        .skua_install
                        .as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &setup))
                    {
                        cx.notify();
                    }
                });
            })
            .detach();
            let (result, done) = oneshot::channel();
            self.skua_update = Some(ScriptUpdate {
                overwrite_edits,
                result,
            });
            self.activity = Some(Activity::Updating(root));
            cx.notify();
            return cx.spawn(async move |_, _| {
                let _demand = demand;
                done.await.unwrap_or_else(|_| Err("Cancelled.".into()))
            });
        }
        let work = self.start(Activity::Updating(root.clone()), cx, async move |github| {
            service::update_components(&github, &store, &dir, overwrite_edits, None).await
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| this.record_update(root, &result, cx));
            result?.result()
        })
    }

    fn record_update(
        &mut self,
        root: PathBuf,
        result: &Result<service::Update, String>,
        cx: &mut Context<Self>,
    ) {
        if let Ok(update) = result
            && let Some(Err(error)) = &update.support
        {
            self.support_error = Some(error.clone());
        }
        let scripts = result.as_ref().and_then(|update| update.scripts.as_ref());
        let status = match scripts {
            Ok(Updated::Edited(_)) => return,
            Ok(Updated::Replaced) if root == self.skua_scripts() => {
                cx.emit(SkuaChanged);
                Status::Current
            }
            Ok(Updated::Replaced | Updated::Current) => Status::Current,
            Err(message) => Status::Failed(message.clone()),
        };
        self.status.insert(root, status);
        cx.notify();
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
                if root == this.skua_scripts() {
                    this.support_error = None;
                }
                this.status.remove(&root);
                crate::script_inputs::uninstalled(&canonical, cx);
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
        if self.activity.is_some() {
            return Task::ready(Err(E::from(BUSY.to_owned())));
        }
        self.activity = Some(activity);
        cx.notify();
        let token = self.token.clone();
        let api = self.api.clone();
        let (mut finish, done) = oneshot::channel();
        let work = cx.background_spawn(async move {
            let result = download(api, token, |github| async {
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
    api: String,
    token: Option<String>,
    work: impl FnOnce(GitHub) -> Fut,
) -> Result<T, E> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| E::from(format!("Couldn't start the download: {error}.")))?;
    let result = runtime.block_on(async {
        let github = GitHub::at(&api, token).map_err(|error| E::from(format!("{error}.")))?;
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
        let packages =
            cx.new(|_| Packages::new(fake.url(), store.clone(), skua, root.join("token"), None));
        cx.update(|cx| {
            crate::settings::init(root.join("settings.json"), |_| {}, cx);
            cx.set_global(Shared(packages.clone()));
            start(cx);
        });
        let early = packages
            .update(cx, |packages, cx| {
                packages.install_link("github.com/o/r", "", cx)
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
            let packages = cx
                .new(|_| Packages::new(fake.url(), store.clone(), skua, root.join("token"), None));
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
        let packages =
            cx.new(|_| Packages::new(fake.url(), store.clone(), skua, root.join("token"), None));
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
        let packages = cx.new(|_| Packages::new(fake.url(), store, skua, root.join("token"), None));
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
        let packages =
            cx.new(|_| Packages::new(fake.url(), store.clone(), skua, root.join("token"), None));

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
