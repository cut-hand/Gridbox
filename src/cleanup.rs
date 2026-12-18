use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Default)]
pub struct Scan {
    pub root: PathBuf,
    pub files: Vec<Candidate>,
    pub unreadable: usize,
}

pub struct Candidate {
    pub path: PathBuf,
    modified: SystemTime,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64),
}

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes junctions and other reparse points.
        return m.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    m.is_symlink()
}

fn hidden(path: &Path, _m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if _m.file_attributes() & 2 != 0 {
            return true;
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        if _m.st_flags() & 0x8000 != 0 {
            return true;
        } // UF_HIDDEN
    }
    path.file_name()
        .is_some_and(|n| n.as_encoded_bytes().starts_with(b"."))
}

impl Candidate {
    fn new(path: PathBuf, m: &fs::Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            path,
            modified: m.modified()?,
            size: m.len(),
            #[cfg(unix)]
            identity: (m.dev(), m.ino()),
        })
    }

    fn unchanged(&self) -> io::Result<bool> {
        let m = self.path.symlink_metadata()?;
        if linked(&m)
            || !m.is_file()
            || !hidden(&self.path, &m)
            || self.path.canonicalize()? != self.path
        {
            return Ok(false);
        }
        let now = Self::new(self.path.clone(), &m)?;
        #[cfg(unix)]
        if self.identity != now.identity {
            return Ok(false);
        }
        Ok(self.modified == now.modified && self.size == now.size)
    }
}

pub fn scan(root: &Path) -> io::Result<Scan> {
    let m = root.symlink_metadata()?;
    if linked(&m) || !m.is_dir() {
        return Err(io::Error::other("请选择普通文件夹"));
    }
    let root = root.canonicalize()?;
    let mut result = Scan {
        root: root.clone(),
        ..Default::default()
    };
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        let entries = match dir.read_dir() {
            Ok(entries) => entries,
            Err(e) if dir == result.root => return Err(e),
            Err(_) => {
                result.unreadable += 1;
                continue;
            }
        };
        for item in entries {
            let visit = || -> io::Result<()> {
                let path = item?.path();
                let m = path.symlink_metadata()?;
                if linked(&m) {
                    return Ok(());
                }
                let invisible = hidden(&path, &m);
                if m.is_dir() && !invisible {
                    dirs.push(path);
                } else if m.is_file() && invisible {
                    result.files.push(Candidate::new(path, &m)?);
                }
                Ok(())
            };
            if visit().is_err() {
                result.unreadable += 1;
            }
        }
    }
    result.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

// Only act on the preview. Never fall back to unlinking a file.
pub fn clean(scan: &mut Scan) -> usize {
    let ctx = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    let ctx = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut ctx = ctx;
        ctx.set_delete_method(DeleteMethod::NsFileManager);
        ctx
    };
    let count = scan.files.len();
    scan.files
        .retain(|f| !f.unchanged().unwrap_or(false) || ctx.delete(&f.path).is_err());
    count - scan.files.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_ignores_hidden_trees_and_detects_changes() {
        let root = std::env::temp_dir().join(format!("gridbox-scan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join("照片")).unwrap();
        for file in [".git/.config", "照片/.DS_Store", "照片/a.jpg", ".env"] {
            fs::write(root.join(file), "test").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let plan = scan(&root).unwrap();
        assert_eq!(plan.files.len(), 2);
        assert!(plan.files.iter().all(|f| f.unchanged().unwrap()));
        fs::write(root.join(".env"), "updated").unwrap();
        let env = plan
            .files
            .iter()
            .find(|f| f.path.ends_with(".env"))
            .unwrap();
        assert!(!env.unchanged().unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}
