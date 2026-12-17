use std::{
    fs::{self, File},
    io,
    path::Path,
    sync::LazyLock,
};

use anyhow::{Context as _, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{
    Channel,
    bundle::{self, Archive, Staged},
    version_label,
};
use crate::packages::github::{GitHub, GitHubError};

const ZIP: &str = "Mira.zip";
static REPOSITORY: LazyLock<(&str, &str)> = LazyLock::new(|| {
    env!("CARGO_PKG_REPOSITORY")
        .strip_prefix("https://github.com/")
        .and_then(|path| path.split_once('/'))
        .expect("the package repository is on GitHub")
});

#[derive(Deserialize)]
struct Release {
    draft: bool,
    prerelease: bool,
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Update {
    pub(crate) version: Version,
    pub(crate) notes: Option<String>,
    pub(crate) page: String,
    zip: Download,
    delta: Option<Download>,
}

#[derive(Clone)]
struct Download {
    id: u64,
    size: u64,
    sha256: String,
}

impl Update {
    pub(crate) fn size(&self) -> u64 {
        self.delta.as_ref().unwrap_or(&self.zip).size
    }

    #[cfg(test)]
    pub(crate) fn preview(version: Version) -> Self {
        Self {
            notes: Some(
                "- **Sheets for file panels.** Open and save panels attach to the window that asked for them.\n- **Update from the sidebar.** Download and restart Mira without opening Settings.\n- Fixes a crash when closing a tab mid-login."
                    .into(),
            ),
            page: format!(
                "{}/releases/tag/v{version}",
                env!("CARGO_PKG_REPOSITORY")
            ),
            version,
            zip: Download { id: 0, size: 18_000_000, sha256: String::new() },
            delta: None,
        }
    }
}

impl Release {
    fn version(&self, channel: Channel) -> Option<Version> {
        if self.draft || self.prerelease != (channel == Channel::Nightly) {
            return None;
        }
        let version = Version::parse(self.tag_name.strip_prefix('v')?).ok()?;
        (Channel::of(&version) == Some(channel)).then_some(version)
    }

    fn asset(&self, name: &str, version: &Version) -> Result<Download> {
        let asset = self
            .assets
            .iter()
            .find(|a| a.name == name)
            .with_context(|| {
                format!("Mira {} has no {name} to download", version_label(version))
            })?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .context("GitHub didn’t provide a checksum for the download")?
            .to_ascii_lowercase();
        ensure!(
            asset.size > 0,
            "The download for Mira {} is empty",
            version_label(version)
        );
        Ok(Download {
            id: asset.id,
            size: asset.size,
            sha256,
        })
    }

    fn update(self, version: Version, current: &Version) -> Result<Update> {
        let zip = self.asset(ZIP, &version)?;
        let delta = self
            .asset(&format!("Mira-from-{current}.delta"), &version)
            .ok()
            .filter(|patch| patch.size < zip.size);
        Ok(Update {
            version,
            notes: self
                .body
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty()),
            page: self.html_url,
            zip,
            delta,
        })
    }
}

pub(super) async fn latest(
    github: &GitHub,
    current: &Version,
    channel: Channel,
    app: Option<&Path>,
) -> Result<Option<Update>> {
    let newest = match channel {
        Channel::Stable => github
            .latest_release::<Release>(REPOSITORY.0, REPOSITORY.1)
            .await
            .map(|release| release.and_then(|r| Some((r.version(channel)?, r)))),
        Channel::Nightly => newest_nightly(github).await,
    }
    .context("Couldn’t check GitHub for updates")?;
    newest
        .filter(|(v, _)| v > current)
        .map(|(v, r)| {
            let mut update = r.update(v, current)?;
            if update.delta.is_some() && !app.is_some_and(bundle::can_patch) {
                update.delta = None;
            }
            Ok(update)
        })
        .transpose()
}

async fn newest_nightly(github: &GitHub) -> Result<Option<(Version, Release)>, GitHubError> {
    let mut page = 1;
    loop {
        let releases: Vec<Release> = github.releases(REPOSITORY.0, REPOSITORY.1, page).await?;
        let last_page = releases.len() < 30;
        let newest = releases
            .into_iter()
            .filter_map(|r| Some((r.version(Channel::Nightly)?, r)))
            .max_by(|(a, _), (b, _)| a.cmp(b));
        if newest.is_some() || last_page {
            return Ok(newest);
        }
        page += 1;
    }
}

impl Update {
    pub(super) async fn stage(
        &mut self,
        github: &GitHub,
        target: &Path,
        mut progress: impl FnMut(f32),
    ) -> Result<Staged> {
        loop {
            let dir = Staged::workspace(target)?;
            let file = dir.join("download");
            let (asset, archive) = match &self.delta {
                Some(delta) => (delta, Archive::Delta(&file)),
                None => (&self.zip, Archive::Zip(&file)),
            };
            let result = download(github, asset, &file, &mut progress)
                .await
                .with_context(|| format!("Couldn’t download Mira {}", version_label(&self.version)))
                .and_then(|()| {
                    Staged::unpack(
                        target.to_owned(),
                        dir.clone(),
                        archive,
                        self.version.clone(),
                    )
                });
            let Err(error) = result else { return result };
            let _ = fs::remove_dir_all(&dir);
            if self.delta.take().is_none() {
                return Err(error);
            }
            tracing::warn!(%error, "delta update failed, downloading the full app");
            progress(0.0);
        }
    }
}

async fn download(
    github: &GitHub,
    asset: &Download,
    to: &Path,
    mut progress: impl FnMut(f32),
) -> Result<()> {
    github
        .download_asset(
            REPOSITORY.0,
            REPOSITORY.1,
            asset.id,
            to,
            asset.size,
            |bytes| progress(bytes as f32 / asset.size as f32),
        )
        .await?;
    let mut hash = Sha256::new();
    let size = io::copy(&mut File::open(to)?, &mut hash)?;
    ensure!(
        size == asset.size && hex::encode(hash.finalize()) == asset.sha256,
        "The download didn’t match GitHub’s checksum"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            draft: false,
            prerelease: false,
            tag_name: tag.into(),
            html_url: format!("https://github.com/toommyliu/mira/releases/tag/{tag}"),
            body: None,
            assets: vec![Asset {
                id: 17,
                name: ZIP.into(),
                size: 512,
                digest: Some(format!("sha256:{}", "AB".repeat(32))),
            }],
        }
    }

    #[test]
    fn offers_only_a_newer_stable_zip_with_a_github_checksum() {
        let current = Version::new(0, 1, 1);
        let version = release("v0.1.2").version(Channel::Stable).unwrap();
        let update = release("v0.1.2").update(version.clone(), &current).unwrap();
        assert_eq!(update.version, Version::new(0, 1, 2));
        assert_eq!(update.zip.sha256, "ab".repeat(32));
        for tag in ["v0.1.0", "v0.1.1", "v0.1.2-beta.1", "0.1.2", "unversioned"] {
            assert!(
                release(tag)
                    .version(Channel::Stable)
                    .is_none_or(|v| v <= current),
                "{tag}"
            );
        }
        let mut unverified = release("v0.1.2");
        unverified.assets[0].digest = None;
        assert!(unverified.update(version.clone(), &current).is_err());
        let mut missing = release("v0.1.2");
        missing.assets[0].name = "Mira-osx-arm64-Portable.zip".into();
        assert!(missing.update(version.clone(), &current).is_err());
    }

    #[test]
    fn only_a_smaller_verified_delta_for_this_exact_build_changes_the_download_size() {
        let current = Version::parse("0.5.6-nightly.20261217.189").unwrap();
        let size = |from: &str, size, digest| {
            let mut next = release("v0.5.6");
            next.assets.push(Asset {
                id: 18,
                name: format!("Mira-from-{from}.delta"),
                size,
                digest,
            });
            next.update(Version::new(0, 5, 6), &current).unwrap().size()
        };
        let valid = || Some(format!("sha256:{}", "ab".repeat(32)));
        let from = current.to_string();
        assert_eq!(size(&from, 40, valid()), 40);
        assert_eq!(size("0.5.6-nightly.20261217.188", 40, valid()), 512);
        assert_eq!(size(&from, 40, None), 512);
        assert_eq!(size(&from, 0, valid()), 512);
        assert_eq!(size(&from, 513, valid()), 512);
    }

    #[tokio::test]
    async fn each_channel_offers_only_its_own_newest_release() {
        use crate::packages::fake::{Fake, Reply};
        use serde_json::json;
        let api = Fake::start();
        let github = GitHub::at(&api.url(), None).unwrap();
        let path = format!("/repos/{}/{}/releases", REPOSITORY.0, REPOSITORY.1);
        let release = |tag: &str, prerelease: bool, draft: bool| {
            json!({
                "tag_name": tag, "prerelease": prerelease, "draft": draft, "html_url": "https://example.com",
                "assets": [{"id": 1, "name": ZIP, "size": 2, "digest": format!("sha256:{}", "aa".repeat(32))}]
            })
        };
        let version = |text: &str| Version::parse(text).unwrap();
        let offered = async |current: &str, channel: Channel| {
            latest(&github, &version(current), channel, None)
                .await
                .unwrap()
                .map(|update| update.version.to_string())
        };
        api.route(
            &format!("{path}/latest"),
            Reply::json(release("v0.2.1", false, false).to_string()),
        );
        api.route(
            &format!("{path}?page=1"),
            Reply::json(
                serde_json::to_string(&vec![release("v0.2.2-nightly.20261128.50", true, true); 30])
                    .unwrap(),
            ),
        );
        api.route(
            &format!("{path}?page=2"),
            Reply::json(
                json!([
                    release("v0.2.1-nightly.20261127.41", true, false),
                    release("v0.2.1", false, false),
                    release("v0.2.2-nightly.20261128.44", true, false),
                ])
                .to_string(),
            ),
        );
        assert_eq!(
            offered("0.2.0", Channel::Stable).await.as_deref(),
            Some("0.2.1")
        );
        assert_eq!(
            offered("0.2.0", Channel::Nightly).await.as_deref(),
            Some("0.2.2-nightly.20261128.44")
        );
        assert_eq!(
            offered("0.2.1-nightly.20261127.41", Channel::Stable)
                .await
                .as_deref(),
            Some("0.2.1")
        );
        assert_eq!(
            offered("0.2.2-nightly.20261128.44", Channel::Stable).await,
            None
        );
        api.route(
            &format!("{path}?page=2"),
            Reply::json(json!([release("v0.2.1-nightly.20261127.41", true, false)]).to_string()),
        );
        assert_eq!(
            offered("0.2.1-nightly.20261127.41", Channel::Nightly).await,
            None
        );
        assert_eq!(
            offered("0.2.0", Channel::Nightly).await.as_deref(),
            Some("0.2.1-nightly.20261127.41")
        );
    }

    #[tokio::test]
    async fn a_revoked_token_still_finds_updates() {
        use crate::packages::fake::{Fake, Reply};
        let api = Fake::start();
        api.reject("revoked");
        api.route(
            &format!("/repos/{}/{}/releases/latest", REPOSITORY.0, REPOSITORY.1),
            Reply::json(
                serde_json::json!({
                    "tag_name": "v0.2.1", "prerelease": false, "draft": false, "html_url": "https://example.com",
                    "assets": [{"id": 1, "name": ZIP, "size": 2, "digest": format!("sha256:{}", "aa".repeat(32))}]
                })
                .to_string(),
            ),
        );
        let github = GitHub::at(&api.url(), Some("revoked".into())).unwrap();
        let update = latest(&github, &Version::new(0, 2, 0), Channel::Stable, None)
            .await
            .unwrap();
        assert_eq!(update.map(|u| u.version), Some(Version::new(0, 2, 1)));
    }

    #[test]
    fn only_published_nightly_tags_are_eligible_for_the_nightly_channel() {
        let mut r = release("v0.2.1-nightly.20261127.42");
        assert!(r.version(Channel::Nightly).is_none());
        r.prerelease = true;
        assert!(r.version(Channel::Stable).is_none());
        let nightly = r.version(Channel::Nightly).unwrap();
        assert!(nightly > Version::new(0, 2, 0) && nightly < Version::new(0, 2, 1));
        r.draft = true;
        assert!(r.version(Channel::Nightly).is_none());
        r.draft = false;
        for tag in [
            "v0.2.1-beta.1",
            "v0.2.1",
            "v0.2.1-nightly.20261127.x",
            "v0.2.1-nightly.2026112.42",
            "v0.2.1-nightly.20261127.42+abc",
        ] {
            r.tag_name = tag.into();
            assert!(r.version(Channel::Nightly).is_none(), "{tag}");
        }
    }
}
