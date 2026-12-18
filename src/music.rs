// Adapted from cut-hand/Netease_url (MIT, see THIRD_PARTY.md).
use aes::cipher::{BlockEncrypt, KeyInit};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::{
    fmt::Write as _,
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

pub type Result<T> = std::result::Result<T, String>;
pub const LEVELS: [&str; 9] = [
    "standard", "exhigh", "lossless", "hires", "sky", "jyeffect", "jymaster", "vivid", "dolby",
];
const SITE: &str = "https://music.163.com";
const API: &str = "https://interface3.music.163.com";
const USER_AGENT:&str="Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/2.10.2.200154";

#[derive(Clone, Debug)]
pub struct Song {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    cover: String,
}
#[derive(Debug, PartialEq)]
enum Query {
    Search(String),
    Song(u64),
    Playlist(u64),
    Album(u64),
}

fn query(raw: &str, mode: i32) -> Result<Query> {
    let input = raw.trim();
    if input.is_empty() {
        return Err("请输入关键词、链接或 ID".into());
    }
    let mut kind = mode;
    let mut id = input.to_owned();
    if let Some(start) = input.find("https://").or_else(|| input.find("http://")) {
        let url = Url::parse(input[start..].split_whitespace().next().unwrap())
            .map_err(|_| "链接格式不正确")?;
        if !matches!(url.host_str(), Some("music.163.com" | "y.music.163.com")) {
            return Err("请使用网易云音乐的完整分享链接".into());
        }
        let url = match url.fragment().filter(|s| s.starts_with('/')) {
            Some(path) => url.join(path).map_err(|_| "无法识别链接")?,
            None => url,
        };
        let mut parts = url
            .path_segments()
            .ok_or("链接缺少类型")?
            .filter(|s| !s.is_empty() && !matches!(*s, "m" | "mobile"));
        kind = match parts.next() {
            Some("song") => 1,
            Some("playlist") => 2,
            Some("album") => 3,
            _ => return Err("支持歌曲、歌单和专辑链接".into()),
        };
        id = url
            .query_pairs()
            .find(|(k, _)| k == "id")
            .map(|(_, v)| v.into_owned())
            .or_else(|| parts.next().map(str::to_owned))
            .ok_or("链接中没有 ID")?;
    } else if mode == 0 {
        return Ok(Query::Search(id));
    }
    let n = id
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or("请输入有效的数字 ID 或完整链接")?;
    Ok(match kind {
        2 => Query::Playlist(n),
        3 => Query::Album(n),
        _ => Query::Song(n),
    })
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(s, "{b:02x}").unwrap();
    }
    s
}
fn encrypted(path: &str, body: &str) -> String {
    let path = path.replacen("/eapi/", "/api/", 1);
    let digest = Md5::digest(format!("nobody{path}use{body}md5forencrypt"));
    let mut data = format!("{path}-36cd479b6b5-{body}-36cd479b6b5-{}", hex(&digest)).into_bytes();
    let pad = 16 - data.len() % 16;
    data.resize(data.len() + pad, pad as u8);
    let cipher = aes::Aes128::new(b"e82ckenh8dichen8".into());
    for block in data.chunks_exact_mut(16) {
        cipher.encrypt_block(block.into());
    }
    hex(&data)
}

fn parse_songs(data: &Value) -> Result<Vec<Song>> {
    let rows = data.as_array().ok_or("无法读取歌曲列表")?;
    rows.iter()
        .map(|s| {
            let album = s.get("al").unwrap_or(&s["album"]);
            let artist = s
                .get("ar")
                .unwrap_or(&s["artists"])
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a["name"].as_str())
                .collect::<Vec<_>>()
                .join("、");
            Ok(Song {
                id: s["id"].as_u64().ok_or("歌曲缺少 ID")?,
                title: s["name"].as_str().ok_or("歌曲缺少名称")?.into(),
                artist,
                album: album["name"].as_str().unwrap_or_default().into(),
                cover: album["picUrl"].as_str().unwrap_or_default().into(),
            })
        })
        .collect()
}
fn media_url(raw: &str) -> Result<Url> {
    let mut u = Url::parse(raw).map_err(|_| "没有可用的媒体链接")?;
    let domain = u.domain().unwrap_or("");
    if !matches!(u.scheme(), "https" | "http")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
        || !(domain.ends_with(".music.126.net")
            || domain.ends_with(".music.163.com")
            || domain == "music.163.com")
    {
        return Err("媒体地址不属于受支持的网易云域名".into());
    }
    u.set_scheme("https").map_err(|_| "不支持的媒体地址")?;
    Ok(u)
}
fn network_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(n, _) => format!("网易云请求失败（HTTP {n}）"),
        _ => "无法连接网易云音乐，请检查网络后重试".into(),
    }
}
fn checked(data: Value) -> Result<Value> {
    match data["code"].as_i64() {
        Some(200) => Ok(data),
        Some(301 | 401) => Err("请重新扫码登录".into()),
        Some(c) => Err(format!("网易云返回错误 {c}，请稍后再试")),
        None => Err("无法识别网易云响应".into()),
    }
}
fn session_cookie(headers: &[&str]) -> Option<String> {
    headers
        .iter()
        .filter_map(|s| s.split(';').next()?.trim().strip_prefix("MUSIC_U="))
        .find(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic() && b != b';'))
        .map(String::from)
}
pub struct Client {
    http: ureq::Agent,
    session: String,
    pub cancel: Arc<AtomicBool>,
}
impl Client {
    pub fn new(session: String, cancel: Arc<AtomicBool>) -> Result<Self> {
        let tls = native_tls::TlsConnector::new().map_err(|_| "无法初始化安全连接")?;
        let http = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .https_only(true)
            .redirects(0)
            .try_proxy_from_env(true)
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .user_agent(USER_AGENT)
            .build();
        Ok(Self {
            http,
            session,
            cancel,
        })
    }
    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("已取消".into())
        } else {
            Ok(())
        }
    }
    fn api(&self, url: &str, fields: Option<&[(&str, &str)]>) -> Result<(Value, Option<String>)> {
        self.check()?;
        let mut cookie = "os=pc; appver=8.9.70; deviceId=pyncm!".to_owned();
        if !self.session.is_empty() {
            cookie.push_str("; MUSIC_U=");
            cookie.push_str(&self.session);
        }
        let req = self
            .http
            .request(if fields.is_some() { "POST" } else { "GET" }, url)
            .timeout(Duration::from_secs(25))
            .set("Referer", "https://music.163.com/")
            .set("Cookie", &cookie);
        let response = if let Some(form) = fields {
            req.send_form(form)
        } else {
            req.call()
        }
        .map_err(network_error)?;
        if response.status() != 200 {
            return Err("服务返回了意外的跳转".into());
        }
        let token = session_cookie(&response.all("set-cookie"));
        let value = serde_json::from_reader(response.into_reader().take(16 * 1024 * 1024))
            .map_err(|_| "响应格式错误或内容过大")?;
        Ok((value, token))
    }
    fn post(&self, url: &str, fields: &[(&str, &str)]) -> Result<Value> {
        checked(self.api(url, Some(fields))?.0)
    }
    fn eapi(&self, path: &str, mut body: Value) -> Result<(Value, Option<String>)> {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            % 10_000_000
            + 20_000_000;
        body["header"]=Value::String(json!({"os":"pc","appver":"","osver":"","deviceId":"pyncm!","requestId":id.to_string()}).to_string());
        self.api(
            &format!("{API}{path}"),
            Some(&[("params", &encrypted(path, &body.to_string()))]),
        )
    }
    pub fn account(&self) -> Result<(u64, Option<Url>)> {
        let data = self.post(&format!("{SITE}/api/nuser/account/get"), &[])?;
        account_info(&data)
    }
    pub fn avatar(&self, mut url: Url) -> Result<Vec<u8>> {
        url.query_pairs_mut().append_pair("param", "96y96");
        let mut bytes = Vec::new();
        self.fetch(url)?
            .into_reader()
            .take(2 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|_| "头像读取失败")?;
        Ok(bytes)
    }
    pub fn qr_key(&self) -> Result<String> {
        let d = checked(self.eapi("/eapi/login/qrcode/unikey", json!({"type":1}))?.0)?;
        d["unikey"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .ok_or("获取登录二维码失败".into())
    }
    pub fn qr_status(&self, key: &str) -> Result<(i64, Option<String>)> {
        let (d, c) = self.eapi(
            "/eapi/login/qrcode/client/login",
            json!({"type":1,"key":key}),
        )?;
        Ok((d["code"].as_i64().unwrap_or(-1), c))
    }
    fn details(&self, ids: &[u64]) -> Result<Vec<Song>> {
        let c = ids
            .iter()
            .map(|id| json!({"id":id,"v":0}))
            .collect::<Vec<_>>();
        let d = self.post(
            &format!("{API}/api/v3/song/detail"),
            &[("c", &json!(c).to_string())],
        )?;
        parse_songs(&d["songs"])
    }
    pub fn find(&self, input: &str, mode: i32) -> Result<Vec<Song>> {
        match query(input, mode)? {
            Query::Search(s) => {
                let d = self.post(
                    &format!("{SITE}/api/cloudsearch/pc"),
                    &[("s", &s), ("type", "1"), ("limit", "50")],
                )?;
                if d["result"]["songCount"] == 0 {
                    return Ok(vec![]);
                }
                parse_songs(&d["result"]["songs"])
            }
            Query::Song(id) => self.details(&[id]),
            Query::Playlist(id) => {
                let d = self.post(
                    &format!("{SITE}/api/v6/playlist/detail"),
                    &[("id", &id.to_string())],
                )?;
                let ids = d["playlist"]["trackIds"]
                    .as_array()
                    .ok_or("歌单不可用")?
                    .iter()
                    .filter_map(|s| s["id"].as_u64())
                    .collect::<Vec<_>>();
                let mut tracks = vec![];
                for chunk in ids.chunks(100) {
                    tracks.extend(self.details(chunk)?);
                }
                Ok(tracks)
            }
            Query::Album(id) => {
                let d = checked(self.api(&format!("{SITE}/api/v1/album/{id}"), None)?.0)?;
                parse_songs(&d["songs"])
            }
        }
    }
    pub fn resolve(&self, id: u64, level: &str) -> Result<Media> {
        let mut payload =
            json!({"ids":[id],"level":level,"encodeType":if level=="dolby"{"mp4"}else{"flac"}});
        if level == "sky" {
            payload["immerseType"] = json!("c51");
        }
        let d = checked(self.eapi("/eapi/song/enhance/player/url/v1", payload)?.0)?;
        media(&d["data"][0])
    }
}
pub struct Media {
    pub url: Url,
    pub level: String,
    ext: String,
    size: Option<u64>,
}
fn account_info(data: &Value) -> Result<(u64, Option<Url>)> {
    let id = data["profile"]["userId"]
        .as_u64()
        .or_else(|| data["account"]["id"].as_u64())
        .filter(|id| *id > 0)
        .ok_or("账号信息不可用")?;
    let url = data["profile"]["avatarUrl"]
        .as_str()
        .and_then(|s| media_url(s).ok());
    Ok((id, url))
}

fn quality_name(level: &str) -> &'static str {
    match level {
        "standard" => "标准",
        "higher" => "较高",
        "exhigh" => "极高",
        "lossless" => "无损",
        "hires" => "高解析无损",
        "sky" => "沉浸环绕声",
        "jyeffect" => "高清环绕声",
        "jymaster" => "超清母带",
        "vivid" => "臻音全景声",
        "dolby" => "杜比全景声",
        _ => "未知音质",
    }
}

#[derive(Default)]
pub struct Saved {
    pub audio: String,
    pub lyrics: bool,
    pub cover: bool,
}
impl Saved {
    pub fn message(&self, lyrics: bool, cover: bool) -> String {
        let mut msg = format!("已保存音频 {}", self.audio);
        if self.lyrics {
            msg.push_str("、歌词");
        }
        if self.cover {
            msg.push_str("、封面");
        }
        if lyrics && !self.lyrics {
            msg.push_str("，歌词未保存");
        }
        if cover && !self.cover {
            msg.push_str("，封面未保存");
        }
        msg
    }
}
fn media(row: &Value) -> Result<Media> {
    if !row["freeTrialInfo"].is_null() {
        return Err("当前账号仅可试听".into());
    }
    let url = media_url(
        row["url"]
            .as_str()
            .ok_or("无可用音源，请检查账号权限或更换音质")?,
    )?;
    let ext = row["type"]
        .as_str()
        .unwrap_or_else(|| url.path().rsplit('.').next().unwrap_or(""))
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "mp3" | "flac" | "m4a" | "mp4" | "aac" | "wav") {
        return Err("不支持的音频格式".into());
    }
    Ok(Media {
        ext,
        url,
        level: quality_name(row["level"].as_str().unwrap_or_default()).into(),
        size: row["size"].as_u64().filter(|n| *n > 0),
    })
}

fn basename(s: &Song) -> String {
    let mut name = String::new();
    for ch in format!("{} - {}", s.artist, s.title).chars() {
        if name.len() >= 170 {
            break;
        }
        name.push(if ch.is_control() || "\\/:*?\"<>|".contains(ch) {
            '_'
        } else {
            ch
        });
    }
    name.trim_matches([' ', '.']).to_owned()
}

fn save(
    dir: &Path,
    name: &str,
    mut input: impl Read,
    expected: Option<u64>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let mut out = tempfile::NamedTempFile::new_in(dir).map_err(|_| "无法在所选目录写入文件")?;
    let mut buf = [0u8; 65536];
    let mut size = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        let n = input.read(&mut buf).map_err(|_| "下载中断")?;
        if n == 0 {
            break;
        }
        size += n as u64;
        out.write_all(&buf[..n]).map_err(|_| "文件写入失败")?;
        progress(size, expected);
    }
    if size == 0 || expected.is_some_and(|n| n != size) {
        return Err("文件不完整".into());
    }
    out.persist_noclobber(dir.join(name)).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            "文件已存在"
        } else {
            "保存失败"
        }
    })?;
    Ok(())
}

impl Client {
    fn fetch(&self, mut url: Url) -> Result<ureq::Response> {
        for _ in 0..5 {
            self.check()?;
            // Media requests must never carry the login cookie.
            let r = self
                .http
                .get(url.as_str())
                .set("Referer", "https://music.163.com/")
                .call()
                .map_err(network_error)?;
            match r.status() {
                200 => {
                    if r.content_type().starts_with("text/") || r.content_type().contains("json") {
                        return Err("服务器没有返回媒体文件".into());
                    }
                    return Ok(r);
                }
                301 | 302 | 303 | 307 | 308 => {
                    let target = url
                        .join(r.header("Location").ok_or("媒体链接已失效")?)
                        .map_err(|_| "媒体地址无效")?;
                    url = media_url(target.as_str())?;
                }
                _ => return Err("媒体请求失败".into()),
            }
        }
        Err("媒体重定向过多".into())
    }
    pub fn download(
        &self,
        s: &Song,
        level: &str,
        dir: &Path,
        lyrics: bool,
        cover: bool,
        progress: impl FnMut(u64, Option<u64>),
    ) -> Result<Saved> {
        let media = self.resolve(s.id, level)?;
        let stem = basename(s);
        let file = format!("{stem}.{}", media.ext);
        if dir.join(&file).exists() {
            return Err("文件已存在，已跳过".into());
        }
        let response = self.fetch(media.url)?;
        let expected = media
            .size
            .or_else(|| response.header("Content-Length")?.parse().ok());
        save(
            dir,
            &file,
            response.into_reader(),
            expected,
            &self.cancel,
            progress,
        )?;
        let mut result = Saved {
            audio: format!("{file}（{}）", media.level),
            ..Default::default()
        };
        if lyrics {
            let lrc = || -> Result<()> {
                let d = self.post(
                    &format!("{API}/api/song/lyric"),
                    &[
                        ("id", &s.id.to_string()),
                        ("lv", "0"),
                        ("tv", "0"),
                        ("cp", "false"),
                    ],
                )?;
                let text = d["lrc"]["lyric"].as_str().ok_or("无歌词")?;
                save(
                    dir,
                    &format!("{stem}.lrc"),
                    text.as_bytes(),
                    None,
                    &self.cancel,
                    |_, _| {},
                )
            };
            result.lyrics = lrc().is_ok();
        }
        if cover {
            let image = || -> Result<()> {
                let url = if s.cover.is_empty() {
                    let d = self.details(&[s.id])?;
                    media_url(&d.first().ok_or("无封面")?.cover)?
                } else {
                    media_url(&s.cover)?
                };
                let response = self.fetch(url)?;
                let ext = match response.content_type() {
                    "image/png" => "png",
                    "image/webp" => "webp",
                    "image/jpeg" => "jpg",
                    _ => return Err("未知图片格式".into()),
                };
                save(
                    dir,
                    &format!("{stem}.{ext}"),
                    response.into_reader(),
                    None,
                    &self.cancel,
                    |_, _| {},
                )
            };
            result.cover = image().is_ok();
        }
        Ok(result)
    }
}

pub fn qr_pixels(key: &str) -> Result<(u32, Vec<u8>)> {
    let mut url = Url::parse("https://music.163.com/login").unwrap();
    url.query_pairs_mut().append_pair("codekey", key);
    let code = qrcode::QrCode::new(url.as_str()).map_err(|_| "生成二维码失败")?;
    let n = code.width() + 8;
    let scale = 384 / n;
    let side = n * scale;
    let mut pixels = vec![255; side * side * 3];
    for y in 0..side {
        for x in 0..side {
            let (a, b) = (x / scale, y / scale);
            if a >= 4
                && b >= 4
                && a < n - 4
                && b < n - 4
                && code[(a - 4, b - 4)] == qrcode::Color::Dark
            {
                let i = (y * side + x) * 3;
                pixels[i..i + 3].fill(0);
            }
        }
    }
    Ok((side as u32, pixels))
}

#[cfg(test)]
#[path = "music_tests.rs"]
mod tests;
