use i_slint_common::sharedfontdb::{fontdb, ttf_parser, FONT_DB};

// Use the renderer's database so the TTC face index matches what Slint draws.
fn supports_ui(db: &fontdb::Database, family: &str) -> bool {
    let Some(id) = db.query(&fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        ..Default::default()
    }) else {
        return false;
    };
    db.with_face_data(id, |bytes, index| {
        ttf_parser::Face::parse(bytes, index).is_ok_and(|face| {
            "方格工具箱重命名文件夹网易云音乐清理隐藏下载路径Aa1"
                .chars()
                .all(|c| face.glyph_index(c).is_some())
        })
    })
    .unwrap_or(false)
}

pub fn select() -> Option<String> {
    FONT_DB.with_borrow_mut(|shared| {
        let db = shared.make_mut();
        let family = [
            "PingFang SC",
            "苹方-简",
            "Heiti SC",
            "Hiragino Sans GB",
            "Songti SC",
            "PingFang TC",
            "Noto Sans CJK SC",
            "Noto Sans SC",
        ]
        .into_iter()
        .find(|name| supports_ui(db, name))
        .or_else(|| {
            db.faces()
                .filter_map(|face| face.families.first().map(|f| f.0.as_str()))
                .find(|name| supports_ui(db, name))
        })?
        .to_owned();
        db.set_sans_serif_family(family.clone());
        Some(family)
    })
}
