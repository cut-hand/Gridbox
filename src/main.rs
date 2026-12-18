#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use slint::{ComponentHandle, Model, VecModel};
use std::{cell::RefCell, rc::Rc};
mod rules;
#[cfg(target_os = "macos")]
mod system_font;
use rules::*;
slint::include_modules!();

mod batch;
mod cleanup;
mod music;
mod music_ui;
mod video;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc, Arc,
};
#[derive(Default)]
struct Progress {
    total: AtomicUsize,
    done: AtomicUsize,
}
struct Loading {
    progress: Arc<Progress>,
    rx: mpsc::Receiver<Result<State, String>>,
}

use batch::*;
use slint::winit_030::{winit::event::WindowEvent, WinitWindowAccessor, WinitWindowEventResult};
use std::{collections::HashSet, fs, path::PathBuf};
#[derive(Default)]
struct State {
    cleanup: cleanup::Scan,
    clean_rx: Option<mpsc::Receiver<std::io::Result<(cleanup::Scan, Option<usize>)>>>,
    pending: Option<(i32, Batch)>,
    job: Option<Job>,
    loading: Option<Loading>,
    dir: PathBuf,
    items: Vec<String>,
    meta: Vec<Info>,
    occupied: HashSet<String>,
    previous: Option<Batch>,
    plan: Vec<Step>,
    edits: std::collections::HashMap<String, String>,
}
fn invalid(n: &str) -> bool {
    let base = n.split('.').next().unwrap_or("").to_ascii_uppercase();
    n.encode_utf16().count() > 255
        || n.len() > 255
        || n.trim().is_empty()
        || n.ends_with('.')
        || n.ends_with(' ')
        || n.chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
        || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (1..=9).any(|i| base == format!("COM{i}") || base == format!("LPT{i}"))
}

fn preview(ui: &AppWindow, d: &mut State) {
    if matches!(ui.get_page(), 4 | 5) {
        return;
    }
    if let Some(job) = &d.loading {
        let n = job.progress.total.load(Ordering::Relaxed);
        let i = job.progress.done.load(Ordering::Relaxed);
        ui.set_summary(if n == 0 {
            "正在读取目录…".into()
        } else {
            format!("正在加载 {i} / {n}").into()
        });
        return;
    }
    let a = ui.get_first();
    let b = ui.get_second();
    let folder = ui.get_page() == 2;
    let line = ui.get_page() == 3;
    let rule = Rule {
        mode: ui.get_mode(),
        a: a.as_str(),
        b: b.as_str(),
        variant: ui.get_variant(),
        folder,
    };
    let mut message = None;
    let mut out: Vec<_> = if line {
        edited_lines(
            &d.items,
            ui.get_names().as_str(),
            ui.get_keep(),
            &d.occupied,
            &d.edits,
        )
    } else {
        d.items
            .iter()
            .enumerate()
            .map(|(i, n)| {
                rule.run(n, i, &d.meta[i]).unwrap_or_else(|e| {
                    message = Some(e);
                    (n.clone(), "无效")
                })
            })
            .collect()
    };
    if ui.get_page() == 1 {
        finish_in(
            &d.occupied,
            &d.items,
            &mut out,
            ui.get_name_case(),
            ui.get_ext_case(),
            ui.get_number_conflicts(),
            ui.get_separator().as_str(),
            ui.get_digits().clamp(1, 8) as usize,
        );
    }
    if !line {
        for (old, row) in d.items.iter().zip(&mut out) {
            if let Some(new) = d.edits.get(old) {
                *row = (new.clone(), if new == old { "不变" } else { "手动" });
            }
        }
    }
    let mut targets = HashSet::new();
    let mut conflicts = HashSet::new();
    if !line {
        for (n, _) in &out {
            let k = key(n);
            if !targets.insert(k.clone()) {
                conflicts.insert(k);
            }
        }
    }
    d.plan.clear();
    let mut bad = false;
    let mut rows = vec![];
    for (old, (new, mut status)) in d.items.iter().zip(out) {
        if !safe(&new) || !safe(old) {
            status = "无效"
        }
        if !line && conflicts.contains(&key(&new)) {
            status = "重名"
        }
        if (folder || status == "手动") && key(old) != key(&new) && d.occupied.contains(&key(&new))
        {
            status = "已占用"
        }
        let error = matches!(
            status,
            "无效" | "重名" | "已占用" | "名称不足" | "已跳过" | "未识别"
        );
        if !line && matches!(status, "无效" | "重名" | "已占用") {
            bad = true;
        }
        if !error && old != &new && status != "不变" {
            d.plan.push(Step {
                old: old.clone(),
                new: new.clone(),
                hash: String::new(),
            })
        }
        let info = &d.meta[rows.len()];
        let display = if ui.get_page() == 1
            && rule.mode == 11
            && matches!(status, "未识别" | "不变" | "可用")
        {
            info.color.as_deref().unwrap_or(if info.reason.is_empty() {
                "不支持"
            } else {
                info.reason
            })
        } else {
            status
        };
        rows.push(Entry {
            old: old.as_str().into(),
            proposed: new.into(),
            status: display.into(),
            invalid: error,
        });
    }
    if bad {
        d.plan.clear();
    }
    ui.set_rows(Rc::new(VecModel::from(rows)).into());
    ui.set_can_run(!d.plan.is_empty());
    ui.set_can_undo(d.previous.is_some());
    ui.set_location(d.dir.to_string_lossy().to_string().into());
    let count = ui
        .get_names()
        .lines()
        .filter(|n| !n.trim().is_empty())
        .count();
    ui.set_summary(if d.items.is_empty() {
        "请选择项目或拖入目录".into()
    } else if let Some(e) = message {
        e.into()
    } else if bad {
        "请先处理重名或无效名称".into()
    } else if ui.get_page() == 1 && rule.mode == 11 {
        let found = d.meta.iter().filter(|m| m.color.is_some()).count();
        format!(
            "识别 {found}/{} 项 · {} 项待修改",
            d.items.len(),
            d.plan.len()
        )
        .into()
    } else if line {
        format!(
            "{} 个文件 · {} 行 · {} 项待修改",
            d.items.len(),
            count,
            d.plan.len()
        )
        .into()
    } else {
        format!("共 {} 项 · {} 项待修改", d.items.len(), d.plan.len()).into()
    });
}
fn alert(s: &str) {
    rfd::MessageDialog::new()
        .set_title("Gridbox")
        .set_description(s)
        .show();
}
fn start_load(ui: &AppWindow, d: &mut State, paths: Vec<PathBuf>, scan: Option<bool>) {
    if paths.is_empty() {
        return;
    }
    let page = ui.get_page();
    *d = State::default();
    preview(ui, d);
    let (tx, rx) = mpsc::channel();
    let progress = Arc::new(Progress::default());
    d.loading = Some(Loading {
        progress: progress.clone(),
        rx,
    });
    preview(ui, d);
    std::thread::spawn(move || {
        let scan = scan.unwrap_or_else(|| page != 2 && paths.len() == 1 && paths[0].is_dir());
        let _ = tx.send(load(page, paths, scan, &progress));
    });
}
fn load(
    page: i32,
    paths: Vec<PathBuf>,
    scan: bool,
    progress: &Arc<Progress>,
) -> Result<State, String> {
    let folder = page == 2;
    let dir = if scan {
        paths[0].clone()
    } else {
        paths[0].parent().ok_or("无上层目录")?.to_owned()
    };
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("目录无效".into());
    }
    let entries = if scan {
        fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .map(|e| e.map(|v| v.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    } else {
        paths
    };
    let mut items = vec![];
    let mut seen = HashSet::new();
    for p in entries {
        if Arc::strong_count(progress) == 1 {
            return Err("已取消".into());
        }
        if p.parent() != Some(dir.as_path()) {
            return Err("一次仅处理同一个目录中的项目".into());
        }
        let Some(n) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if scan
            && (n.starts_with('.')
                || n.eq_ignore_ascii_case("desktop.ini")
                || n.eq_ignore_ascii_case("thumbs.db"))
        {
            continue;
        }
        let Ok(m) = p.symlink_metadata() else {
            continue;
        };
        if (if folder { m.is_dir() } else { m.is_file() }) && safe(n) && seen.insert(key(n)) {
            items.push(n.to_owned())
        }
    }
    if items.is_empty() {
        return Err(if folder {
            "没有可处理的文件夹"
        } else {
            "没有可处理的文件"
        }
        .into());
    }
    items.sort_by(|a, b| natural(a, b));
    let occupied = occupants(&dir)?;
    progress.total.store(items.len(), Ordering::Relaxed);
    let mut meta = Vec::with_capacity(items.len());
    for n in &items {
        if Arc::strong_count(progress) == 1 {
            return Err("已取消".into());
        }
        meta.push(if page == 1 {
            Info::read(&dir.join(n), true)
        } else {
            Info::default()
        });
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    Ok(State {
        dir,
        items,
        meta,
        occupied,
        ..Default::default()
    })
}
enum Outcome {
    Done(Batch, HashSet<String>),
}
struct Job {
    activity: Arc<Activity>,
    rx: mpsc::Receiver<Result<Outcome, String>>,
    kind: i32,
}
fn launch(
    ui: &AppWindow,
    d: &mut State,
    kind: i32,
    work: impl FnOnce(&Activity) -> Result<Outcome, String> + Send + 'static,
) {
    let (tx, rx) = mpsc::channel();
    let activity = Arc::new(Activity::default());
    ui.set_percent(0);
    ui.set_active_file("".into());
    ui.set_detail_text("".into());
    ui.set_job_title(["正在重命名", "正在撤销"][kind as usize].into());
    ui.set_popup(8);
    ui.set_notice("正在准备…".into());
    d.job = Some(Job {
        activity: activity.clone(),
        rx,
        kind,
    });
    std::thread::spawn(move || {
        let _ = tx.send(work(&activity));
    });
}
fn fail(ui: &AppWindow, e: String) {
    ui.set_notice(e.into());
    ui.set_popup(9);
}
fn confirm(ui: &AppWindow, d: &mut State, batch: Batch, kind: i32) {
    let path = batch.dir.display();
    let prompt = format!(
        "{}\n\n将{} {} 项。{}\n{}",
        path,
        ["重命名", "撤销"][kind as usize],
        batch.steps.len(),
        "不会覆盖已有项目。",
        batch
            .steps
            .iter()
            .take(3)
            .map(|s| format!("{} → {}", s.old, s.new))
            .collect::<Vec<_>>()
            .join("\n")
    );

    ui.set_offer_verify(kind == 0 && !batch.folder);
    d.pending = Some((kind, batch));
    ui.set_notice(prompt.into());
    ui.set_popup(7);
}
fn run_cleanup(ui: &AppWindow, state: Rc<RefCell<State>>, folder: Option<PathBuf>) {
    if ui.get_page() != 4 || state.borrow().clean_rx.is_some() {
        return;
    }
    let depth = usize::try_from(ui.get_clean_depth()).ok();
    let include = ui.get_include_hidden_dirs();
    let mut scan = std::mem::take(&mut state.borrow_mut().cleanup);
    ui.set_job_title(
        if folder.is_some() {
            "扫描隐藏文件"
        } else {
            "正在清理"
        }
        .into(),
    );
    ui.set_percent(0);
    ui.set_notice("正在处理…".into());
    ui.set_active_file("".into());
    ui.set_detail_text("".into());
    ui.set_popup(8);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = match folder {
            Some(path) => cleanup::scan(&path, depth, include).map(|s| (s, None)),
            None => {
                let moved = cleanup::clean(&mut scan);
                Ok((scan, Some(moved)))
            }
        };
        let _ = tx.send(result);
    });
    state.borrow_mut().clean_rx = Some(rx);
}

fn poll_cleanup(ui: &AppWindow, d: &mut State) {
    let Some(rx) = &d.clean_rx else { return };
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Disconnected) => Err(std::io::Error::other("任务中断")),
        Err(mpsc::TryRecvError::Empty) => return,
    };
    d.clean_rx = None;
    ui.set_popup(0);
    ui.set_clean_count(0);
    ui.set_clean_checked(Default::default());
    ui.set_clean_paths(Default::default());
    ui.set_clean_folder("".into());
    ui.set_clean_status("".into());
    match result {
        Ok((scan, moved)) => {
            ui.set_clean_folder(scan.root.to_string_lossy().as_ref().into());
            let paths = scan
                .files
                .iter()
                .map(|file| {
                    let name = file.path.strip_prefix(&scan.root).unwrap_or(&file.path);
                    slint::SharedString::from(name.to_string_lossy().as_ref())
                })
                .collect::<Vec<_>>();
            let mut details = Vec::new();
            if let Some(n) = moved {
                details.push(format!(
                    "已移走 {n} 个，{} 个未能移走",
                    ui.get_clean_requested() as usize - n
                ));
            }
            if scan.unreadable > 0 {
                details.push(format!("{} 项无法读取", scan.unreadable));
            }
            if scan.skipped_links > 0 {
                details.push(format!("已跳过 {} 个链接", scan.skipped_links));
            }
            let status = details.join(" · ");
            ui.set_clean_checked(Rc::new(VecModel::from(vec![false; paths.len()])).into());
            ui.set_clean_paths(Rc::new(VecModel::from(paths)).into());
            ui.set_clean_status(status.into());
            d.cleanup = scan;
        }
        Err(e) => fail(&ui, e.to_string()),
    }
}

fn request(ui: &AppWindow, d: &mut State, kind: i32) {
    if d.job.is_some() || d.loading.is_some() {
        return;
    }
    match kind {
        0 if !d.plan.is_empty() => confirm(
            ui,
            d,
            Batch {
                dir: d.dir.clone(),
                folder: ui.get_page() == 2,
                steps: d.plan.clone(),
            },
            0,
        ),
        1 => {
            if let Some(batch) = d.previous.clone() {
                confirm(ui, d, batch, 1)
            }
        }
        3 if ui.get_popup() == 7 => {
            let Some((kind, mut batch)) = d.pending.take() else {
                return;
            };
            let verify = kind == 0 && !batch.folder && ui.get_verify_content();
            launch(ui, d, kind, move |activity| {
                batch.run(verify, activity)?;
                activity.stage("正在刷新目录".into());
                let occupied = occupants(&batch.dir).unwrap_or_default();
                Ok(Outcome::Done(batch, occupied))
            });
        }
        _ => {
            d.pending = None;
            ui.set_popup(0);
        }
    }
}
fn poll_job(ui: &AppWindow, d: &mut State) {
    let Some(job) = &d.job else { return };
    let kind = job.kind;
    let result = match job.rx.try_recv() {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Disconnected) => Err("后台操作中断，请检查文件夹".into()),
        Err(mpsc::TryRecvError::Empty) => {
            let (pct, stage, file, detail) = job.activity.snapshot();
            ui.set_percent(pct);
            ui.set_active_file(file.into());
            ui.set_detail_text(detail.into());
            if !stage.is_empty() {
                ui.set_notice(stage.into());
            }
            return;
        }
    };
    d.job = None;
    match result {
        Err(e) => fail(ui, e),
        Ok(Outcome::Done(batch, occupied)) => {
            ui.set_job_title(["重命名完成", "撤销完成"][kind as usize].into());
            ui.set_percent(100);
            ui.set_notice(
                format!("已完成 {} / {} 项", batch.steps.len(), batch.steps.len()).into(),
            );
            ui.set_active_file(
                batch
                    .steps
                    .last()
                    .map(|s| s.new.as_str())
                    .unwrap_or("")
                    .into(),
            );
            ui.set_detail_text("".into());
            let weak = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(440), move || {
                if let Some(ui) = weak.upgrade() {
                    if ui.get_popup() == 8 && ui.get_percent() == 100 {
                        ui.set_popup(0)
                    }
                }
            });
            d.edits.clear();
            let map: std::collections::HashMap<_, _> =
                batch.steps.iter().map(|s| (&s.old, &s.new)).collect();
            for n in &mut d.items {
                if let Some(changed) = map.get(n) {
                    *n = (*changed).clone()
                }
            }
            d.previous = if kind == 1 {
                None
            } else {
                Some(batch.reversed())
            };
            d.occupied = occupied;
            ui.set_names("".into());
            if ui.get_page() != 3 {
                mode(ui, 0);
                ui.set_first("".into());
            }
            preview(ui, d);
            ui.set_summary(
                format!(
                    "已{} {} 项",
                    ["重命名", "撤销"][kind as usize],
                    batch.steps.len()
                )
                .into(),
            );
        }
    }
}
fn mode(ui: &AppWindow, m: i32) {
    let (a, b) = match m {
        0 if ui.get_page() == 1 => ("IMG", "照片"),
        0 => ("旅行", "旅途"),
        1 => ("精选_", ""),
        2 => ("归档_", "1,3"),
        3 if ui.get_page() == 2 => ("0", "0"),
        3 => ("IMG_", ""),
        4 => (r"^([A-Z]+)_(\d+)", "$2_$1"),
        5 => ("{original}_{camera}", "1,3"),
        6 => ("", "小写"),
        11 => ("_", ""),
        _ => ("YYYY-MM-DD HH.MI.SS", ""),
    };
    ui.set_mode(m);
    ui.set_variant(if m == 7 {
        ui.get_priority()
    } else if m == 0 && ui.get_page() == 1 {
        1
    } else {
        0
    });
    ui.set_first(a.into());
    ui.set_second(b.into());
}

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(target_os = "macos")]
    let family = system_font::select();
    let ui = AppWindow::new()?;
    let _music = music_ui::attach(&ui);
    #[cfg(windows)]
    ui.set_ui_font("Microsoft YaHei".into());
    #[cfg(target_os = "macos")]
    if let Some(name) = family {
        ui.set_ui_font(name.into());
    }
    let state = Rc::new(RefCell::new(State::default()));
    let guard = ui.as_weak();
    ui.window().on_close_requested(move || {
        if guard.upgrade().is_some_and(|u| u.get_popup() == 8) {
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            slint::CloseRequestResponse::HideWindow
        }
    });
    let weak = ui.as_weak();
    let access = move || (weak.unwrap(), state.clone());
    let get = access.clone();
    let poll = slint::Timer::default();
    poll.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(100),
        move || {
            let (ui, state) = get();
            let Ok(mut d) = state.try_borrow_mut() else {
                return;
            };
            if d.clean_rx.is_some() {
                return poll_cleanup(&ui, &mut d);
            }
            if d.job.is_some() {
                poll_job(&ui, &mut d);
                return;
            }
            let Some(job) = &d.loading else { return };
            let result = match job.rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => {
                    preview(&ui, &mut d);
                    return;
                }
                Err(_) => Err("加载中断".into()),
            };
            d.loading = None;
            match result {
                Ok(data) => {
                    *d = data;
                    preview(&ui, &mut d);
                }
                Err(e) => {
                    preview(&ui, &mut d);
                    drop(d);
                    alert(&e);
                }
            }
        },
    );
    let debounce = Rc::new(slint::Timer::default());
    let queue = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
    let clear_pending = {
        let timer = debounce.clone();
        let q = queue.clone();
        move || {
            timer.stop();
            q.borrow_mut().clear();
        }
    };
    let cancel = clear_pending.clone();
    let get = access.clone();
    ui.on_clear_list(move || {
        cancel();
        let (ui, state) = get();
        let mut d = state.borrow_mut();
        *d = State::default();
        preview(&ui, &mut d);
    });
    let cancel = clear_pending.clone();
    let get = access.clone();
    ui.on_edit_name(move |old, new, reset| {
        let (ui, state) = get();
        let mut d = state.borrow_mut();
        let Some(i) = d.items.iter().position(|x| x == old.as_str()) else {
            return "列表已更新，请重新选择".into();
        };
        if !reset && !safe(new.as_str()) {
            return "名称为空、过长或含非法字符".into();
        }
        let previous = d.edits.remove(old.as_str());
        if !reset {
            d.edits.insert(old.to_string(), new.to_string());
        }
        preview(&ui, &mut d);
        let row = ui.get_rows().row_data(i).unwrap();
        if !reset && row.invalid {
            d.edits.remove(old.as_str());
            if let Some(v) = previous {
                d.edits.insert(old.to_string(), v);
            }
            preview(&ui, &mut d);
            return format!("目标名称{}，请修改", row.status).into();
        }
        ui.set_new_name(row.proposed);
        "".into()
    });
    let get = access.clone();
    ui.on_choose(move |page| {
        cancel();
        let (ui, state) = get();
        ui.set_page(page);
        if page == 5 {
            *state.borrow_mut() = State::default();
            ui.invoke_music_open();
            return;
        }
        if page == 4 {
            *state.borrow_mut() = State::default();
            ui.set_clean_count(0);
            ui.set_clean_checked(Default::default());
            ui.set_clean_paths(Default::default());
            ui.set_clean_folder("".into());
            ui.set_clean_status("".into());
            return;
        }
        ui.set_number_conflicts(true);
        ui.set_name_case(0);
        ui.set_ext_case(0);
        ui.set_digits(2);
        ui.set_separator("_".into());
        ui.set_priority(0);

        *state.borrow_mut() = State::default();
        ui.set_keep(true);
        ui.set_names("".into());
        mode(&ui, if page == 1 { 7 } else { 0 });
        preview(&ui, &mut state.borrow_mut());
    });
    let get = access.clone();
    ui.on_switch_mode(move |m| {
        let (ui, d) = get();
        mode(&ui, m);
        preview(&ui, &mut d.borrow_mut());
    });
    let get = access.clone();
    ui.on_refresh(move || {
        let (ui, d) = get();
        if let Ok(mut data) = d.try_borrow_mut() {
            preview(&ui, &mut data);
        };
    });
    let get = access.clone();
    ui.on_pick(move |scan| {
        let (ui, d) = get();
        let dlg = rfd::FileDialog::new();
        let paths = if scan {
            dlg.pick_folder().map(|p| vec![p])
        } else if ui.get_page() == 2 {
            dlg.pick_folders()
        } else {
            dlg.pick_files()
        };
        if let Some(paths) = paths {
            clear_pending();
            start_load(&ui, &mut d.borrow_mut(), paths, Some(scan));
        }
    });
    let get = access.clone();
    ui.on_rescan_hidden(move || {
        let (ui, d) = get();
        if ui.get_popup() != 0 {
            return;
        }
        let dir = d.borrow().cleanup.root.clone();
        if !dir.as_os_str().is_empty() {
            run_cleanup(&ui, d, Some(dir));
        }
    });
    let get = access.clone();
    ui.on_select_hidden(move |index| {
        let (ui, d) = get();
        if ui.get_page() != 4 || ui.get_popup() != 0 {
            return;
        }
        let mut state = d.borrow_mut();
        let files = &mut state.cleanup.files;
        if index == -1 {
            let select = ui.get_clean_count() as usize != files.len();
            for file in files.iter_mut() {
                file.selected = select;
            }
            ui.set_clean_checked(Rc::new(VecModel::from(vec![select; files.len()])).into());
            ui.set_clean_count(if select { files.len() as i32 } else { 0 });
        } else if let Some(file) = files.get_mut(index as usize) {
            file.selected = !file.selected;
            ui.get_clean_checked()
                .set_row_data(index as usize, file.selected);
            ui.set_clean_count(ui.get_clean_count() + if file.selected { 1 } else { -1 });
        }
    });
    let get = access.clone();
    ui.on_scan_hidden(move || {
        let (ui, d) = get();
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            run_cleanup(&ui, d, Some(dir));
        }
    });
    let get = access.clone();
    ui.on_perform(move |kind| {
        let (ui, d) = get();
        if ui.get_page()==4 {
            if kind == 3 && ui.get_popup() == 7 && d.borrow().cleanup.selected_count()>0 {
                run_cleanup(&ui, d, None);
            } else if kind == 0 && ui.get_popup()==0 && d.borrow().cleanup.selected_count()>0 {
                let data = d.borrow();
                let scan=&data.cleanup;
                let count=scan.selected_count();
                ui.set_clean_requested(count as i32);
                ui.set_offer_verify(false);
                let mut prompt=format!("将选中的 {count} 个文件移至回收站或废纸篓。请核对配置文件，清理后无法在应用内撤销。\n\n{}\n",scan.root.display());
                for file in scan.files.iter().filter(|f|f.selected) {
                    prompt.push('\n');
                    prompt.push_str(&file.path.strip_prefix(&scan.root).unwrap_or(&file.path).to_string_lossy());
                }
                ui.set_notice(prompt.into());
                ui.set_popup(7);
            } else {
                ui.set_popup(0);
            }
            return;
        }
        request(&ui, &mut d.borrow_mut(), kind);
    });
    let get = access.clone();
    ui.on_reorder(move |index, delta| {
        let (ui, state) = get();
        let mut d = state.borrow_mut();
        if index < 0 {
            d.items.sort_by(|a, b| natural(a, b));
        } else if index + delta >= 0
            && ((index + delta) as usize) < d.items.len()
            && (index as usize) < d.items.len()
        {
            d.items.swap(index as usize, (index + delta) as usize)
        }
        preview(&ui, &mut d);
    });

    ui.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::DroppedFile(p) = event {
            queue.borrow_mut().push(p.clone());
            let get = access.clone();
            let q = queue.clone();
            debounce.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(180),
                move || {
                    let (ui, d) = get();
                    let paths = std::mem::take(&mut *q.borrow_mut());
                    if matches!(ui.get_page(), 0 | 4 | 5) || ui.get_popup() != 0 || paths.is_empty()
                    {
                        return;
                    }
                    start_load(&ui, &mut d.borrow_mut(), paths, None);
                },
            );
        }
        WinitWindowEventResult::Propagate
    });
    #[cfg(feature = "render-check")]
    {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(800), move || {
            let ui = weak.unwrap();
            for p in 0..4 {
                if p > 0 {
                    ui.invoke_choose(p);
                }
                if p == 3 {
                    ui.set_names("远山\n河岸\n日落".into());
                    ui.set_rows(
                        Rc::new(VecModel::from(
                            vec![
                                ("IMG_01.JPG", "远山.JPG"),
                                ("IMG_02.JPG", "河岸.JPG"),
                                ("IMG_03.JPG", "日落.JPG"),
                            ]
                            .into_iter()
                            .map(|(a, b)| Entry {
                                old: a.into(),
                                proposed: b.into(),
                                status: "可用".into(),
                                invalid: false,
                            })
                            .collect::<Vec<_>>(),
                        ))
                        .into(),
                    );
                    ui.set_summary("3 个文件 · 3 行 · 3 项待修改".into());
                }
                let buf = ui.window().take_snapshot().unwrap();
                let mut rgb = Vec::new();
                for px in buf.as_slice() {
                    rgb.extend_from_slice(&[px.r, px.g, px.b, 255]);
                }
                std::fs::write(
                    format!("screen-{p}-{}-{}.rgba", buf.width(), buf.height()),
                    rgb,
                )
                .unwrap();
            }
            slint::quit_event_loop().unwrap();
        });
    }
    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(m: i32, k: i32, a: &str, b: &str, n: &str) -> String {
        Rule {
            mode: m,
            variant: k,
            a,
            b,
            folder: false,
        }
        .apply(n, 0)
        .unwrap()
        .0
    }
    #[test]
    fn basic() {
        assert_eq!(f(0, 1, "img", "照片", "Img_3.JPG"), "照片_3.JPG");
        assert_eq!(f(1, 0, "x", "!", "a.tar.gz"), "xa.tar!.gz");
        assert_eq!(parts("a.tar.gz", true), ("a.tar.gz", ""));
        assert_eq!(parts(".env", false), (".env", ""));
        assert!(invalid("CON.txt") && invalid("a/b") && !invalid("旅行_1"));
        assert_eq!(f(2, 0, "A", "7,4", "xx.jpg"), "A0007.jpg");
    }
    #[test]
    fn delete() {
        assert_eq!(f(3, 0, "_", "", "a_b.jpg"), "ab.jpg");
        assert_eq!(f(3, 1, "1", "", "👨‍👩‍👦图.png"), "图.png");
        assert_eq!(f(3, 2, "1", "", "旅行图.png"), "旅行.png");
        assert_eq!(f(3, 3, "2-3", "", "旅行照片.jpg"), "旅片.jpg");
    }
    #[test]
    fn dates() {
        for n in [
            "IMG_20240512_153045.jpg",
            "2024-05-12 15.30.45.png",
            "20240512153045.JPG",
        ] {
            assert_eq!(
                f(9, 0, "YYYY-MM-DD HH.MI.SS", "", n),
                "2024-05-12 15.30.45".to_owned() + parts(n, false).1
            );
        }
        assert_eq!(f(9, 0, "yyyyMMdd", "", "20230229.png"), "20230229.png");
        assert_eq!(f(9, 0, "yyyyMMdd", "", "1704067200000.png"), "20240101.png");
        assert_eq!(f(9, 0, "yyyyMMdd", "", "1704067200.png"), "20240101.png");
        assert_eq!(f(7, 0, "yyyyMMdd", "", "20230222.png"), "20240511.png");
        assert_eq!(f(10, 0, "yyyyMMdd", "", "x.png"), "20240512.png");
    }
    #[test]
    fn metadata() {
        let apply = |mode, a: &'static str, n: &str, i| {
            Rule {
                mode,
                variant: 0,
                a,
                b: "",
                folder: false,
            }
            .apply(n, i)
            .unwrap()
        };
        assert_eq!(apply(8, "yyyy", "test.jpg", 1).1, "未识别");
        assert_eq!(apply(7, "yyyy", "test.jpg", 1).1, "创建");
        assert_eq!(apply(7, "yyyy", FILES[1], 1).1, "文件名");
        assert_eq!(apply(11, "_", "D.MP4", 2).0, "D_D-Log M.MP4");
        assert_eq!(apply(11, "_", "D_D-Log M.MP4", 2).0, "D_D-Log M.MP4");
    }
    #[test]
    fn formatting() {
        assert_eq!(
            f(4, 0, r"(\w+)_(\d+)", "$2_$1", "IMG_001.JPG"),
            "001_IMG.JPG"
        );
        assert_eq!(
            f(5, 0, "{year}_{camera}_{original}_{index}", "2,3", "A.JPG"),
            "2024_RICOH_A_002.JPG"
        );
        assert_eq!(f(6, 2, "", "小写", "img.JPG"), "IMG.jpg");
        for (mode, a) in [(4, "["), (5, "{bad}"), (2, "A"), (3, "a")] {
            assert!(Rule {
                mode,
                variant: 0,
                a,
                b: "",
                folder: false
            }
            .apply("a.jpg", 0)
            .is_err());
        }
    }
    #[test]
    fn conflicts() {
        let mut out = vec![
            ("X.jpg".into(), "可用"),
            ("x.JPG".into(), "可用"),
            ("X_01.jpg".into(), "不变"),
        ];
        finish(
            &["A.jpg".into(), "B.jpg".into(), "X_01.jpg".into()],
            &mut out,
            0,
            0,
            true,
            "_",
            2,
        );
        assert_eq!(out[1].0, "x_02.JPG");
    }
    #[test]
    fn options() {
        let mut out = vec![("Hello.JPG".into(), "可用"), ("hello.jpg".into(), "可用")];
        let items = ["a.JPG".into(), "b.jpg".into()];
        finish(&items, &mut out, 2, 1, true, "-", 3);
        assert_eq!(out[1].0, "HELLO-001.jpg");
        out[1].0 = "hello.jpg".into();
        finish(&items, &mut out, 0, 0, false, "", 2);
        assert_eq!(out[1].1, "已跳过");
        let rule = Rule {
            mode: 7,
            variant: 4,
            a: "yyyyMMdd",
            b: "",
            folder: false,
        };
        assert_eq!(rule.apply(FILES[0], 0).unwrap().1, "创建");
    }
    #[test]
    fn folder_trim() {
        let run = |a: &str, b: &str, n: &str| {
            Rule {
                mode: 3,
                a,
                b,
                variant: 0,
                folder: true,
            }
            .apply(n, 0)
        };
        assert_eq!(run("3", "0", "旅行_上海").unwrap().0, "上海");
        assert_eq!(run("0", "2", "照片_01").unwrap().0, "照片_");
        assert_eq!(run("1", "1", "👨‍👩‍👦上海市").unwrap().0, "上海");
        assert_eq!(run("0", "0", "a.b").unwrap().0, "a.b");
        assert_eq!(run("1", "1", "a.b.c").unwrap().0, ".b.");
        for (a, b) in [
            ("1", "1"),
            ("-1", "0"),
            ("0", "x"),
            ("0", "99999999999999999999999999"),
        ] {
            assert!(run(a, b, "上海").is_err());
        }
        assert_eq!(
            f(5, 0, "{original}_{camera}", "1,3", "IMG.JPG"),
            "IMG_RICOH.JPG"
        );
    }
}
