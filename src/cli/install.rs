use std::{
    env, fs, io,
    os::unix::fs::symlink,
    path::PathBuf,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Link {
    Missing,
    Ours,
    Elsewhere(PathBuf),
    Blocked,
}

pub(crate) struct Tool {
    link: PathBuf,
    exe: PathBuf,
}

impl Tool {
    pub(crate) fn find() -> io::Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| io::Error::other("Mira couldn’t find your home folder."))?;
        Ok(Self {
            link: home.join(".local/bin/mira"),
            exe: env::current_exe()?.canonicalize()?,
        })
    }

    pub(crate) fn check(&self) -> Link {
        match fs::symlink_metadata(&self.link) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Link::Missing,
            Ok(found) if found.is_symlink() => {
                if fs::canonicalize(&self.link).is_ok_and(|target| target == self.exe) {
                    Link::Ours
                } else {
                    Link::Elsewhere(fs::read_link(&self.link).unwrap_or_default())
                }
            }
            _ => Link::Blocked,
        }
    }

    pub(crate) fn install(&self) -> io::Result<Link> {
        match self.check() {
            Link::Ours => return Ok(Link::Ours),
            Link::Blocked => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Another file is already at ~/.local/bin/mira.",
                ));
            }
            Link::Elsewhere(_) => fs::remove_file(&self.link)?,
            Link::Missing => {}
        }
        if let Some(folder) = self.link.parent() {
            fs::create_dir_all(folder)?;
        }
        symlink(&self.exe, &self.link)?;
        Ok(self.check())
    }
}

#[cfg(test)]
impl Tool {
    pub(crate) fn at(link: &std::path::Path, exe: &std::path::Path) -> Self {
        Self {
            link: link.to_owned(),
            exe: exe.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installing_links_this_mira_and_never_replaces_another_file() {
        let root = std::env::temp_dir().join(format!("mira-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let (exe, moved) = (root.join("Mira.app/mira"), root.join("Old.app/mira"));
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "").unwrap();
        let link = root.join("home/.local/bin/mira");
        let tool = Tool::at(&link, &exe);

        assert_eq!(tool.check(), Link::Missing);
        assert_eq!(tool.install().unwrap(), Link::Ours);
        assert_eq!(fs::read_link(&link).unwrap(), exe);

        fs::remove_file(&link).unwrap();
        symlink(&moved, &link).unwrap();
        assert_eq!(tool.check(), Link::Elsewhere(moved));
        assert_eq!(tool.install().unwrap(), Link::Ours);

        fs::remove_file(&link).unwrap();
        fs::write(&link, "someone else's").unwrap();
        assert_eq!(tool.check(), Link::Blocked);
        assert!(tool.install().is_err());
        assert_eq!(fs::read_to_string(&link).unwrap(), "someone else's");
        fs::remove_dir_all(root).unwrap();
    }
}
