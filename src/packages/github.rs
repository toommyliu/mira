use std::{
    fs::File,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::{
    Response, StatusCode,
    header::{self, HeaderMap},
};
use serde::Deserialize;
use url::Url;

use super::{PackagePath, Sha};

pub(crate) static REPOSITORY: LazyLock<(&str, &str)> = LazyLock::new(|| {
    env!("CARGO_PKG_REPOSITORY")
        .strip_prefix("https://github.com/")
        .and_then(|path| path.split_once('/'))
        .expect("the package repository is on GitHub")
});

const API: &str = "https://api.github.com";
const USER_AGENT: &str = concat!("Mira/", env!("CARGO_PKG_VERSION"));
const JSON: &str = "application/vnd.github+json";
const RAW: &str = "application/vnd.github.raw";
const SECONDARY_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Locator {
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) branch: Option<String>,
    pub(crate) path: PackagePath,
}

impl Locator {
    pub(crate) fn parse(link: &str) -> Result<Self, String> {
        let unusable = || "Use a link like github.com/owner/repo.".to_owned();
        let link = link.trim();
        let link = link.split(['?', '#']).next().unwrap_or_default();
        let (host, path) = match link.split_once("://") {
            Some((scheme, link))
                if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
            {
                link.split_once('/').ok_or_else(unusable)?
            }
            Some(_) => return Err(unusable()),
            None => link.split_once('/').ok_or_else(unusable)?,
        };
        let rest = if host.eq_ignore_ascii_case("github.com")
            || host.eq_ignore_ascii_case("www.github.com")
        {
            path
        } else if host.contains('.') || link.contains("://") {
            return Err(unusable());
        } else {
            link
        };
        let mut segments = rest.trim_end_matches('/').split('/');
        let owner = segments
            .next()
            .filter(|owner| name(owner))
            .ok_or_else(unusable)?;
        let repo = segments.next().ok_or_else(unusable)?;
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        if !name(repo) {
            return Err(unusable());
        }
        let decode = |segment: &str| {
            percent_encoding::percent_decode_str(segment)
                .decode_utf8()
                .map(|segment| segment.into_owned())
                .map_err(|_| unusable())
        };
        let tree: Vec<String> = match segments.next() {
            None => Vec::new(),
            Some("tree") => segments.map(decode).collect::<Result<_, _>>()?,
            Some("blob") => {
                return Err(
                    "That link points to a file. Enter a link to the repository or package folder."
                        .into(),
                );
            }
            Some(_) => return Err(unusable()),
        };
        let (branch, path) = match tree.as_slice() {
            [] => (None, String::new()),
            [branch, path @ ..] => (Some(branch.clone()), path.join("/")),
        };
        if let Some(branch) = &branch
            && !valid_branch(branch)
        {
            return Err(format!("\"{branch}\" isn't a valid branch name."));
        }
        let path = PackagePath::parse(&path).ok_or("That link points outside the repository.")?;
        Ok(Self {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            branch,
            path,
        })
    }
}

fn name(text: &str) -> bool {
    !text.is_empty()
        && !matches!(text, "." | "..")
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn valid_branch(branch: &str) -> bool {
    !branch.starts_with('/')
        && !branch.ends_with('/')
        && !branch.contains("..")
        && !branch.contains("//")
        && !branch.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Repository {
    pub(crate) id: u64,
    pub(crate) owner: String,
    pub(crate) name: String,
    pub(crate) default_branch: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Head {
    pub(crate) commit: Sha,
    pub(crate) tree: Sha,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum GitHubError {
    #[error("not found")]
    NotFound,
    #[error("the branch doesn't exist")]
    NoBranch,
    #[error("the folder doesn't exist on that branch")]
    NoFolder,
    #[error("GitHub's rate limit was reached")]
    RateLimited { retry_at: SystemTime },
    #[error("Exceeds the {} MB download limit", .0 / 1_000_000)]
    TooLarge(u64),
    #[error("GitHub returned an error. Try again.")]
    Status(StatusCode),
    #[error("GitHub returned a response Mira couldn't read. Try again.")]
    Unexpected,
    #[error("GitHub timed out. Try again.")]
    TimedOut,
    #[error("Couldn't reach GitHub. Check your internet connection and try again.")]
    Unreachable,
    #[error("{}", super::io_cause(
        *.0,
        "Couldn't save the downloaded package. Check your Mira folder and try again."
    ))]
    SaveFailed(std::io::ErrorKind),
}

async fn metadata<T>(
    request: impl Future<Output = Result<T, GitHubError>>,
) -> Result<T, GitHubError> {
    tokio::time::timeout(Duration::from_secs(300), request)
        .await
        .map_err(|_| GitHubError::TimedOut)?
}

impl From<reqwest::Error> for GitHubError {
    fn from(error: reqwest::Error) -> Self {
        let timed_out = error.is_timeout();
        tracing::warn!(error = %error.without_url(), "a GitHub request failed");
        if timed_out {
            Self::TimedOut
        } else {
            Self::Unreachable
        }
    }
}

impl From<std::io::Error> for GitHubError {
    fn from(error: std::io::Error) -> Self {
        tracing::warn!(%error, "couldn't save a download");
        Self::SaveFailed(error.kind())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Auth {
    Anonymous,
    Token,
    Rejected,
}

struct Token {
    secret: String,
    rejected: AtomicBool,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct Account {
    token_path: PathBuf,
    api: String,
    repository: String,
}

impl Account {
    pub(crate) fn new(token_path: PathBuf) -> Self {
        Self {
            token_path,
            api: API.into(),
            repository: env!("CARGO_PKG_REPOSITORY").into(),
        }
    }

    #[cfg(any(test, debug_assertions))]
    pub(crate) fn against(api: String, token_path: PathBuf) -> Self {
        Self {
            repository: api.clone(),
            api,
            token_path,
        }
    }

    pub(super) fn token(&self) -> Option<String> {
        #[cfg(debug_assertions)]
        if self.token_path.as_os_str().is_empty() {
            return None;
        }
        super::token::load(&self.token_path).unwrap_or_else(|error| {
            tracing::warn!(%error, "couldn’t read the GitHub token");
            None
        })
    }

    pub(super) fn save_token(&self, text: &str) -> std::io::Result<()> {
        #[cfg(debug_assertions)]
        if self.token_path.as_os_str().is_empty() {
            return Err(std::io::Error::other(
                "Mock updates don’t use GitHub tokens",
            ));
        }
        super::token::save(&self.token_path, text)
    }

    pub(crate) fn client(&self) -> Result<GitHub, GitHubError> {
        GitHub::build(self, Requests::Api)
    }

    pub(crate) async fn download_release_asset(
        &self,
        version: &str,
        name: &str,
        to: &Path,
        max: u64,
        progress: impl FnMut(u64),
    ) -> Result<(), GitHubError> {
        let github = GitHub::build(self, Requests::PublicAsset)?;
        let tag = format!("v{version}");
        let response = if github.auth() == Auth::Token
            && let Ok(response) = github.tagged_asset(&tag, name).await
        {
            response
        } else {
            let url = format!("{}/releases/download/{tag}/{name}", self.repository);
            let response = github
                .fetch(Url::parse(&url).map_err(|_| GitHubError::Unexpected)?, None)
                .await?;
            if !response.status().is_success() {
                return Err(status_error(response.status()));
            }
            response
        };
        GitHub::save_response(response, to, max, progress).await
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Requests {
    Api,
    PublicAsset,
}

pub(crate) struct GitHub {
    client: reqwest::Client,
    api: Url,
    token: Option<Token>,
    requests: Requests,
}

impl GitHub {
    #[cfg(test)]
    pub(crate) fn at(api: &str, token: Option<String>) -> Result<Self, GitHubError> {
        let dir = tempfile::tempdir()?;
        let account = Account::against(api.into(), dir.path().join("github-token"));
        if let Some(token) = token {
            account.save_token(&token)?;
        }
        account.client()
    }

    fn build(account: &Account, requests: Requests) -> Result<Self, GitHubError> {
        let api = Url::parse(&account.api).map_err(|_| GitHubError::Unexpected)?;
        let client = reqwest::Client::builder();
        #[cfg(any(test, debug_assertions))]
        let client = if api.scheme() == "http" {
            client.no_proxy()
        } else {
            client
        };
        let client = client
            .user_agent(USER_AGENT)
            .https_only(api.scheme() == "https")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(match requests {
                Requests::Api => Duration::from_secs(10),
                Requests::PublicAsset => Duration::from_secs(15),
            })
            .read_timeout(Duration::from_secs(30))
            .build()?;
        let token = account.token().map(|secret| Token {
            secret,
            rejected: AtomicBool::new(false),
        });
        Ok(Self {
            client,
            api,
            token,
            requests,
        })
    }

    pub(crate) fn auth(&self) -> Auth {
        match &self.token {
            None => Auth::Anonymous,
            Some(token) if token.rejected.load(Ordering::Relaxed) => Auth::Rejected,
            Some(_) => Auth::Token,
        }
    }

    pub(crate) async fn repository(
        &self,
        owner: &str,
        repo: &str,
    ) -> Result<Repository, GitHubError> {
        self.repository_at(&["repos", owner, repo]).await
    }

    pub(crate) async fn repository_by_id(&self, id: u64) -> Result<Repository, GitHubError> {
        self.repository_at(&["repositories", &id.to_string()]).await
    }

    async fn repository_at(&self, segments: &[&str]) -> Result<Repository, GitHubError> {
        #[derive(Deserialize)]
        struct Owner {
            login: String,
        }
        #[derive(Deserialize)]
        struct Payload {
            id: u64,
            name: String,
            owner: Owner,
            default_branch: String,
        }
        let payload: Payload = self.json(segments, None).await?;
        Ok(Repository {
            id: payload.id,
            owner: payload.owner.login,
            name: payload.name,
            default_branch: payload.default_branch,
        })
    }

    pub(crate) async fn head(
        &self,
        owner: &str,
        repo: &str,
        branch: &str,
        path: &PackagePath,
    ) -> Result<Head, GitHubError> {
        #[derive(Deserialize)]
        struct Tree {
            sha: Sha,
        }
        #[derive(Deserialize)]
        struct Details {
            tree: Tree,
        }
        #[derive(Deserialize)]
        struct Commit {
            sha: Sha,
            commit: Details,
        }
        #[derive(Deserialize)]
        struct Branch {
            commit: Commit,
        }
        #[derive(Deserialize)]
        struct Entry {
            name: String,
            r#type: String,
            sha: Sha,
        }
        let mut segments = vec!["repos", owner, repo, "branches"];
        segments.extend(branch.split('/'));
        let branch: Branch = match self.json(&segments, None).await {
            Err(GitHubError::NotFound) => return Err(GitHubError::NoBranch),
            result => result?,
        };
        let commit = branch.commit.sha;
        let Some((parent, last)) = path.split_last() else {
            return Ok(Head {
                commit,
                tree: branch.commit.commit.tree.sha,
            });
        };
        let mut segments = vec!["repos", owner, repo, "contents"];
        segments.extend(parent.segments());
        let listing: serde_json::Value =
            match self.json(&segments, Some(("ref", commit.as_str()))).await {
                Err(GitHubError::NotFound) => return Err(GitHubError::NoFolder),
                result => result?,
            };
        let entries: Vec<Entry> = match listing {
            serde_json::Value::Array(_) => {
                serde_json::from_value(listing).map_err(|_| GitHubError::Unexpected)?
            }
            _ => return Err(GitHubError::NoFolder),
        };
        entries
            .into_iter()
            .find(|entry| entry.name == last && entry.r#type == "dir")
            .map(|entry| Head {
                commit,
                tree: entry.sha,
            })
            .ok_or(GitHubError::NoFolder)
    }

    pub(crate) async fn file(
        &self,
        owner: &str,
        repo: &str,
        commit: &Sha,
        path: &PackagePath,
        max: u64,
    ) -> Result<Vec<u8>, GitHubError> {
        metadata(async {
            let mut segments = vec!["repos", owner, repo, "contents"];
            segments.extend(path.segments());
            let mut response = self
                .send(&segments, Some(("ref", commit.as_str())), RAW)
                .await?;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                body.extend_from_slice(&chunk);
                if body.len() as u64 > max {
                    return Err(GitHubError::TooLarge(max));
                }
            }
            Ok(body)
        })
        .await
    }

    pub(crate) async fn download(
        &self,
        owner: &str,
        repo: &str,
        commit: &Sha,
        to: &Path,
        max: u64,
    ) -> Result<(), GitHubError> {
        let response = self
            .send(
                &["repos", owner, repo, "zipball", commit.as_str()],
                None,
                JSON,
            )
            .await?;
        Self::save_response(response, to, max, |_| {}).await
    }

    pub(crate) async fn releases<T: serde::de::DeserializeOwned>(
        &self,
        owner: &str,
        repo: &str,
        page: u32,
    ) -> Result<Vec<T>, GitHubError> {
        self.json(
            &["repos", owner, repo, "releases"],
            Some(("page", &page.to_string())),
        )
        .await
    }

    pub(crate) async fn latest_release<T: serde::de::DeserializeOwned>(
        &self,
        owner: &str,
        repo: &str,
    ) -> Result<Option<T>, GitHubError> {
        match self
            .json(&["repos", owner, repo, "releases", "latest"], None)
            .await
        {
            Ok(release) => Ok(Some(release)),
            Err(GitHubError::NotFound) => {
                // GitHub returns 404 both for an empty release feed and for a repo we can't read.
                self.repository(owner, repo).await?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    async fn tagged_asset(&self, tag: &str, name: &str) -> Result<Response, GitHubError> {
        #[derive(Deserialize)]
        struct Release {
            tag_name: String,
            assets: Vec<Asset>,
        }
        #[derive(Deserialize)]
        struct Asset {
            id: u64,
            name: String,
        }
        let (owner, repo) = *REPOSITORY;
        let release: Release = self
            .json(&["repos", owner, repo, "releases", "tags", tag], None)
            .await?;
        if release.tag_name != tag {
            return Err(GitHubError::Unexpected);
        }
        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .ok_or(GitHubError::NotFound)?;
        self.asset_response(owner, repo, asset.id).await
    }

    async fn asset_response(
        &self,
        owner: &str,
        repo: &str,
        id: u64,
    ) -> Result<Response, GitHubError> {
        self.send(
            &["repos", owner, repo, "releases", "assets", &id.to_string()],
            None,
            "application/octet-stream",
        )
        .await
    }

    pub(crate) async fn download_asset(
        &self,
        owner: &str,
        repo: &str,
        id: u64,
        to: &Path,
        max: u64,
        progress: impl FnMut(u64),
    ) -> Result<(), GitHubError> {
        let response = self.asset_response(owner, repo, id).await?;
        Self::save_response(response, to, max, progress).await
    }

    async fn save_response(
        mut response: Response,
        to: &Path,
        max: u64,
        mut progress: impl FnMut(u64),
    ) -> Result<(), GitHubError> {
        if response.content_length().is_some_and(|length| length > max) {
            return Err(GitHubError::TooLarge(max));
        }
        let mut file = File::create(to)?;
        let mut written = 0;
        while let Some(chunk) = response.chunk().await? {
            written += chunk.len() as u64;
            if written > max {
                return Err(GitHubError::TooLarge(max));
            }
            file.write_all(&chunk)?;
            progress(written);
        }
        file.sync_all()?;
        Ok(())
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        segments: &[&str],
        query: Option<(&str, &str)>,
    ) -> Result<T, GitHubError> {
        metadata(async {
            let response = self.send(segments, query, JSON).await?;
            let body = response.bytes().await?;
            serde_json::from_slice(&body).map_err(|_| GitHubError::Unexpected)
        })
        .await
    }

    async fn fetch(
        &self,
        mut url: Url,
        mut api: Option<(&str, Option<&Token>)>,
    ) -> Result<Response, GitHubError> {
        for _ in 0..=10 {
            let mut request = self.client.get(url);
            if let Some((accept, token)) = api {
                request = request
                    .header(header::ACCEPT, accept)
                    .header("X-GitHub-Api-Version", "2022-11-28");
                if let Some(token) = token {
                    request = request.bearer_auth(&token.secret);
                }
            }
            let response = request.send().await?;
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            url = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| response.url().join(location).ok())
                .ok_or(GitHubError::Unexpected)?;
            // Renamed repositories still need the API headers, including the
            // asset media type. Once we leave the API, keep all later hops public.
            if url.origin() != self.api.origin() {
                api = None;
            }
        }
        Err(GitHubError::Unexpected)
    }

    async fn send(
        &self,
        segments: &[&str],
        query: Option<(&str, &str)>,
        accept: &str,
    ) -> Result<Response, GitHubError> {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .map_err(|_| GitHubError::Unexpected)?
            .pop_if_empty()
            .extend(segments);
        if let Some((key, value)) = query {
            url.query_pairs_mut().append_pair(key, value);
        }
        let token = self
            .token
            .as_ref()
            .filter(|token| !token.rejected.load(Ordering::Relaxed));
        let mut response = self.fetch(url.clone(), Some((accept, token))).await?;
        if self.requests == Requests::Api
            && let Some(token) = token
            && response.status() == StatusCode::UNAUTHORIZED
        {
            token.rejected.store(true, Ordering::Relaxed);
            response = self.fetch(url, Some((accept, None))).await?;
        }
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::NOT_FOUND => Err(GitHubError::NotFound),
            status @ (StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS) => {
                match retry_at(response.headers(), SystemTime::now()) {
                    Some(retry_at) => Err(GitHubError::RateLimited { retry_at }),
                    None if status == StatusCode::TOO_MANY_REQUESTS => {
                        Err(GitHubError::RateLimited {
                            retry_at: SystemTime::now() + SECONDARY_WAIT,
                        })
                    }
                    None => Err(status_error(status)),
                }
            }
            status => Err(status_error(status)),
        }
    }
}

fn status_error(status: StatusCode) -> GitHubError {
    tracing::warn!(%status, "GitHub returned an error");
    GitHubError::Status(status)
}

fn retry_at(headers: &HeaderMap, now: SystemTime) -> Option<SystemTime> {
    let number = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    if let Some(seconds) = number("retry-after") {
        return Some(now + Duration::from_secs(seconds));
    }
    if number("x-ratelimit-remaining") == Some(0) {
        let reset = number("x-ratelimit-reset")
            .map(|epoch| UNIX_EPOCH + Duration::from_secs(epoch))
            .unwrap_or(now + SECONDARY_WAIT);
        return Some(reset.max(now));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::fake::{Fake, Reply};

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
    const ROOT_TREE: &str = "1111111111111111111111111111111111111111";
    const FOLDER_TREE: &str = "2222222222222222222222222222222222222222";

    fn located(owner: &str, repo: &str, branch: Option<&str>, path: &str) -> Locator {
        Locator {
            owner: owner.into(),
            repo: repo.into(),
            branch: branch.map(Into::into),
            path: PackagePath::parse(path).unwrap(),
        }
    }

    #[test]
    fn links_name_a_repository_and_optionally_a_branch_and_folder() {
        for link in [
            "https://github.com/toommyliu/mira",
            "github.com/toommyliu/mira/",
            "GitHub.com/toommyliu/mira",
            "https://www.github.com/toommyliu/mira.git",
            "toommyliu/mira",
            "https://github.com/toommyliu/mira?tab=readme#install",
        ] {
            assert_eq!(
                Locator::parse(link),
                Ok(located("toommyliu", "mira", None, "")),
                "{link}"
            );
        }
        assert_eq!(
            Locator::parse(
                "HTTPS://WWW.GitHub.com/toommyliu/mira/tree/Main/script-packages/Dailies"
            ),
            Ok(located(
                "toommyliu",
                "mira",
                Some("Main"),
                "script-packages/Dailies"
            ))
        );
        assert_eq!(
            Locator::parse("github.com/o/r/tree/main/my%20scripts/d%C3%A9j%C3%A0"),
            Ok(located("o", "r", Some("main"), "my scripts/déjà"))
        );
        assert_eq!(
            Locator::parse("github.com/toommyliu/mira/tree/dev"),
            Ok(located("toommyliu", "mira", Some("dev"), ""))
        );
        for (link, problem) in [
            (
                "https://gitlab.com/a/b",
                "Use a link like github.com/owner/repo.",
            ),
            (
                "github.com/toommyliu",
                "Use a link like github.com/owner/repo.",
            ),
            (
                "github.com/a/b/issues",
                "Use a link like github.com/owner/repo.",
            ),
            (
                "github.com/a/b/blob/main/package.json",
                "That link points to a file. Enter a link to the repository or package folder.",
            ),
            (
                "github.com/a/b/tree/main/../x",
                "That link points outside the repository.",
            ),
            (
                "github.com/a/b/tree/bad..name",
                "\"bad..name\" isn't a valid branch name.",
            ),
        ] {
            assert_eq!(Locator::parse(link), Err(problem.into()), "{link}");
        }
    }

    #[test]
    fn package_links_keep_the_installed_branch_and_encode_each_segment() {
        let mut receipt = crate::packages::store::tests::receipt(Default::default());
        receipt.branch = "feat/dev#1".into();
        receipt.path = PackagePath::parse("c#-bots/quests?").unwrap();
        let link = receipt.origin().url;
        assert_eq!(
            link,
            "https://github.com/o/r/tree/feat%2Fdev%231/c%23-bots/quests%3F"
        );
        assert_eq!(
            Locator::parse(&link),
            Ok(located(
                "o",
                "r",
                Some(&receipt.branch),
                receipt.path.as_str()
            ))
        );
    }

    fn branch_reply() -> Reply {
        Reply::json(format!(
            r#"{{"name":"main","commit":{{"sha":"{COMMIT}","commit":{{"tree":{{"sha":"{ROOT_TREE}"}}}}}}}}"#
        ))
    }

    #[tokio::test]
    async fn a_head_names_the_commit_and_the_tree_of_the_package_folder() {
        let fake = Fake::start();
        fake.route("/repos/o/r/branches/feat/x", branch_reply());
        fake.route(
            &format!("/repos/o/r/contents/script-packages?ref={COMMIT}"),
            Reply::json(format!(
                r#"[{{"name":"dailies","type":"dir","sha":"{FOLDER_TREE}"}},{{"name":"notes.md","type":"file","sha":"{ROOT_TREE}"}}]"#
            )),
        );
        let github = GitHub::at(&fake.url(), None).unwrap();
        let head = |path: &str| {
            let github = &github;
            let path = PackagePath::parse(path).unwrap();
            async move { github.head("o", "r", "feat/x", &path).await }
        };
        let commit = Sha::parse(COMMIT).unwrap();
        assert_eq!(
            head("").await.unwrap(),
            Head {
                commit: commit.clone(),
                tree: Sha::parse(ROOT_TREE).unwrap()
            }
        );
        assert_eq!(
            head("script-packages/dailies").await.unwrap(),
            Head {
                commit,
                tree: Sha::parse(FOLDER_TREE).unwrap()
            }
        );
        assert!(matches!(
            head("script-packages/notes.md").await,
            Err(GitHubError::NoFolder)
        ));
        assert!(matches!(
            head("missing/weekly").await,
            Err(GitHubError::NoFolder)
        ));
        assert!(matches!(
            github.head("o", "r", "gone", &PackagePath::default()).await,
            Err(GitHubError::NoBranch)
        ));
    }

    #[tokio::test]
    async fn private_repository_redirects_keep_credentials_only_within_the_api() {
        let api = Fake::start();
        let other = Fake::start();
        let renamed = Reply::json(
            r#"{"id":7,"name":"renamed","owner":{"login":"o"},"default_branch":"main"}"#,
        );
        api.route(
            "/repos/o/old",
            Reply::status(301).header("location", "/repositories/7"),
        );
        api.route("/repositories/7", renamed.clone());
        let github = GitHub::at(&api.url(), Some("private-token".into())).unwrap();
        assert_eq!(github.repository("o", "old").await.unwrap().name, "renamed");
        let requests = api.requests();
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert!(request.contains("authorization: Bearer private-token\r\n"));
            assert!(request.contains("accept: application/vnd.github+json\r\n"));
        }

        api.route(
            "/repos/o/moved",
            Reply::status(302).header("location", &format!("{}/away", other.url())),
        );
        other.route(
            "/away",
            Reply::status(302).header("location", &format!("{}/back", api.url())),
        );
        api.route("/back", renamed);
        github.repository("o", "moved").await.unwrap();
        assert!(!other.requests()[0].contains("authorization:"));
        assert!(!api.requests().last().unwrap().contains("authorization:"));
    }

    #[tokio::test]
    async fn github_failures_say_what_went_wrong() {
        let fake = Fake::start();
        fake.route("/repos/o/private", Reply::status(404));
        fake.route(
            "/repos/o/limited",
            Reply::status(403)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "4102444800"),
        );
        fake.route(
            "/repos/o/secondary",
            Reply::status(403).header("retry-after", "30"),
        );
        fake.route("/repos/o/forbidden", Reply::status(403));
        fake.route("/repos/o/garbled", Reply::json("{"));
        let github = GitHub::at(&fake.url(), Some("token".into())).unwrap();
        assert!(matches!(
            github.repository("o", "private").await,
            Err(GitHubError::NotFound)
        ));
        assert!(matches!(
            github.repository("o", "limited").await,
            Err(GitHubError::RateLimited { retry_at }) if retry_at == UNIX_EPOCH + Duration::from_secs(4_102_444_800)
        ));
        let before = SystemTime::now();
        assert!(matches!(
            github.repository("o", "secondary").await,
            Err(GitHubError::RateLimited { retry_at }) if retry_at >= before + Duration::from_secs(30)
        ));
        assert!(matches!(
            github.repository("o", "forbidden").await,
            Err(GitHubError::Status(StatusCode::FORBIDDEN))
        ));
        assert!(matches!(
            github.repository("o", "garbled").await,
            Err(GitHubError::Unexpected)
        ));
    }

    #[tokio::test]
    async fn a_rejected_token_is_sent_once_and_then_left_off() {
        let api = Fake::start();
        api.reject("revoked");
        api.route(
            "/repos/o/public",
            Reply::json(
                r#"{"id":7,"name":"public","owner":{"login":"o"},"default_branch":"main"}"#,
            ),
        );
        let github = GitHub::at(&api.url(), Some("revoked".into())).unwrap();
        assert_eq!(github.repository("o", "public").await.unwrap().id, 7);
        assert!(matches!(
            github.repository("o", "private").await,
            Err(GitHubError::NotFound)
        ));
        let authorized: Vec<bool> = api
            .requests()
            .iter()
            .map(|request| request.contains("authorization:"))
            .collect();
        assert_eq!(authorized, [true, false, false]);
    }

    #[tokio::test]
    async fn the_token_goes_to_github_but_not_to_the_archive_host() {
        let archive = Fake::start();
        archive.route("/archive.zip", Reply::bytes(b"zip bytes".to_vec()));
        let api = Fake::start();
        api.route(
            &format!("/repos/o/r/zipball/{COMMIT}"),
            Reply::status(302).header("location", &format!("{}/archive.zip", archive.url())),
        );
        api.route(
            "/repos/o/r",
            Reply::json(r#"{"id":7,"name":"R","owner":{"login":"O"},"default_branch":"trunk"}"#),
        );
        api.route(
            "/repos/o/r/releases/latest",
            Reply::json(r#"{"tag_name":"v0.1.2"}"#),
        );
        api.route(
            "/repos/o/r/releases/assets/17",
            Reply::status(302).header("location", &format!("{}/archive.zip", archive.url())),
        );
        let github = GitHub::at(&api.url(), Some("secret".into())).unwrap();
        assert_eq!(
            github.repository("o", "r").await.unwrap(),
            Repository {
                id: 7,
                owner: "O".into(),
                name: "R".into(),
                default_branch: "trunk".into(),
            }
        );
        let folder = crate::test_support::scratch("github");
        let to = folder.join("download.zip");
        github
            .download("o", "r", &Sha::parse(COMMIT).unwrap(), &to, 1_000)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"zip bytes");
        let release: serde_json::Value = github.latest_release("o", "r").await.unwrap().unwrap();
        assert_eq!(release["tag_name"], "v0.1.2");
        let mut received = 0;
        github
            .download_asset("o", "r", 17, &to, 9, |bytes| received = bytes)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"zip bytes");
        assert_eq!(received, 9);
        assert!(
            api.requests()
                .iter()
                .all(|request| request.contains("authorization: Bearer secret\r\n"))
        );
        assert!(
            archive
                .requests()
                .iter()
                .all(|request| !request.to_lowercase().contains("authorization"))
        );
        let small = github
            .download("o", "r", &Sha::parse(COMMIT).unwrap(), &to, 4)
            .await;
        assert!(matches!(small, Err(GitHubError::TooLarge(4))));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_download_can_keep_making_progress_for_more_than_five_minutes() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::time::{advance, pause, resume};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let github = GitHub::at(&url, None).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("Mira.zip");
        let received = std::sync::Arc::new(tokio::sync::Notify::new());
        let next = received.clone();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\n\r\n.")
                .await
                .unwrap();
            for _ in 0..16 {
                next.notified().await;
                pause();
                advance(Duration::from_secs(20)).await;
                resume();
                socket.write_all(b".").await.unwrap();
            }
        });
        github
            .download_asset("o", "r", 1, &target, 17, |_| received.notify_one())
            .await
            .unwrap();
        assert_eq!(std::fs::read(target).unwrap(), [b'.'; 17]);
    }
}
