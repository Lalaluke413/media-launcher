use super::*;
use crate::player::diagnostics::{FailureStage, YtDlpFailure};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

fn headless(executable: &std::path::Path) -> Embedded {
    headless_with_observer(
        executable,
        include_str!("scripts/media_launcher_observer.lua"),
    )
}
fn headless_with_observer(executable: &std::path::Path, source: &str) -> Embedded {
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
        observer_ready: false,
        pending_failures: VecDeque::new(),
        failure: None,
        requests: RefCell::default(),
        request_id: Cell::new(100),
        log: PathBuf::from("native-test"),
        status: PlaybackStatus::default(),
        subtitle_state: None,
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
    p.observe_subtitles();
    p.initialize_observer_source(source, Duration::from_secs(2))
        .unwrap();
    p
}
fn fixture(path: &std::path::Path, output: &str, status: i32) {
    fixture_with_diagnostic(path, output, status, "controlled diagnostic");
}
fn fixture_with_diagnostic(path: &std::path::Path, output: &str, status: i32, diagnostic: &str) {
    // Fixture content is controlled test data, never user input.
    fs::write(path, format!("#!/bin/sh\ncat <<'FIXTURE'\n{output}\nFIXTURE\ncat >&2 <<'DIAGNOSTIC'\n{diagnostic}\nDIAGNOSTIC\nexit {status}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn run(p: &mut Embedded, path: &str) -> Vec<super::super::observation::Observation> {
    p.launch(OsStr::new(path)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut completed = None;
    while Instant::now() < deadline {
        completed = p.poll();
        if completed.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(completed.is_some() && !p.active, "native fixture timed out");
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
            .any(|o| matches!(o.event, Kind::ExtractionUnobserved { .. }))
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
    let failure = p.take_failure().unwrap();
    assert_eq!(failure.stage, FailureStage::MpvLoading);
    assert_eq!(failure.yt_dlp_status, Some(0));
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

#[test]
#[ignore = "requires native libmpv with Lua and POSIX shell"]
fn delayed_extraction_reaches_typed_player_failure() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("yt-dlp-fixture");
    fixture_with_diagnostic(
        &exe,
        "{}",
        1,
        "ERROR: [LxhereSite] shows/private/movie?session=SECRET: Unable to download JSON metadata: HTTP Error 403: Forbidden",
    );
    let source = include_str!("scripts/media_launcher_observer.lua");
    let command = "mp.commandv('script-message-to', target, 'media-launcher/observer-v1', utils.format_json(record))";
    let source = source.replace(command, &format!("if record.kind == 'extraction' then mp.add_timeout(0.025, function() {command} end) else {command} end"));
    let embedded = headless_with_observer(&exe, &source);
    let mut player = crate::player::Player {
        backend: crate::player::Backend::Embedded(Arc::new(std::sync::Mutex::new(embedded))),
        _window_thread: std::marker::PhantomData,
    };
    let settings = Settings {
        config: Default::default(),
        config_path: dir.path().join("config.toml"),
        data_dir: dir.path().join("data"),
    };
    player
        .launch(&settings, OsStr::new("ytdl://fixture-failure"))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut completed = None;
    let mut stopped_before_reporting = false;
    while Instant::now() < deadline {
        completed = player.poll();
        if completed.is_some() {
            break;
        }
        stopped_before_reporting |= !player.active();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(completed.unwrap().is_err());
    assert!(
        stopped_before_reporting,
        "diagnostic wait must not keep playback active"
    );
    let failure = player.take_failure().unwrap();
    assert_eq!(
        failure.stage,
        FailureStage::YtDlp(YtDlpFailure::Extractor {
            name: Some("LxhereSite".into())
        })
    );
    assert_eq!(failure.yt_dlp_status, Some(1));
    let display = failure.to_string();
    assert!(display.contains("Unable to download JSON metadata"));
    assert!(display.contains("HTTP Error 403: Forbidden"));
    assert!(!display.contains("SECRET") && !display.contains("shows/"));
}

#[test]
#[ignore = "requires native libmpv with Lua and POSIX shell"]
fn pending_old_failure_does_not_control_or_classify_new_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("yt-dlp-fixture");
    fixture(&exe, "{}", 1);
    let mut p = headless(&exe);
    p.timeline.submit();
    p.timeline.start(10);
    p.timeline.record(
        Some(1),
        Kind::End {
            entry: 10,
            reason: super::super::observation::EndReason::Error,
            error: -17,
        },
    );
    p.pending_failures.push_back(PendingFailure {
        attempt_id: Some(1),
        fallback: "unrecognized format".into(),
        deadline: Instant::now() + EVIDENCE_GRACE,
    });
    assert!(p.report_pending_failure().is_none());
    let local = dir.path().join("local.wav");
    fs::write(&local, wav()).unwrap();
    p.launch(local.as_os_str()).unwrap();
    p.timeline.lua(LuaMessage::parse(serde_json::json!({"version":1,"kind":"extraction","entry":10,"hook":"on_load_fail","status":1,"stderr":"ERROR: [Fixture] id: Unable to download JSON metadata: HTTP Error 403"}).to_string().as_bytes()).unwrap());
    assert!(p.report_pending_failure().unwrap().is_err());
    assert!(
        p.active,
        "reporting the old failure must not stop the new playback"
    );
    assert_eq!(p.take_failure().unwrap().attempt_id, Some(1));
    assert_eq!(p.timeline.current, Some(2));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut result = None;
    while Instant::now() < deadline {
        result = p.poll();
        if result.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(result.unwrap().is_ok());
}

#[test]
#[ignore = "requires native libmpv with Lua, POSIX shell and a loopback fixture server"]
fn successful_extraction_then_http403_is_mpv_loading_failure() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://{}/private/movie?token=SECRET",
        listener.local_addr().unwrap()
    );
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let responses = Arc::new(AtomicUsize::new(0));
    let served = responses.clone();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !stopped.load(Ordering::Relaxed) && Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut request = [0; 4096];
                    let _ = stream.read(&mut request);
                    if stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").is_ok() {
                        served.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("fixture server: {e}"),
            }
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("yt-dlp-fixture");
    fixture(&exe,&serde_json::json!({"url":url,"title":"Fixture","extractor":"youtube","format_id":"test","ext":"mp4"}).to_string(),0);
    let mut p = headless(&exe);
    p.api
        .check(
            unsafe { (p.api.request_logs)(p.core, c"warn".as_ptr()) },
            "request logs",
        )
        .unwrap();
    let records = run(&mut p, "ytdl://fixture-stream-failure");
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
    let failure = p.take_failure().unwrap();
    assert_eq!(failure.stage, FailureStage::MpvLoading);
    assert_eq!(failure.yt_dlp_status, Some(0));
    assert!(failure.mpv_error.is_some_and(|e| e < 0));
    assert!(
        responses.load(Ordering::Relaxed) > 0,
        "fixture must actually serve HTTP 403"
    );
    assert!(!format!("{records:?}").contains("SECRET"));
    assert!(
        !records
            .iter()
            .any(|o| matches!(o.event, Kind::Log { .. }) && o.attempt_id.is_some())
    );
}
