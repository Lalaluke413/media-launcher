use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

fn headless(executable: &std::path::Path) -> Embedded {
    let api = Api::load(None).expect("native test requires libmpv");
    let core = unsafe { (api.create)() };
    assert!(!core.is_null());
    let mut p = Embedded {
        api,
        core,
        render: std::ptr::null_mut(),
        owner: std::thread::current().id(),
        notify: Box::default(),
        lookup: Box::new(Lookup {
            initial: std::ptr::null_mut(),
            functions: HashMap::new(),
        }),
        _extractor: tempfile::NamedTempFile::new().unwrap().into_temp_path(),
        observer_script: None,
        timeline: Timeline::default(),
        requests: RefCell::default(),
        request_id: Cell::new(100),
        log: PathBuf::from("native-test"),
        status: PlaybackStatus::default(),
        active: false,
        render_error: None,
        save_on_stop: false,
    };
    for (name, value) in [
        ("config", "no"),
        ("vo", "null"),
        ("ao", "null"),
        ("idle", "yes"),
        ("terminal", "no"),
    ] {
        p.option(name, value).unwrap();
    }
    p.option(
        "script-opts",
        &format!("ytdl_hook-ytdl_path={}", executable.display()),
    )
    .unwrap();
    p.api
        .check(unsafe { (p.api.initialize)(core) }, "init")
        .unwrap();
    p.initialize_observer().unwrap();
    p
}
fn fixture(path: &std::path::Path, output: &str, status: i32) {
    // Fixture content is JSON from this test, never user input.
    fs::write(path, format!("#!/bin/sh\ncat <<'FIXTURE'\n{output}\nFIXTURE\nprintf '%s\\n' 'controlled diagnostic' >&2\nexit {status}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn run(p: &mut Embedded, path: &str) -> Vec<super::super::observation::Observation> {
    p.launch(OsStr::new(path)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while p.active && Instant::now() < deadline {
        p.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!p.active, "native fixture timed out");
    // on_after_end_file message can arrive after the native end event.
    for _ in 0..20 {
        p.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    p.timeline.drain().collect()
}
fn wav() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(b"RIFF");
    b.extend(1636u32.to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(8000u32.to_le_bytes());
    b.extend(16000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(1600u32.to_le_bytes());
    b.resize(1644, 0);
    b
}
fn base64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let v = ((c[0] as u32) << 16)
            | ((c.get(1).copied().unwrap_or(0) as u32) << 8)
            | c.get(2).copied().unwrap_or(0) as u32;
        for i in 0..4 {
            out.push(if i > c.len() {
                '='
            } else {
                A[((v >> (18 - 6 * i)) & 63) as usize] as char
            });
        }
    }
    out
}
#[test]
#[ignore = "requires native libmpv 0.41 with Lua and POSIX shell; no display or network needed"]
fn controlled_extraction_bridge() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("yt-dlp-fixture");
    let local = dir.path().join("local.wav");
    fs::write(&local, wav()).unwrap();
    let good = serde_json::json!({"url": format!("data:audio/wav;base64,{}",base64(&wav())), "title":"Fixture", "extractor":"fixture", "format_id":"test", "ext":"wav"}).to_string();
    fixture(&exe, &good, 0);
    let mut p = headless(&exe);
    let records = run(&mut p, "ytdl://fixture-success");
    assert!(records.iter().any(|o| matches!(&o.event, Kind::Extraction(m) if m.status == Some(0) && m.hook.as_deref() == Some("on_load"))));
    assert!(records.iter().any(|o| matches!(o.event, Kind::FileLoaded)));
    assert!(
        records
            .iter()
            .any(|o| matches!(o.event, Kind::PlaybackRestart))
    );
    assert_eq!(
        records
            .iter()
            .filter(|o| matches!(o.event, Kind::Extraction(_)))
            .count(),
        1
    );
    let records = run(&mut p, local.to_str().unwrap());
    assert!(
        !records
            .iter()
            .any(|o| matches!(o.event, Kind::Extraction(_)))
    );
    assert!(
        records
            .iter()
            .any(|o| matches!(o.event, Kind::ExtractionUnobserved))
    );
    fixture(&exe, "{}", 1);
    let records = run(&mut p, "ytdl://fixture-failure");
    assert!(
        records
            .iter()
            .any(|o| matches!(&o.event, Kind::Extraction(m) if m.status == Some(1)))
    );
    assert!(records.iter().any(|o| matches!(
        o.event,
        Kind::End {
            reason: super::super::observation::EndReason::Error,
            ..
        }
    )));
    fixture(
        &exe,
        r#"{"url":"data:application/octet-stream;base64,bm90IG1lZGlh","title":"Bad media","extractor":"fixture"}"#,
        0,
    );
    let records = run(&mut p, "ytdl://fixture-open-failure");
    assert!(
        records
            .iter()
            .any(|o| matches!(&o.event, Kind::Extraction(m) if m.status == Some(0)))
    );
    assert!(records.iter().any(|o| matches!(
        o.event,
        Kind::End {
            reason: super::super::observation::EndReason::Error,
            ..
        }
    )));
    assert!(!records.iter().any(|o| matches!(o.event, Kind::FileLoaded)));
    // A non-whitelisted HTTP URL tries the native opener before on_load_fail.
    // Closed loopback port fails immediately, without contacting the internet.
    fixture(&exe, &good, 0);
    let records = run(&mut p, "http://127.0.0.1:1/fixture");
    assert!(records.iter().any(
        |o| matches!(&o.event, Kind::Extraction(m) if m.hook.as_deref() == Some("on_load_fail"))
    ));
    assert!(records.iter().any(|o| matches!(o.event, Kind::FileLoaded)));
    fixture(&exe, "{}", 1);
    let records = run(&mut p, "http://127.0.0.1:1/fixture-failure");
    assert!(records.iter().any(|o| matches!(&o.event, Kind::Extraction(m) if m.status == Some(1) && m.hook.as_deref() == Some("on_load_fail"))));
    assert!(records.iter().any(|o| matches!(
        o.event,
        Kind::End {
            reason: super::super::observation::EndReason::Error,
            ..
        }
    )));
}
#[test]
#[ignore = "requires native libmpv with Lua and POSIX shell"]
fn stopping_loading_and_failed_observer_initialization() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("yt-dlp-fixture");
    fs::write(&exe, "#!/bin/sh\nsleep 1\nexit 1\n").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    let mut p = headless(&exe);
    p.launch(OsStr::new("ytdl://slow-fixture")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while p.timeline.file.is_none() && Instant::now() < deadline {
        p.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(p.timeline.file.is_some());
    p.command(&["stop"]).unwrap();
    while p.active && Instant::now() < deadline {
        p.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!p.active);
    let records: Vec<_> = p.timeline.drain().collect();
    assert!(records.iter().any(|o| matches!(
        o.event,
        Kind::End {
            reason: super::super::observation::EndReason::Stop,
            ..
        }
    )));
    // Bad script and script without ready both fail explicitly and do not close mpv.
    assert!(
        p.initialize_observer_source("this is invalid Lua!", Duration::from_millis(100))
            .is_err()
    );
    assert!(
        p.initialize_observer_source("local unused = true", Duration::from_millis(100))
            .is_err()
    );
    let local = dir.path().join("local.wav");
    fs::write(&local, wav()).unwrap();
    assert!(
        run(&mut p, local.to_str().unwrap())
            .iter()
            .any(|o| matches!(o.event, Kind::FileLoaded))
    );
}
