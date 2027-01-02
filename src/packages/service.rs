use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{
    Collection, Kind, Manifest, ManifestError, PackagePath, Plain,
    archive::{self, ArchiveError, Limits},
    github::{Auth, GitHub, GitHubError, Head, Locator},
    store::{Directory, Edits, PackageStore, Receipt, ReplaceError, Staged, StoreError},
};

pub(crate) const LIMITS: Limits = Limits {
    download: 25_000_000,
    unpacked: 100_000_000,
    file: 10_000_000,
    files: 10_000,
};
const SKUA_LIMITS: Limits = Limits {
    file: 32_000_000,
    ..LIMITS
};
const MANIFEST_LIMIT: u64 = 256 * 1024;
const NOT_A_COLLECTION: &str = "Mira doesn't manage this Skua folder.";
const NO_SCRIPTS: &str = "This package doesn't contain any runnable scripts.";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Failure {
    #[error("Installation cancelled.")]
    Cancelled,
    #[error("This package is already installed.")]
    AlreadyInstalled { root: PathBuf, name: String },
    #[error("{0}")]
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    pub(crate) root: PathBuf,
    pub(crate) name: String,
    pub(crate) repository: u64,
    pub(crate) path: PackagePath,
}

fn verify_collection(store: &PackageStore, expected: &Receipt) -> Result<(), String> {
    if store.kind() != Kind::Skua {
        return Ok(());
    }
    let collection = Collection::of(expected).ok_or(NOT_A_COLLECTION)?;
    let root = store.package(collection.folder);
    if collection.receipt(store)?.as_ref() != Some(expected) {
        return Err(format!(
            "The {} installation at {} changed. Try again.",
            collection.name,
            root.display()
        ));
    }
    validate_collection(collection, &root, &expected.files).map_err(|error| {
        tracing::warn!(%error, path = %root.display(), "an installed package failed validation");
        error.to_string()
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PackageUpdated {
    Current,
    Edited(Edits),
    Replaced,
}

pub(crate) async fn install(
    github: &GitHub,
    store: &PackageStore,
    locator: &Locator,
) -> Result<Installed, Failure> {
    let collection = match store.kind() {
        Kind::Mira => None,
        Kind::Skua => {
            let collection = Collection::at(locator).ok_or_else(|| NOT_A_COLLECTION.to_owned())?;
            if let Some(receipt) = collection.receipt(store)? {
                verify_collection(store, &receipt)?;
                return Err(Failure::AlreadyInstalled {
                    root: store.package(collection.folder),
                    name: collection.name.into(),
                });
            }
            if let Some(needed) = collection.needs
                && needed.receipt(store)?.is_none()
            {
                return Err(Failure::Other(format!(
                    "{} needs the {needed} package. Install {needed} first.",
                    collection.name,
                    needed = needed.name,
                )));
            }
            Some(collection)
        }
    };
    let label = format!("{}/{}", locator.owner, locator.repo);
    let repository = github
        .repository(&locator.owner, &locator.repo)
        .await
        .map_err(|error| explain(error, github, &label))?;
    let receipts: Vec<(String, Receipt)> = match store.kind() {
        Kind::Mira => store
            .receipts()
            .into_iter()
            .filter(|(_, receipt)| receipt.repository == repository.id)
            .collect(),
        Kind::Skua => Vec::new(),
    };
    let already = |(dir, receipt): &(String, Receipt)| {
        let root = store.package(dir);
        let name = fs::read(root.join("package.json"))
            .ok()
            .and_then(|bytes| Manifest::parse(&bytes).ok())
            .map_or_else(|| receipt.repo.clone(), |manifest| manifest.name);
        Failure::AlreadyInstalled { root, name }
    };
    let source = Source {
        owner: repository.owner,
        repo: repository.name,
        branch: locator.branch.clone().unwrap_or(repository.default_branch),
        path: locator.path.clone(),
    };
    if let Some(collection) = collection
        && (repository.id == 0
            || !collection.repository(&source.owner, &source.repo)
            || locator.branch.is_none())
    {
        return Err(Failure::Other(format!(
            "GitHub didn’t return the {} script repository.",
            collection.name
        )));
    }
    let linked = tree_path(&source.branch, &source.path);
    if let Some(same) = receipts
        .iter()
        .find(|(_, receipt)| tree_path(&receipt.branch, &receipt.path) == linked)
    {
        return Err(already(same));
    }
    let (source, head) = locate(github, source).await?;
    if let Some(same) = receipts
        .iter()
        .find(|(_, receipt)| receipt.path == source.path)
    {
        return Err(already(same));
    }
    let (staged, files, name) = fetch(github, store, collection, &source, &head).await?;
    let dir = match collection {
        None => match source.path.split_last() {
            Some((_, last)) => format!("{}-{}-{last}", source.owner, source.repo),
            None => format!("{}-{}", source.owner, source.repo),
        },
        Some(collection) => {
            super::dotnet::install_for_skua().await?;
            collection.folder.to_owned()
        }
    };
    let receipt = Receipt {
        repository: repository.id,
        owner: source.owner,
        repo: source.repo,
        path: source.path,
        branch: source.branch,
        commit: head.commit,
        tree: head.tree,
        files,
    };
    let root = store
        .publish(staged, &dir, &receipt)
        .map_err(|error| match error {
            StoreError::Exists(dir) => Failure::Other(format!(
                "A folder named {dir} is already in your packages folder."
            )),
            StoreError::Io(error) => Failure::Other(file_error("install it", error)),
        })?;
    verify_collection(store, &receipt)?;
    Ok(Installed {
        root,
        name,
        repository: receipt.repository,
        path: receipt.path,
    })
}

pub(crate) async fn check(
    github: &GitHub,
    store: &PackageStore,
    receipt: &Receipt,
) -> Result<Option<Head>, String> {
    let head = latest(github, store, receipt).await?.map(|(_, head)| head);
    if head.is_none() {
        verify_collection(store, receipt)?;
    }
    Ok(head)
}

async fn latest(
    github: &GitHub,
    store: &PackageStore,
    receipt: &Receipt,
) -> Result<Option<(Source, Head)>, String> {
    let repository = github
        .repository_by_id(receipt.repository)
        .await
        .map_err(|error| {
            explain(
                error,
                github,
                &format!("{}/{}", receipt.owner, receipt.repo),
            )
        })?;
    if store.kind() == Kind::Skua {
        let collection = Collection::of(receipt).ok_or(NOT_A_COLLECTION)?;
        if repository.id != receipt.repository
            || !collection.repository(&repository.owner, &repository.name)
        {
            return Err(format!(
                "GitHub didn’t return the installed {} repository.",
                collection.name
            ));
        }
    }
    let source = Source {
        owner: repository.owner,
        repo: repository.name,
        branch: receipt.branch.clone(),
        path: receipt.path.clone(),
    };
    let head = head(github, &source)
        .await
        .map_err(|error| unavailable(error, github, &source))?;
    Ok((head.tree != receipt.tree).then_some((source, head)))
}

pub(super) async fn update(
    github: &GitHub,
    store: &PackageStore,
    dir: &str,
    overwrite_edits: bool,
) -> Result<PackageUpdated, String> {
    let collection = match store.kind() {
        Kind::Mira => None,
        Kind::Skua => Some(Collection::in_folder(dir).ok_or(NOT_A_COLLECTION)?),
    };
    let package = store.package(dir);
    let original = Directory::open(&package).map_err(|e| e.to_string())?;
    let receipt = match collection {
        Some(collection) => collection.receipt(store)?,
        None => Receipt::read(&package)?,
    }
    .ok_or("This package wasn't installed from GitHub, so Mira can't update it.")?;
    let Some((source, head)) = latest(github, store, &receipt).await? else {
        original.check(&package).map_err(|e| e.to_string())?;
        verify_collection(store, &receipt)?;
        return Ok(PackageUpdated::Current);
    };
    let (staged, files, _) = fetch(github, store, collection, &source, &head)
        .await
        .map_err(|failure| failure.to_string())?;
    let next = Receipt {
        owner: source.owner,
        repo: source.repo,
        commit: head.commit,
        tree: head.tree,
        files,
        repository: receipt.repository,
        branch: receipt.branch.clone(),
        path: receipt.path.clone(),
    };
    match store.replace(staged, dir, original, &receipt, &next, overwrite_edits) {
        Ok(()) => {
            verify_collection(store, &next)?;
            Ok(PackageUpdated::Replaced)
        }
        Err(ReplaceError::Edited(edits)) => Ok(PackageUpdated::Edited(edits)),
        Err(ReplaceError::Io(error)) => Err(file_error("update it", error)),
    }
}

struct Source {
    owner: String,
    repo: String,
    branch: String,
    path: PackagePath,
}

impl Source {
    fn label(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

fn tree_path(branch: &str, path: &PackagePath) -> String {
    if path.is_root() {
        branch.to_owned()
    } else {
        format!("{branch}/{path}")
    }
}

async fn head(github: &GitHub, source: &Source) -> Result<Head, GitHubError> {
    github
        .head(&source.owner, &source.repo, &source.branch, &source.path)
        .await
}

fn unavailable(error: GitHubError, github: &GitHub, source: &Source) -> String {
    let label = source.label();
    match error {
        GitHubError::NoBranch => format!(
            "{label} doesn't have a \"{}\" branch. Check the link and try again.",
            source.branch
        ),
        GitHubError::NoFolder => {
            format!(
                "{label} doesn't have a \"{}\" folder on branch \"{}\". Check the link and try again.",
                source.path, source.branch
            )
        }
        error => explain(error, github, &label),
    }
}

// A GitHub tree link doesn't mark where a branch name containing slashes ends and the folder begins.
async fn locate(github: &GitHub, mut source: Source) -> Result<(Source, Head), String> {
    let named = source.branch.clone();
    loop {
        match head(github, &source).await {
            Ok(head) => return Ok((source, head)),
            Err(GitHubError::NoBranch) => match source.path.split_first() {
                Some((first, rest)) => {
                    source.branch = format!("{}/{first}", source.branch);
                    source.path = rest;
                }
                None if source.branch == named => {
                    return Err(unavailable(GitHubError::NoBranch, github, &source));
                }
                None => {
                    return Err(format!(
                        "{} doesn't have a branch matching \"{}\". Check the link and try again.",
                        source.label(),
                        source.branch
                    ));
                }
            },
            Err(error) => return Err(unavailable(error, github, &source)),
        }
    }
}

enum Contents<'a> {
    Package((Vec<u8>, Manifest)),
    Collection(&'a Collection),
}

async fn fetch(
    github: &GitHub,
    store: &PackageStore,
    collection: Option<&Collection>,
    source: &Source,
    head: &Head,
) -> Result<(Staged, archive::Files, String), Failure> {
    let label = source.label();
    let (contents, limits) = match collection {
        None => (
            Contents::Package(manifest(github, source, head).await?),
            LIMITS,
        ),
        Some(collection) => (Contents::Collection(collection), SKUA_LIMITS),
    };
    let staged = store
        .stage()
        .map_err(|error| Failure::Other(file_error("prepare the download", error)))?;
    let download = staged.file("download.zip");
    github
        .download(
            &source.owner,
            &source.repo,
            &head.commit,
            &download,
            limits.download,
        )
        .await
        .map_err(|error| match error {
            GitHubError::TooLarge(limit) => format!(
                "{label} is larger than the {} MB package limit.",
                limit / 1_000_000
            ),
            error => explain(error, github, &label),
        })?;
    let files =
        archive::extract(&download, &source.path, &staged.unpacked(), limits).map_err(|error| {
            tracing::warn!(?error, "couldn't unpack a package download");
            Failure::Other(match error {
                ArchiveError::Reserved => format!("Couldn't install it: {error}."),
                error => error.to_string(),
            })
        })?;
    tokio::task::yield_now().await;
    let unpacked = staged.unpacked();
    let name = match contents {
        Contents::Package((manifest, parsed)) => {
            if fs::read(unpacked.join("package.json")).ok().as_deref() != Some(&manifest[..]) {
                return Err(Failure::Other(
                    "The download didn't match what GitHub reported. Try again.".into(),
                ));
            }
            if !has_scripts(&unpacked.join("scripts")) {
                return Err(Failure::Other(NO_SCRIPTS.into()));
            }
            parsed.name
        }
        Contents::Collection(collection) => {
            validate_collection(collection, &unpacked, &files)?;
            collection.name.to_owned()
        }
    };
    Ok((staged, files, name))
}

fn validate_collection(
    collection: &Collection,
    root: &Path,
    files: &archive::Files,
) -> Result<(), Failure> {
    let usable = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
            && fs::File::open(path).is_ok()
    };
    let required = |name: &str| {
        files.contains_key(&PackagePath::parse(name).unwrap()) && usable(&root.join(name))
    };
    if let Some(missing) = collection.required().iter().find(|name| !required(name)) {
        tracing::warn!(%missing, "a package file is missing, empty or unreadable");
        return Err(Failure::Other(
            "This package is missing required files. Reinstall it or check the folder.".into(),
        ));
    }
    if !collection.index().is_none_or(required)
        || !collection.listed(root).is_ok_and(|scripts| {
            scripts.iter().any(|script| {
                let file = root.join(script.path.as_str());
                file.ancestors()
                    .skip(1)
                    .take_while(|dir| *dir != root)
                    .all(|dir| !dir.is_symlink())
                    && usable(&file)
            })
        })
    {
        return Err(Failure::Other(match collection.index() {
            Some(index) => {
                format!("Mira needs a readable {index} that lists at least one usable C# script.")
            }
            None => "This Skua folder has no runnable C# scripts.".into(),
        }));
    }
    Ok(())
}

async fn manifest(
    github: &GitHub,
    source: &Source,
    head: &Head,
) -> Result<(Vec<u8>, Manifest), Failure> {
    let label = source.label();
    let manifest_path = source
        .path
        .join("package.json")
        .expect("package.json is a safe segment");
    let manifest = match github
        .file(
            &source.owner,
            &source.repo,
            &head.commit,
            &manifest_path,
            MANIFEST_LIMIT,
        )
        .await
    {
        Ok(manifest) => manifest,
        Err(GitHubError::NotFound) => {
            return Err(Failure::Other(
                "This isn't a Mira script package. It has no package.json.".into(),
            ));
        }
        Err(error) => return Err(Failure::Other(explain(error, github, &label))),
    };
    let parsed = Manifest::parse(&manifest).map_err(|error| {
        if let ManifestError::Unreadable(cause) = &error {
            tracing::warn!(%cause, "couldn't parse a package manifest");
        }
        Failure::Other(error.to_string())
    })?;
    Ok((manifest, parsed))
}

fn has_scripts(dir: &Path) -> bool {
    let Ok(items) = fs::read_dir(dir) else {
        return false;
    };
    items.flatten().any(|item| {
        let name = item.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            return false;
        }
        match item.file_type() {
            Ok(kind) if kind.is_dir() => has_scripts(&item.path()),
            Ok(_) => super::runnable(&name),
            Err(_) => false,
        }
    })
}

pub(super) fn file_error(action: &str, error: io::Error) -> String {
    if let Some(Plain(message)) = error.get_ref().and_then(|inner| inner.downcast_ref()) {
        return (*message).into();
    }
    format!(
        "Couldn't {action}: {}.",
        error.to_string().trim_end_matches('.')
    )
}

fn explain(error: GitHubError, github: &GitHub, label: &str) -> String {
    match error {
        GitHubError::NotFound | GitHubError::NoBranch | GitHubError::NoFolder => {
            match github.auth() {
                Auth::Anonymous => format!(
                    "Couldn't find {label}. If it's private, add a GitHub token in Settings."
                ),
                Auth::Token => format!(
                    "Couldn't find {label}. Check the link and make sure your GitHub token has access."
                ),
                Auth::Rejected => format!(
                    "Couldn't find {label}. Your GitHub token expired or was revoked, so Mira can only see public repositories. Update it in Settings."
                ),
            }
        }
        GitHubError::RateLimited { retry_at } => {
            let wait = retry_at
                .duration_since(SystemTime::now())
                .unwrap_or_default();
            let minutes = wait.as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            match github.auth() {
                Auth::Rejected => format!(
                    "GitHub's rate limit was reached because your token expired or was revoked. Update your token in Settings, or try again in {minutes} {unit}."
                ),
                Auth::Anonymous | Auth::Token => {
                    format!("GitHub's rate limit was reached. Try again in {minutes} {unit}.")
                }
            }
        }
        GitHubError::Status(_) => {
            format!("GitHub returned an error while loading {label}. Try again.")
        }
        GitHubError::TooLarge(limit) => {
            tracing::warn!(%label, limit, "a GitHub response was too large");
            GitHubError::Unexpected.to_string()
        }
        error @ (GitHubError::TimedOut
        | GitHubError::Unreachable
        | GitHubError::SaveFailed(_)
        | GitHubError::Unexpected) => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{
        packages::{
            RECEIPT, SKUA,
            archive::tests::{Item, write_zip},
            fake::{Fake, Reply},
            store::tests::Bin,
        },
        test_support::scratch,
    };

    const FIRST: (&str, &str) = (
        "1111111111111111111111111111111111111111",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    const SECOND: (&str, &str) = (
        "2222222222222222222222222222222222222222",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    );
    const NO_LIST: &str =
        "Mira needs a readable scripts.json that lists at least one usable C# script.";
    const MANIFEST: &str = r#"{"name":"Dailies","mira":{}}"#;

    struct World {
        root: PathBuf,
        fake: Fake,
        bin: Bin,
        store: PackageStore,
    }

    impl World {
        fn new() -> Self {
            Self::of(Kind::Mira)
        }

        fn of(kind: Kind) -> Self {
            let root = scratch("service");
            let (bin, trash) = Bin::new(&root);
            let store = PackageStore::new(root.join("packages"), trash, kind);
            let fake = Fake::start();
            let repository =
                r#"{"id":42,"name":"r","owner":{"login":"o"},"default_branch":"main"}"#;
            fake.route("/repos/o/r", Reply::json(repository));
            fake.route("/repositories/42", Reply::json(repository));
            Self {
                root,
                fake,
                bin,
                store,
            }
        }

        fn github(&self, token: Option<&str>) -> GitHub {
            GitHub::at(&self.fake.url(), token.map(Into::into)).unwrap()
        }

        fn serve(&self, release: (&str, &str), manifest: Option<&str>, files: &[(&str, &str)]) {
            self.serve_at("r", release, manifest, files);
        }

        fn serve_at(
            &self,
            repo: &str,
            (commit, tree): (&str, &str),
            manifest: Option<&str>,
            files: &[(&str, &str)],
        ) {
            self.fake.route(
                &format!("/repos/o/{repo}/contents/pkgs?ref={commit}"),
                Reply::json(format!(
                    r#"[{{"name":"dailies","type":"dir","sha":"{tree}"}}]"#
                )),
            );
            if let Some(manifest) = manifest {
                self.fake.route(
                    &format!("/repos/o/{repo}/contents/pkgs/dailies/package.json?ref={commit}"),
                    Reply::bytes(manifest.as_bytes().to_vec()),
                );
            }
            let paths: Vec<String> = files
                .iter()
                .map(|(path, _)| format!("pkgs/dailies/{path}"))
                .collect();
            let mut entries = vec![("README.md", "repo")];
            for (path, (_, text)) in paths.iter().zip(files) {
                entries.push((path, text));
            }
            self.serve_root_at(&format!("o/{repo}"), "main", (commit, tree), &entries);
        }

        fn serve_root(&self, release: (&str, &str), files: &[(&str, &str)]) {
            self.serve_root_at("auqw/Scripts", "Skua", release, files);
        }

        fn serve_root_at(
            &self,
            repo: &str,
            branch: &str,
            (commit, _): (&str, &str),
            files: &[(&str, &str)],
        ) {
            self.fake.route(
                &format!("/repos/{repo}/branches/{branch}"),
                Reply::json(format!(
                    r#"{{"commit":{{"sha":"{commit}","commit":{{"tree":{{"sha":"{commit}"}}}}}}}}"#
                )),
            );
            let top = format!("o-r-{}", &commit[..7]);
            let names: Vec<String> = files
                .iter()
                .map(|(path, _)| format!("{top}/{path}"))
                .collect();
            let items: Vec<Item> = files
                .iter()
                .zip(&names)
                .map(|((_, text), name)| Item::File(name, text.as_bytes()))
                .collect();
            let zip = self.root.join(format!("{commit}.zip"));
            write_zip(&zip, &items);
            self.fake.route(
                &format!("/repos/{repo}/zipball/{commit}"),
                Reply::bytes(fs::read(&zip).unwrap()),
            );
        }

        fn packages(&self) -> Vec<String> {
            let Ok(items) = fs::read_dir(self.store.root()) else {
                return Vec::new();
            };
            let mut names: Vec<String> = items
                .flatten()
                .map(|item| item.file_name().to_string_lossy().into_owned())
                .filter(|name| name != ".staging")
                .collect();
            names.sort();
            names
        }

        fn downloads(&self) -> usize {
            self.fake
                .requests()
                .iter()
                .filter(|request| request.contains("/zipball/"))
                .count()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    type Case = (
        Option<&'static str>,
        &'static [(&'static str, &'static str)],
        &'static str,
    );

    fn dailies() -> Locator {
        Locator::parse("github.com/o/r/tree/main/pkgs/dailies").unwrap()
    }

    #[tokio::test]
    async fn a_package_folder_installs_once_with_its_receipt() {
        let world = World::new();
        world.serve(
            FIRST,
            Some(MANIFEST),
            &[("package.json", MANIFEST), ("scripts/spin.ts", "spin")],
        );
        let github = world.github(None);
        assert_eq!(
            install(&github, &world.store, &dailies()).await,
            Ok(Installed {
                root: world.store.package("o-r-dailies"),
                name: "Dailies".into(),
                repository: 42,
                path: dailies().path,
            })
        );
        let installed = world.store.package("o-r-dailies");
        assert_eq!(
            fs::read_to_string(installed.join("scripts/spin.ts")).unwrap(),
            "spin"
        );
        assert!(!installed.join("README.md").exists());
        let receipt = Receipt::read(&installed).unwrap().unwrap();
        assert_eq!(
            (
                receipt.repository,
                receipt.branch.as_str(),
                receipt.path.as_str()
            ),
            (42, "main", "pkgs/dailies")
        );
        assert_eq!((receipt.commit.as_str(), receipt.tree.as_str()), FIRST);
        assert_eq!(receipt.files.len(), 2);

        assert_eq!(
            install(&github, &world.store, &dailies()).await,
            Err(Failure::AlreadyInstalled {
                root: world.store.package("o-r-dailies"),
                name: "Dailies".into(),
            })
        );
        assert_eq!(world.packages(), ["o-r-dailies"]);
        assert_eq!(world.downloads(), 1);
    }

    #[tokio::test]
    async fn repositories_that_arent_usable_packages_are_refused_before_anything_is_kept() {
        let cases: [Case; 5] = [
            (
                Some(r#"{"name":"left-pad"}"#),
                &[],
                "This repository isn't a Mira package.",
            ),
            (
                None,
                &[],
                "This isn't a Mira script package. It has no package.json.",
            ),
            (
                Some(r#"{"name":"x","mira":{"requires":"999.0.0"}}"#),
                &[],
                "This package requires Mira 999.0.0 or newer. Update Mira to install it.",
            ),
            (
                Some(MANIFEST),
                &[("package.json", MANIFEST), ("lib/a.ts", "a")],
                NO_SCRIPTS,
            ),
            (
                Some(MANIFEST),
                &[
                    ("package.json", "{\"changed\":true}"),
                    ("scripts/a.ts", "a"),
                ],
                "The download didn't match what GitHub reported. Try again.",
            ),
        ];
        for (manifest, files, message) in cases {
            let world = World::new();
            world.serve(FIRST, manifest, files);
            let failure = install(&world.github(None), &world.store, &dailies()).await;
            assert_eq!(failure, Err(Failure::Other(message.into())));
            assert!(world.packages().is_empty(), "{message}");
            assert_eq!(
                world.downloads(),
                usize::from(!files.is_empty()),
                "{message}"
            );
            assert!(
                fs::read_dir(world.store.root().join(".staging"))
                    .map(|mut items| items.next().is_none())
                    .unwrap_or(true)
            );
        }

        let world = World::new();
        let missing = Locator::parse("github.com/o/private").unwrap();
        assert_eq!(
            install(&world.github(None), &world.store, &missing).await,
            Err(Failure::Other(
                "Couldn't find o/private. If it's private, add a GitHub token in Settings.".into()
            ))
        );
        assert_eq!(
            install(&world.github(Some("t")), &world.store, &missing).await,
            Err(Failure::Other(
                "Couldn't find o/private. Check the link and make sure your GitHub token has access."
                    .into()
            ))
        );
        world.fake.reject("revoked");
        assert_eq!(
            install(&world.github(Some("revoked")), &world.store, &missing).await,
            Err(Failure::Other(
                "Couldn't find o/private. Your GitHub token expired or was revoked, so Mira can only see public repositories. Update it in Settings."
                    .into()
            ))
        );
        world.fake.route(
            "/repos/o/limited",
            Reply::status(403)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "0"),
        );
        let limited = Locator::parse("github.com/o/limited").unwrap();
        assert_eq!(
            install(&world.github(Some("revoked")), &world.store, &limited).await,
            Err(Failure::Other(
                "GitHub's rate limit was reached because your token expired or was revoked. Update your token in Settings, or try again in 1 minute."
                    .into()
            ))
        );
        for (link, problem) in [
            (
                "github.com/o/r/tree/gone",
                "o/r doesn't have a \"gone\" branch. Check the link and try again.",
            ),
            (
                "github.com/o/r/tree/gone/pkgs/dailies",
                "o/r doesn't have a branch matching \"gone/pkgs/dailies\". Check the link and try again.",
            ),
        ] {
            let branch = Locator::parse(link).unwrap();
            assert_eq!(
                install(&world.github(None), &world.store, &branch).await,
                Err(Failure::Other(problem.into())),
                "{link}"
            );
        }
    }

    fn branch_lookups(world: &World) -> Vec<String> {
        world
            .fake
            .requests()
            .iter()
            .filter_map(|request| request.split(' ').nth(1))
            .filter(|target| target.contains("/branches/"))
            .map(str::to_owned)
            .collect()
    }

    #[tokio::test]
    async fn a_link_to_a_branch_with_slashes_in_its_name_installs_from_that_branch() {
        let tip = || {
            Reply::json(format!(
                r#"{{"commit":{{"sha":"{0}","commit":{{"tree":{{"sha":"{0}"}}}}}}}}"#,
                FIRST.0
            ))
        };
        let files = [("package.json", MANIFEST), ("scripts/spin.ts", "spin")];

        let world = World::new();
        world.serve(FIRST, Some(MANIFEST), &files);
        world.fake.route("/repos/o/r/branches/feat/x", tip());
        let github = world.github(None);
        let link = Locator::parse("github.com/o/r/tree/feat/x/pkgs/dailies").unwrap();
        install(&github, &world.store, &link).await.unwrap();
        let installed = world.store.package("o-r-dailies");
        let receipt = Receipt::read(&installed).unwrap().unwrap();
        assert_eq!(
            (receipt.branch.as_str(), receipt.path.as_str()),
            ("feat/x", "pkgs/dailies")
        );
        let lookups = ["/repos/o/r/branches/feat", "/repos/o/r/branches/feat/x"];
        assert_eq!(branch_lookups(&world), lookups);

        world
            .fake
            .route("/repos/o/r/branches/feat/x", Reply::status(404));
        assert_eq!(
            install(&github, &world.store, &link).await,
            Err(Failure::AlreadyInstalled {
                root: installed.clone(),
                name: "Dailies".into(),
            })
        );
        assert_eq!(branch_lookups(&world), lookups);

        let other = Locator::parse("github.com/o/r/tree/main/pkgs/dailies").unwrap();
        assert_eq!(
            install(&github, &world.store, &other).await,
            Err(Failure::AlreadyInstalled {
                root: installed,
                name: "Dailies".into(),
            })
        );

        let world = World::new();
        world.serve_root_at("o/r", "feat/x", FIRST, &files);
        world.fake.route(
            &format!("/repos/o/r/contents/package.json?ref={}", FIRST.0),
            Reply::bytes(MANIFEST.into()),
        );
        let link = Locator::parse("github.com/o/r/tree/feat/x").unwrap();
        assert_eq!(
            install(&world.github(None), &world.store, &link).await,
            Ok(Installed {
                root: world.store.package("o-r"),
                name: "Dailies".into(),
                repository: 42,
                path: PackagePath::default(),
            })
        );
        let receipt = Receipt::read(&world.store.package("o-r")).unwrap().unwrap();
        assert_eq!(
            (receipt.branch.as_str(), receipt.path.as_str()),
            ("feat/x", "")
        );
    }

    #[tokio::test]
    async fn updates_follow_the_installed_repository_not_its_old_name() {
        let world = World::new();
        world.serve(
            FIRST,
            Some(MANIFEST),
            &[("package.json", MANIFEST), ("scripts/spin.ts", "spin")],
        );
        let github = world.github(None);
        install(&github, &world.store, &dailies()).await.unwrap();
        let dir = "o-r-dailies";

        world.fake.route(
            "/repositories/42",
            Reply::json(
                r#"{"id":42,"name":"renamed","owner":{"login":"o"},"default_branch":"main"}"#,
            ),
        );
        world.serve_at(
            "renamed",
            SECOND,
            Some(MANIFEST),
            &[("package.json", MANIFEST), ("scripts/spin.ts", "spin v2")],
        );
        world.serve(
            (
                "3333333333333333333333333333333333333333",
                "cccccccccccccccccccccccccccccccccccccccc",
            ),
            Some(MANIFEST),
            &[
                ("package.json", MANIFEST),
                ("scripts/spin.ts", "someone else's script"),
            ],
        );
        assert_eq!(
            update(&github, &world.store, dir, false).await,
            Ok(PackageUpdated::Replaced)
        );
        let installed = world.store.package(dir);
        assert_eq!(
            fs::read_to_string(installed.join("scripts/spin.ts")).unwrap(),
            "spin v2"
        );
        let receipt = Receipt::read(&installed).unwrap().unwrap();
        assert_eq!((receipt.repository, receipt.repo.as_str()), (42, "renamed"));
    }

    #[tokio::test]
    async fn an_update_waits_for_new_files_and_asks_before_replacing_edits() {
        let world = World::new();
        world.serve(
            FIRST,
            Some(MANIFEST),
            &[("package.json", MANIFEST), ("scripts/spin.ts", "spin")],
        );
        let github = world.github(None);
        install(&github, &world.store, &dailies()).await.unwrap();
        let dir = "o-r-dailies";
        let installed = world.store.package(dir);
        let receipt = || Receipt::read(&installed).unwrap().unwrap();
        assert_eq!(check(&github, &world.store, &receipt()).await, Ok(None));
        assert_eq!(
            update(&github, &world.store, dir, false).await,
            Ok(PackageUpdated::Current)
        );

        world.serve(
            SECOND,
            Some(MANIFEST),
            &[("package.json", MANIFEST), ("scripts/spin.ts", "spin v2")],
        );
        let available = check(&github, &world.store, &receipt())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(available.tree.as_str(), SECOND.1);

        fs::write(installed.join("scripts/spin.ts"), "my tweak").unwrap();
        let Ok(PackageUpdated::Edited(edits)) = update(&github, &world.store, dir, false).await
        else {
            panic!("an edited package should ask first");
        };
        assert_eq!(
            edits.changed,
            [PackagePath::parse("scripts/spin.ts").unwrap()]
        );
        assert_eq!(
            fs::read_to_string(installed.join("scripts/spin.ts")).unwrap(),
            "my tweak"
        );

        assert_eq!(
            update(&github, &world.store, dir, true).await,
            Ok(PackageUpdated::Replaced)
        );
        assert_eq!(
            fs::read_to_string(installed.join("scripts/spin.ts")).unwrap(),
            "spin v2"
        );
        assert_eq!((receipt().commit.as_str(), receipt().tree.as_str()), SECOND);
        assert!(world.bin.contents().contains(&b"my tweak".to_vec()));
        assert_eq!(check(&github, &world.store, &receipt()).await, Ok(None));
        assert!(installed.join(RECEIPT).exists());

        world
            .fake
            .route("/repos/o/r/branches/main", Reply::status(404));
        assert_eq!(
            check(&github, &world.store, &receipt()).await,
            Err("o/r doesn't have a \"main\" branch. Check the link and try again.".into())
        );
    }

    #[tokio::test]
    async fn skua_scripts_install_without_a_manifest_and_tolerate_the_quest_cache() {
        let world = World::of(Kind::Skua);
        let root = SKUA.locator();
        let repo = r#"{"id":42,"name":"Scripts","owner":{"login":"auqw"},"default_branch":"main"}"#;
        world.fake.route("/repos/auqw/Scripts", Reply::json(repo));
        world.fake.route("/repositories/42", Reply::json(repo));
        world.serve_root(FIRST, &[("Story/Intro.cs", "class Intro {}")]);
        let github = world.github(None);
        assert_eq!(
            install(&github, &world.store, &root).await,
            Err(Failure::Other(
                "This package is missing required files. Reinstall it or check the folder.".into()
            ))
        );
        assert!(world.packages().is_empty());

        world.serve_root(
            FIRST,
            &[
                ("CoreBots.cs", "class CoreBots {}"),
                ("Story/Intro.cs", "class Intro {}"),
            ],
        );
        assert_eq!(
            install(&github, &world.store, &root).await,
            Err(Failure::Other(NO_LIST.into()))
        );
        assert!(world.packages().is_empty());

        let wrong_case = [
            ("corebots.cs", "class CoreBots { }"),
            ("scripts.json", r#"[{"name":"Intro","path":"Intro.cs"}]"#),
            ("Intro.cs", "class Intro {}"),
        ];
        world.serve_root(FIRST, &wrong_case);
        assert_eq!(
            install(&github, &world.store, &root).await,
            Err(Failure::Other(
                "This package is missing required files. Reinstall it or check the folder.".into()
            ))
        );
        assert!(world.packages().is_empty());

        world.serve_root(
            FIRST,
            &[
                ("CoreBots.cs", "class CoreBots {}"),
                ("QuestData.json", "[]"),
                (
                    "scripts.json",
                    r#"[{"name":"Intro","path":"Story/Intro.cs"}]"#,
                ),
                ("Story/Intro.cs", "class Intro {}"),
            ],
        );
        let Installed {
            root: installed,
            name,
            ..
        } = install(&github, &world.store, &root).await.unwrap();
        assert_eq!(installed, world.store.package("Scripts"));
        assert_eq!(name, "Skua");
        assert_eq!(
            fs::read_to_string(installed.join("Story/Intro.cs")).unwrap(),
            "class Intro {}"
        );

        let receipt = fs::read(installed.join(RECEIPT)).unwrap();
        world.serve_root(
            SECOND,
            &[
                ("CoreBots.cs", "class CoreBots { }"),
                ("README.md", "Skua scripts"),
                ("scripts.json", r#"[{"name":"Read me","path":"README.md"}]"#),
                ("Story/Intro.cs", "class Intro {}"),
            ],
        );
        assert_eq!(
            update(&github, &world.store, "Scripts", false).await,
            Err(NO_LIST.into())
        );
        assert_eq!(fs::read(installed.join(RECEIPT)).unwrap(), receipt);
        assert_eq!(
            fs::read_to_string(installed.join("CoreBots.cs")).unwrap(),
            "class CoreBots {}"
        );

        world.serve_root(
            SECOND,
            &[
                ("CoreBots.cs", "class CoreBots { }"),
                ("QuestData.json", "[]"),
                (
                    "scripts.json",
                    r#"[{"name":"Intro","path":"Story/Intro.cs"}]"#,
                ),
                ("Story/Intro.cs", "class Intro {}"),
            ],
        );
        fs::write(installed.join("QuestData.json"), "[{\"id\":1}]").unwrap();
        assert_eq!(
            update(&github, &world.store, "Scripts", false).await,
            Ok(PackageUpdated::Replaced)
        );
        assert_eq!(
            fs::read_to_string(installed.join("CoreBots.cs")).unwrap(),
            "class CoreBots { }"
        );
    }
}
