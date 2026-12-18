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
    pub skipped_links: usize,
}

pub struct Candidate {
    pub path: PathBuf,
    pub selected: bool,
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

#[cfg(target_os = "macos")]
fn finder_invisible(path: &Path) -> bool {
    use std::{
        ffi::{c_char, c_void, CString},
        os::unix::ffi::OsStrExt,
    };
    extern "C" {
        fn getxattr(
            path: *const c_char,
            name: *const c_char,
            value: *mut c_void,
            size: usize,
            position: u32,
            options: i32,
        ) -> isize;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut info = [0u8; 32];
    // Finder flags are big endian at offset 8. XATTR_NOFOLLOW avoids following symlinks.
    let n = unsafe {
        getxattr(
            path.as_ptr(),
            c"com.apple.FinderInfo".as_ptr(),
            info.as_mut_ptr().cast(),
            info.len(),
            0,
            1,
        )
    };
    n >= 10 && u16::from_be_bytes([info[8], info[9]]) & 0x4000 != 0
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
        if _m.st_flags() & 0x8000 != 0 || finder_invisible(path) {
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
            selected: false,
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

impl Scan {
    pub fn selected_count(&self) -> usize {
        self.files.iter().filter(|file| file.selected).count()
    }
}

// The chosen folder is depth zero. None means unlimited.
pub fn scan(root: &Path, max_depth: Option<usize>, include_hidden_dirs: bool) -> io::Result<Scan> {
    let m = root.symlink_metadata()?;
    if linked(&m) || !m.is_dir() {
        return Err(io::Error::other("请选择普通文件夹"));
    }
    let root = root.canonicalize()?;
    let mut result = Scan {
        root: root.clone(),
        ..Default::default()
    };
    let mut dirs = vec![(root, 0)];
    while let Some((dir, depth)) = dirs.pop() {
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
                    result.skipped_links += 1;
                    return Ok(());
                }
                if m.is_dir() {
                    if max_depth.is_none_or(|limit| depth < limit)
                        && (include_hidden_dirs || !hidden(&path, &m))
                    {
                        dirs.push((path, depth + 1));
                    }
                } else if m.is_file() && hidden(&path, &m) {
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
    clean_selected(scan, |path| ctx.delete(path).is_ok())
}

fn clean_selected(scan: &mut Scan, mut move_to_trash: impl FnMut(&Path) -> bool) -> usize {
    let count = scan.files.len();
    scan.files.retain_mut(|f| {
        let selected = std::mem::take(&mut f.selected);
        !selected || !f.unchanged().unwrap_or(false) || !move_to_trash(&f.path)
    });
    count - scan.files.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_hidden_directories_and_selection() {
        let root = std::env::temp_dir().join(format!("gridbox-scan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join("照片")).unwrap();
        for file in [".git/.config", "照片/.DS_Store", "照片/a.jpg", ".env"] {
            fs::write(root.join(file), "test").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        fs::create_dir(root.join("照片/子目录")).unwrap();
        fs::write(root.join("照片/子目录/.deep"), "test").unwrap();
        fs::write(root.join(".git/config"), "normal").unwrap();
        assert_eq!(scan(&root, Some(0), true).unwrap().files.len(), 1);
        assert_eq!(scan(&root, Some(1), true).unwrap().files.len(), 3);
        assert_eq!(scan(&root, None, false).unwrap().files.len(), 3);
        let mut all = scan(&root, None, true).unwrap();
        assert_eq!(all.files.len(), 4);
        assert_eq!(all.selected_count(), 0);
        assert_eq!(clean_selected(&mut all, |_| panic!("nothing selected")), 0);
        #[cfg(unix)]
        assert_eq!(all.skipped_links, 1);
        let plan = scan(&root, Some(1), false).unwrap();
        assert_eq!(plan.files.len(), 2);
        assert!(plan.files.iter().all(|f| f.unchanged().unwrap()));
        fs::write(root.join(".env"), "updated").unwrap();
        let env = plan
            .files
            .iter()
            .find(|f| f.path.ends_with(".env"))
            .unwrap();
        assert!(!env.unchanged().unwrap());
        for f in &mut all.files {
            f.selected = !f.path.ends_with(".config");
        }
        let mut attempted = Vec::new();
        assert_eq!(
            clean_selected(&mut all, |p| {
                attempted.push(p.to_owned());
                p.ends_with(".DS_Store")
            }),
            1
        );
        assert_eq!(attempted.len(), 2);
        assert!(attempted
            .iter()
            .all(|p| p.ends_with(".deep") || p.ends_with(".DS_Store")));
        assert_eq!(all.files.len(), 3);
        assert_eq!(all.selected_count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}
