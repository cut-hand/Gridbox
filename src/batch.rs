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
#[cfg(test)]
pub fn lines(
    names: &[String],
    text: &str,
    keep: bool,
    occupied: &HashSet<String>,
) -> Vec<(String, &'static str)> {
    edited_lines(names, text, keep, occupied, &HashMap::new())
}
pub fn edited_lines(
    names: &[String],
    text: &str,
    keep: bool,
    occupied: &HashSet<String>,
    edits: &HashMap<String, String>,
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
            if let Some(t) = edits.get(n) {
                return (
                    t.clone(),
                    if !safe(t) {
                        "无效"
                    } else if n == t {
                        "不变"
                    } else {
                        "可用"
                    },
                );
            }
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
#[derive(Default)]
pub struct Activity {
    pub bytes: std::sync::atomic::AtomicU64,
    current: std::sync::Mutex<Meter>,
}
#[derive(Default)]
struct Meter {
    stage: String,
    file: String,
    index: usize,
    count: usize,
    completed: usize,
    units: usize,
    finished: usize,
    offset: u64,
    length: u64,
}
impl Activity {
    pub fn stage(&self, s: String) {
        let mut m = self.current.lock().unwrap();
        m.stage = s;
        m.length = 0;
    }
    fn begin(&self, count: usize, passes: usize) {
        *self.current.lock().unwrap() = Meter {
            count,
            units: count * passes,
            ..Default::default()
        };
    }
    fn item(&self, stage: &str, i: usize, name: &str) {
        let mut m = self.current.lock().unwrap();
        m.stage = stage.into();
        m.file = name.into();
        m.index = i + 1;
        m.length = 0;
    }
    fn advance(&self, renamed: bool) {
        let mut m = self.current.lock().unwrap();
        m.finished += 1;
        m.length = 0;
        if renamed {
            m.completed += 1;
        }
    }
    pub fn snapshot(&self) -> (i32, String, String, String) {
        let m = self.current.lock().unwrap();
        let pos = self
            .bytes
            .load(std::sync::atomic::Ordering::Relaxed)
            .saturating_sub(m.offset);
        let fraction = if m.length == 0 {
            0.0
        } else {
            (pos as f64 / m.length as f64).min(1.0)
        };
        let pct = ((m.finished as f64 + fraction) * 100.0 / m.units.max(1) as f64).min(99.0) as i32;
        let mut detail = if m.count == 0 {
            String::new()
        } else {
            format!("第 {} / {} 项", m.index, m.count)
        };
        if m.length > 0 {
            detail.push_str(&format!(
                "   ·   {:.1} / {:.1} MB",
                pos as f64 / 1e6,
                m.length as f64 / 1e6
            ));
        } else if m.completed > 0 || m.stage == "写入新名称" {
            detail.push_str(&format!("   ·   已完成 {} 项", m.completed));
        }
        (pct, m.stage.clone(), m.file.clone(), detail)
    }
    fn transfer(&self, mut file: File, mut out: impl Write) -> Res<()> {
        use std::io::Read;
        let length = file.metadata().map(|m| m.len()).unwrap_or(0);
        {
            let mut m = self.current.lock().unwrap();
            m.length = length;
            m.offset = self.bytes.load(std::sync::atomic::Ordering::Relaxed);
        }
        let mut buf = vec![0; 256 * 1024];
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.to_string()),
            };
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            self.bytes
                .fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }
}
// A quick stamp avoids opening large files for ordinary renames.
fn stamp(m: &fs::Metadata) -> Res<String> {
    let modified = m.modified().map_err(|e| e.to_string())?;
    Ok(format!(
        "meta:{}:{:?}:{:?}",
        m.len(),
        modified,
        m.created().ok()
    ))
}
fn digest(p: &Path, activity: &Activity) -> Res<String> {
    let file = File::open(p).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    activity.transfer(file, &mut h)?;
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
    fn validate(&self, activity: &Activity) -> Res<()> {
        let mut old = HashSet::new();
        let mut targets = HashSet::new();
        let originals: HashSet<_> = self.steps.iter().map(|s| s.old.as_str()).collect();
        for (i, x) in self.steps.iter().enumerate() {
            activity.item("检查文件", i, &x.old);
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
                    if x.hash.starts_with("meta:") {
                        stamp(&m)? != x.hash
                    } else {
                        activity.item("校验文件内容", i, &x.old);
                        digest(&p, activity)? != x.hash
                    }
                }
            {
                return Err(format!("内容已变化，停止处理 {}", x.old));
            }
            activity.advance(false);
        }
        for e in fs::read_dir(&self.dir).map_err(|e| e.to_string())? {
            let n = e
                .map_err(|e| e.to_string())?
                .file_name()
                .to_string_lossy()
                .into_owned();
            if targets.contains(&key(&n)) && !originals.contains(n.as_str()) {
                return Err(format!("目标已占用 {n}"));
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn execute(&mut self, backup: bool) -> Res<()> {
        self.run(backup, true, &Activity::default())
    }
    pub fn run(&mut self, backup: bool, verify: bool, activity: &Activity) -> Res<()> {
        if self.steps.is_empty() {
            return Err("没有待修改项".into());
        }
        // Each file passes through validation, preparation and two atomic moves.
        // Backup copy and backup verification are separate units when enabled.
        activity.begin(
            self.steps.len(),
            4 + usize::from(backup) + usize::from(backup && verify),
        );
        self.validate(activity)?;
        let token = id();
        let save = self.dir.join(format!("{BACK}{token}"));
        if backup {
            fs::create_dir(&save).map_err(|e| e.to_string())?;
        }
        let mut records = vec![];
        for (i, x) in self.steps.iter_mut().enumerate() {
            let p = self.dir.join(&x.old);
            activity.item("准备重命名", i, &x.old);
            if x.hash.is_empty() {
                if verify && !self.folder {
                    activity.item("校验原文件", i, &x.old);
                }
                x.hash = if self.folder {
                    format!("{:?}", check(&p, true)?.created().ok())
                } else if !verify {
                    stamp(&check(&p, false)?)?
                } else {
                    digest(&p, activity)?
                };
            }
            activity.advance(false);
            if backup {
                activity.item("创建备份", i, &x.old);
                let copy = save.join(format!("{i}.bin"));
                let input = File::open(&p).map_err(|e| e.to_string())?;
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&copy)
                    .map_err(|e| e.to_string())?;
                activity.transfer(input, &mut file)?;

                file.sync_all().map_err(|e| e.to_string())?;
                drop(file);
                activity.advance(false);
                if verify {
                    activity.item("校验备份", i, &x.old);
                    if digest(&copy, activity)? != x.hash {
                        return Err("备份校验失败，已取消".into());
                    }
                    activity.advance(false);
                    records.push(json!([x.old, x.new, x.hash]));
                } else {
                    let src = check(&p, false)?;
                    let dst = check(&copy, false)?;
                    if src.len() != dst.len() || stamp(&src)? != x.hash {
                        return Err("备份期间文件发生变化，已取消".into());
                    }
                    records.push(json!([x.old, x.new, x.hash, stamp(&dst)?]));
                }
            }
        }
        if backup {
            let mut j = File::create_new(save.join("journal.json")).map_err(|e| e.to_string())?;
            j.write_all(
                json!({"gridbox":if verify {1}else{2},"records":records})
                    .to_string()
                    .as_bytes(),
            )
            .and_then(|_| j.sync_all())
            .map_err(|e| e.to_string())?;
        }
        let mut history: Vec<(PathBuf, PathBuf)> = vec![];
        for stage in 0..2 {
            for (i, x) in self.steps.iter().enumerate() {
                if stage == 0 {
                    activity.item("暂存原名称", i, &x.old);
                } else {
                    activity.item("写入新名称", i, &x.new);
                }
                let tmp = self.dir.join(format!(".gridbox-{token}-{i}"));
                let (a, b) = if stage == 0 {
                    (self.dir.join(&x.old), tmp)
                } else {
                    (tmp, self.dir.join(&x.new))
                };
                if let Err(e) = move_new(&a, &b) {
                    activity.stage("操作受阻，正在回退".into());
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
                activity.advance(stage == 1);
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn restore(dir: &Path, save: &Path) -> Res<Self> {
        Self::read_backup(dir, save, &Activity::default())
    }
    pub fn read_backup(dir: &Path, save: &Path, activity: &Activity) -> Res<Self> {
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
        let quick = doc["gridbox"] == 2;
        if !quick && doc["gridbox"] != 1 {
            return Err(err.into());
        }
        let mut steps = vec![];
        let records = doc["records"].as_array().ok_or(err)?;
        activity.begin(records.len(), 2);
        for (i, x) in records.iter().enumerate() {
            activity.item("检查历史备份", i, x[0].as_str().ok_or(err)?);
            let hash = x[2].as_str().ok_or(err)?.to_owned();
            let p = save.join(format!("{i}.bin"));
            let m = check(&p, false)?;
            if quick {
                if !hash.starts_with("meta:") || stamp(&m)? != x[3].as_str().ok_or(err)? {
                    return Err("备份信息不匹配".into());
                }
            } else if hash.len() != 64
                || !hash.bytes().all(|c| c.is_ascii_hexdigit())
                || digest(&p, activity)? != hash
            {
                return Err("备份文件校验失败".into());
            }
            activity.advance(false);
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
        b.validate(activity)?;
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
    fn progress_counts() {
        let a = Activity::default();
        a.begin(2, 4);
        a.item("检查文件", 0, "a");
        assert_eq!(a.snapshot().0, 0);
        for _ in 0..6 {
            a.advance(false);
        }
        a.item("写入新名称", 0, "b");
        assert_eq!(a.snapshot().0, 75);
        a.advance(true);
        a.item("写入新名称", 1, "c");
        let (percent, _, file, detail) = a.snapshot();
        assert_eq!(percent, 87);
        assert_eq!(file, "c");
        assert!(detail.contains("已完成 1 项"));
        a.advance(true);
        assert_eq!(a.snapshot().0, 99); // UI reserves 100% for confirmed success.
    }
    #[test]
    fn optional_content_check() {
        let dir = std::env::temp_dir().join(format!("gridbox-check-{}", id()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        let bytes = 4 * 1024 * 1024;
        File::create_new(&a).unwrap().set_len(bytes).unwrap();
        let make = || Batch {
            dir: dir.clone(),
            folder: false,
            steps: vec![step("a", "b")],
        };
        let activity = Activity::default();
        let read = || activity.bytes.load(std::sync::atomic::Ordering::Relaxed);
        let mut job = make();
        job.run(false, false, &activity).unwrap();
        job.reversed().run(false, false, &activity).unwrap();
        assert_eq!(read(), 0);
        let mut verified = make();
        verified.run(false, true, &activity).unwrap();
        assert_eq!(read(), bytes);
        verified.reversed().run(false, false, &activity).unwrap();
        assert_eq!(read(), bytes * 2);
        let mut backed = make();
        backed.run(true, false, &activity).unwrap();
        assert_eq!(read(), bytes * 3);
        let save = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| e.path().is_dir())
            .unwrap()
            .path();
        Batch::read_backup(&dir, &save, &activity)
            .unwrap()
            .run(false, false, &activity)
            .unwrap();
        assert_eq!(read(), bytes * 3);
        let mut quick = make();
        quick.run(false, false, &activity).unwrap();
        fs::write(&b, "modified").unwrap();
        assert!(quick.reversed().run(false, false, &activity).is_err());
        assert!(Batch::restore(&dir, &save).is_err());
        fs::write(&a, "occupied").unwrap();
        assert!(make().run(false, false, &activity).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"modified");
        fs::remove_dir_all(dir).unwrap();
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
