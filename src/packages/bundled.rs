use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{Manifest, PackagePath, github::Locator, store::PackageStore};

const REPOSITORY: u64 = 1_467_257_118;
const OWNER: &str = "toommyliu";
const REPO: &str = "mira";
const BRANCH: &str = "main";
const FOLDER: &str = "script-packages";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recommended {
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) locator: Locator,
}

pub(crate) fn resources() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.parent()?.join("Resources"))
}

pub(crate) fn recommended(resources: &Path, store: &PackageStore) -> Vec<Recommended> {
    let Ok(entries) = fs::read_dir(resources.join(FOLDER)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    let installed: Vec<PackagePath> = store
        .receipts()
        .into_iter()
        .filter(|(_, receipt)| receipt.repository == REPOSITORY)
        .map(|(_, receipt)| receipt.path)
        .collect();
    names
        .into_iter()
        .filter_map(|name| {
            let path = PackagePath::parse(FOLDER)?.join(&name)?;
            if installed.contains(&path) {
                return None;
            }
            let bytes = fs::read(resources.join(FOLDER).join(&name).join("package.json")).ok()?;
            let manifest = Manifest::parse(&bytes).ok()?;
            Some(Recommended {
                name: manifest.name,
                description: manifest.description,
                locator: Locator {
                    owner: OWNER.into(),
                    repo: REPO.into(),
                    branch: Some(BRANCH.into()),
                    path,
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::{
        Kind,
        archive::tests::scratch,
        store::{
            Receipt,
            tests::{Bin, receipt, stage_files},
        },
    };

    fn bundle(root: &Path) -> PathBuf {
        let resources = root.join("Resources");
        for (file, text) in [
            (
                "dailies/package.json",
                r#"{"name":"Dailies","description":"Daily runs.","mira":{}}"#,
            ),
            ("dailies/scripts/spin.ts", "spin"),
            ("weekly/package.json", r#"{"name":"Weekly","mira":{}}"#),
            ("weekly/scripts/boss.ts", "boss"),
        ] {
            let path = resources.join(FOLDER).join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        resources
    }

    #[test]
    fn bundled_packages_are_recommended_until_installed() {
        let root = scratch("bundled");
        let resources = bundle(&root);
        let (_bin, trash) = Bin::new(&root);
        let store = PackageStore::new(root.join("packages"), trash, Kind::Mira);
        let names = |store: &PackageStore| -> Vec<String> {
            recommended(&resources, store)
                .into_iter()
                .map(|package| package.name)
                .collect()
        };
        assert_eq!(names(&store), ["Dailies", "Weekly"]);

        let (staged, files) = stage_files(&store, &[("scripts/spin.ts", "spin")]);
        let dailies = Receipt {
            repository: REPOSITORY,
            owner: OWNER.into(),
            repo: REPO.into(),
            path: PackagePath::parse("script-packages/dailies").unwrap(),
            ..receipt(files)
        };
        store
            .publish(staged, "toommyliu-mira-dailies", &dailies)
            .unwrap();
        let left = recommended(&resources, &store);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, "Weekly");
        assert_eq!(left[0].locator.path.as_str(), "script-packages/weekly");

        let empty = scratch("bundled");
        assert!(recommended(&empty, &store).is_empty());
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(empty).unwrap();
    }
}
