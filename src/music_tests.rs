use super::*;

#[test]
fn share_links_and_ids() {
    assert_eq!(
        query("分享歌曲 https://music.163.com/#/song?id=42&userid=7", 0).unwrap(),
        Query::Song(42)
    );
    assert_eq!(
        query("https://music.163.com/playlist?id=13", 0).unwrap(),
        Query::Playlist(13)
    );
    assert_eq!(
        query("https://y.music.163.com/m/album/27", 0).unwrap(),
        Query::Album(27)
    );
    assert_eq!(query("25", 2).unwrap(), Query::Playlist(25));
    assert_eq!(query("  童年  ", 0).unwrap(), Query::Search("童年".into()));
    assert!(query("https://music.163.com.invalid/song?id=1", 0).is_err());
    assert!(query("no ID", 1).is_err());
}
#[test]
fn eapi_matches_openssl_vector() {
    assert_eq!(encrypted("/eapi/login/qrcode/unikey",r#"{"type": 1}"#),"1ca81a97b7baeb099f29a9b99a25cd6e58e7ba5b35f25231033065c776830c0a8627d63324a4a11316988c785a29f7eb9f8174e2a4358cae7323e7745fb441237841e6d6fe8c928094755aa68a65b94361b4807f4ae1dd1e24f17b32e7a3e428");
}
#[test]
fn qr_and_session() {
    let (side, buf) = qr_pixels("demo").unwrap();
    assert_eq!(buf.len(), (side * side * 3) as usize);
    assert!(buf.contains(&0));
    assert_eq!(
        session_cookie(&["test=ignore", "MUSIC_U=demo==; HttpOnly; Secure"]).as_deref(),
        Some("demo==")
    );
    assert!(session_cookie(&["MUSIC_U=invalid\nvalue"]).is_none());
}
#[test]
fn track_metadata_and_names() {
    let songs=parse_songs(&json!([{"name":"../音乐","id":7,"ar":[{"name":"甲"},{"name":"乙"}],"al":{"name":"唱片","picUrl":"https://p1.music.126.net/a.jpg"}}])).unwrap();
    assert_eq!(songs[0].artist, "甲、乙");
    assert_eq!(songs[0].album, "唱片");
    assert!(!basename(&songs[0]).contains('/'));
    assert!(checked(json!({"code":301})).is_err());
}
#[test]
fn validate_media_and_access() {
    let row = json!({"url":"http://m801.music.126.net/demo.flac","type":"flac","size":20,"level":"lossless"});
    let track = media(&row).unwrap();
    assert_eq!(track.url.scheme(), "https");
    assert_eq!(track.size, Some(20));
    assert!(media_url("https://p1.music.126.net.example.org/abc").is_err());
    assert!(media_url("http://localhost/example.mp3").is_err());
    assert!(media(&json!({"url":null})).is_err());
    let mut trial = row;
    trial["freeTrialInfo"] = json!({"start":0,"end":30});
    assert!(media(&trial).is_err());
}
#[test]
fn downloads_are_atomic_and_do_not_replace_files() {
    let dir = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let write =
        |name: &str, data: &[u8], size| save(dir.path(), name, data, Some(size), &stop, |_, _| {});
    write("a.mp3", b"audio", 5).unwrap();
    assert!(write("a.mp3", b"other", 5).is_err());
    assert_eq!(std::fs::read(dir.path().join("a.mp3")).unwrap(), b"audio");
    assert!(write("b.mp3", b"partial", 20).is_err());
    stop.store(true, Ordering::Relaxed);
    assert!(write("c.mp3", b"music", 5).is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn profile_with_optional_avatar() {
    let (id, url) = account_info(
        &json!({"profile":{"userId":123,"avatarUrl":"http://p1.music.126.net/avatar.jpg"}}),
    )
    .unwrap();
    assert_eq!(id, 123);
    assert_eq!(url.unwrap().scheme(), "https");
    assert_eq!(
        account_info(
            &json!({"account":{"id":456},"profile":{"avatarUrl":"https://fake.invalid/x"}})
        )
        .unwrap(),
        (456, None)
    );
    assert!(account_info(&json!({"profile":null})).is_err());
}

#[test]
fn saved_summary_without_path() {
    let song = Song {
        id: 425824684,
        artist: "Tom Rosenthal".into(),
        title: "Go Solo".into(),
        album: String::new(),
        cover: String::new(),
    };
    assert_eq!(basename(&song), "Tom Rosenthal - Go Solo");
    let files = Saved {
        audio: format!("{}.flac（{}）", basename(&song), quality_name("lossless")),
        lyrics: false,
        cover: true,
    };
    assert_eq!(
        files.message(true, true),
        "已保存音频 Tom Rosenthal - Go Solo.flac（无损）、封面，歌词未保存"
    );
    assert!(LEVELS.iter().all(|level| quality_name(level) != "未知音质"));
}

#[test]
fn download_progress_tracks_written_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let data = vec![7u8; 145000];
    for (name, total) in [("known", Some(145000)), ("unknown", None)] {
        let mut updates = Vec::new();
        save(
            dir.path(),
            name,
            data.as_slice(),
            total,
            &stop,
            |written, size| {
                assert_eq!(size, total);
                updates.push(written);
            },
        )
        .unwrap();
        assert!(updates.len() > 1);
        assert!(updates.windows(2).all(|a| a[0] < a[1]));
        assert_eq!(updates.last(), Some(&145000));
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), data);
    }
    let result = save(
        dir.path(),
        "cancel",
        data.as_slice(),
        None,
        &stop,
        |_, _| stop.store(true, Ordering::Relaxed),
    );
    assert_eq!(result.unwrap_err(), "已取消");
    assert!(!dir.path().join("cancel").exists());
}
