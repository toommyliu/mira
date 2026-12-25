use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    packages::{self, Collection, Manifest, ManifestError, Origin},
    script_inputs::{self, Meta},
};

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.display().to_string(),
    )
}

fn metadata(path: &Path) -> Meta {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| script_inputs::read_meta(path, &text))
        .unwrap_or_default()
}

pub(crate) fn read_name(path: &Path) -> String {
    metadata(path).name.unwrap_or_else(|| file_name(path))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CatalogEntry {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) folder: Option<String>,
    pub(crate) source: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceKind {
    Folder,
    Package {
        version: Option<Arc<str>>,
        description: Option<Arc<str>>,
        origin: Option<Origin>,
    },
    Skua {
        origin: Option<Origin>,
    },
}

impl SourceKind {
    pub(crate) fn origin(&self) -> Option<&Origin> {
        match self {
            SourceKind::Folder => None,
            SourceKind::Package { origin, .. } | SourceKind::Skua { origin } => origin.as_ref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScriptSource {
    pub(crate) root: PathBuf,
    pub(crate) name: Arc<str>,
    pub(crate) kind: SourceKind,
    pub(crate) problem: Option<Arc<str>>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ScriptLibrary {
    pub(crate) entries: Vec<CatalogEntry>,
    pub(crate) sources: Vec<ScriptSource>,
    pub(crate) importable: Vec<(String, PathBuf)>,
}

impl ScriptLibrary {
    fn add(&mut self, mut source: ScriptSource, scanned: io::Result<Vec<CatalogEntry>>) {
        let index = Some(self.sources.len());
        match scanned {
            Ok(entries) => {
                self.entries
                    .extend(entries.into_iter().map(|entry| CatalogEntry {
                        source: index,
                        ..entry
                    }));
            }
            Err(error) => {
                tracing::warn!(%error, path = %source.root.display(), "couldn't read a script source");
                source.problem.get_or_insert("Can't read".into());
            }
        }
        self.sources.push(source);
    }
}

pub(crate) fn scan_all(
    built_in: &Path,
    added: &[PathBuf],
    packages: &Path,
    skua: &Path,
) -> ScriptLibrary {
    let mut library = ScriptLibrary::default();
    match scan(built_in) {
        Ok(entries) => library.entries = entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, path = %built_in.display(), "couldn't read the scripts folder");
        }
    }
    for root in added {
        if let Some((source, scripts, _)) = package(root.clone()) {
            library.add(
                ScriptSource {
                    kind: SourceKind::Folder,
                    ..source
                },
                scripts,
            );
            continue;
        }
        let source = ScriptSource {
            root: root.clone(),
            name: file_name(root).into(),
            kind: SourceKind::Folder,
            problem: None,
        };
        library.add(source, scan(root));
    }
    let mut roots: Vec<_> = package_roots(packages)
        .filter(|path| {
            path.join("package.json").is_file() || path.join(packages::RECEIPT).is_file()
        })
        .collect();
    roots.sort();
    let mut installed = Vec::new();
    for (source, scripts, entry) in roots.into_iter().filter_map(package) {
        if let Some(entry) = entry {
            installed.push(entry);
        }
        library.add(source, scripts);
    }
    installed.sort_by(|a, b| a.dir.cmp(&b.dir));
    library.importable = super::modules::importable_from(&installed);
    let mut installed: Vec<&str> = Vec::new();
    for collection in packages::COLLECTIONS {
        let Some((mut source, mut scripts)) = skua_package(collection, skua) else {
            continue;
        };
        if let Some(needed) = collection.needs
            && !installed.contains(&needed.name)
        {
            source.problem = Some(format!("Needs the {} package.", needed.name).into());
            scripts = Ok(Vec::new());
        }
        installed.push(collection.name);
        library.add(source, scripts);
    }
    library
}

fn skua_package(
    collection: &Collection,
    home: &Path,
) -> Option<(ScriptSource, io::Result<Vec<CatalogEntry>>)> {
    let root = home.join(collection.folder);
    let (receipt, problem) = match packages::Receipt::read(&root) {
        Ok(None) => return None,
        Ok(receipt) => (receipt, None),
        Err(problem) => (None, Some(problem.into())),
    };
    let origin = receipt.as_ref().map(packages::Receipt::origin);
    let scripts = skua_entries(collection, &root);
    let source = ScriptSource {
        root,
        name: collection.name.into(),
        kind: SourceKind::Skua { origin },
        problem,
    };
    Some((source, scripts))
}

fn skua_entries(collection: &Collection, root: &Path) -> io::Result<Vec<CatalogEntry>> {
    let mut entries: Vec<CatalogEntry> = collection
        .listed(root)?
        .into_iter()
        .filter_map(|listed| {
            let (folder, _) = listed.path.split_last()?;
            Some(CatalogEntry {
                path: root.join(listed.path.as_str()),
                name: listed.name,
                folder: (!folder.is_root()).then(|| folder.to_string()),
                description: listed.description,
                tags: listed.tags,
                source: None,
            })
        })
        .collect();
    sort_entries(&mut entries);
    Ok(entries)
}

fn sort_entries(entries: &mut [CatalogEntry]) {
    entries.sort_by_cached_key(|entry| {
        (
            entry.folder.as_deref().unwrap_or_default().to_lowercase(),
            entry.name.to_lowercase(),
        )
    });
}

fn package_roots(packages: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(packages)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|item| item.path())
}

struct ManifestFile {
    bytes: Vec<u8>,
    parsed: Result<Manifest, ManifestError>,
}

fn read_manifest(root: &Path) -> io::Result<ManifestFile> {
    let bytes = fs::read(root.join("package.json"))?;
    let parsed = Manifest::parse(&bytes);
    Ok(ManifestFile { bytes, parsed })
}

fn package(
    root: PathBuf,
) -> Option<(
    ScriptSource,
    io::Result<Vec<CatalogEntry>>,
    Option<Installed>,
)> {
    let (origin, problem) = match packages::Receipt::read(&root) {
        Ok(receipt) => (receipt.map(|receipt| receipt.origin()), None),
        Err(problem) => (None, Some(problem.into())),
    };
    let installed = origin.is_some() || problem.is_some();
    let mut source = ScriptSource {
        name: root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
        root,
        kind: SourceKind::Package {
            version: None,
            description: None,
            origin: origin.clone(),
        },
        problem,
    };
    let file = match read_manifest(&source.root) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !installed => return None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            source.problem = Some("Its package.json is missing.".into());
            return Some((source, Ok(Vec::new()), None));
        }
        Err(error) => return Some((source, Err(error), None)),
    };
    let (manifest, entry) = match file.parsed {
        Ok(manifest) => {
            let entry = Installed {
                dir: file_name(&source.root),
                root: source.root.clone(),
                name: manifest.name.clone(),
                manifest: Ok(manifest.clone()),
            };
            (manifest, Some(entry))
        }
        Err(ManifestError::NotAPackage) if !installed => return None,
        Err(error) => {
            source.problem = Some(error.to_string().into());
            let entry = installed_from_file(
                source.root.clone(),
                ManifestFile {
                    bytes: file.bytes,
                    parsed: Err(error),
                },
            );
            return Some((source, Ok(Vec::new()), entry));
        }
    };
    let scripts = match scan(&source.root.join("scripts")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        scanned => scanned,
    };
    source.name = manifest.name.into();
    source.kind = SourceKind::Package {
        version: manifest.version.map(Into::into),
        description: manifest.description.map(Into::into),
        origin,
    };
    Some((source, scripts, entry))
}

fn scan(root: &Path) -> io::Result<Vec<CatalogEntry>> {
    let mut entries = Vec::new();
    visit(root, root, &mut entries)?;
    sort_entries(&mut entries);
    Ok(entries)
}

fn visit(root: &Path, dir: &Path, entries: &mut Vec<CatalogEntry>) -> io::Result<()> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = item.path();
        if item.file_type()?.is_dir() {
            if let Err(error) = visit(root, &path, entries) {
                tracing::warn!(%error, path = %path.display(), "couldn't read a script folder");
            }
            continue;
        }
        let meta = if packages::is_skua_script(&path) {
            if !fs::read_to_string(&path).is_ok_and(|text| text.contains(packages::SKUA_ENTRY)) {
                continue;
            }
            Meta::default()
        } else if packages::runnable(name) {
            metadata(&path)
        } else {
            continue;
        };
        let folder = dir
            .strip_prefix(root)
            .ok()
            .filter(|folder| !folder.as_os_str().is_empty())
            .map(|folder| folder.display().to_string());
        entries.push(CatalogEntry {
            path,
            name: meta.name.unwrap_or_else(|| name.to_owned()),
            folder,
            description: meta.description,
            tags: Vec::new(),
            source: None,
        });
    }
    Ok(())
}

pub(super) struct Installed {
    pub(super) dir: String,
    pub(super) root: PathBuf,
    pub(super) name: String,
    pub(super) manifest: Result<Manifest, ManifestError>,
}

fn installed_from_file(root: PathBuf, file: ManifestFile) -> Option<Installed> {
    let ManifestFile {
        bytes,
        parsed: manifest,
    } = file;
    let name = match &manifest {
        Ok(manifest) => manifest.name.clone(),
        Err(ManifestError::NotAPackage) => return None,
        Err(_) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()?
            .get("name")?
            .as_str()?
            .trim()
            .to_owned(),
    };
    Some(Installed {
        dir: file_name(&root),
        root,
        name,
        manifest,
    })
}

pub(super) fn installed_packages(packages: &Path) -> Vec<Installed> {
    let mut installed: Vec<Installed> = package_roots(packages)
        .filter_map(|root| installed_from_file(root.clone(), read_manifest(&root).ok()?))
        .collect();
    installed.sort_by(|a, b| a.dir.cmp(&b.dir));
    installed
}

pub(super) fn package_root(folder: &Path) -> Result<Option<PathBuf>, String> {
    for scripts in folder
        .ancestors()
        .filter(|dir| dir.file_name() == Some("scripts".as_ref()))
    {
        let Some(root) = scripts.parent() else {
            continue;
        };
        let Ok(file) = read_manifest(root) else {
            continue;
        };
        match file.parsed {
            Ok(_) => return Ok(Some(root.to_owned())),
            Err(ManifestError::NotAPackage) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECEIPT: &str = r#"{"repository":1,"owner":"o","repo":"r","path":"","branch":"main","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{}}"#;

    #[test]
    fn runnable_scripts_follow_folder_order_and_keep_their_source_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (file, text) in [
            ("scripts/.hidden.ts", ""),
            ("scripts/nested/.ignored.js", ""),
            (
                "scripts/nested/name.mjs",
                "export const meta = { name: 'Daily' };",
            ),
            ("scripts/start.mts", ""),
            ("z/Bot.cs", "void ScriptMain() {}"),
            ("z/Helper.cs", "void ScriptMain () {}"),
            ("a/run.ts", ""),
            ("packages/b/package.json", r#"{"name":"First","mira":{}}"#),
            ("packages/b/scripts/b.js", ""),
            ("packages/a/package.json", r#"{"name":"Second","mira":{}}"#),
            ("packages/a/scripts/a.js", ""),
            ("skua/Scripts/.mira-install.json", RECEIPT),
            (
                "skua/Scripts/scripts.json",
                r#"[{"name":"Boost","path":"Free/Spin.cs"}]"#,
            ),
            ("skua/Scripts/Free/Spin.cs", ""),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let ScriptLibrary {
            entries: listed,
            sources,
            ..
        } = scan_all(
            &root.join("scripts"),
            &[root.join("z"), root.join("a")],
            &root.join("packages"),
            &root.join("skua"),
        );
        let rows: Vec<_> = listed
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.folder.as_deref(),
                    entry.source.map(|i| sources[i].name.as_ref()),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("start.mts", None, None),
                ("Daily", Some("nested"), None),
                ("Bot.cs", None, Some("z")),
                ("run.ts", None, Some("a")),
                ("a.js", None, Some("Second")),
                ("b.js", None, Some("First")),
                ("Boost", Some("Free"), Some("Skua")),
            ]
        );
        assert_eq!(listed[1].path, root.join("scripts/nested/name.mjs"));
        assert_eq!(listed[6].path, root.join("skua/Scripts/Free/Spin.cs"));
    }

    #[test]
    fn scripts_without_an_index_are_listed_from_their_headers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let main = "class Bot { void ScriptMain(IScriptInterface bot) {} }";
        for (file, header, body) in [
            ("skua/Scripts/.mira-install.json", RECEIPT, ""),
            ("skua/Scripts/scripts.json", "[]", ""),
            ("skua/UltrasLW/.mira-install.json", RECEIPT, ""),
            ("skua/UltrasLW/README.md", "ScriptMain(", ""),
            (
                "skua/UltrasLW/CoreLoneWolf.cs",
                "/*\nname: Core LoneWolf\n*/\n",
                main,
            ),
            (
                "skua/UltrasLW/Extras/Helper.cs",
                "/*\nname: Helper\n*/\n",
                "class Helper {}",
            ),
            (
                "skua/UltrasLW/UltraDage_LW.cs",
                "\u{feff}/*\r\nname: Ultra Dage LW\r\ndescription: Four players: one taunts.\r\ntags: ultra, Dage, null, DAGE\r\n*/\r\n",
                main,
            ),
            (
                "skua/UltrasLW/Extras/Unknown.cs",
                "/*\nname: null\ndescription: null\ntags: null\n*/\n",
                main,
            ),
            ("skua/UltrasLW/Extras/Bare.cs", "// name: Ignored\n", main),
            ("skua/UltrasLW/.Hidden.cs", "", main),
            ("skua/UltrasLW/.github/Template.cs", "", main),
            ("added/Loose.cs", "/*\nname: Loose bot\n*/\n", main),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{header}{body}")).unwrap();
        }
        let scan = || {
            scan_all(
                &root.join("scripts"),
                &[root.join("added")],
                &root.join("packages"),
                &root.join("skua"),
            )
        };
        let library = scan();
        let listed: Vec<_> = library
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.source.map(|index| &*library.sources[index].name),
                    entry.folder.as_deref(),
                    entry.name.as_str(),
                    entry.description.as_deref(),
                    entry.tags.join(","),
                )
            })
            .collect();
        let ultras = Some("UltrasLW");
        let extras = Some("Extras");
        assert_eq!(
            listed,
            [
                (Some("added"), None, "Loose.cs", None, String::new()),
                (
                    ultras,
                    None,
                    "Ultra Dage LW",
                    Some("Four players: one taunts."),
                    "ultra,Dage".into()
                ),
                (ultras, extras, "Bare.cs", None, String::new()),
                (ultras, extras, "Unknown.cs", None, String::new()),
            ]
        );
        assert_eq!(library.sources[2].problem, None);

        fs::remove_dir_all(root.join("skua/Scripts")).unwrap();
        let library = scan();
        assert_eq!(library.entries.len(), 1);
        assert_eq!(&*library.sources[1].name, "UltrasLW");
        assert_eq!(
            library.sources[1].problem.as_deref(),
            Some("Needs the Skua package.")
        );
    }

    #[test]
    fn a_package_without_scripts_can_still_export_a_module() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let packages = root.join("packages");
        let package = packages.join("helpers");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":" Helpers ","mira":{},"main":"index.ts"}"#,
        )
        .unwrap();
        fs::write(package.join("index.ts"), "").unwrap();
        let library = scan_all(&root.join("scripts"), &[], &packages, &root.join("skua"));
        assert!(library.entries.is_empty());
        assert_eq!(library.sources.len(), 1);
        assert_eq!(&*library.sources[0].name, "Helpers");
        assert_eq!(library.sources[0].problem, None);
        let installed = installed_packages(&packages);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].dir, "helpers");
        assert_eq!(installed[0].name, "Helpers");
        assert_eq!(
            installed[0].manifest.as_ref().unwrap().main.as_deref(),
            Some("index.ts")
        );
    }

    #[test]
    fn the_library_lists_runnable_scripts_grouped_by_source() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path();
        let built_in = temp.join("scripts");
        let community = temp.join("community");
        let missing = temp.join("unplugged");
        let authoring = temp.join("authoring");
        let packages = temp.join("packages");
        let skua = temp.join("skua");
        assert_eq!(
            scan_all(&built_in, &[], &packages, &skua),
            ScriptLibrary::default()
        );
        for (file, contents) in [
            (
                "scripts/zeta.ts",
                "export const meta = { name: \"Alchemy\", description: \"Brews potions.\" } satisfies Meta;",
            ),
            ("scripts/Alpha.js", ""),
            ("scripts/notes.txt", ""),
            ("scripts/types.d.ts", ""),
            ("scripts/farming/daily.mts", ""),
            ("scripts/farming/hunt.ts", ""),
            ("scripts/node_modules/lib/index.js", ""),
            ("scripts/.git/hook.js", ""),
            ("community/daily.ts", "export const meta = { name: 5 };"),
            ("community/bosses/dage.ts", ""),
            (
                "community/bosses/Gold.cs",
                "public class Gold { public void ScriptMain(IScriptInterface bot) { } }",
            ),
            (
                "community/bosses/Helper.cs",
                "public static class Helper { }",
            ),
            (
                "authoring/package.json",
                r#"{"name":"Work in progress","mira":{}}"#,
            ),
            ("authoring/scripts/draft.ts", ""),
            ("authoring/lib/helper.ts", ""),
            (
                "packages/dailies/package.json",
                r#"{"name":"@lucent/dailies","version":"0.0.3","description":"Daily runs.","mira":{}}"#,
            ),
            ("packages/dailies/scripts/spin.ts", ""),
            ("packages/dailies/lib/wheel.ts", ""),
            ("packages/broken/package.json", "{"),
            ("packages/broken/.mira-install.json", RECEIPT),
            ("packages/deleted/.mira-install.json", RECEIPT),
            ("packages/deleted/scripts/spin.ts", ""),
            ("packages/stripped/package.json", r#"{"name":"left-pad"}"#),
            ("packages/stripped/.mira-install.json", RECEIPT),
            (
                "packages/future/package.json",
                r#"{"name":"Future","mira":{"requires":"999.0.0"}}"#,
            ),
            ("packages/future/scripts/later.ts", ""),
            ("packages/npm/package.json", r#"{"name":"left-pad"}"#),
            ("packages/npm/scripts/pad.ts", ""),
            ("packages/not-a-package/loose.ts", ""),
            ("skua/Scripts/.mira-install.json", RECEIPT),
            (
                "skua/Scripts/scripts.json",
                r#"[{"name":"null","path":"CoreBots.cs"},{"name":"Free Daily Boost","description":"Claims the free daily boost.","tags":["daily","boost","null","","Daily"],"path":"Dailies/FreeDailyBoost.cs"},{"name":"No details","description":"null","tags":["null"],"path":"Other/NoDetails.cs"},{"name":"Gone","path":"Gone.cs"},{"name":"Escape","path":"../outside.cs"}]"#,
            ),
            ("skua/Scripts/CoreBots.cs", ""),
            ("skua/Scripts/Other/NoDetails.cs", ""),
            ("skua/Scripts/Dailies/FreeDailyBoost.cs", ""),
            ("skua/outside.cs", ""),
        ] {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        let library = scan_all(
            &built_in,
            &[community.clone(), missing.clone(), authoring.clone()],
            &packages,
            &skua,
        );
        let listed: Vec<(Option<usize>, Option<&str>, &str)> = library
            .entries
            .iter()
            .map(|entry| (entry.source, entry.folder.as_deref(), entry.name.as_ref()))
            .collect();
        assert_eq!(
            listed,
            [
                (None, None, "Alchemy"),
                (None, None, "Alpha.js"),
                (None, Some("farming"), "daily.mts"),
                (None, Some("farming"), "hunt.ts"),
                (Some(0), None, "daily.ts"),
                (Some(0), Some("bosses"), "dage.ts"),
                (Some(0), Some("bosses"), "Gold.cs"),
                (Some(2), None, "draft.ts"),
                (Some(4), None, "spin.ts"),
                (Some(8), Some("Dailies"), "Free Daily Boost"),
                (Some(8), Some("Other"), "No details"),
            ]
        );
        assert_eq!(
            library.entries[0].description.as_deref(),
            Some("Brews potions.")
        );
        let skua_details: Vec<(Option<&str>, Vec<&str>)> = library
            .entries
            .iter()
            .filter(|entry| entry.source == Some(8))
            .map(|entry| {
                (
                    entry.description.as_deref(),
                    entry.tags.iter().map(|tag| tag.as_ref()).collect(),
                )
            })
            .collect();
        assert_eq!(
            skua_details,
            [
                (Some("Claims the free daily boost."), vec!["daily", "boost"]),
                (None, vec![]),
            ]
        );
        let sources: Vec<(&Path, &str, Option<&str>)> = library
            .sources
            .iter()
            .map(|source| {
                (
                    source.root.as_path(),
                    source.name.as_ref(),
                    source.problem.as_deref(),
                )
            })
            .collect();
        let invalid = sources[3].2.unwrap();
        assert!(
            invalid.starts_with("Its package.json isn't valid: "),
            "{invalid}"
        );
        assert_eq!(
            sources,
            [
                (community.as_path(), "community", None),
                (missing.as_path(), "unplugged", Some("Can't read")),
                (authoring.as_path(), "Work in progress", None),
                (packages.join("broken").as_path(), "broken", Some(invalid)),
                (packages.join("dailies").as_path(), "@lucent/dailies", None),
                (
                    packages.join("deleted").as_path(),
                    "deleted",
                    Some("Its package.json is missing.")
                ),
                (
                    packages.join("future").as_path(),
                    "future",
                    Some("Needs Mira 999.0.0 or newer.")
                ),
                (
                    packages.join("stripped").as_path(),
                    "stripped",
                    Some("This isn't a Mira script package.")
                ),
                (skua.join("Scripts").as_path(), "Skua", None),
            ]
        );
        for index in [3, 5, 7] {
            assert!(matches!(
                &library.sources[index].kind,
                SourceKind::Package { origin: Some(origin), .. }
                    if origin.url == "https://github.com/o/r"
            ));
        }
        assert_eq!(library.sources[2].kind, SourceKind::Folder);
        assert_eq!(
            library.sources[4].kind,
            SourceKind::Package {
                version: Some("0.0.3".into()),
                description: Some("Daily runs.".into()),
                origin: None,
            }
        );
    }

    #[test]
    fn scan_all_importable_matches_module_discovery_with_conflicts_and_broken_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let packages = dir.path().join("packages");
        let write = |rel: &str, text: &str| {
            let path = packages.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(
            "a-valid/package.json",
            r#"{"name":"@mira/valid","main":"index.ts","mira":{}}"#,
        );
        write("a-valid/index.ts", "export const ok = true;");
        write(
            "b-dup-good/package.json",
            r#"{"name":"@mira/dup","main":"index.ts","mira":{}}"#,
        );
        write("b-dup-good/index.ts", "export const dup = 1;");
        write(
            "c-dup-broken/package.json",
            r#"{"name":"@mira/dup","mira":{"minVersion":"999.0.0"}}"#,
        );
        write("d-not-pkg/package.json", r#"{"name":"plain"}"#);
        write(
            "e-scripts-only/package.json",
            r#"{"name":"@mira/no-main","mira":{}}"#,
        );
        write(
            "e-scripts-only/scripts/run.ts",
            "export default function* () {}",
        );

        let library = scan_all(
            &dir.path().join("scripts"),
            &[],
            &packages,
            &dir.path().join("skua"),
        );
        let expected_main = fs::canonicalize(packages.join("a-valid/index.ts")).unwrap();
        assert_eq!(
            library.importable,
            vec![("@mira/valid".to_owned(), expected_main)]
        );
        assert_eq!(
            library.importable,
            super::super::modules::importable(&packages)
        );
    }
}
