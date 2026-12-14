use chrono::{DateTime, NaiveDate, NaiveDateTime};
use regex::{Regex, RegexBuilder};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default, Clone)]
pub struct Info {
    pub shot: Option<NaiveDateTime>,
    pub created: Option<NaiveDateTime>,
    pub device: [String; 4],
    pub video: bool,
    pub color: Option<String>,
}
impl Info {
    pub fn read(path: &std::path::Path, media: bool) -> Self {
        use exif::{In, Tag, Value};
        use std::{
            fs::File,
            io::{BufReader, Read, Seek, SeekFrom},
        };
        let mut info = Self::default();
        info.created = path
            .metadata()
            .and_then(|m| m.created())
            .ok()
            .map(|t| chrono::DateTime::<chrono::Local>::from(t).naive_local());
        if !media {
            return info;
        }
        let Ok(f) = File::open(path) else { return info };
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "mov" | "mp4" | "m4v") {
            info.video = true;
            let mut file = BufReader::new(f);
            let mut data = vec![];
            let _ = file.by_ref().take(2_097_152).read_to_end(&mut data);
            if let Ok(size) = file.seek(SeekFrom::End(0)) {
                if size > 2_097_152
                    && file
                        .seek(SeekFrom::Start((size - 2_097_152).max(2_097_152)))
                        .is_ok()
                {
                    let _ = file.take(2_097_152).read_to_end(&mut data);
                }
            }
            for (j, _) in data.windows(4).enumerate().filter(|(_, w)| *w == b"mvhd") {
                let Some(buf) = data.get(j + 4..j + 16) else {
                    continue;
                };
                let n = match buf[0] {
                    0 => u32::from_be_bytes(buf[4..8].try_into().unwrap()) as u64,
                    1 => u64::from_be_bytes(buf[4..12].try_into().unwrap()),
                    _ => continue,
                };
                if n >= 2082844800 && n < 7000000000 {
                    info.shot = DateTime::from_timestamp(n as i64 - 2082844800, 0)
                        .map(|t| t.with_timezone(&chrono::Local).naive_local());
                    break;
                }
            }
            static COLOR: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(
                    r#"(?i)ColorGammaSxS[\s"':=>]{1,16}(D-Log M|D-Log|HLG|Normal|D-Cinelike)\b"#,
                )
                .unwrap()
            });
            info.color = COLOR
                .captures(&String::from_utf8_lossy(&data))
                .map(|c| c[1].to_owned());
        } else if matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "tiff" | "tif" | "heic" | "heif" | "png" | "webp" | "dng"
        ) {
            if let Ok(ex) = exif::Reader::new().read_from_container(&mut BufReader::new(f)) {
                let field = |tag| {
                    ex.get_field(tag, In::PRIMARY)
                        .and_then(|v| match &v.value {
                            Value::Ascii(a) => a.first().map(|x| {
                                String::from_utf8_lossy(x)
                                    .trim_matches('\0')
                                    .trim()
                                    .to_string()
                            }),
                            x => x.get_uint(0).map(|n| n.to_string()),
                        })
                        .unwrap_or_default()
                };
                info.shot = [Tag::DateTimeOriginal, Tag::DateTimeDigitized]
                    .iter()
                    .find_map(|t| {
                        NaiveDateTime::parse_from_str(&field(*t), "%Y:%m:%d %H:%M:%S").ok()
                    });
                info.device = [
                    field(Tag::Make),
                    field(Tag::Model),
                    field(Tag::LensModel),
                    field(Tag::PhotographicSensitivity),
                ];
            }
        }
        info
    }
}
#[cfg(test)]
pub const FILES: [&str; 4] = [
    "IMG_0421.JPG",
    "IMG_20240512_153045.jpg",
    "DJI_0003.MP4",
    "IMG_1715527850.png",
];
type Result<T> = std::result::Result<T, &'static str>;

#[cfg(test)]
fn stamp(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, "%Y%m%d%H%M%S").ok()
}
fn from_name(s: &str) -> Option<NaiveDateTime> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^0-9])((?:19|20)[0-9]{2})[-_. ]?([01][0-9])[-_. ]?([0-3][0-9])(?:[Tt_ .-]?([0-2][0-9])[:._-]?([0-5][0-9])[:._-]?([0-5][0-9]))?(?:$|[^0-9])").unwrap()
    });
    for c in DATE.captures_iter(s) {
        let v = |i| {
            c.get(i)
                .map(|m| m.as_str().parse::<u32>().unwrap())
                .unwrap_or(0)
        };
        if let Some(t) = NaiveDate::from_ymd_opt(v(1) as i32, v(2), v(3))
            .and_then(|d| d.and_hms_opt(v(4), v(5), v(6)))
        {
            return Some(t);
        }
    }
    s.split(|c: char| !c.is_ascii_digit()).find_map(|part| {
        let n = part.parse::<i64>().ok()?;
        match part.len() {
            10 => DateTime::from_timestamp(n, 0),
            13 => DateTime::from_timestamp_millis(n),
            _ => None,
        }
        .map(|t| t.naive_utc())
    })
}
fn time_source(mode: i32, s: &str, info: &Info) -> Option<(NaiveDateTime, &'static str)> {
    if mode == 7 || mode == 8 {
        if let Some(t) = info.shot {
            return Some((t, if info.video { "媒体" } else { "EXIF" }));
        }
    }
    if mode == 7 || mode == 9 {
        if let Some(t) = from_name(s) {
            return Some((t, "文件名"));
        }
    }
    if mode == 7 || mode == 10 {
        return info.created.map(|t| (t, "创建"));
    }
    None
}
fn format_date(t: NaiveDateTime, pattern: &str) -> Result<String> {
    if pattern.trim().is_empty() || pattern.contains('%') {
        return Err("请填写日期格式，例如 yyyyMMdd_HHmmss");
    }
    let mut f = pattern.to_string();
    for (a, b) in [
        ("yyyy", "%Y"),
        ("MM", "%m"),
        ("dd", "%d"),
        ("HH", "%H"),
        ("mm", "%M"),
        ("ss", "%S"),
    ] {
        f = f.replace(a, b)
    }
    if !f.contains('%') {
        return Err("格式需含 yyyy、MM、dd、HH、mm 或 ss");
    }
    Ok(t.format(&f).to_string())
}
fn seq(b: &str, i: usize) -> Result<String> {
    let msg = "请按“起始值,位数”输入，位数 1–9";
    let (a, w) = b.split_once([',', '，']).ok_or(msg)?;
    let start = a.trim().parse::<u32>().map_err(|_| msg)?;
    let width = w.trim().parse::<usize>().map_err(|_| msg)?;
    if !(1..=9).contains(&width) {
        return Err(msg);
    }
    Ok(format!("{:0width$}", u64::from(start) + i as u64))
}
fn template(s: &str, pat: &str, b: &str, i: usize, info: &Info) -> Result<String> {
    let t = || time_source(7, s, info).map(|x| x.0).ok_or("缺少时间");
    let index = seq(b, i)?;
    let mut rest = pat;
    let mut out = String::new();
    while let Some((head, tail)) = rest.split_once('{') {
        if head.contains('}') {
            return Err("模板括号不匹配");
        }
        out.push_str(head);
        let (token, next) = tail.split_once('}').ok_or("模板括号不匹配")?;
        let part = match token {
            "original" => s.to_string(),
            "index" => index.clone(),
            "date" => t()?.format("%Y-%m-%d %H.%M.%S").to_string(),
            "time" => t()?.format("%H-%M-%S").to_string(),
            "year" => t()?.format("%Y").to_string(),
            "month" => t()?.format("%m").to_string(),
            "day" => t()?.format("%d").to_string(),
            "camera" => info.device[0].to_string(),
            "model" => info.device[1].to_string(),
            "lens" => info.device[2].to_string(),
            "iso" => info.device[3].to_string(),
            _ => return Err("未知占位符，点右上角问号查看模板说明"),
        };
        out.push_str(&part);
        rest = next;
    }
    if rest.contains('}') {
        return Err("模板括号不匹配");
    }
    out.push_str(rest);
    Ok(out)
}
fn remove(s: &str, how: i32, a: &str) -> Result<String> {
    if how == 0 {
        return Ok(if a.is_empty() {
            s.to_string()
        } else {
            s.replace(a, "")
        });
    }
    let n = |v: &str| {
        v.trim()
            .parse::<usize>()
            .ok()
            .filter(|v| *v > 0)
            .ok_or("请输入大于 0 的字符数或位置")
    };
    let len = s.graphemes(true).count();
    let (from, end) = match how {
        1 => (0, n(a)?),
        2 => (len.saturating_sub(n(a)?), len),
        _ => {
            let (l, r) = a.split_once('-').ok_or("位置范围示例 2-4，包含两端")?;
            let (l, r) = (n(l)?, n(r)?);
            if r < l {
                return Err("结束位置不能小于开始位置");
            }
            (l - 1, r)
        }
    };
    Ok(s.graphemes(true)
        .enumerate()
        .filter(|(j, _)| *j < from || *j >= end)
        .map(|(_, g)| g)
        .collect())
}
pub fn key(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}
pub fn parts(n: &str, folder: bool) -> (&str, &str) {
    let at = if folder {
        n.len()
    } else {
        n.rfind('.').filter(|k| *k > 0).unwrap_or(n.len())
    };
    n.split_at(at)
}
pub struct Rule<'a> {
    pub mode: i32,
    pub a: &'a str,
    pub b: &'a str,
    pub variant: i32,
    pub folder: bool,
}
impl Rule<'_> {
    #[cfg(test)]
    pub fn apply(&self, name: &str, i: usize) -> Result<(String, &'static str)> {
        let mut info = Info {
            created: stamp("20240512101520"),
            ..Default::default()
        };
        if i == 0 {
            info.shot = stamp("20240511091233");
            info.device[0] = "RICOH".into();
        }
        if i == 2 {
            info.color = Some("D-Log M".into())
        }
        self.run(name, i, &info)
    }
    pub fn run(&self, name: &str, i: usize, info: &Info) -> Result<(String, &'static str)> {
        let (s, ext) = parts(name, self.folder);
        let (a, b, k) = (self.a, self.b, self.variant);
        if a.len() > 512 || b.len() > 512 {
            return Err("输入过长，请缩短规则");
        }
        let mut source = "可用";
        let mut suffix = ext.to_string();
        let base = match self.mode {
            0 if a.is_empty() => s.to_string(),
            0 if k == 1 => RegexBuilder::new(&regex::escape(a))
                .case_insensitive(true)
                .build()
                .map_err(|_| "查找内容过长")?
                .replace_all(s, regex::NoExpand(b))
                .into_owned(),
            0 => s.replace(a, b),
            1 => format!("{a}{s}{b}"),
            2 => format!("{a}{}", seq(b, i)?),
            3 if self.folder => {
                let count = |v: &str| {
                    v.trim()
                        .parse::<usize>()
                        .map_err(|_| "开头和末尾请输入非负整数")
                };
                let (left, right) = (count(a)?, count(b)?);
                let len = s.graphemes(true).count();
                if left.saturating_add(right) >= len {
                    return Err("删除后至少要保留一个字符");
                }
                s.graphemes(true)
                    .skip(left)
                    .take(len - left - right)
                    .collect()
            }
            3 => remove(s, k, a)?,
            4 => {
                if a.is_empty() {
                    return Err("请输入正则表达式");
                }
                let re = RegexBuilder::new(a)
                    .case_insensitive(k == 1)
                    .size_limit(1_000_000)
                    .build()
                    .map_err(|_| "正则无效或过于复杂，请检查表达式")?;
                if !re.is_match(s) {
                    return Ok((name.into(), "无匹配"));
                }
                // RFile-style $2_$1 should not interpret the underscore as a group name.
                let mut replacement = String::new();
                let mut chars = b.chars().peekable();
                while let Some(ch) = chars.next() {
                    if ch != '$' {
                        replacement.push(ch);
                        continue;
                    }
                    if chars.peek() == Some(&'$') {
                        chars.next();
                        replacement.push_str("$$");
                        continue;
                    }
                    let mut digits = String::new();
                    while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                        digits.push(chars.next().unwrap())
                    }
                    if digits.is_empty() {
                        replacement.push('$')
                    } else {
                        if digits
                            .parse::<usize>()
                            .map_or(true, |v| v >= re.captures_len())
                        {
                            return Err("替换内容引用了不存在的分组");
                        }
                        replacement.push_str("${");
                        replacement.push_str(&digits);
                        replacement.push('}');
                    }
                }
                re.replace_all(s, replacement.as_str()).into_owned()
            }
            5 => template(s, a, b, i, info)?,
            6 => {
                suffix = match b {
                    "小写" => ext.to_lowercase(),
                    "大写" => ext.to_uppercase(),
                    _ => ext.into(),
                };
                match k {
                    1 => s.to_lowercase(),
                    2 => s.to_uppercase(),
                    3 => {
                        let mut chars = s.chars();
                        chars
                            .next()
                            .map(|c| c.to_uppercase().to_string() + chars.as_str())
                            .unwrap_or_default()
                    }
                    _ => s.to_string(),
                }
            }
            7..=10 => {
                let picked = if self.mode == 7 {
                    [
                        [8, 9, 10],
                        [8, 10, 9],
                        [9, 8, 10],
                        [9, 10, 8],
                        [10, 8, 9],
                        [10, 9, 8],
                    ][k.clamp(0, 5) as usize]
                        .iter()
                        .find_map(|&m| time_source(m, s, info))
                } else {
                    time_source(self.mode, s, info)
                };
                let Some((t, label)) = picked else {
                    return Ok((name.into(), "未识别"));
                };
                source = label;
                format_date(t, a)?
            }
            11 => {
                let Some(color) = &info.color else {
                    return Ok((name.into(), "未识别"));
                };
                let end = format!("{a}{color}");
                if key(s).ends_with(&key(&end)) {
                    s.to_string()
                } else {
                    format!("{s}{end}")
                }
            }
            _ => return Err("规则不可用"),
        };
        if base.trim().is_empty() {
            return Err("规则会清空文件名，请调整输入");
        }
        let new = base + &suffix;
        if new == name {
            source = "不变"
        }
        Ok((new, source))
    }
}

pub fn finish_in(
    occupied: &std::collections::HashSet<String>,
    items: &[String],
    out: &mut [(String, &'static str)],
    case: i32,
    ext: i32,
    number: bool,
    separator: &str,
    digits: usize,
) {
    let mut used = occupied.clone();
    used.extend(items.iter().map(|n| key(n)));
    for ((new, status), old) in out.iter_mut().zip(items) {
        if matches!(*status, "未识别" | "无效" | "无匹配") {
            continue;
        }
        let (stem, suffix) = parts(new, false);
        let base = match case {
            1 => stem.to_lowercase(),
            2 => stem.to_uppercase(),
            3 => {
                let mut it = stem.chars();
                it.next()
                    .map(|c| c.to_uppercase().to_string() + it.as_str())
                    .unwrap_or_default()
            }
            _ => stem.to_owned(),
        };
        let end = match ext {
            1 => suffix.to_lowercase(),
            2 => suffix.to_uppercase(),
            _ => suffix.to_owned(),
        };
        *new = format!("{base}{end}");
        if new == old {
            *status = "不变";
            continue;
        }
        if *status == "不变" {
            *status = "可用"
        }
        if key(new) != key(old) && used.contains(&key(new)) {
            if !number {
                *new = old.clone();
                *status = "已跳过";
                continue;
            }
            *new = (1..)
                .map(|n| format!("{base}{separator}{n:0digits$}{end}"))
                .find(|v| !used.contains(&key(v)))
                .unwrap();
            *status = "已编号";
        }
        used.insert(key(new));
    }
}

#[cfg(test)]
pub fn finish(
    items: &[String],
    out: &mut [(String, &'static str)],
    case: i32,
    ext: i32,
    number: bool,
    separator: &str,
    digits: usize,
) {
    finish_in(
        &Default::default(),
        items,
        out,
        case,
        ext,
        number,
        separator,
        digits,
    )
}
