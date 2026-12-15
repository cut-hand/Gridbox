//! Read QuickTime metadata by key index. Seek directly to the indexed DJI metadata sample.
use crate::rules::Info;
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Clone, Copy)]
struct Atom {
    kind: [u8; 4],
    start: u64,
    end: u64,
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn num(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}
struct Reader<R> {
    file: R,
    left: usize,
    mode: Option<String>,
    conflict: bool,
    found_key: bool,
    malformed: bool,
    media: Vec<Atom>,
    tracks: Vec<Atom>,
    ranges: Vec<(u64, u64)>,
}
impl<R: Read + Seek> Reader<R> {
    fn bytes(&mut self, pos: u64, n: usize) -> io::Result<Vec<u8>> {
        self.left = self.left.checked_sub(n).ok_or_else(invalid)?;
        self.file.seek(SeekFrom::Start(pos))?;
        let mut b = vec![0; n];
        self.file.read_exact(&mut b)?;
        Ok(b)
    }
    fn children(&mut self, mut pos: u64, end: u64) -> io::Result<Vec<Atom>> {
        let mut out = vec![];
        while end.saturating_sub(pos) >= 8 {
            let h = self.bytes(pos, 8)?;
            let (size, head) = match num(&h) {
                0 => (end - pos, 8),
                1 if end - pos >= 16 => (
                    u64::from_be_bytes(self.bytes(pos + 8, 8)?.try_into().unwrap()),
                    16,
                ),
                x => (x as u64, 8),
            };
            if size < head || size > end - pos || out.len() >= 32768 {
                self.malformed = true;
                break;
            }
            out.push(Atom {
                kind: h[4..8].try_into().unwrap(),
                start: pos + head,
                end: pos + size,
            });
            pos += size;
        }
        Ok(out)
    }
    fn metadata(&mut self, a: Atom) -> io::Result<()> {
        if a.end - a.start < 8 {
            return Ok(());
        }
        // ISO meta has version/flags; QuickTime also permits a bare child list.
        let offset = if num(&self.bytes(a.start, 4)?) == 0 {
            4
        } else {
            0
        };
        let boxes = self.children(a.start + offset, a.end)?;
        self.indexed(&boxes)
    }
    fn indexed(&mut self, boxes: &[Atom]) -> io::Result<()> {
        let mut keys = boxes.iter().filter(|a| &a.kind == b"keys");
        let Some(k) = keys.next() else { return Ok(()) };
        if keys.next().is_some() {
            self.malformed = true;
            return Ok(());
        }
        if !(8..=1048576).contains(&(k.end - k.start)) {
            return Err(invalid());
        }
        let keys = self.bytes(k.start, (k.end - k.start) as usize)?;
        let mut tail = &keys[8..];
        let mut ids = std::collections::HashSet::new();
        for i in 1..=num(&keys[4..]) {
            if tail.len() < 8 {
                return Err(invalid());
            }
            let n = num(tail) as usize;
            if n < 8 || n > tail.len() {
                return Err(invalid());
            }
            let name = std::str::from_utf8(&tail[8..n])
                .unwrap_or_default()
                .trim_matches(['\0', ' ', '\r', '\n']);
            if name.eq_ignore_ascii_case("com.dji.camera.ColorGammaSxS") {
                self.found_key = true;
                ids.insert(i);
            }
            tail = &tail[n..];
        }
        if ids.is_empty() {
            return Ok(());
        }
        for list in boxes.iter().filter(|b| &b.kind == b"ilst") {
            for entry in self.children(list.start, list.end)? {
                if !ids.contains(&num(&entry.kind)) {
                    continue;
                }
                for d in self.children(entry.start, entry.end)? {
                    if &d.kind != b"data" || !(9..=520).contains(&(d.end - d.start)) {
                        continue;
                    }
                    let data = self.bytes(d.start, (d.end - d.start) as usize)?;
                    let raw = &data[8..];
                    let value = match num(&data) & 0xffffff {
                        1 | 0 => String::from_utf8(raw.to_vec()).ok(),
                        2 if raw.len() % 2 == 0 => String::from_utf16(
                            &raw.chunks_exact(2)
                                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                                .collect::<Vec<_>>(),
                        )
                        .ok(),
                        _ => String::from_utf8(raw.to_vec())
                            .ok()
                            .filter(|v| known(v.trim_matches('\0').trim()).is_some()),
                    };
                    let Some(value) = value else { continue };
                    let v = value
                        .trim_matches(|c: char| c == '\0' || c == '\u{feff}' || c.is_whitespace());
                    let v = known(v).unwrap_or(v);
                    if v.is_empty()
                        || v.chars().count() > 64
                        || v.chars()
                            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
                        || matches!(
                            v.to_ascii_lowercase().as_str(),
                            "unknown" | "undefined" | "none" | "n/a"
                        )
                    {
                        continue;
                    }
                    if self.mode.as_deref().is_some_and(|m| m != v) {
                        self.conflict = true
                    }
                    self.mode = Some(v.into());
                }
            }
        }
        Ok(())
    }
    fn visit(&mut self, start: u64, end: u64, depth: usize, info: &mut Info) -> io::Result<()> {
        if depth > 5 {
            return Err(invalid());
        }
        let atoms = self.children(start, end)?;
        if depth == 0 {
            for a in &atoms {
                if &a.kind == b"moov" || &a.kind == b"udta" || &a.kind == b"meta" {
                    self.ranges.push((a.start, a.end));
                }
            }
            let last = atoms.last().map_or(0, |a| a.end);
            if end > last {
                self.ranges.push((last, end));
            }
        }
        if atoms.iter().any(|a| &a.kind == b"keys") && self.indexed(&atoms).is_err() {
            self.malformed = true
        }
        for a in atoms {
            if depth == 0 && &a.kind == b"mdat" {
                self.media.push(a)
            }
            if &a.kind == b"minf" && self.tracks.len() < 32 {
                self.tracks.push(a)
            }
            match &a.kind {
                b"moov" | b"udta" | b"trak" | b"mdia" => {
                    if self.visit(a.start, a.end, depth + 1, info).is_err() {
                        self.malformed = true
                    }
                }
                b"meta" => {
                    if self.metadata(a).is_err() {
                        self.malformed = true
                    }
                }
                b"mvhd" if a.end - a.start >= 12 => {
                    let h = self.bytes(a.start, 12)?;
                    let t = match h[0] {
                        0 => num(&h[4..]) as u64,
                        1 => u64::from_be_bytes(h[4..].try_into().unwrap()),
                        _ => continue,
                    };
                    if (2082844800..7000000000).contains(&t) {
                        info.shot = chrono::DateTime::from_timestamp(t as i64 - 2082844800, 0)
                            .map(|x| x.with_timezone(&chrono::Local).naive_local());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
fn known(s: &str) -> Option<&'static str> {
    match s.to_ascii_lowercase().as_str() {
        "dlog2" | "d-log2" | "d-log 2" => Some("D-Log2"),
        "dlogm" | "d-logm" | "d-log m" | "dlog m" => Some("D-Log M"),
        "d-log" | "dlog" => Some("D-Log"),
        "rec.709" | "rec709" | "rec 709" => Some("Rec.709"),
        "hlg" => Some("HLG"),
        "rec.2100 hlg" => Some("Rec.2100 HLG"),
        "normal" => Some("Normal"),
        "d-cinelike" => Some("D-Cinelike"),
        _ => None,
    }
}
impl<R: Read + Seek> Reader<R> {
    // Recover a complete adjacent pair from a nonstandard metadata wrapper.
    // Only inspect container ranges, never look for standalone gamma strings.
    fn recover(&mut self) {
        for (start, end) in std::mem::take(&mut self.ranges).into_iter().rev().take(8) {
            let n = (end - start).min(524288) as usize;
            let Ok(data) = self.bytes(end - n as u64, n) else {
                break;
            };
            let mut pairs = 0;
            for (i, tag) in data.windows(4).enumerate().rev() {
                if tag != b"keys" || i < 4 {
                    continue;
                }
                let p = i - 4;
                let len = num(&data[p..]) as usize;
                if !(16..=65536).contains(&len) || p + len + 8 > n {
                    continue;
                }
                let q = p + len;
                if &data[q + 4..q + 8] != b"ilst" {
                    continue;
                }
                let size = num(&data[q..]) as usize;
                if size < 8 || q + size > n {
                    continue;
                }
                let base = end - n as u64;
                let pair = [
                    Atom {
                        kind: *b"keys",
                        start: base + (p + 8) as u64,
                        end: base + q as u64,
                    },
                    Atom {
                        kind: *b"ilst",
                        start: base + (q + 8) as u64,
                        end: base + (q + size) as u64,
                    },
                ];
                if self.indexed(&pair).is_err() {
                    self.malformed = true;
                }
                pairs += 1;
                if pairs == 16 {
                    break;
                }
            }
        }
    }
}

// DJMD sample zero contains the stream metadata. Parse only the required
// protobuf paths. Reject truncated lengths and ambiguous repeated fields.
fn varint(buf: &mut &[u8]) -> Option<u64> {
    let mut x = 0;
    for i in 0..10 {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        if i == 9 && b > 1 {
            return None;
        }
        x |= ((b & 127) as u64) << (i * 7);
        if b < 128 {
            return Some(x);
        }
    }
    None
}
fn field(mut msg: &[u8], id: u64, wire: u64) -> Option<&[u8]> {
    let mut value = None;
    while !msg.is_empty() {
        let tag = varint(&mut msg)?;
        if tag >> 3 == 0 {
            return None;
        }
        let buf = match tag & 7 {
            0 => {
                let before = msg;
                varint(&mut msg)?;
                &before[..before.len() - msg.len()]
            }
            w @ (1 | 2 | 5) => {
                let n = match w {
                    1 => 8,
                    5 => 4,
                    _ => usize::try_from(varint(&mut msg)?).ok()?,
                };
                let (v, rest) = msg.split_at_checked(n)?;
                msg = rest;
                v
            }
            _ => return None,
        };
        if tag >> 3 == id {
            if tag & 7 != wire || value.is_some() {
                return None;
            }
            value = Some(buf)
        }
    }
    value
}
fn pocket_mode(b: &[u8]) -> Option<&'static str> {
    let header = field(field(b, 1, 2)?, 1, 2)?;
    let proto = field(header, 1, 2)?;
    if proto != b"dvtm_osmo_pocket_4.proto" {
        return None;
    }
    let color = field(field(field(b, 2, 2)?, 2, 2)?, 3, 2)?;
    // Pocket 4P encodes its default profile as a present but empty
    // ColorMode message. Never treat missing or malformed metadata as SDR.
    if color.is_empty() || color == [8, 0] {
        return (field(header, 10, 2)? == b"DJI OsmoPocket4P").then_some("Rec.709");
    }
    let mut number = field(color, 1, 0)?;
    match varint(&mut number)? {
        22 => Some("D-Log2"),
        2 => Some("D-Log"),
        19 => Some("D-Log M"),
        _ => None,
    }
}
impl<R: Read + Seek> Reader<R> {
    fn djmd(&mut self, minf: Atom) -> io::Result<Option<&'static str>> {
        let Some(stbl) = self
            .children(minf.start, minf.end)?
            .into_iter()
            .find(|a| &a.kind == b"stbl")
        else {
            return Ok(None);
        };
        let list = self.children(stbl.start, stbl.end)?;
        let find = |k: &[u8; 4]| list.iter().find(|a| &a.kind == k).ok_or_else(invalid);
        let desc = find(b"stsd")?;
        if desc.end - desc.start < 16 || self.bytes(desc.start + 12, 4)? != b"djmd" {
            return Ok(None);
        }
        let stsz = find(b"stsz")?;
        if stsz.end - stsz.start < 12 {
            return Err(invalid());
        }
        let z = self.bytes(stsz.start + 4, 8)?;
        if num(&z[4..]) == 0 {
            return Ok(None);
        }
        let mut size = num(&z) as u64;
        if size == 0 {
            if stsz.end - stsz.start < 16 {
                return Err(invalid());
            }
            size = num(&self.bytes(stsz.start + 12, 4)?) as u64;
        }
        let of = find(b"stco").or_else(|_| find(b"co64"))?;
        let wide = &of.kind == b"co64";
        let len = if wide { 8 } else { 4 };
        if of.end - of.start < 8 + len || num(&self.bytes(of.start + 4, 4)?) == 0 {
            return Err(invalid());
        }
        let v = self.bytes(of.start + 8, len as usize)?;
        let pos = if wide {
            u64::from_be_bytes(v.try_into().unwrap())
        } else {
            num(&v) as u64
        };
        if size == 0
            || size > 1048576
            || !self
                .media
                .iter()
                .any(|a| a.start <= pos && pos < a.end && size <= a.end - pos)
        {
            return Ok(None);
        }
        Ok(pocket_mode(&self.bytes(pos, size as usize)?))
    }
}

pub fn inspect<R: Read + Seek>(mut file: R, info: &mut Info) {
    let Ok(end) = file.seek(SeekFrom::End(0)) else {
        return;
    };
    let mut r = Reader {
        file,
        left: 4 * 1024 * 1024,
        mode: None,
        conflict: false,
        found_key: false,
        malformed: false,
        ranges: vec![],
        media: vec![],
        tracks: vec![],
    };
    if r.visit(0, end, 0, info).is_err() {
        r.malformed = true
    }
    if r.mode.is_none() && !r.conflict {
        r.recover()
    }
    if r.mode.is_none() && !r.conflict {
        for track in std::mem::take(&mut r.tracks) {
            if let Ok(Some(mode)) = r.djmd(track) {
                if r.mode.as_deref().is_some_and(|s| s != mode) {
                    r.conflict = true
                }
                r.mode = Some(mode.into());
            }
        }
    }
    info.color = if r.conflict { None } else { r.mode };
    info.reason = if r.conflict {
        "字段冲突"
    } else if info.color.is_some() {
        "已识别"
    } else if r.found_key {
        "值无效"
    } else if r.malformed || end < 8 {
        "结构异常"
    } else {
        "缺字段"
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        [
            &((payload.len() + 8) as u32).to_be_bytes()[..],
            kind,
            payload,
        ]
        .concat()
    }
    fn meta(value: &str, full: bool) -> Vec<u8> {
        let keys = atom(
            b"keys",
            &[
                vec![0, 0, 0, 0, 0, 0, 0, 2],
                atom(b"mdta", b"other"),
                atom(b"mdta", b"com.dji.camera.ColorGammaSxS"),
            ]
            .concat(),
        );
        let entry = |i: u32, s: &str| {
            atom(
                &i.to_be_bytes(),
                &atom(
                    b"data",
                    &[&[0, 0, 0, 1, 0, 0, 0, 0][..], s.as_bytes()].concat(),
                ),
            )
        };
        let list = atom(b"ilst", &[entry(1, "Normal"), entry(2, value)].concat());
        atom(
            b"meta",
            &[vec![0; if full { 4 } else { 0 }], list, keys].concat(),
        )
    }
    #[test]
    fn pocket4p_default_profile() {
        fn msg(id: u8, data: &[u8]) -> Vec<u8> {
            [&[id * 8 + 2, data.len() as u8][..], data].concat()
        }
        let sample = |model: &[u8], color: &[u8]| {
            let header = [msg(1, b"dvtm_osmo_pocket_4.proto"), msg(10, model)].concat();
            [msg(1, &msg(1, &header)), msg(2, &msg(2, color))].concat()
        };
        let p = b"DJI OsmoPocket4P";
        for value in [&[][..], &[8, 0]] {
            assert_eq!(pocket_mode(&sample(p, &msg(3, value))), Some("Rec.709"));
        }
        assert_eq!(pocket_mode(&sample(p, &msg(3, &[8, 22]))), Some("D-Log2"));
        assert_eq!(pocket_mode(&sample(p, &[])), None);
        assert_eq!(pocket_mode(&sample(b"other", &msg(3, &[]))), None);
        for bad in [&[8][..], &[8, 99], &[8, 0, 8, 22], &[16, 0]] {
            assert_eq!(pocket_mode(&sample(p, &msg(3, bad))), None);
        }
    }
    #[test]
    fn pocket4p_sample() {
        fn msg(tag: u8, b: &[u8]) -> Vec<u8> {
            [&[tag * 8 + 2, b.len() as u8][..], b].concat()
        }
        let proto = msg(1, &msg(1, &msg(1, b"dvtm_osmo_pocket_4.proto")));
        let clip = |mode: u8, wide: bool, off: u32| {
            let sample = [proto.clone(), msg(2, &msg(2, &msg(3, &[8, mode])))].concat();
            let mut sd = vec![0; 8];
            sd[7] = 1;
            sd.extend(atom(b"djmd", &[]));
            let mut sz = vec![0; 12];
            sz[11] = 1;
            sz.extend((sample.len() as u32).to_be_bytes());
            let mut pos = vec![0; 8];
            pos[7] = 1;
            if wide {
                pos.extend([0; 4])
            }
            pos.extend(off.to_be_bytes());
            let st = atom(
                b"stbl",
                &[
                    atom(b"stsd", &sd),
                    atom(b"stsz", &sz),
                    atom(if wide { b"co64" } else { b"stco" }, &pos),
                ]
                .concat(),
            );
            [
                atom(b"mdat", &sample),
                atom(b"moov", &atom(b"trak", &atom(b"mdia", &atom(b"minf", &st)))),
            ]
            .concat()
        };
        for wide in [false, true] {
            assert_eq!(read(clip(22, wide, 8)).color.as_deref(), Some("D-Log2"));
            assert!(read(clip(22, wide, 9)).color.is_none());
            assert!(read(clip(99, wide, 8)).color.is_none());
            assert_eq!(
                read([clip(22, wide, 8), meta("Rec.709", true)].concat())
                    .color
                    .as_deref(),
                Some("Rec.709")
            );
        }
        assert_eq!(pocket_mode(&[0x0a, 0xff]), None);
    }
    fn pair(v: &str) -> Vec<u8> {
        let b = meta(v, false);
        let end = 8 + num(&b[8..]) as usize;
        [&b[end..], &b[8..end]].concat()
    }
    #[test]
    fn nested_dji() {
        let clip = atom(b"moov", &atom(b"uuid", &pair("DLogM")));
        assert_eq!(read(clip).color.as_deref(), Some("D-Log M"));
        assert!(read(atom(b"mdat", &pair("DLogM"))).color.is_none());
        assert_eq!(
            read(atom(b"udta", &pair("Rec709"))).color.as_deref(),
            Some("Rec.709")
        );
        let clip = [meta("D-Log2", true), vec![0, 0, 0, 1, 0, 0, 0, 5]].concat();
        assert_eq!(read(clip).color.as_deref(), Some("D-Log2"));
    }
    #[test]
    fn diagnose_color() {
        assert_eq!(read(meta("unknown", false)).reason, "值无效");
        assert_eq!(read(atom(b"moov", b"")).reason, "缺字段");
        assert_eq!(
            read([meta("HLG", true), meta("Normal", true)].concat()).reason,
            "字段冲突"
        );
        let info = read(meta("Rec.709", true));
        let rule = crate::rules::Rule {
            mode: 11,
            a: "_",
            b: "",
            variant: 0,
            folder: false,
        };
        let n = "2026-10-06 18.06.12 [DJI]_Rec.709.MP4";
        assert_eq!(rule.run(n, 0, &info).unwrap().0, n);
    }
    fn read(b: Vec<u8>) -> Info {
        let mut info = Info::default();
        inspect(Cursor::new(b), &mut info);
        info
    }
    #[test]
    fn indexed_color() {
        for v in ["D-Log2", "Rec.709", "D-Log M", "HLG", "D-Cinelike"] {
            let info = read(atom(b"moov", &atom(b"udta", &meta(v, true))));
            assert_eq!(info.color.as_deref(), Some(v));
            let rule = crate::rules::Rule {
                mode: 11,
                a: "_",
                b: "",
                variant: 0,
                folder: false,
            };
            assert_eq!(
                rule.run("DJI_01.MP4", 0, &info).unwrap().0,
                format!("DJI_01_{v}.MP4")
            );
        }
    }
    #[test]
    fn no_false_positive() {
        for v in ["unknown", "Undefined", "n/a", "None", "", "x/y"] {
            assert!(read(meta(v, false)).color.is_none())
        }
        assert!(
            read([meta("D-Log2", false), meta("Rec.709", true)].concat())
                .color
                .is_none()
        );
        assert!(read(atom(b"mdat", b"ColorGammaSxS: Normal"))
            .color
            .is_none());
        let mut short = meta("HLG", true);
        short.pop();
        assert!(read(short).color.is_none());
    }
    #[test]
    fn skip_large_payload() {
        let data = [
            atom(b"mdat", &vec![0; 3_000_000]),
            atom(b"moov", &meta("Rec.709", false)),
            atom(b"free", &vec![0; 3_000_000]),
        ]
        .concat();
        let mut r = Reader {
            file: Cursor::new(&data),
            left: 512,
            mode: None,
            conflict: false,
            found_key: false,
            malformed: false,
            ranges: vec![],
            media: vec![],
            tracks: vec![],
        };
        r.visit(0, data.len() as u64, 0, &mut Info::default())
            .unwrap();
        assert_eq!(r.mode.as_deref(), Some("Rec.709"));
    }
}
