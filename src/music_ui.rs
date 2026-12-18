use crate::{
    music::{self, Client, Result, Song},
    AppWindow, Track,
};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
const SERVICE: &str = "io.github.cut-hand.gridbox.music";

enum Event {
    Message(String),
    Progress(String, u64, Option<u64>),
    Code(u32, Vec<u8>),
    Signed(String),
    Tracks(Vec<Song>),
    Link(String, String),
    Done(String),
}
type Sender = mpsc::Sender<Result<Event>>;
#[derive(Default)]
struct State {
    songs: Vec<Song>,
    directory: Option<PathBuf>,
    session: String,
    pending: Option<mpsc::Receiver<Result<Event>>>,
    cancel: Arc<AtomicBool>,
    initialized: bool,
    profile: Option<mpsc::Receiver<Profile>>,
}
enum Profile {
    Id(u64),
    Avatar(Vec<u8>),
}
fn decode_avatar(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    Some(
        reader
            .decode()
            .ok()?
            .thumbnail_exact(72, 72)
            .into_rgb8()
            .into_raw(),
    )
}
impl State {
    fn load_profile(&mut self, ui: &AppWindow) {
        ui.set_music_signed(true);
        ui.set_account_id("正在获取账号…".into());
        ui.set_avatar(Image::default());
        let token = self.session.clone();
        let (tx, rx) = mpsc::channel();
        self.profile = Some(rx);
        std::thread::spawn(move || {
            let Ok(client) = Client::new(token, Arc::default()) else {
                return;
            };
            let Ok((id, url)) = client.account() else {
                return;
            };
            if tx.send(Profile::Id(id)).is_err() {
                return;
            }
            if let Some(pixels) = url
                .and_then(|u| client.avatar(u).ok())
                .and_then(|data| decode_avatar(&data))
            {
                let _ = tx.send(Profile::Avatar(pixels));
            }
        });
    }
    fn poll_profile(&mut self, ui: &AppWindow) {
        let Some(rx) = &self.profile else { return };
        match rx.try_recv() {
            Ok(Profile::Id(id)) => ui.set_account_id(format!("ID {id}").into()),
            Ok(Profile::Avatar(data)) => {
                ui.set_avatar(Image::from_rgb8(
                    SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&data, 72, 72),
                ))
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.profile = None;
                if !ui.get_account_id().starts_with("ID ") {
                    ui.set_account_id("账号信息不可用".into());
                }
            }
            _ => {}
        }
    }

    fn stop(&mut self, ui: &AppWindow) {
        self.cancel.store(true, Ordering::Relaxed);
        if self.pending.take().is_some() {
            ui.set_music_status("已取消，已保存的文件会保留".into())
        }
        ui.set_downloading(false);
        ui.set_music_busy(false);
        ui.set_music_qr_open(false);
        ui.set_music_qr(Image::default());
        ui.set_music_link("".into());
    }
    fn run(
        &mut self,
        ui: &AppWindow,
        label: &str,
        job: impl FnOnce(Client, &Sender) -> Result<Event> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.cancel = Arc::default();
        let stop = self.cancel.clone();
        let token = self.session.clone();
        ui.set_music_busy(true);
        ui.set_music_status(label.into());
        std::thread::spawn(move || {
            let res = Client::new(token, stop).and_then(|client| job(client, &tx));
            let _ = tx.send(res);
        });
    }
    fn poll(&mut self, ui: &AppWindow) {
        self.poll_profile(ui);
        let Some(rx) = &self.pending else { return };
        let e = loop {
            match rx.try_recv() {
                Ok(Ok(Event::Progress(title, bytes, total))) => {
                    ui.set_music_status(title.into());
                    let mb = bytes as f64 / 1_000_000.;
                    if let Some(size) = total.filter(|n| *n > 0) {
                        let fraction = (bytes as f64 / size as f64).min(1.);
                        ui.set_download_progress(fraction as f32);
                        ui.set_download_size(
                            format!(
                                "{mb:.1} / {:.1} MB  ·  {}%",
                                size as f64 / 1_000_000.,
                                (fraction * 100.) as u32
                            )
                            .into(),
                        );
                    } else {
                        ui.set_download_progress(-1.);
                        ui.set_download_size(if bytes == 0 {
                            "正在准备…".into()
                        } else {
                            format!("已下载 {mb:.1} MB").into()
                        });
                    }
                }
                Ok(v) => break v,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => break Err("音乐任务中断".into()),
            }
        };
        let status = match e {
            Ok(Event::Progress(..)) => unreachable!(),
            Ok(Event::Message(msg)) => {
                ui.set_music_status(msg.into());
                return;
            }
            Ok(Event::Code(n, data)) => {
                ui.set_music_qr(Image::from_rgb8(
                    SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&data, n, n),
                ));
                ui.set_music_qr_open(true);
                ui.set_music_status("等待扫码".into());
                return;
            }
            Ok(Event::Tracks(songs)) => {
                let tracks = songs
                    .iter()
                    .map(|s| Track {
                        title: s.title.as_str().into(),
                        artist: s.artist.as_str().into(),
                        album: s.album.as_str().into(),
                    })
                    .collect::<Vec<_>>();
                ui.set_music_tracks(Rc::new(VecModel::from(tracks)).into());
                self.songs = songs;
                if self.songs.is_empty() {
                    "未找到歌曲".into()
                } else {
                    format!("共 {} 首，选择音质后可解析或下载", self.songs.len())
                }
            }
            Ok(Event::Signed(token)) => {
                self.session = token;
                self.load_profile(ui);
                #[cfg(target_os = "macos")]
                if security_framework::passwords::set_generic_password(
                    SERVICE,
                    "netease",
                    self.session.as_bytes(),
                )
                .is_ok()
                {
                    "已登录，登录凭据已保存到系统钥匙串".into()
                } else {
                    "已登录，钥匙串不可用，仅本次有效".into()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "已登录，仅本次运行有效".into()
                }
            }
            Ok(Event::Link(url, label)) => {
                ui.set_music_link(url.into());
                label
            }
            Ok(Event::Done(s)) | Err(s) => s,
        };
        self.pending = None;
        ui.set_downloading(false);
        ui.set_music_busy(false);
        ui.set_music_qr_open(false);
        ui.set_music_qr(Image::default());
        ui.set_music_status(status.into());
    }
}
fn login(client: Client, tx: &Sender) -> Result<Event> {
    let key = client.qr_key()?;
    let (n, data) = music::qr_pixels(&key)?;
    tx.send(Ok(Event::Code(n, data))).map_err(|_| "已取消")?;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_secs(2));
        if client.cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        match client.qr_status(&key)? {
            (801, _) => continue,
            (802, _) => {
                let _ = tx.send(Ok(Event::Message("已扫码，请在手机上确认".into())));
            }
            (803, Some(token)) => return Ok(Event::Signed(token)),
            (800, _) => break,
            _ => return Err("未能登录，请重新扫码".into()),
        }
    }
    Err("二维码已过期，请重新扫码".into())
}
fn quality(ui: &AppWindow) -> &'static str {
    music::LEVELS
        .get(ui.get_music_level() as usize)
        .copied()
        .unwrap_or("standard")
}

fn choose_directory(ui: &AppWindow, state: &mut State) {
    if state.pending.is_some() {
        return;
    }
    let mut dialog = rfd::FileDialog::new().set_title("选择音乐下载路径");
    if let Some(path) = &state.directory {
        dialog = dialog.set_directory(path);
    }
    if let Some(path) = dialog.pick_folder() {
        ui.set_music_directory(path.to_string_lossy().as_ref().into());
        ui.set_music_status(format!("下载路径　{}", path.display()).into());
        state.directory = Some(path);
    }
}

pub fn attach(ui: &AppWindow) -> slint::Timer {
    let state = Rc::new(RefCell::new(State::default()));
    let weak = ui.as_weak();
    let access = move || (weak.unwrap(), state.clone());
    let get = access.clone();
    ui.on_music_open(move || {
        let (ui, d) = get();
        let mut state = d.borrow_mut();
        if state.initialized {
            return;
        }
        state.initialized = true;
        ui.set_music_status("粘贴完整链接可自动识别类型，搜索最多显示 50 首".into());
        #[cfg(target_os = "macos")]
        if let Ok(bytes) = security_framework::passwords::get_generic_password(SERVICE, "netease") {
            if let Ok(token) = String::from_utf8(bytes) {
                if !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic() && b != b';') {
                    state.session = token;
                    state.load_profile(&ui);
                    ui.set_music_status("已载入钥匙串中的登录凭据".into());
                }
            }
        }
    });
    let get = access.clone();
    ui.on_music_stop(move || {
        let (ui, d) = get();
        d.borrow_mut().stop(&ui);
    });
    let get = access.clone();
    ui.on_music_login(move || {
        let (ui, d) = get();
        let mut state = d.borrow_mut();
        if state.session.is_empty() {
            state.run(&ui, "正在获取二维码…", login)
        } else {
            state.session.clear();
            state.profile = None;
            ui.set_avatar(Image::default());
            ui.set_account_id("".into());
            ui.set_music_signed(false);
            ui.set_music_status("已退出登录".into());
            #[cfg(target_os = "macos")]
            if let Err(err) =
                security_framework::passwords::delete_generic_password(SERVICE, "netease")
            {
                if err.code() != -25300 {
                    ui.set_music_status("本次会话已退出，未能删除钥匙串凭据".into())
                }
            }
        }
    });
    let get = access.clone();
    ui.on_music_find(move || {
        let (ui, d) = get();
        let input = ui.get_music_query().to_string();
        let mode = ui.get_music_kind();
        let mut state = d.borrow_mut();
        if state.pending.is_some() {
            return;
        }
        state.songs.clear();
        ui.set_music_tracks(Default::default());
        state.run(&ui, "正在获取歌曲…", move |client, _| {
            client.find(&input, mode).map(Event::Tracks)
        });
    });
    let get = access.clone();
    ui.on_music_resolve(move |i| {
        let (ui, d) = get();
        let mut state = d.borrow_mut();
        let Some(id) = state.songs.get(i as usize).map(|s| s.id) else {
            return;
        };
        let level = quality(&ui);
        state.run(&ui, "正在解析…", move |client, _| {
            let media = client.resolve(id, level)?;
            Ok(Event::Link(
                media.url.into(),
                format!("实际音质 {} · 链接有时效，可选中复制", media.level),
            ))
        });
    });
    let get = access.clone();
    ui.on_choose_directory(move || {
        let (ui, d) = get();
        choose_directory(&ui, &mut d.borrow_mut());
    });
    let get = access.clone();
    ui.on_music_save(move |i| {
        let (ui, d) = get();
        let mut state = d.borrow_mut();
        if state.pending.is_some() {
            return;
        }
        if state.directory.is_none() {
            choose_directory(&ui, &mut state);
        }
        let Some(dir) = state.directory.clone() else {
            return;
        };
        let songs = if i < 0 {
            state.songs.clone()
        } else {
            state.songs.get(i as usize).cloned().into_iter().collect()
        };
        let (lyrics, cover, level) = (ui.get_music_lyrics(), ui.get_music_cover(), quality(&ui));
        ui.set_downloading(true);
        ui.set_download_progress(-1.);
        ui.set_download_size("".into());
        state.run(&ui, "准备下载…", move |client, tx| {
            let total = songs.len();
            let mut saved = 0;
            let mut lyrics_count = 0;
            let mut cover_count = 0;
            let mut last = String::new();
            for (n, s) in songs.iter().enumerate() {
                if client.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let title = format!("正在下载  {}/{}　{} - {}", n + 1, total, s.artist, s.title);
                tx.send(Ok(Event::Progress(title.clone(), 0, None)))
                    .map_err(|_| "已取消")?;
                let mut last_update = None::<Instant>;
                let result = client.download(s, level, &dir, lyrics, cover, |bytes, size| {
                    if last_update.is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
                        || size == Some(bytes)
                    {
                        let _ = tx.send(Ok(Event::Progress(title.clone(), bytes, size)));
                        last_update = Some(Instant::now());
                    }
                });
                if total == 1 {
                    return result.map(|files| Event::Done(files.message(lyrics, cover)));
                }
                match result {
                    Ok(files) => {
                        saved += 1;
                        lyrics_count += usize::from(files.lyrics);
                        cover_count += usize::from(files.cover);
                    }
                    Err(msg) => last = format!("，最近一项为{}（{msg}）", s.title),
                }
            }
            let mut msg = format!("已保存音频 {saved}/{total} 首");
            if lyrics {
                msg.push_str(&format!("、歌词 {lyrics_count}/{total} 份"));
            }
            if cover {
                msg.push_str(&format!("、封面 {cover_count}/{total} 张"));
            }
            Ok(Event::Done(format!("{msg}{last}")))
        });
    });
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            let (ui, d) = access();
            if let Ok(mut state) = d.try_borrow_mut() {
                state.poll(&ui);
            };
        },
    );
    timer
}
