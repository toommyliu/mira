use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use serde_json::Value;
use tracing::warn;

use super::modules::importable;

include!(concat!(env!("OUT_DIR"), "/script_types.rs"));

const STAMP: &str = "version";
const CONFIG: &str = "tsconfig.json";

static WRITING: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Mutex::default);
static PACKAGE_LINK_REVISION: AtomicU64 = AtomicU64::new(0);

fn writing() -> MutexGuard<'static, HashMap<PathBuf, u64>> {
    WRITING.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn begin_package_link() -> u64 {
    PACKAGE_LINK_REVISION.fetch_add(1, Ordering::SeqCst) + 1
}

pub(crate) fn install_types(dir: &Path) -> io::Result<()> {
    let _writing = writing();
    let stamp = dir.join(STAMP);
    if fs::read_to_string(&stamp).is_ok_and(|stamp| stamp == VERSION) {
        return Ok(());
    }
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() => remove_unlisted(dir, dir)?,
        Ok(_) => fs::remove_file(dir)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for (path, text) in FILES {
        let path = dir.join(path);
        if fs::read(&path).is_ok_and(|current| current == text.as_bytes()) {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
    }
    fs::write(stamp, VERSION)
}

fn remove_unlisted(root: &Path, dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            remove_unlisted(root, &path)?;
            if fs::read_dir(&path)?.next().is_none() {
                fs::remove_dir(&path)?;
            }
        } else if !kind.is_file()
            || !FILES.iter().any(|(listed, _)| {
                path.strip_prefix(root)
                    .is_ok_and(|path| path == Path::new(listed))
            })
        {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

pub(crate) fn link_packages(types: &Path, packages: &Path) {
    let mut latest = writing();
    let revision = begin_package_link();
    let mapped = importable(packages);
    if let Err(error) = map_packages(types, &mapped, revision, &mut latest) {
        warn!(%error, path = %types.display(), "couldn't map the installed packages for editors");
    }
}

pub(crate) fn link_importable(types: &Path, importable: &[(String, PathBuf)], revision: u64) {
    let mut latest = writing();
    if let Err(error) = map_packages(types, importable, revision, &mut latest) {
        warn!(%error, path = %types.display(), "couldn't map the installed packages for editors");
    }
}

fn map_packages(
    types: &Path,
    importable: &[(String, PathBuf)],
    revision: u64,
    latest: &mut HashMap<PathBuf, u64>,
) -> io::Result<()> {
    if latest.get(types).is_some_and(|&written| written > revision) {
        return Ok(());
    }
    let base = FILES
        .iter()
        .find(|(path, _)| *path == CONFIG)
        .map(|(_, text)| *text)
        .expect("the script types include a tsconfig.json");
    let mut config: Value = serde_json::from_str(base)?;
    let paths = config
        .pointer_mut("/compilerOptions/paths")
        .and_then(Value::as_object_mut)
        .expect("the script types' tsconfig.json maps paths");
    for (name, main) in importable {
        paths
            .entry(name.clone())
            .or_insert_with(|| serde_json::json!([main]));
    }
    let text = format!("{}\n", serde_json::to_string_pretty(&config)?);
    let target = types.join(CONFIG);
    if fs::read_to_string(&target).is_ok_and(|current| current == text) {
        latest.insert(types.to_path_buf(), revision);
        return Ok(());
    }
    let partial = target.with_extension("json.partial");
    match fs::write(&partial, text) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(()) => {
            fs::rename(partial, target)?;
            latest.insert(types.to_path_buf(), revision);
            Ok(())
        }
    }
}

pub(crate) fn link_types<'a>(folders: impl IntoIterator<Item = &'a Path>, types: &Path) {
    for folder in folders {
        if let Err(error) = link(folder, types) {
            warn!(%error, path = %folder.display(), "couldn't add a tsconfig.json");
        }
    }
}

fn link(folder: &Path, types: &Path) -> io::Result<()> {
    let config = serde_json::json!({ "extends": types.join(CONFIG) });
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(folder.join("tsconfig.json"));
    let mut file = match created {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
            ) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    writeln!(file, "{}", serde_json::to_string_pretty(&config)?)
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::fs::{MetadataExt, symlink},
        path::PathBuf,
    };

    use super::*;

    fn scratch() -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let dir =
            std::env::temp_dir().join(format!("mira-typings-{:x}", u64::from_ne_bytes(random)));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn install_writes_once_and_replaces_stale_types() {
        let root = scratch();
        let types = root.join("types");

        install_types(&types).unwrap();
        assert_eq!(fs::read_to_string(types.join(STAMP)).unwrap(), VERSION);
        for (path, text) in FILES {
            assert_eq!(fs::read_to_string(types.join(path)).unwrap(), *text);
        }

        let config = types.join("tsconfig.json");
        fs::write(&config, "edited").unwrap();
        install_types(&types).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), "edited");

        let declarations = types.join("node_modules/mira/mira.d.ts");
        let inode = |path: &Path| fs::metadata(path).unwrap().ino();
        let watched = (inode(&types), inode(&declarations));
        fs::write(types.join(STAMP), "stale").unwrap();
        fs::write(&declarations, "stale").unwrap();
        fs::write(types.join("unknown.d.ts"), "").unwrap();
        install_types(&types).unwrap();
        assert_ne!(fs::read_to_string(&config).unwrap(), "edited");
        assert_ne!(fs::read_to_string(&declarations).unwrap(), "stale");
        assert_eq!(fs::read_to_string(types.join(STAMP)).unwrap(), VERSION);
        assert!(!types.join("unknown.d.ts").exists());
        assert_eq!((inode(&types), inode(&declarations)), watched);

        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.d.ts"), "keep").unwrap();
        fs::remove_file(&declarations).unwrap();
        symlink(outside.join("keep.d.ts"), &declarations).unwrap();
        fs::write(types.join(STAMP), "stale").unwrap();
        install_types(&types).unwrap();
        assert!(fs::symlink_metadata(&declarations).unwrap().is_file());
        fs::remove_dir_all(&types).unwrap();
        symlink(&outside, &types).unwrap();
        install_types(&types).unwrap();
        assert!(fs::symlink_metadata(&types).unwrap().is_dir());
        assert_eq!(
            fs::read_to_string(outside.join("keep.d.ts")).unwrap(),
            "keep"
        );

        let package = types.join("node_modules/mira");
        fs::remove_dir_all(&package).unwrap();
        fs::write(&package, "").unwrap();
        fs::write(types.join(STAMP), "stale").unwrap();
        install_types(&types).unwrap();
        assert!(declarations.is_file());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn installed_packages_map_to_their_main_for_editors() {
        let root = scratch();
        let types = root.join("types");
        let packages = root.join("packages");
        install_types(&types).unwrap();
        let add = |dir: &str, name: &str| {
            let package = packages.join(dir);
            fs::create_dir_all(&package).unwrap();
            fs::write(
                package.join("package.json"),
                format!(r#"{{"name":"{name}","main":"index.ts","mira":{{}}}}"#),
            )
            .unwrap();
            fs::write(package.join("index.ts"), "").unwrap();
            fs::canonicalize(package.join("index.ts")).unwrap()
        };
        let paths = || {
            let config: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(types.join(CONFIG)).unwrap()).unwrap();
            config["compilerOptions"]["paths"].clone()
        };

        let dailies = add("o-dailies", "@mira/dailies");
        add("o-mira", "mira");
        add("o-twin", "twin");
        add("p-twin", "twin");
        link_packages(&types, &packages);
        let mapped = paths();
        assert_eq!(mapped["@mira/dailies"], serde_json::json!([dailies]));
        assert_eq!(mapped["mira"], serde_json::json!(["./mira.d.ts"]));
        assert!(mapped.get("twin").is_none());

        fs::remove_dir_all(packages.join("o-dailies")).unwrap();
        link_packages(&types, &packages);
        assert!(paths().get("@mira/dailies").is_none());
        assert!(paths().get("effect").is_some());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn link_creates_a_tsconfig_only_where_none_exists() {
        let root = scratch();
        let types = root.join("types");
        let empty = root.join("empty");
        let owned = root.join("owned");
        fs::create_dir_all(&empty).unwrap();
        fs::create_dir_all(&owned).unwrap();
        fs::write(owned.join("tsconfig.json"), "{ \"mine\": true }").unwrap();

        for _ in 0..2 {
            link(&empty, &types).unwrap();
            link(&owned, &types).unwrap();
            link(&root.join("missing"), &types).unwrap();
        }

        let linked: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(empty.join("tsconfig.json")).unwrap())
                .unwrap();
        assert_eq!(
            linked,
            serde_json::json!({ "extends": types.join("tsconfig.json") })
        );
        assert_eq!(
            fs::read_to_string(owned.join("tsconfig.json")).unwrap(),
            "{ \"mine\": true }"
        );
        assert!(!root.join("missing").exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_package_mapping_cannot_overwrite_a_newer_package_link() {
        let root = scratch();
        let types = root.join("types");
        let packages = root.join("packages");
        install_types(&types).unwrap();
        fs::create_dir_all(packages.join("old")).unwrap();
        fs::write(
            packages.join("old/package.json"),
            r#"{"name":"@mira/old","main":"index.ts","mira":{}}"#,
        )
        .unwrap();
        fs::write(packages.join("old/index.ts"), "export const v = 1;").unwrap();

        let stale_rev = begin_package_link();
        let stale = importable(&packages);

        fs::remove_dir_all(packages.join("old")).unwrap();
        fs::create_dir_all(packages.join("fresh")).unwrap();
        fs::write(
            packages.join("fresh/package.json"),
            r#"{"name":"@mira/fresh","main":"index.ts","mira":{}}"#,
        )
        .unwrap();
        fs::write(packages.join("fresh/index.ts"), "export const v = 2;").unwrap();
        link_packages(&types, &packages);

        link_importable(&types, &stale, stale_rev);

        let config: Value =
            serde_json::from_str(&fs::read_to_string(types.join(CONFIG)).unwrap()).unwrap();
        let paths = config["compilerOptions"]["paths"].as_object().unwrap();
        assert!(paths.get("@mira/fresh").is_some());
        assert!(paths.get("@mira/old").is_none());

        fs::remove_dir_all(root).unwrap();
    }
}
