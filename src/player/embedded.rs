use super::{
    PlaybackStatus, SubtitleSelection, SubtitleState,
    diagnostics::PlaybackFailure,
    mpv::{self, Api, Param},
    observation::{Kind, LuaMessage, MESSAGE, Timeline, diagnostic},
    subtitles,
};
use crate::config::Settings;
use eframe::{
    egui,
    glow::{self, HasContext},
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::{CStr, CString, OsStr, c_char, c_void},
    io::Write,
    path::PathBuf,
    sync::Arc,
    thread::ThreadId,
    time::{Duration, Instant},
};

// Completion controls are applied immediately. Only reporting waits briefly for
// the companion's independently queued extraction evidence; no UI-thread sleep.
struct PendingFailure {
    attempt_id: Option<u64>,
    fallback: String,
    deadline: Instant,
}
const EVIDENCE_GRACE: Duration = Duration::from_millis(100);

pub struct Embedded {
    api: Arc<Api>,
    core: *mut c_void,
    render: *mut c_void,
    owner: ThreadId,
    notify: Box<egui::Context>,
    lookup: Box<Lookup>,
    _extractor: tempfile::TempPath,
    observer_script: Option<tempfile::TempPath>,
    timeline: Timeline,
    observer_ready: bool,
    pending_failures: VecDeque<PendingFailure>,
    failure: Option<PlaybackFailure>,
    requests: RefCell<HashMap<u64, (Option<u64>, u64)>>,
    request_id: Cell<u64>,
    log: PathBuf,
    pub status: PlaybackStatus,
    subtitle_state: Option<SubtitleState>,
    pub active: bool,
    render_error: Option<String>,
    save_on_stop: bool,
}
// SAFETY: egui requires Send callbacks. This does not permit moving GL work:
// every access checks the creating thread, and the shared Mutex serializes it.
// Callback clones retain an inert object after close frees its GL/core handles.
unsafe impl Send for Embedded {}

impl Embedded {
    pub fn new(settings: &Settings, cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let lookup = cc
            .get_proc_address
            .ok_or("Embedded playback requires the OpenGL renderer")?;
        let api = Api::load(settings.config.player.libmpv.as_deref())?;
        let mut extractor = tempfile::Builder::new()
            .prefix("media-launcher-ytdlp-")
            .suffix(".conf")
            .tempfile()
            .map_err(|e| format!("Cannot create yt-dlp configuration: {e}"))?;
        extractor
            .write_all(settings.extractor_config()?.as_bytes())
            .map_err(|e| e.to_string())?;
        let (log, file) = super::log_file()?;

        // SAFETY: The loaded API has checked signatures and retains its library.
        let core = unsafe { (api.create)() };
        if core.is_null() {
            return Err("libmpv could not create a player".into());
        }
        let mut player = Self {
            api,
            core,
            render: std::ptr::null_mut(),
            owner: std::thread::current().id(),
            notify: Box::new(cc.egui_ctx.clone()),
            lookup: Box::new(Lookup {
                initial: std::ptr::null_mut(),
                functions: HashMap::new(),
            }),
            _extractor: extractor.into_temp_path(),
            observer_script: None,
            timeline: Timeline::with_sink(file),
            observer_ready: false,
            pending_failures: VecDeque::new(),
            failure: None,
            requests: RefCell::new(HashMap::new()),
            request_id: Cell::new(100),
            log,
            status: PlaybackStatus::default(),
            subtitle_state: None,
            active: false,
            render_error: None,
            save_on_stop: false,
        };
        // libmpv reads mpv.conf during initialize, potentially replacing initial
        // options. Apply startup-only options first, then reapply runtime options
        // and our integration after initialization, before creating the renderer.
        player.option("config", "yes")?;
        for arg in &settings.config.player.args {
            let (name, value) = option(arg)?;
            if startup_option(name) {
                player.option(name, value)?;
            }
        }
        player.option("vo", "libmpv")?;
        player.api.check(
            unsafe { (player.api.initialize)(core) },
            "Initializing libmpv",
        )?;
        // Legacy mpv input.conf (including an SDL gamepad source enabled by the
        // user's configuration) must not compete with application actions.
        player.init_command(&["define-section", "media-launcher", "", "force"])?;
        player.init_command(&["enable-section", "media-launcher", "exclusive"])?;
        for arg in &settings.config.player.args {
            let (name, value) = option(arg)?;
            if !startup_option(name) {
                player.apply_option(name, value)?;
            }
        }
        if let Some(executable) = &settings.config.yt_dlp.executable {
            player.apply_option(
                "script-opts-append",
                &format!("ytdl_hook-ytdl_path={}", executable.display()),
            )?;
        }
        let extractor = player
            ._extractor
            .to_str()
            .ok_or("Temporary directory must be valid Unicode for yt-dlp")?;
        player.apply_option(
            "ytdl-raw-options-append",
            &format!("config-locations={extractor}"),
        )?;

        // These belong to the application, even if mpv.conf specifies a VO/window.
        for (name, value) in [
            ("vo", "libmpv"),
            ("idle", "yes"),
            ("keep-open", "no"),
            ("terminal", "no"),
            ("input-terminal", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("osc", "no"),
        ] {
            player.option(name, value)?;
        }
        let logs = unsafe { (player.api.request_logs)(core, c"warn".as_ptr()) };
        if logs < 0 {
            player.timeline.record(
                None,
                Kind::Instrumentation(format!("warning log subscription failed: {logs}")),
            );
        }
        if let Err(error) = player.initialize_observer() {
            player.timeline.record(None, Kind::Instrumentation(error));
        }
        // Register properties after readiness so its event drain cannot consume
        // initial playback/resume settings needed by the normal polling loop.
        for (name, format) in [
            (c"pause", 3),
            (c"volume", 5),
            (c"mute", 3),
            (c"time-pos", 5),
            (c"duration", 5),
            (c"options/save-position-on-quit", 3),
        ] {
            player.api.check(
                unsafe { (player.api.observe)(core, 0, name.as_ptr(), format) },
                "Observing playback",
            )?;
        }
        for (name, format) in [
            (c"paused-for-cache", 3),
            (c"cache-buffering-state", 4),
            (c"seeking", 3),
        ] {
            let result = unsafe { (player.api.observe)(core, 0, name.as_ptr(), format) };
            if result < 0 {
                player.timeline.record(
                    None,
                    Kind::Instrumentation(format!(
                        "optional observer unavailable: {} ({result})",
                        name.to_string_lossy()
                    )),
                );
            }
        }
        player.observe_subtitles();
        let context = std::ptr::from_mut(player.notify.as_mut()).cast();
        unsafe { (player.api.wakeup)(core, Some(wake), context) };
        // eframe's resolver is borrowed only during construction. Keep the
        // callback data and resolved pointers owned for the renderer's lifetime.
        // libmpv resolves its GL functions synchronously in render_create.
        let mut initial = InitialLookup { get_proc: lookup };
        player.lookup.initial = std::ptr::from_mut(&mut initial).cast();
        let mut init = mpv::GlInit {
            get_proc,
            context: std::ptr::from_mut(player.lookup.as_mut()).cast(),
        };
        let mut params = vec![
            Param {
                kind: 1,
                data: c"opengl".as_ptr().cast_mut().cast(),
            },
            Param::new(2, &mut init),
        ];
        // Supplying the host display enables libmpv's compatible hardware-decoder
        // interop paths. Its lifetime includes on_exit, where our renderer is freed.
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        if let Ok(display) = cc.display_handle() {
            match display.as_raw() {
                RawDisplayHandle::Xlib(display) => {
                    if let Some(display) = display.display {
                        params.push(Param {
                            kind: 8,
                            data: display.as_ptr(),
                        });
                    }
                }
                RawDisplayHandle::Wayland(display) => params.push(Param {
                    kind: 9,
                    data: display.display.as_ptr(),
                }),
                _ => {}
            }
        }
        params.push(Param::end());
        let result =
            unsafe { (player.api.render_create)(&mut player.render, core, params.as_mut_ptr()) };
        player.lookup.initial = std::ptr::null_mut();
        player.api.check(result, "Creating mpv OpenGL renderer")?;
        unsafe { (player.api.render_callback)(player.render, Some(wake), context) };
        eprintln!("Embedded mpv log: {}", player.log.display());
        Ok(player)
    }
    fn initialize_observer(&mut self) -> Result<(), String> {
        self.initialize_observer_source(
            include_str!("scripts/media_launcher_observer.lua"),
            std::time::Duration::from_secs(2),
        )
    }
    fn initialize_observer_source(
        &mut self,
        source: &str,
        timeout: std::time::Duration,
    ) -> Result<(), String> {
        // load-script returns before Lua initialization. Wait for its final ready
        // message before exposing this player to launch(). No file is queued yet.
        let name = unsafe { (self.api.client_name)(self.core) };
        if name.is_null() {
            return Err("observer: client name unavailable".into());
        }
        let name = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(|_| "observer: invalid client name")?;
        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err("observer: unsupported client name".into());
        }
        let mut script = tempfile::Builder::new()
            .prefix("media-launcher-observer-")
            .suffix(".lua")
            .tempfile()
            .map_err(|e| e.to_string())?;
        write!(script, "local target = '{name}'\n{}", source).map_err(|e| e.to_string())?;
        let path = script.into_temp_path();
        self.init_command(&[
            "load-script",
            path.to_str()
                .ok_or("observer: non-Unicode temporary path")?,
        ])?;
        self.observer_script = Some(path);
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let event = unsafe { &*(self.api.wait_event)(self.core, 0.05) };
            if self.observe_event(event) {
                self.observer_ready = true;
                self.timeline
                    .record(None, Kind::Instrumentation("observer ready".into()));
                return Ok(());
            }
        }
        Err("observer readiness timed out; extraction observations unavailable".into())
    }
    fn observe_event(&mut self, event: &mpv::Event) -> bool {
        // SAFETY: called before the next wait_event; all payloads are copied here.
        unsafe {
            match event.id {
                1 => self.timeline.record(self.timeline.current, Kind::Shutdown),
                2 if !event.data.is_null() => {
                    let log = &*event.data.cast::<mpv::LogMessage>();
                    if !log.prefix.is_null() && !log.level.is_null() && !log.text.is_null() {
                        self.timeline.record(
                            None, // mpv logs carry no file/request ID; timing is context only.
                            Kind::Log {
                                prefix: diagnostic(&CStr::from_ptr(log.prefix).to_string_lossy()),
                                severity: diagnostic(&CStr::from_ptr(log.level).to_string_lossy()),
                                text: diagnostic(&CStr::from_ptr(log.text).to_string_lossy()),
                            },
                        );
                    }
                }
                6 if !event.data.is_null() => self
                    .timeline
                    .start((*event.data.cast::<mpv::StartFile>()).entry),
                7 if !event.data.is_null() => {
                    let end = &*event.data.cast::<mpv::EndFile>();
                    self.timeline.record(
                        self.timeline.for_entry(end.entry),
                        Kind::End {
                            reason: end.reason.into(),
                            error: end.error,
                            entry: end.entry,
                        },
                    );
                    if self.timeline.file == Some(end.entry) {
                        self.timeline.file = None;
                    }
                }
                8 => self
                    .timeline
                    .record(self.timeline.current, Kind::FileLoaded),
                20 => self.timeline.record(self.timeline.current, Kind::Seek),
                21 => self
                    .timeline
                    .record(self.timeline.current, Kind::PlaybackRestart),
                24 => self.timeline.record(
                    None,
                    Kind::Instrumentation("mpv event queue overflow; observations lost".into()),
                ),
                16 if !event.data.is_null() => {
                    let message = &*event.data.cast::<mpv::ClientMessage>();
                    if message.count == 2 && !message.args.is_null() {
                        let args = std::slice::from_raw_parts(message.args, 2);
                        if !args[0].is_null()
                            && !args[1].is_null()
                            && CStr::from_ptr(args[0]).to_bytes() == MESSAGE
                        {
                            if let Some(m) = LuaMessage::parse(CStr::from_ptr(args[1]).to_bytes()) {
                                if m.kind == "ready" {
                                    return true;
                                }
                                self.timeline.lua(m);
                            } else {
                                self.timeline.record(
                                    None,
                                    Kind::Instrumentation("invalid observer message".into()),
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }
    fn apply_option(&self, name: &str, value: &str) -> Result<(), String> {
        for suffix in ["append", "add", "pre", "del", "clr", "toggle", "set"] {
            if let Some(name) = name.strip_suffix(&format!("-{suffix}")) {
                // List suffixes are CLI syntax, not C option names. change-list
                // preserves existing values and applies the same list operation.
                return self.init_command(&["change-list", name, suffix, value]);
            }
        }
        self.option(name, value)
    }
    fn init_command(&self, args: &[&str]) -> Result<(), String> {
        debug_assert!(self.render.is_null());
        self.sync_command(args, "Configuring embedded mpv")
    }
    fn sync_command(&self, args: &[&str], operation: &str) -> Result<(), String> {
        let args = args
            .iter()
            .map(|a| CString::new(*a))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "mpv option contains NUL")?;
        let pointers: Vec<_> = args
            .iter()
            .map(|arg| arg.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();
        self.api.check(
            unsafe { (self.api.command_sync)(self.core, pointers.as_ptr()) },
            operation,
        )
    }
    fn assert_owner(&self) {
        assert_eq!(
            self.owner,
            std::thread::current().id(),
            "libmpv GL context used on another thread"
        );
    }
    fn option(&self, name: &str, value: &str) -> Result<(), String> {
        let name = CString::new(name).map_err(|_| "mpv option contains NUL")?;
        let value = CString::new(value).map_err(|_| "mpv option contains NUL")?;
        self.option_cstr(&name, &value)
    }
    fn option_cstr(&self, name: &CStr, value: &CStr) -> Result<(), String> {
        // Only used before initializing the renderer; playback operations are async.
        self.api.check(
            unsafe { (self.api.set_option)(self.core, name.as_ptr(), value.as_ptr()) },
            &format!("Setting mpv option {}", name.to_string_lossy()),
        )
    }
    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        // Back is the embedded equivalent of leaving mpv. Honor the user's
        // existing resume preference rather than inventing application history.
        if args == ["stop"] && self.active && !self.status.loading && self.save_on_stop {
            self.command_native(vec![c"write-watch-later-config".into()], 3)?;
        }
        self.command_native(
            args.iter()
                .map(|a| CString::new(*a).map_err(|_| "mpv command contains NUL".to_owned()))
                .collect::<Result<Vec<_>, _>>()?,
            2,
        )
    }
    fn command_native(&self, args: Vec<CString>, id: u64) -> Result<(), String> {
        self.assert_owner();
        if self.core.is_null() {
            return Err("Embedded player is closed".into());
        }
        let pointers: Vec<_> = args
            .iter()
            .map(|arg| arg.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();
        // mpv_command_async copies the strings before returning and is render-thread safe.
        let request = self.request_id.get() + 1;
        self.request_id.set(request);
        let result = unsafe { (self.api.command)(self.core, request, pointers.as_ptr()) };
        if result >= 0 {
            let mut requests = self.requests.borrow_mut();
            if requests.len() >= 256
                && let Some(oldest) = requests.keys().min().copied()
            {
                requests.remove(&oldest);
            }
            requests.insert(request, (self.timeline.current, id));
        }
        self.api.check(result, "mpv command")
    }
    fn observe_subtitles(&self) {
        for name in [c"track-list", c"sid", c"sub-visibility"] {
            // Request a change notification only. Read the current data after
            // draining lifecycle events, since property events carry no entry ID.
            let result = unsafe { (self.api.observe)(self.core, 0, name.as_ptr(), 0) };
            if let Err(error) = self.api.check(result, "Observing subtitles") {
                eprintln!("{error}");
            }
        }
    }

    fn int_property(&self, name: &CStr) -> Option<i64> {
        let mut value = 0i64;
        let result = unsafe {
            (self.api.get_property)(
                self.core,
                name.as_ptr(),
                4,
                std::ptr::from_mut(&mut value).cast(),
            )
        };
        (result >= 0).then_some(value)
    }

    fn playing_entry(&self) -> Option<i64> {
        let index = self
            .int_property(c"playlist-playing-pos")
            .filter(|&pos| pos >= 0)?;
        let property = CString::new(format!("playlist/{index}/id")).ok()?;
        self.int_property(&property)
    }

    fn read_subtitles(&self, entry: i64) -> Option<SubtitleState> {
        if self.playing_entry() != Some(entry) {
            return None;
        }
        let mut node = mpv::Node {
            value: mpv::NodeValue { integer: 0 },
            format: 0,
        };
        // SAFETY: mpv initializes and owns the node contents on success.
        let tracks = unsafe {
            let result = (self.api.get_property)(
                self.core,
                c"track-list".as_ptr(),
                mpv::FORMAT_NODE,
                std::ptr::from_mut(&mut node).cast(),
            );
            if result < 0 {
                return None;
            }
            let tracks = subtitles::tracks(&node);
            (self.api.free_node)(&mut node);
            tracks
        };
        let mut visible = 1i32;
        unsafe {
            (self.api.get_property)(
                self.core,
                c"sub-visibility".as_ptr(),
                3,
                std::ptr::from_mut(&mut visible).cast(),
            );
        }
        let selected = (visible != 0)
            .then(|| self.int_property(c"current-tracks/sub/id"))
            .flatten();
        (self.playing_entry() == Some(entry)).then_some(SubtitleState {
            entry,
            selected,
            tracks,
        })
    }

    pub fn subtitles(&self) -> Option<&SubtitleState> {
        self.subtitle_state.as_ref()
    }

    pub fn select_subtitle(&mut self, selection: SubtitleSelection) -> Result<(), String> {
        self.assert_owner();
        if !self.active || self.status.loading || self.timeline.file != Some(selection.entry) {
            return Err("The video has changed or is still loading".into());
        }
        let current = self
            .read_subtitles(selection.entry)
            .ok_or("Subtitle tracks are no longer available")?;
        if let Some(id) = selection.track
            && !current.tracks.iter().any(|track| track.id == id)
        {
            return Err("That subtitle track is no longer available".into());
        }
        let sid = selection
            .track
            .map_or_else(|| "no".to_owned(), |id| id.to_string());
        if self.playing_entry() != Some(selection.entry) {
            return Err("The video has changed".into());
        }
        self.sync_command(
            &["set", "file-local-options/sid", &sid],
            "Selecting subtitles",
        )?;
        if selection.track.is_some() {
            self.sync_command(
                &["set", "file-local-options/sub-visibility", "yes"],
                "Showing subtitles",
            )?;
        }
        self.subtitle_state = self.read_subtitles(selection.entry);
        Ok(())
    }

    pub fn launch(&mut self, media: &OsStr) -> Result<(), String> {
        self.assert_owner();
        if self.active {
            return Err("Playback is already active".into());
        }
        // Drain old native events before changing the attempt ID, without
        // consuming a deferred error report that application logic still needs.
        self.poll_inner(false);
        self.timeline.submit();
        self.subtitle_state = None;
        self.command(&["set", "pause", "no"])?;
        self.command_native(
            vec![c"loadfile".into(), native_string(media)?, c"replace".into()],
            1,
        )?;
        self.status = PlaybackStatus {
            loading: true,
            volume: self.status.volume,
            muted: self.status.muted,
            ..Default::default()
        };
        self.active = true;
        Ok(())
    }
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        self.poll_inner(true)
    }
    fn poll_inner(&mut self, report_failure: bool) -> Option<Result<(), String>> {
        self.assert_owner();
        if self.core.is_null() {
            return None;
        }
        if let Some(error) = self.render_error.take() {
            let _ = self.command(&["stop"]);
            self.active = false;
            self.subtitle_state = None;
            self.status = PlaybackStatus {
                volume: self.status.volume,
                muted: self.status.muted,
                ..Default::default()
            };
            self.failure = Some(PlaybackFailure::unknown(
                self.timeline.current,
                &error,
                self.log.clone(),
            ));
            return Some(Err(format!(
                "{}. Log: {}",
                diagnostic(&error),
                self.log.display()
            )));
        }
        let mut finished = None;
        let mut subtitles_changed = false;
        let mut finished_attempt = self.timeline.current;
        // SAFETY: timeout 0 is render-thread safe. Consume each payload before the
        // next wait_event invalidates it. Only this thread drains this handle.
        unsafe {
            loop {
                let event = &*(self.api.wait_event)(self.core, 0.0);
                if self.observe_event(event) {
                    self.observer_ready = true;
                    self.timeline
                        .record(None, Kind::Instrumentation("observer ready (late)".into()));
                }
                let request = if event.id == 5 {
                    self.requests.borrow_mut().remove(&event.userdata)
                } else {
                    None
                };
                if event.id == 5 && event.error < 0 {
                    self.timeline.record(
                        request.and_then(|r| r.0),
                        Kind::CommandFailed {
                            request: event.userdata,
                            error: event.error,
                        },
                    );
                }
                let command_kind = request.map(|r| r.1).unwrap_or(event.userdata);
                match event.id {
                    0 => break,
                    1 if self.active => {
                        finished = Some(Err("libmpv shut down".into()));
                    }
                    5 if event.error < 0
                        && command_kind != 3
                        && self.active
                        && request.is_some_and(|r| r.0 == self.timeline.current) =>
                    {
                        finished = Some(self.api.check(event.error, "Playback command"));
                    }
                    6 => {
                        self.subtitle_state = None;
                        self.status.loading = true;
                    }
                    7 if self.active && !event.data.is_null() => {
                        let end = &*event.data.cast::<mpv::EndFile>();
                        if self.timeline.file.is_none() {
                            self.subtitle_state = None;
                        }
                        // Redirects (e.g. playlist expansion) are not playback completion.
                        if end.reason != 5
                            && self.timeline.for_entry(end.entry) == self.timeline.current
                        {
                            finished_attempt = self.timeline.for_entry(end.entry);
                            finished = Some(match (end.reason, end.error) {
                                (4, code) if code < 0 => self.api.check(code, "Playback failed"),
                                (4, _) => Err("mpv reported a playback error".into()),
                                _ => Ok(()),
                            });
                        }
                    }
                    8 => {
                        self.status.loading = false;
                        subtitles_changed = true;
                    }
                    22 if !event.data.is_null() => {
                        let property = &*event.data.cast::<mpv::Property>();
                        if property.name.is_null() {
                            continue;
                        }
                        let name = CStr::from_ptr(property.name);
                        if !property.data.is_null() {
                            match (name.to_bytes(), property.format) {
                                (b"paused-for-cache", 3) => self.timeline.property(
                                    "paused-for-cache",
                                    *property.data.cast::<i32>() as i64,
                                ),
                                (b"seeking", 3) => self
                                    .timeline
                                    .property("seeking", *property.data.cast::<i32>() as i64),
                                // Deciles are buffering occupancy, never download progress.
                                (b"cache-buffering-state", 4) => self.timeline.property(
                                    "cache-buffering-decile",
                                    (*property.data.cast::<i64>()).clamp(0, 100) / 10,
                                ),
                                _ => {}
                            }
                        }
                        match (name.to_bytes(), property.format) {
                            (b"track-list" | b"sid" | b"sub-visibility", _) => {
                                subtitles_changed = true;
                            }
                            (b"options/save-position-on-quit", 3) if !property.data.is_null() => {
                                self.save_on_stop = *property.data.cast::<i32>() != 0;
                            }
                            (b"pause", 3) if !property.data.is_null() => {
                                self.status.paused = *property.data.cast::<i32>() != 0
                            }
                            (b"volume", 5) if !property.data.is_null() => {
                                self.status.volume = *property.data.cast::<f64>();
                            }
                            (b"mute", 3) if !property.data.is_null() => {
                                self.status.muted = *property.data.cast::<i32>() != 0;
                            }
                            (b"time-pos", 5) if !property.data.is_null() => {
                                self.status.position = Some(*property.data.cast::<f64>())
                            }
                            (b"duration", 5) if !property.data.is_null() => {
                                self.status.duration = Some(*property.data.cast::<f64>())
                            }
                            (b"time-pos", _) => self.status.position = None,
                            (b"duration", _) => self.status.duration = None,
                            _ => {}
                        }
                        self.timeline.position = self.status.position;
                    }
                    _ => {}
                }
            }
        }
        if subtitles_changed && self.active && !self.status.loading {
            self.subtitle_state = self
                .timeline
                .file
                .and_then(|entry| self.read_subtitles(entry));
        }
        if let Some(result) = finished {
            self.active = false;
            self.subtitle_state = None;
            self.status = PlaybackStatus {
                volume: self.status.volume,
                muted: self.status.muted,
                ..Default::default()
            };
            match result {
                Ok(()) => return Some(Ok(())),
                Err(error) => {
                    let _ = self.command(&["stop"]);
                    let waiting = self.observer_ready
                        && finished_attempt
                            .is_some_and(|id| self.timeline.diagnostics.awaiting_extraction(id));
                    self.pending_failures.push_back(PendingFailure {
                        attempt_id: finished_attempt,
                        fallback: diagnostic(&error),
                        deadline: Instant::now()
                            + if waiting {
                                EVIDENCE_GRACE
                            } else {
                                Duration::ZERO
                            },
                    });
                }
            }
        }
        if report_failure {
            self.report_pending_failure()
        } else {
            None
        }
    }
    fn report_pending_failure(&mut self) -> Option<Result<(), String>> {
        let pending = self.pending_failures.front()?;
        let waiting = pending
            .attempt_id
            .is_some_and(|id| self.timeline.diagnostics.awaiting_extraction(id));
        if waiting && Instant::now() < pending.deadline && self.pending_failures.len() < 8 {
            self.notify
                .request_repaint_after(pending.deadline.saturating_duration_since(Instant::now()));
            return None;
        }
        let pending = self.pending_failures.pop_front().unwrap();
        let failure = pending
            .attempt_id
            .and_then(|id| {
                self.timeline
                    .diagnostics
                    .failure(id, &pending.fallback, self.log.clone())
            })
            .unwrap_or_else(|| {
                PlaybackFailure::unknown(pending.attempt_id, &pending.fallback, self.log.clone())
            });
        // Preserve poll's string error contract. Typed evidence is available to
        // application logic separately, and formatting remains outside classification.
        let fallback = format!("{}. Log: {}", pending.fallback, self.log.display());
        self.failure = Some(failure);
        if !self.pending_failures.is_empty() {
            self.notify.request_repaint();
        }
        Some(Err(fallback))
    }
    pub fn take_failure(&mut self) -> Option<PlaybackFailure> {
        self.failure.take()
    }
    #[allow(dead_code)]
    pub(super) fn drain_observations(&mut self) -> Vec<super::observation::Observation> {
        self.timeline.drain().collect()
    }
    pub fn render(&mut self, info: egui::PaintCallbackInfo, painter: &eframe::egui_glow::Painter) {
        self.assert_owner();
        if self.render.is_null() || !self.active || info.screen_size_px.contains(&0) {
            return;
        }
        let framebuffer = painter.intermediate_fbo();
        let mut fbo = mpv::Fbo {
            id: framebuffer.map_or(0, |fb| fb.0.get() as i32),
            width: info.screen_size_px[0] as i32,
            height: info.screen_size_px[1] as i32,
            format: 0,
        };
        let mut flip = 1_i32;
        let mut block = 0_i32;
        let mut params = [
            Param::new(3, &mut fbo),
            Param::new(4, &mut flip),
            Param::new(12, &mut block),
            Param::end(),
        ];
        // SAFETY: eframe's context is current in its paint callback. The target is
        // the whole window framebuffer, and UI overlays are painted afterwards.
        unsafe {
            // egui enables these for its own meshes. libmpv's render_gl contract
            // requires their default (disabled) state, including intermediate
            // video passes. egui restores its painting state after this callback.
            painter.gl().disable(glow::SCISSOR_TEST);
            painter.gl().disable(glow::BLEND);
            (self.api.render_update)(self.render);
            let result = (self.api.render)(self.render, params.as_mut_ptr());
            painter
                .gl()
                .bind_framebuffer(glow::FRAMEBUFFER, framebuffer);
            if result < 0 {
                self.render_error = self.api.check(result, "Rendering video").err();
                self.notify.request_repaint();
            }
        }
    }
    pub fn close(&mut self) {
        if self.core.is_null() && self.render.is_null() {
            return;
        }
        self.assert_owner();
        // The GL context must still be current. eframe calls on_exit before it
        // destroys the context. Renderer destruction must precede core destruction.
        unsafe {
            if !self.render.is_null() {
                (self.api.render_callback)(self.render, None, std::ptr::null_mut());
                (self.api.render_free)(self.render);
                self.render = std::ptr::null_mut();
            }
            if !self.core.is_null() {
                (self.api.wakeup)(self.core, None, std::ptr::null_mut());
                (self.api.destroy)(self.core);
                self.core = std::ptr::null_mut();
            }
        }
        self.active = false;
    }
}
impl Drop for Embedded {
    fn drop(&mut self) {
        if (!self.core.is_null() || !self.render.is_null())
            && self.owner != std::thread::current().id()
        {
            // Never unwind and unload a library with live C callbacks/GL resources.
            std::process::abort();
        }
        self.close();
    }
}

struct InitialLookup<'a> {
    get_proc: &'a dyn Fn(&CStr) -> *const c_void,
}
struct Lookup {
    initial: *mut c_void,
    functions: HashMap<CString, usize>,
}
unsafe extern "C" fn get_proc(context: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: the boxed lookup outlives the renderer. Its initial resolver is
    // live only during render_create; subsequent requests use retained pointers.
    // GL API calls and this resolver are confined to the same window thread.
    let lookup = unsafe { &mut *context.cast::<Lookup>() };
    let name = unsafe { CStr::from_ptr(name) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(pointer) = lookup.functions.get(name) {
            return *pointer as *mut c_void;
        }
        if lookup.initial.is_null() {
            return std::ptr::null_mut();
        }
        let initial = unsafe { &*lookup.initial.cast::<InitialLookup<'_>>() };
        let pointer = (initial.get_proc)(name);
        lookup.functions.insert(name.to_owned(), pointer as usize);
        pointer.cast_mut()
    }))
    .unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn wake(context: *mut c_void) {
    // SAFETY: the boxed egui Context stays alive until callbacks are unregistered
    // and the mpv render/core handles have both been destroyed.
    let context = unsafe { &*context.cast::<egui::Context>() };
    // Do not let a Rust panic unwind through a C callback.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| context.request_repaint()));
}
fn native_string(value: &OsStr) -> Result<CString, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        CString::new(value.as_bytes()).map_err(|_| "Media path contains NUL".into())
    }
    #[cfg(not(unix))]
    {
        CString::new(
            value
                .to_str()
                .ok_or("libmpv requires Unicode media paths on Windows")?,
        )
        .map_err(|_| "Media path contains NUL".into())
    }
}
fn option(arg: &str) -> Result<(&str, &str), String> {
    let option = arg
        .strip_prefix("--")
        .ok_or("mpv options must start with --")?;
    if let Some((name, value)) = option.split_once('=') {
        Ok((name, value))
    } else if let Some(name) = option.strip_prefix("no-") {
        Ok((name, "no"))
    } else {
        Ok((option, "yes"))
    }
}

fn startup_option(name: &str) -> bool {
    matches!(
        name,
        "config"
            | "config-dir"
            | "input-conf"
            | "load-scripts"
            | "scripts"
            | "player-operation-mode"
            | "input-app-events"
    )
}

#[cfg(all(test, unix))]
#[path = "embedded_instrumentation_tests.rs"]
mod instrumentation_tests;
