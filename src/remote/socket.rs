use std::{
    ffi::{CStr, OsStr},
    fs::{self, DirBuilder, Permissions},
    io,
    os::unix::{
        ffi::OsStrExt as _,
        fs::{DirBuilderExt as _, FileTypeExt as _, MetadataExt as _, PermissionsExt as _},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

const SUN_PATH: usize = 104;

pub(crate) fn path() -> io::Result<PathBuf> {
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    let length = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if length == 0 || length > buffer.len() {
        return Err(io::Error::last_os_error());
    }
    let temp = CStr::from_bytes_until_nul(&buffer).map_err(io::Error::other)?;
    let path = Path::new(OsStr::from_bytes(temp.to_bytes())).join("mira/cli.sock");
    fits(&path)?;
    Ok(path)
}

pub(crate) fn mine(uid: u32) -> bool {
    uid == unsafe { libc::geteuid() }
}

fn fits(path: &Path) -> io::Result<()> {
    if path.as_os_str().len() < SUN_PATH {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidFilename,
        format!(
            "The command line socket path is longer than macOS allows: {}",
            path.display()
        ),
    ))
}

pub(super) struct Bound {
    path: PathBuf,
    identity: (u64, u64),
}

impl Drop for Bound {
    fn drop(&mut self) {
        let ours = fs::symlink_metadata(&self.path)
            .is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == self.identity);
        if ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) fn bind(path: &Path) -> io::Result<(UnixListener, Bound)> {
    fits(path)?;
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("The command line socket has no folder."))?;
    private(folder)?;
    match fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_socket() => {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "Another program is listening on the command line socket.",
                ));
            }
            fs::remove_file(path)?;
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("Something other than a socket is at {}.", path.display()),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(path)?;
    let created = fs::symlink_metadata(path)?;
    let bound = Bound {
        path: path.to_owned(),
        identity: (created.dev(), created.ino()),
    };
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((listener, bound))
}

fn private(folder: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let found = fs::symlink_metadata(folder)?;
    if found.is_dir() && mine(found.uid()) && found.mode() & 0o777 == 0o700 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} has to be a folder only you can open.", folder.display()),
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mira-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn the_socket_sits_in_a_private_folder_and_leaves_with_its_owner() {
        let root = folder("socket-owner");
        let path = root.join("mira/cli.sock");

        let (listener, bound) = bind(&path).unwrap();
        assert_eq!(mode(&root.join("mira")), 0o700);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(
            bind(&path).err().map(|error| error.kind()),
            Some(io::ErrorKind::AddrInUse)
        );
        drop(listener);
        drop(bound);
        assert!(!path.exists());

        let (listener, bound) = bind(&path).unwrap();
        drop(listener);
        fs::remove_file(&path).unwrap();
        let (_other, _theirs) = bind(&path).unwrap();
        drop(bound);
        assert!(path.exists(), "a socket someone else made stays");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_a_dead_socket_is_cleared_from_the_socket_path() {
        let root = folder("socket-stale");
        let path = root.join("mira/cli.sock");
        DirBuilder::new()
            .mode(0o700)
            .create(root.join("mira"))
            .unwrap();
        drop(UnixListener::bind(&path).unwrap());
        assert!(
            bind(&path).is_ok(),
            "a socket nobody listens on is replaced"
        );
        assert!(!path.exists(), "the replacement leaves with its owner");

        fs::write(&path, "notes").unwrap();
        assert!(bind(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "notes");

        fs::remove_file(&path).unwrap();
        let target = root.join("target");
        fs::write(&target, "kept").unwrap();
        symlink(&target, &path).unwrap();
        assert!(bind(&path).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "kept");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_others_can_open_or_a_link_is_refused() {
        let root = folder("socket-folder");
        fs::create_dir(root.join("open")).unwrap();
        fs::set_permissions(root.join("open"), Permissions::from_mode(0o755)).unwrap();
        assert!(bind(&root.join("open/cli.sock")).is_err());

        fs::create_dir(root.join("real")).unwrap();
        fs::set_permissions(root.join("real"), Permissions::from_mode(0o700)).unwrap();
        symlink(root.join("real"), root.join("linked")).unwrap();
        assert!(bind(&root.join("linked/cli.sock")).is_err());
        assert!(!root.join("real/cli.sock").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_socket_path_longer_than_macos_allows_is_refused_by_its_bytes() {
        let home = format!("/Users/{}", "名前".repeat(16));
        let long = Path::new(&home).join("mira/cli.sock");
        assert!(long.to_str().unwrap().chars().count() < SUN_PATH);
        let refused = bind(&long).err().map(|error| error.kind());
        assert_eq!(refused, Some(io::ErrorKind::InvalidFilename));
        assert!(path().unwrap().as_os_str().len() < SUN_PATH);
    }
}
