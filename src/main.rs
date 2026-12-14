#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use slint::{ComponentHandle, VecModel};
use std::{cell::RefCell, rc::Rc};
mod rules;
use rules::*;
slint::include_modules!();

mod batch;
use batch::*;
use slint::winit_030::{winit::event::WindowEvent, WinitWindowAccessor, WinitWindowEventResult};
use std::{collections::HashSet, fs, path::PathBuf};
#[derive(Default)]
struct State {
    dir: PathBuf,
    items: Vec<String>,
    meta: Vec<Info>,
    occupied: HashSet<String>,
    previous: Option<Batch>,
    plan: Vec<Step>,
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
        lines(
            &d.items,
            ui.get_names().as_str(),
            ui.get_keep(),
            &d.occupied,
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
        if folder && key(old) != key(&new) && d.occupied.contains(&key(&new)) {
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
        rows.push(Entry {
            old: old.as_str().into(),
            proposed: new.into(),
            status: status.into(),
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
fn load(ui: &AppWindow, d: &mut State, paths: Vec<PathBuf>, scan: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let folder = ui.get_page() == 2;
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
    let meta = items
        .iter()
        .map(|n| {
            if ui.get_page() == 1 {
                Info::read(&dir.join(n), true)
            } else {
                Info::default()
            }
        })
        .collect();
    *d = State {
        dir,
        items,
        meta,
        occupied,
        ..Default::default()
    };
    preview(ui, d);
    Ok(())
}
fn execute(ui: &AppWindow, d: &mut State, kind: i32) -> Result<(), String> {
    let mut batch = match kind {
        0 => Batch {
            dir: d.dir.clone(),
            folder: ui.get_page() == 2,
            steps: d.plan.clone(),
        },
        1 => d.previous.clone().ok_or("没有可撤销的记录")?,
        _ => {
            let Some(dir) = rfd::FileDialog::new()
                .set_title("选择行序重命名时的原文件夹")
                .pick_folder()
            else {
                return Ok(());
            };
            let mut saves: Vec<_> = fs::read_dir(&dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(BACK))
                .map(|e| e.path())
                .filter(|p| p.join("journal.json").is_file())
                .collect();
            saves.sort();
            let mut result = Err("此目录没有可用的 Gridbox 行序备份".to_string());
            for path in saves.iter().rev() {
                result = Batch::restore(&dir, path);
                if result.is_ok() {
                    break;
                }
            }
            result?
        }
    };
    let backup = kind == 0 && ui.get_page() == 3;
    let path = batch.dir.display();
    let prompt = format!(
        "{}\n\n将{} {} 项。{}\n{}",
        path,
        ["重命名", "撤销", "恢复"][kind as usize],
        batch.steps.len(),
        if backup {
            "会在同一目录创建完整备份，请确保磁盘空间充足。"
        } else {
            "不会覆盖已有项目。"
        },
        batch
            .steps
            .iter()
            .take(4)
            .map(|s| format!("{} → {}", s.old, s.new))
            .collect::<Vec<_>>()
            .join("\n")
    );
    if rfd::MessageDialog::new()
        .set_title("确认文件操作")
        .set_description(prompt)
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        != rfd::MessageDialogResult::Ok
    {
        return Ok(());
    }
    batch.execute(backup)?;
    let map: std::collections::HashMap<_, _> =
        batch.steps.iter().map(|s| (&s.old, &s.new)).collect();
    if kind == 2 {
        d.dir = batch.dir.clone();
        d.items = batch.steps.iter().map(|s| s.new.clone()).collect();
        d.meta = vec![Info::default(); d.items.len()];
    } else {
        for n in &mut d.items {
            if let Some(changed) = map.get(n) {
                *n = (*changed).clone()
            }
        }
    }
    d.previous = if kind == 1 {
        None
    } else {
        Some(batch.reversed())
    };
    d.occupied = occupants(&d.dir).unwrap_or_default();
    ui.set_names("".into());
    if ui.get_page() != 3 {
        mode(ui, 0);
        ui.set_first("".into());
    }
    preview(ui, d);
    ui.set_summary(
        format!(
            "已{} {} 项",
            ["重命名", "撤销", "恢复"][kind as usize],
            batch.steps.len()
        )
        .into(),
    );
    Ok(())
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
        _ => ("yyyy-MM-dd HH.mm.ss", ""),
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
    let ui = AppWindow::new()?;
    #[cfg(windows)]
    ui.set_ui_font("Microsoft YaHei".into());
    #[cfg(target_os = "macos")]
    ui.set_ui_font("PingFang SC".into());
    let state = Rc::new(RefCell::new(State::default()));
    let weak = ui.as_weak();
    let access = move || (weak.unwrap(), state.clone());
    let get = access.clone();
    ui.on_choose(move |page| {
        let (ui, state) = get();
        ui.set_page(page);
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
            if let Err(e) = load(&ui, &mut d.borrow_mut(), paths, scan) {
                alert(&e)
            }
        }
    });
    let get = access.clone();
    ui.on_perform(move |kind| {
        let (ui, d) = get();
        if let Err(e) = execute(&ui, &mut d.borrow_mut(), kind) {
            alert(&e)
        };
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
    let queue = Rc::new(RefCell::new(Vec::new()));
    let debounce = slint::Timer::default();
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
                    if ui.get_page() == 0 || ui.get_popup() != 0 || paths.is_empty() {
                        return;
                    }
                    let scan = ui.get_page() != 2 && paths.len() == 1 && paths[0].is_dir();
                    if let Err(e) = load(&ui, &mut d.borrow_mut(), paths, scan) {
                        alert(&e)
                    };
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
                f(9, 0, "yyyy-MM-dd HH.mm.ss", "", n),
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
