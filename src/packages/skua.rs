use std::{fs, io, path::Path, ptr};

use super::{
    PackagePath, RECEIPT, Recommended,
    github::Locator,
    store::{self, PackageStore, Receipt},
};

pub(crate) struct Collection {
    pub(crate) folder: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    owner: &'static str,
    repo: &'static str,
    branch: &'static str,
    required: &'static [&'static str],
    listing: Listing,
    pub(crate) needs: Option<&'static Collection>,
}

enum Listing {
    Index(&'static str),
    Headers,
}

pub(crate) static SKUA: Collection = Collection {
    folder: "Scripts",
    name: "Skua",
    description: "Skua scripts from auqw/Scripts.",
    owner: "auqw",
    repo: "Scripts",
    branch: "Skua",
    required: &["CoreBots.cs"],
    listing: Listing::Index("scripts.json"),
    needs: None,
};

pub(crate) static ULTRAS_LW: Collection = Collection {
    folder: "UltrasLW",
    name: "UltrasLW",
    description: "Army scripts for ultra bosses and dungeons from l0newolf12/UltrasLW.",
    owner: "l0newolf12",
    repo: "UltrasLW",
    branch: "main",
    required: &["CoreLoneWolf.cs"],
    listing: Listing::Headers,
    needs: Some(&SKUA),
};

pub(crate) static COLLECTIONS: [&Collection; 2] = [&SKUA, &ULTRAS_LW];

pub(crate) struct Listed {
    pub(crate) path: PackagePath,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) tags: Vec<String>,
}

impl Collection {
    pub(crate) fn at(locator: &Locator) -> Option<&'static Self> {
        COLLECTIONS.into_iter().find(|collection| {
            collection.repository(&locator.owner, &locator.repo)
                && locator.path.is_root()
                && locator
                    .branch
                    .as_deref()
                    .is_none_or(|branch| branch == collection.branch)
        })
    }

    pub(super) fn in_folder(folder: &str) -> Option<&'static Self> {
        COLLECTIONS
            .into_iter()
            .find(|collection| collection.folder == folder)
    }

    pub(super) fn of(receipt: &Receipt) -> Option<&'static Self> {
        COLLECTIONS
            .into_iter()
            .find(|collection| collection.recognizes(receipt))
    }

    pub(super) fn repository(&self, owner: &str, repo: &str) -> bool {
        owner.eq_ignore_ascii_case(self.owner) && repo.eq_ignore_ascii_case(self.repo)
    }

    pub(super) fn required(&self) -> &'static [&'static str] {
        self.required
    }

    pub(super) fn index(&self) -> Option<&'static str> {
        match self.listing {
            Listing::Index(file) => Some(file),
            Listing::Headers => None,
        }
    }

    fn recognizes(&self, receipt: &Receipt) -> bool {
        receipt.repository != 0
            && self.repository(&receipt.owner, &receipt.repo)
            && receipt.branch == self.branch
            && receipt.path.is_root()
            && self
                .required
                .iter()
                .copied()
                .chain(self.index())
                .all(|name| {
                    receipt
                        .files
                        .contains_key(&PackagePath::parse(name).unwrap())
                })
    }

    pub(super) fn receipt(&self, store: &PackageStore) -> Result<Option<Receipt>, String> {
        let root = store.package(self.folder);
        let invalid = || {
            tracing::warn!(path = %root.display(), "couldn't verify an installed package");
            format!(
                "Couldn't verify the {} package. Reinstall it or check the folder.",
                self.name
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
            .filter(|receipt| self.recognizes(receipt))
            .ok_or_else(invalid)?;
        Ok(Some(receipt))
    }

    pub(super) fn locator(&self) -> Locator {
        Locator {
            owner: self.owner.into(),
            repo: self.repo.into(),
            branch: Some(self.branch.into()),
            path: PackagePath::default(),
        }
    }

    pub(crate) fn listed(&self, root: &Path) -> io::Result<Vec<Listed>> {
        match self.listing {
            Listing::Index(file) => indexed(root, file),
            Listing::Headers => described(root),
        }
    }
}

pub(super) fn recommended(store: &PackageStore) -> Vec<Recommended> {
    let installed: Vec<&Collection> = COLLECTIONS
        .into_iter()
        .filter(|collection| matches!(collection.receipt(store), Ok(Some(_))))
        .collect();
    let has = |wanted: &Collection| installed.iter().any(|have| ptr::eq(*have, wanted));
    COLLECTIONS
        .into_iter()
        .filter(|collection| !has(collection) && collection.needs.is_none_or(has))
        .map(|collection| Recommended {
            name: collection.name.into(),
            description: Some(collection.description.into()),
            locator: collection.locator(),
        })
        .collect()
}

fn indexed(root: &Path, file: &str) -> io::Result<Vec<Listed>> {
    #[derive(serde::Deserialize)]
    struct Raw {
        name: Option<String>,
        description: Option<String>,
        tags: Option<Vec<String>>,
        path: String,
    }
    let raw: Vec<Raw> =
        serde_json::from_slice(&fs::read(root.join(file))?).map_err(io::Error::other)?;
    Ok(raw
        .into_iter()
        .filter_map(|raw| {
            let name = known(raw.name.as_deref())?;
            let path = PackagePath::parse(&raw.path)?;
            let file = root.join(path.as_str());
            if !(super::is_skua_script(&file) && file.is_file()) {
                return None;
            }
            Some(Listed {
                path,
                name,
                description: known(raw.description.as_deref()),
                tags: tags(raw.tags.iter().flatten().map(String::as_str)),
            })
        })
        .collect())
}

fn described(root: &Path) -> io::Result<Vec<Listed>> {
    let mut listed = Vec::new();
    store::visit(root, root, &mut Vec::new(), &mut |path, file| {
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let hidden = path.as_str().split('/').any(|part| part.starts_with('.'));
        if hidden || !super::is_skua_script(file) || name.starts_with("Core") {
            return Ok(());
        }
        let text = match fs::read(file) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => {
                tracing::warn!(%error, path = %file.display(), "couldn't read a script");
                return Ok(());
            }
        };
        if text.contains(super::SKUA_ENTRY) {
            listed.push(Listed {
                path,
                name: header(&text, "name").unwrap_or(name),
                description: header(&text, "description"),
                tags: tags(
                    header(&text, "tags")
                        .iter()
                        .flat_map(|tags| tags.split(',')),
                ),
            });
        }
        Ok(())
    })?;
    Ok(listed)
}

fn header(text: &str, field: &str) -> Option<String> {
    let (header, _) = text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .strip_prefix("/*")?
        .split_once("*/")?;
    header.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(field)
            .then(|| known(Some(value)))?
    })
}

fn tags<'a>(raw: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in raw.filter_map(|tag| known(Some(tag))) {
        if !tags.iter().any(|kept| kept.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
    tags
}

fn known(text: Option<&str>) -> Option<String> {
    let text = text?.trim();
    (!text.is_empty() && !text.eq_ignore_ascii_case("null")).then(|| text.to_owned())
}
