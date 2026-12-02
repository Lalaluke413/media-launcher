mod phone;

use crate::{
    input::Action,
    player::{SubtitleSelection, SubtitleState},
};
use eframe::egui;
use serde::Serialize;
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, oneshot, watch},
};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        BodyLimit, Router, RouterService, StatusCode,
        content::{
            Json,
            sse::{Event, KeepAlive, Sse},
        },
        header, request, route,
    },
    runtime::RuntimeLayer,
};

type CommandResult = std::result::Result<(), String>;

pub enum Command {
    Play(String),
    Subtitle(SubtitleSelection),
    Action(Action),
}

pub struct Request {
    pub command: Command,
    pub reply: oneshot::Sender<CommandResult>,
}

#[derive(Default, Clone, PartialEq, Serialize)]
pub struct Status {
    pub active: bool,
    pub embedded: bool,
    pub loading: bool,
    pub paused: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub volume: f64,
    pub muted: bool,
    pub error: bool,
    pub subtitles: Option<SubtitleState>,
}

impl Status {
    fn display_snapshot(&self) -> Self {
        Self {
            position: self.position.filter(|v| v.is_finite()).map(f64::floor),
            duration: self.duration.filter(|v| v.is_finite()).map(f64::floor),
            volume: if self.volume.is_finite() {
                self.volume.round()
            } else {
                0.0
            },
            ..self.clone()
        }
    }
}

pub struct Server {
    requests: mpsc::Receiver<Request>,
    status: Arc<Mutex<Status>>,
    snapshots: watch::Sender<Status>,
    endpoint: Arc<Mutex<Option<std::result::Result<SocketAddr, String>>>>,
    _shutdown: oneshot::Sender<()>,
}

struct WebState {
    requests: mpsc::SyncSender<Request>,
    ctx: egui::Context,
    status: Arc<Mutex<Status>>,
    snapshots: watch::Receiver<Status>,
    streams: Arc<Semaphore>,
}

impl Server {
    pub fn new(address: SocketAddr, ctx: egui::Context) -> Self {
        let (send, requests) = mpsc::sync_channel(32);
        let status = Arc::new(Mutex::new(Status::default()));
        let (snapshots, latest) = watch::channel(Status::default());
        let endpoint = Arc::new(Mutex::new(None));
        let (shutdown, stopped) = oneshot::channel();
        let state = WebState {
            requests: send,
            ctx: ctx.clone(),
            status: status.clone(),
            snapshots: latest,
            streams: Arc::new(Semaphore::new(8)),
        };
        let bound = endpoint.clone();
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|runtime| runtime.block_on(serve(address, state, &bound, stopped)));
            if let Err(error) = result {
                eprintln!("Web server on {address}: {error}");
                *bound.lock().unwrap() = Some(Err(error.to_string()));
                ctx.request_repaint();
            }
        });
        Self {
            requests,
            status,
            snapshots,
            endpoint,
            _shutdown: shutdown,
        }
    }

    pub fn endpoint(&self) -> Option<std::result::Result<SocketAddr, String>> {
        self.endpoint.lock().unwrap().clone()
    }

    pub fn try_recv(&self) -> Option<Request> {
        // Skip commands whose HTTP request timed out while waiting in the queue.
        self.requests
            .try_iter()
            .find(|request| !request.reply.is_closed())
    }

    pub fn publish(&self, status: Status) {
        let snapshot = status.display_snapshot();
        *self.status.lock().unwrap() = status;
        self.snapshots.send_if_modified(|current| {
            if *current == snapshot {
                return false;
            }
            *current = snapshot;
            true
        });
    }
}

async fn serve(
    address: SocketAddr,
    state: WebState,
    endpoint: &Mutex<Option<std::result::Result<SocketAddr, String>>>,
    stopped: oneshot::Receiver<()>,
) -> io::Result<()> {
    let listener = TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    *endpoint.lock().unwrap() = Some(Ok(address));
    state.ctx.request_repaint();
    eprintln!("Web player listening on http://{address}");
    let router = Router::builder()
        .with(state)
        .with(BodyLimit::max(8192))
        .layer(RuntimeLayer::new())
        .page(phone::remote)
        .route(phone::play_url)
        .route(phone::control)
        .route(phone::select_subtitle)
        .route(phone::runtime_script)
        .route(phone::status_script)
        .route(phone::stylesheet)
        .route(get_status)
        .route(events)
        .route(legacy_play)
        .route(legacy_control)
        .build();
    let service = RouterService::new(router).shutdown_timeout(Duration::from_secs(2));
    topcoat::serve_until(listener, service, async {
        let _ = stopped.await;
    })
    .await
}

#[route(GET "/status")]
async fn get_status(
    cx: &Cx,
) -> Result<(
    [(topcoat::router::HeaderName, &'static str); 1],
    Json<Status>,
)> {
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(context::<WebState>(cx).status.lock().unwrap().clone()),
    ))
}

#[route(GET "/events")]
async fn events(cx: &Cx) -> Result<Sse<impl futures_util::Stream<Item = Result<Event>> + use<>>> {
    let state = context::<WebState>(cx);
    let permit = state
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| topcoat::router::error::service_unavailable(2))?;
    let snapshots = state.snapshots.clone();
    let stream = futures_util::stream::unfold(
        (snapshots, permit, true),
        |(mut snapshots, permit, initial)| async move {
            if !initial && snapshots.changed().await.is_err() {
                return None;
            }
            let snapshot = snapshots.borrow_and_update().clone();
            Some((
                Event::new().json_data(&snapshot),
                (snapshots, permit, false),
            ))
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

enum DispatchError {
    Invalid,
    Rejected(String),
    Unavailable,
    Timeout,
}

impl DispatchError {
    fn message(&self) -> &str {
        match self {
            Self::Invalid => "Invalid URL or playback action",
            Self::Rejected(message) => message,
            Self::Unavailable => "Launcher unavailable",
            Self::Timeout => "The launcher did not confirm the command",
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Rejected(message) if message == "Playback is already active" => {
                StatusCode::CONFLICT
            }
            Self::Rejected(_) => StatusCode::BAD_GATEWAY,
            Self::Unavailable | Self::Timeout => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

async fn dispatch(cx: &Cx, command: Option<Command>) -> std::result::Result<(), DispatchError> {
    let command = command.ok_or(DispatchError::Invalid)?;
    let state = context::<WebState>(cx);
    let (reply, result) = oneshot::channel();
    state
        .requests
        .try_send(Request { command, reply })
        .map_err(|_| DispatchError::Unavailable)?;
    state.ctx.request_repaint();
    tokio::time::timeout(Duration::from_secs(2), result)
        .await
        .map_err(|_| DispatchError::Timeout)?
        .map_err(|_| DispatchError::Unavailable)?
        .map_err(DispatchError::Rejected)
}

fn play_command(url: String) -> Option<Command> {
    (url.starts_with("http://") || url.starts_with("https://")).then_some(Command::Play(url))
}

fn action_command(action: &str) -> Option<Command> {
    Some(Command::Action(match action {
        "pause" => Action::PlayPause,
        "stop" => Action::Stop,
        "seek_back" => Action::Seek(-10),
        "seek_forward" => Action::Seek(10),
        "volume_down" => Action::Volume(-5),
        "volume_up" => Action::Volume(5),
        "mute" => Action::Mute,
        _ => return None,
    }))
}

type LegacyResponse = (StatusCode, topcoat::router::HeaderMap, String);

async fn legacy_reply(cx: &Cx, command: Option<Command>) -> Result<LegacyResponse> {
    let mut headers = topcoat::router::HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    match dispatch(cx, command).await {
        Ok(()) => {
            headers.insert(header::LOCATION, "/".parse().unwrap());
            Ok((StatusCode::SEE_OTHER, headers, String::new()))
        }
        Err(DispatchError::Timeout) => Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            headers,
            "Launcher unavailable\n".into(),
        )),
        Err(error) => Ok((error.status(), headers, format!("{}\n", error.message()))),
    }
}

#[route(POST "/play")]
async fn legacy_play(cx: &Cx, body: request::Bytes) -> Result<LegacyResponse> {
    let command = std::str::from_utf8(&body)
        .ok()
        .and_then(|body| form_field(body, "url="))
        .and_then(play_command);
    legacy_reply(cx, command).await
}

#[route(POST "/control")]
async fn legacy_control(cx: &Cx, body: request::Bytes) -> Result<LegacyResponse> {
    let value = std::str::from_utf8(&body)
        .ok()
        .and_then(|body| form_field(body, "action="));
    legacy_reply(cx, value.as_deref().and_then(action_command)).await
}

fn form_field(body: &str, prefix: &str) -> Option<String> {
    percent_decode(
        body.split('&')
            .find_map(|field| field.strip_prefix(prefix))?,
    )
}
fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            b'%' => return None,
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener as TestListener, TcpStream},
        thread,
        time::Instant,
    };

    fn endpoint(server: &Server) -> std::result::Result<SocketAddr, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = server.endpoint() {
                return result;
            }
            assert!(Instant::now() < deadline, "web server did not start");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn connect(addr: SocketAddr, method: &str, path: &str, headers: &str, body: &str) -> TcpStream {
        let mut socket = TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            socket,
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        ).unwrap();
        socket
    }

    fn request(addr: SocketAddr, method: &str, path: &str, headers: &str, body: &str) -> String {
        let mut response = String::new();
        connect(addr, method, path, headers, body)
            .read_to_string(&mut response)
            .unwrap();
        response
    }

    fn procedure(addr: SocketAddr, path: &str, body: &str) -> String {
        request(
            addr,
            "POST",
            path,
            &format!("Origin: http://{addr}\r\nContent-Type: application/json\r\n"),
            body,
        )
    }

    fn snapshot(reader: &mut BufReader<TcpStream>) -> serde_json::Value {
        let mut line = String::new();
        loop {
            assert!(reader.read_line(&mut line).unwrap() > 0, "SSE stream ended");
            if let Some(data) = line.strip_prefix("data:") {
                return serde_json::from_str(data).unwrap();
            }
            line.clear();
        }
    }

    fn next_command(server: &Server) -> Request {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(command) = server.try_recv() {
                return command;
            }
            assert!(Instant::now() < deadline, "command was not dispatched");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn phone_page_procedures_and_legacy_routes_share_the_server() {
        let server = Server::new("127.0.0.1:0".parse().unwrap(), egui::Context::default());
        let addr = endpoint(&server).unwrap();
        let page = request(addr, "GET", "/", "", "");
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains("Media Launcher") && page.contains("/topcoat.js"));
        for path in ["/topcoat.js", "/phone.js", "/phone.css"] {
            assert!(request(addr, "GET", path, "", "").starts_with("HTTP/1.1 200"));
        }
        let denied = request(
            addr,
            "POST",
            "/remote/control",
            "Origin: http://example.org\r\nContent-Type: application/json\r\n",
            r#"["pause"]"#,
        );
        assert!(denied.starts_with("HTTP/1.1 403"), "{denied}");
        let invalid = procedure(addr, "/remote/control", r#"["quit"]"#);
        assert!(
            invalid.contains("Invalid URL or playback action"),
            "{invalid}"
        );
        let invalid = procedure(addr, "/remote/play", r#"["file:///private"]"#);
        assert!(
            invalid.contains("Invalid URL or playback action"),
            "{invalid}"
        );
        let oversized = procedure(
            addr,
            "/remote/play",
            &format!(r#"["{}"]"#, "a".repeat(8192)),
        );
        assert!(oversized.starts_with("HTTP/1.1 413"), "{oversized}");
        assert!(server.try_recv().is_none());

        let response = thread::spawn(move || {
            procedure(addr, "/remote/play", r#"["https://example.com/?a=1&b=2"]"#)
        });
        let incoming = next_command(&server);
        assert!(
            matches!(&incoming.command, Command::Play(url) if url == "https://example.com/?a=1&b=2")
        );
        incoming
            .reply
            .send(Err("Playback is already active".into()))
            .unwrap();
        assert!(
            response
                .join()
                .unwrap()
                .contains("Playback is already active")
        );

        let response =
            thread::spawn(move || request(addr, "POST", "/control", "", "action=seek_back"));
        let incoming = next_command(&server);
        assert!(matches!(
            incoming.command,
            Command::Action(Action::Seek(-10))
        ));
        incoming.reply.send(Ok(())).unwrap();
        let response = response.join().unwrap();
        assert!(
            response.starts_with("HTTP/1.1 303") && response.contains("location: /"),
            "{response}"
        );

        let response = thread::spawn(move || {
            request(
                addr,
                "POST",
                "/play",
                "",
                "url=https%3A%2F%2Fexample.com%2Fx%3Fa%3D1%26b%3D2",
            )
        });
        let incoming = next_command(&server);
        assert!(
            matches!(&incoming.command, Command::Play(url) if url == "https://example.com/x?a=1&b=2")
        );
        incoming.reply.send(Ok(())).unwrap();
        assert!(response.join().unwrap().starts_with("HTTP/1.1 303"));

        let invalid = procedure(addr, "/remote/subtitle", r#"["7","auto"]"#);
        assert!(invalid.contains("Invalid subtitle selection"));
        assert!(server.try_recv().is_none());

        let response = thread::spawn(move || procedure(addr, "/remote/subtitle", r#"["7","off"]"#));
        let incoming = next_command(&server);
        assert!(matches!(
            incoming.command,
            Command::Subtitle(SubtitleSelection {
                entry: 7,
                track: None
            })
        ));
        incoming.reply.send(Ok(())).unwrap();
        assert!(response.join().unwrap().starts_with("HTTP/1.1 200"));

        let response = procedure(addr, "/remote/control", r#"["pause"]"#);
        assert!(response.contains("did not confirm"), "{response}");
        assert!(server.try_recv().is_none());
    }

    #[test]
    fn live_status_is_bounded_and_reconnects_with_the_latest_snapshot() {
        let server = Server::new("127.0.0.1:0".parse().unwrap(), egui::Context::default());
        let addr = endpoint(&server).unwrap();
        let mut streams = (0..8)
            .map(|_| {
                let mut stream = BufReader::new(connect(addr, "GET", "/events", "", ""));
                assert_eq!(snapshot(&mut stream)["active"], false);
                stream
            })
            .collect::<Vec<_>>();
        let capped = request(addr, "GET", "/events", "", "");
        assert!(capped.starts_with("HTTP/1.1 503"), "{capped}");

        let playing = Status {
            active: true,
            embedded: true,
            position: Some(1.25),
            ..Status::default()
        };
        server.publish(playing.clone());
        for stream in streams.iter_mut().take(2) {
            assert_eq!(snapshot(stream)["position"], 1.0);
        }
        server.publish(Status {
            position: Some(1.5),
            ..playing.clone()
        });
        server.publish(Status {
            paused: true,
            position: Some(1.75),
            ..playing
        });
        for stream in streams.iter_mut().take(2) {
            assert_eq!(snapshot(stream)["paused"], true);
        }
        assert!(request(addr, "GET", "/status", "", "").contains(r#""position":1.75"#));
        let response = thread::spawn(move || procedure(addr, "/remote/control", r#"["pause"]"#));
        let incoming = next_command(&server);
        assert!(matches!(
            incoming.command,
            Command::Action(Action::PlayPause)
        ));
        incoming.reply.send(Ok(())).unwrap();
        assert!(response.join().unwrap().starts_with("HTTP/1.1 200"));
        drop(streams);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut stream = BufReader::new(connect(addr, "GET", "/events", "", ""));
            let mut response = String::new();
            stream.read_line(&mut response).unwrap();
            if response.starts_with("HTTP/1.1 200") {
                assert_eq!(snapshot(&mut stream)["paused"], true);
                break;
            }
            assert!(Instant::now() < deadline, "SSE capacity was not released");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn bind_failure_is_reported() {
        let occupied = TestListener::bind("127.0.0.1:0").unwrap();
        let server = Server::new(occupied.local_addr().unwrap(), egui::Context::default());
        assert!(endpoint(&server).is_err());
    }
}
