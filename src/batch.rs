use crate::{
    invalid,
    rules::{key, parts},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
type Res<T> = Result<T, String>;
pub const BACK: &str = ".linerename-backup-";
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    fn sort_key(s: &str) -> String {
        let s = key(s);
        let mut k = String::new();
        let mut c = s.chars().peekable();
        while let Some(ch) = c.next() {
            if ch.is_ascii_digit() {
                let mut n = ch.to_string();
                while c.peek().is_some_and(|x| x.is_ascii_digit()) {
                    n.push(c.next().unwrap())
                }
                let v = n.trim_start_matches('0');
                k.push_str(&format!("0{:05}{v}", v.len()));
            } else {
                k.push(ch)
            }
        }
        k
    }
    sort_key(a).cmp(&sort_key(b)).then(a.cmp(b))
}
pub fn safe(name: &str) -> bool {
    !invalid(name)
        && !name.contains('\u{7f}')
        && !name.starts_with(".gridbox-")
        && !name.starts_with(BACK)
        && !invalid(&name.replace('¹', "1").replace('²', "2").replace('³', "3"))
        && Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name)
}
pub fn occupants(dir: &Path) -> Res<HashSet<String>> {
    fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .map(|r| {
            r.map(|e| key(&e.file_name().to_string_lossy()))
                .map_err(|e| e.to_string())
        })
        .collect()
}
pub fn lines(
    names: &[String],
    text: &str,
    keep: bool,
    occupied: &HashSet<String>,
) -> Vec<(String, &'static str)> {
    let input: Vec<_> = text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut rows: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let Some(&raw) = input.get(i) else {
                return (n.clone(), "名称不足");
            };
            let t = if keep {
                format!("{}{}", raw, parts(n, false).1)
            } else {
                raw.to_owned()
            };
            let status = if !safe(raw) || !safe(&t) {
                "无效"
            } else if key(n) == key(&t) {
                "不变"
            } else {
                "可用"
            };
            (t, status)
        })
        .collect();
    let mut count = HashMap::new();
    for (t, s) in &rows {
        if *s == "可用" {
            *count.entry(key(t)).or_insert(0) += 1
        }
    }
    for (t, s) in &mut rows {
        if *s == "可用" && count[&key(t)] > 1 {
            *s = "重名"
        }
    }
    let mut blocked = occupied.clone();
    for (n, (_, s)) in names.iter().zip(&rows) {
        if *s == "可用" {
            blocked.remove(&key(n));
        }
    }
    let mut reverse = HashMap::new();
    for (i, (t, s)) in rows.iter().enumerate() {
        if *s == "可用" {
            reverse.insert(key(t), i);
        }
    }
    let mut todo: Vec<_> = blocked.into_iter().collect();
    while let Some(k) = todo.pop() {
        if let Some(i) = reverse.remove(&k) {
            rows[i].1 = "已占用";
            todo.push(key(&names[i]));
        }
    }
    for (t, s) in &mut rows {
        if *s == "可用" && occupied.contains(&key(t)) {
            *s = "互换"
        }
    }
    rows
}
fn digest(p: &Path) -> Res<String> {
    let mut file = File::open(p).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    io::copy(&mut file, &mut h).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", h.finalize()))
}
fn check(p: &Path, folder: bool) -> Res<fs::Metadata> {
    let m = fs::symlink_metadata(p).map_err(|_| format!("找不到 {}", p.display()))?;
    if if folder { !m.is_dir() } else { !m.is_file() } {
        return Err("项目类型改变或为链接".into());
    }
    Ok(m)
}
#[cfg(windows)]
fn move_new(a: &Path, b: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileW(a: *const u16, b: *const u16) -> i32;
    }
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let (x, y) = (wide(a), wide(b));
    // MoveFileW refuses an existing destination. Both buffers live through the call.
    if unsafe { MoveFileW(x.as_ptr(), y.as_ptr()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(target_os = "macos")]
fn move_new(a: &Path, b: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    extern "C" {
        fn renamex_np(a: *const i8, b: *const i8, flags: u32) -> i32;
    }
    let (x, y) = (
        CString::new(a.as_os_str().as_bytes())?,
        CString::new(b.as_os_str().as_bytes())?,
    );
    // RENAME_EXCL prevents replacing a destination created after planning.
    if unsafe { renamex_np(x.as_ptr(), y.as_ptr(), 4) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
#[derive(Clone, Debug)]
pub struct Step {
    pub old: String,
    pub new: String,
    pub hash: String,
}
#[derive(Clone, Debug)]
pub struct Batch {
    pub dir: PathBuf,
    pub steps: Vec<Step>,
    pub folder: bool,
}
fn id() -> String {
    format!(
        "{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        std::process::id()
    )
}
impl Batch {
    pub fn reversed(&self) -> Self {
        let mut b = self.clone();
        for x in &mut b.steps {
            std::mem::swap(&mut x.old, &mut x.new)
        }
        b
    }
    fn validate(&self) -> Res<()> {
        let mut old = HashSet::new();
        let mut targets = HashSet::new();
        for x in &self.steps {
            if !safe(&x.old)
                || !safe(&x.new)
                || !old.insert(key(&x.old))
                || !targets.insert(key(&x.new))
            {
                return Err("名称无效或重复".into());
            }
            let p = self.dir.join(&x.old);
            let m = check(&p, self.folder)?;
            if !x.hash.is_empty()
                && if self.folder {
                    format!("{:?}", m.created().ok()) != x.hash
                } else {
                    digest(&p)? != x.hash
                }
            {
                return Err(format!("内容已变化，停止处理 {}", x.old));
            }
        }
        for e in fs::read_dir(&self.dir).map_err(|e| e.to_string())? {
            let n = e
                .map_err(|e| e.to_string())?
                .file_name()
                .to_string_lossy()
                .into_owned();
            if targets.contains(&key(&n)) && !self.steps.iter().any(|x| x.old == n) {
                return Err(format!("目标已占用 {n}"));
            }
        }
        Ok(())
    }
    pub fn execute(&mut self, backup: bool) -> Res<()> {
        if self.steps.is_empty() {
            return Err("没有待修改项".into());
        }
        self.validate()?;
        let token = id();
        let save = self.dir.join(format!("{BACK}{token}"));
        if backup {
            fs::create_dir(&save).map_err(|e| e.to_string())?;
        }
        let mut records = vec![];
        for (i, x) in self.steps.iter_mut().enumerate() {
            let p = self.dir.join(&x.old);
            if x.hash.is_empty() {
                x.hash = if self.folder {
                    format!("{:?}", check(&p, true)?.created().ok())
                } else {
                    digest(&p)?
                };
            }
            if backup {
                let copy = save.join(format!("{i}.bin"));
                let mut input = File::open(&p).map_err(|e| e.to_string())?;
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&copy)
                    .map_err(|e| e.to_string())?;
                io::copy(&mut input, &mut file)
                    .and_then(|_| file.sync_all())
                    .map_err(|e| e.to_string())?;
                drop(file);
                if digest(&copy)? != x.hash {
                    return Err("备份校验失败，已取消".into());
                }
                records.push(json!([x.old, x.new, x.hash]));
            }
        }
        if backup {
            let mut j = File::create_new(save.join("journal.json")).map_err(|e| e.to_string())?;
            j.write_all(
                json!({"gridbox":1,"records":records})
                    .to_string()
                    .as_bytes(),
            )
            .and_then(|_| j.sync_all())
            .map_err(|e| e.to_string())?;
        }
        let mut history: Vec<(PathBuf, PathBuf)> = vec![];
        for stage in 0..2 {
            for (i, x) in self.steps.iter().enumerate() {
                let tmp = self.dir.join(format!(".gridbox-{token}-{i}"));
                let (a, b) = if stage == 0 {
                    (self.dir.join(&x.old), tmp)
                } else {
                    (tmp, self.dir.join(&x.new))
                };
                if let Err(e) = move_new(&a, &b) {
                    let mut ok = true;
                    for (from, to) in history.iter().rev() {
                        if move_new(to, from).is_err() {
                            ok = false
                        }
                    }
                    return Err(if ok {
                        format!("未更改，已回退。{e}")
                    } else {
                        format!("回退受阻，检查 .gridbox-{token} 临时项")
                    });
                }
                history.push((a, b));
            }
        }
        Ok(())
    }
    pub fn restore(dir: &Path, save: &Path) -> Res<Self> {
        let err = "请选择本目录下由 Gridbox 创建的行序备份";
        if save.parent() != Some(dir)
            || !save
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with(BACK)
        {
            return Err(err.into());
        }
        check(save, true)?;
        let path = save.join("journal.json");
        if check(&path, false)?.len() > 16_777_216 {
            return Err(err.into());
        }
        let doc: Value =
            serde_json::from_reader(File::open(path).map_err(|_| err)?).map_err(|_| err)?;
        if doc["gridbox"] != 1 {
            return Err(err.into());
        }
        let mut steps = vec![];
        for (i, x) in doc["records"].as_array().ok_or(err)?.iter().enumerate() {
            let hash = x[2].as_str().ok_or(err)?.to_owned();
            let p = save.join(format!("{i}.bin"));
            check(&p, false)?;
            if digest(&p)? != hash {
                return Err("备份文件校验失败".into());
            }
            steps.push(Step {
                old: x[1].as_str().ok_or(err)?.into(),
                new: x[0].as_str().ok_or(err)?.into(),
                hash,
            });
        }
        let b = Self {
            dir: dir.to_owned(),
            steps,
            folder: false,
        };
        b.validate()?;
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn step(a: &str, b: &str) -> Step {
        Step {
            old: a.into(),
            new: b.into(),
            hash: String::new(),
        }
    }
    #[test]
    fn line_plan() {
        assert!(natural("IMG2", "IMG10").is_lt());
        let names = vec!["a.jpg".to_string(), "b.jpg".to_string()];
        let occ = ["a.jpg", "b.jpg", "c.jpg"].map(key).into_iter().collect();
        let plan = |s| lines(&names, s, true, &occ);
        assert_eq!(plan(" b\r\n\na")[0], ("b.jpg".into(), "互换"));
        assert_eq!(plan("b\nc")[0].1, "已占用");
        assert_eq!(plan("x\nX")[0].1, "重名");
        assert_eq!(plan("../x")[0].1, "无效");
        assert_eq!(plan("x")[1].1, "名称不足");
    }
    #[test]
    fn swap_recover_and_protect() {
        let dir = std::env::temp_dir().join(format!("gridbox-test-{}", id()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        fs::write(&a, "A").unwrap();
        fs::write(&b, "B").unwrap();
        let mut job = Batch {
            dir: dir.clone(),
            folder: false,
            steps: vec![step("a", "b")],
        };
        assert!(job.execute(false).is_err());
        job.steps.push(step("b", "a"));
        job.execute(true).unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"A");
        let save = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| e.path().is_dir())
            .unwrap()
            .path();
        fs::write(&a, "changed").unwrap();
        assert!(job.reversed().execute(false).is_err());
        assert!(Batch::restore(&dir, &save).is_err());
        fs::write(&a, "B").unwrap();
        Batch::restore(&dir, &save).unwrap().execute(false).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"A");
        assert_eq!(fs::read(&b).unwrap(), b"B");
        fs::create_dir(dir.join("旅行")).unwrap();
        job.folder = true;
        job.steps = vec![step("旅行", "旅途")];
        job.execute(false).unwrap();
        job.reversed().execute(false).unwrap();
        assert!(dir.join("旅行").is_dir());
        fs::remove_dir_all(dir).unwrap();
    }
}
