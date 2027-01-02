mod archive;
mod bundled;
pub(crate) mod dotnet;
#[cfg(any(test, debug_assertions))]
pub(crate) mod fake;
pub(crate) mod github;
mod manifest;
mod service;
mod skua;
mod state;
mod store;
mod token;

use std::{fmt, io, path::Path};

use serde::{Deserialize, Serialize};

pub(crate) use bundled::{Recommended, resources};
pub(crate) use github::Locator;
pub(crate) use manifest::{Manifest, ManifestError};
pub(crate) use service::{Failure, Installed, PackageUpdated};
pub(crate) use skua::{COLLECTIONS, Collection, SKUA};
pub(crate) use state::{
    Activity, BUSY, PackageHooks, PackageManager, PackageStatus, PackagesChanged, packages,
};
#[cfg(test)]
pub(crate) use state::{init, init_against, prepare, skua_tests::Fixture as SkuaFixture};
pub(crate) use store::{Edits, Receipt, SkuaScripts, move_to_trash};

pub(crate) const SCRIPT_EXTENSIONS: [&str; 4] = ["ts", "mts", "js", "mjs"];

pub(crate) fn runnable(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    SCRIPT_EXTENSIONS.contains(&extension) && !stem.ends_with(".d")
}

pub(crate) fn is_skua_script(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "cs")
}

pub(crate) const SKUA_ENTRY: &str = "ScriptMain(";

pub(crate) const RECEIPT: &str = ".mira-install.json";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Plain(pub(crate) &'static str);

impl Plain {
    fn io(kind: io::ErrorKind, message: &'static str) -> io::Error {
        io::Error::new(kind, Self(message))
    }
}

fn io_cause(kind: io::ErrorKind, other: &'static str) -> &'static str {
    match kind {
        io::ErrorKind::StorageFull => "Your disk is full. Free up space and try again.",
        io::ErrorKind::PermissionDenied => "Allow access to your Mira folder and try again.",
        _ => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Mira,
    Skua,
}

impl Kind {
    fn generated(self) -> &'static [&'static str] {
        match self {
            Self::Mira => &["tsconfig.json"],
            Self::Skua => &[],
        }
    }

    fn rewritten(self) -> &'static [&'static str] {
        match self {
            Self::Mira => &[],
            Self::Skua => &["QuestData.json"],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    pub(crate) url: String,
    pub(crate) commit: String,
}

impl Receipt {
    pub(crate) fn origin(&self) -> Origin {
        let mut url = url::Url::parse("https://github.com").unwrap();
        url.path_segments_mut()
            .unwrap()
            .push(&self.owner)
            .push(&self.repo)
            .push("tree")
            .push(&self.branch)
            .extend(self.path.segments());
        Origin {
            url: url.into(),
            commit: self.commit.short().to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct PackagePath(String);

impl PackagePath {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let safe =
            |segment: &str| !matches!(segment, "" | "." | "..") && !segment.contains(['\\', '\0']);
        (text.is_empty() || text.split('/').all(safe)).then(|| Self(text.to_owned()))
    }

    pub(crate) fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|segment| !segment.is_empty())
    }

    pub(crate) fn split_first(&self) -> Option<(&str, Self)> {
        match self.0.split_once('/') {
            Some((first, rest)) => Some((first, Self(rest.to_owned()))),
            None if self.is_root() => None,
            None => Some((&self.0, Self::default())),
        }
    }

    pub(crate) fn split_last(&self) -> Option<(Self, &str)> {
        match self.0.rsplit_once('/') {
            Some((parent, last)) => Some((Self(parent.to_owned()), last)),
            None if self.is_root() => None,
            None => Some((Self::default(), &self.0)),
        }
    }

    pub(crate) fn join(&self, segment: &str) -> Option<Self> {
        if self.is_root() {
            Self::parse(segment)
        } else {
            Self::parse(&format!("{}/{segment}", self.0))
        }
    }

    pub(crate) fn strip_prefix(&self, prefix: &Self) -> Option<Self> {
        if prefix.is_root() {
            return Some(self.clone());
        }
        let rest = self.0.strip_prefix(&prefix.0)?;
        match rest.strip_prefix('/') {
            Some(rest) => Some(Self(rest.to_owned())),
            None if rest.is_empty() => Some(Self::default()),
            None => None,
        }
    }
}

impl TryFrom<String> for PackagePath {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("{text} isn't a safe relative path"))
    }
}

impl From<PackagePath> for String {
    fn from(path: PackagePath) -> Self {
        path.0
    }
}

impl fmt::Display for PackagePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Sha(String);

impl Sha {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        (text.len() == 40
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
        .then(|| Self(text.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn short(&self) -> &str {
        &self.0[..7]
    }
}

impl TryFrom<String> for Sha {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("{text} isn't a full commit SHA"))
    }
}

impl From<Sha> for String {
    fn from(sha: Sha) -> Self {
        sha.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_paths_stay_inside_their_package() {
        for safe in ["", "scripts", "script-packages/dailies", "a b/c.ts"] {
            assert!(PackagePath::parse(safe).is_some(), "{safe}");
        }
        for unsafe_path in [
            "/", "/etc", "a//b", "a/", "..", "a/../b", "./a", "a\\b", "a\0",
        ] {
            assert!(PackagePath::parse(unsafe_path).is_none(), "{unsafe_path:?}");
        }
        let path = PackagePath::parse("script-packages/dailies/scripts").unwrap();
        let prefix = PackagePath::parse("script-packages/dailies").unwrap();
        assert_eq!(path.strip_prefix(&prefix).unwrap().as_str(), "scripts");
        assert_eq!(prefix.strip_prefix(&prefix), Some(PackagePath::default()));
        let sibling = PackagePath::parse("script-packages/dailies-old/x").unwrap();
        assert_eq!(sibling.strip_prefix(&prefix), None);
        assert_eq!(
            prefix.split_last(),
            Some((PackagePath::parse("script-packages").unwrap(), "dailies"))
        );
    }
}
