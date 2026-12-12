use std::{fs, io, path::Path};

use super::{
    PackagePath, RECEIPT, Recommended,
    github::Locator,
    store::{Receipt, Store},
};

pub(crate) const FOLDER: &str = "Scripts";
pub(crate) const NAME: &str = "Skua";
pub(crate) const DESCRIPTION: &str = "Scripts by auqw. Selecting a script can run C#.";
const OWNER: &str = "auqw";
const REPO: &str = "Scripts";
pub(crate) const BRANCH: &str = "Skua";

pub(crate) struct Listed {
    pub(crate) path: PackagePath,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) tags: Vec<String>,
}

pub(crate) fn listed(root: &Path) -> io::Result<Vec<Listed>> {
    #[derive(serde::Deserialize)]
    struct Raw {
        name: Option<String>,
        description: Option<String>,
        #[serde(default)]
        tags: Option<Vec<String>>,
        path: String,
    }
    let raw: Vec<Raw> =
        serde_json::from_slice(&fs::read(root.join("scripts.json"))?).map_err(io::Error::other)?;
    Ok(raw
        .into_iter()
        .filter_map(|raw| {
            let name = known(raw.name)?;
            let path = PackagePath::parse(&raw.path)?;
            let file = root.join(path.as_str());
            if !(crate::scripting::is_skua(&file) && file.is_file()) {
                return None;
            }
            let mut tags: Vec<String> = Vec::new();
            for tag in raw
                .tags
                .into_iter()
                .flatten()
                .filter_map(|tag| known(Some(tag)))
            {
                if !tags.iter().any(|kept| kept.eq_ignore_ascii_case(&tag)) {
                    tags.push(tag);
                }
            }
            Some(Listed {
                path,
                name,
                description: known(raw.description),
                tags,
            })
        })
        .collect())
}

fn known(text: Option<String>) -> Option<String> {
    let text = text?.trim().to_owned();
    (!text.is_empty() && !text.eq_ignore_ascii_case("null")).then_some(text)
}

pub(crate) fn is(locator: &Locator) -> bool {
    repository(&locator.owner, &locator.repo)
        && locator.path.is_root()
        && locator
            .branch
            .as_deref()
            .is_none_or(|branch| branch == BRANCH)
}

pub(super) fn repository(owner: &str, repo: &str) -> bool {
    owner.eq_ignore_ascii_case(OWNER) && repo.eq_ignore_ascii_case(REPO)
}

pub(super) fn receipt(store: &Store) -> Result<Option<Receipt>, String> {
    let root = store.package(FOLDER);
    let invalid = || {
        format!(
            "Mira can’t verify the Skua installation at {}.",
            root.display()
        )
    };
    store.check_root().map_err(|error| error.to_string())?;
    match root.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(metadata) if metadata.is_dir() => {}
        _ => return Err(invalid()),
    }
    if !root
        .join(RECEIPT)
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
    {
        return Err(invalid());
    }
    let receipt = Receipt::read(&root)?
        .filter(recognizes)
        .ok_or_else(invalid)?;
    Ok(Some(receipt))
}

impl Receipt {
    pub(crate) fn installed_skua(&self, root: &Path) -> bool {
        recognizes(self)
            && !root.is_symlink()
            && !root.join(RECEIPT).is_symlink()
            && root.parent().is_some_and(|home| !home.is_symlink())
    }
}

pub(super) fn recognizes(receipt: &Receipt) -> bool {
    receipt.repository != 0
        && repository(&receipt.owner, &receipt.repo)
        && receipt.branch == BRANCH
        && receipt.path.is_root()
        && ["CoreBots.cs", "scripts.json"].iter().all(|name| {
            receipt
                .files
                .contains_key(&PackagePath::parse(name).unwrap())
        })
}

pub(super) fn locator() -> Locator {
    Locator {
        owner: OWNER.into(),
        repo: REPO.into(),
        branch: Some(BRANCH.into()),
        path: PackagePath::default(),
    }
}

pub(super) fn recommended() -> Recommended {
    Recommended {
        name: NAME.into(),
        description: Some(DESCRIPTION.into()),
        locator: locator(),
    }
}
