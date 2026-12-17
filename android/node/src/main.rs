//! Android Oink node.
//!
//! Runs the normal Oink agent backend (discovery, pairing, group state, input
//! routing) on Android, with an off-screen display and a backend that forwards
//! injected input to the existing local 47820 helper (root uinput or the
//! accessibility service). A small authenticated NDJSON bridge on localhost
//! exposes the agent API to the Android UI, which handles the pairing dialog.

use anyhow::{Context as _, anyhow};
use oink_agent::api::{self, Request};
use oink_agent::node::{Node, NodeOptions};
use oink_foundation::display::DisplayInfo;
use oink_foundation::input::{
    FeelProfile, Gesture, GesturePhase, InjectEvent, KeyCode, MouseButton, PermissionState, ScrollUnit,
};
use oink_foundation::{Point, Rect};
use oink_input::{CaptureMode, EventHandler, InputBackend, InputError, InputPermissions};
use oink_network::NetworkConfig;
use oink_network::discovery::MdnsMode;
use serde_json::{Value, json};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader as TokioBufReader};
use tokio::net::TcpListener;

mod clipboard;
mod display;

struct Config {
    data_dir: PathBuf,
    name: String,
    inject_addr: String,
    inject_token: String,
    control_addr: String,
    control_token: String,
    width: u32,
    height: u32,
    xdpi: Option<f64>,
    ydpi: Option<f64>,
    port: u16,
}

fn argument(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|pair| pair[0] == name).map(|pair| pair[1].clone())
}

fn parse_config() -> anyhow::Result<Config> {
    let args: Vec<String> = std::env::args().collect();
    let data_dir = argument(&args, "--data-dir")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("--data-dir is required"))?;
    let inject_token = argument(&args, "--inject-token")
        .filter(|token| !token.is_empty())
        .ok_or_else(|| anyhow!("--inject-token is required"))?;
    let control_token = argument(&args, "--control-token")
        .filter(|token| !token.is_empty())
        .ok_or_else(|| anyhow!("--control-token is required"))?;
    let width = argument(&args, "--width")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1280);
    let height = argument(&args, "--height")
        .and_then(|value| value.parse().ok())
        .unwrap_or(800);
    let port = argument(&args, "--port")
        .and_then(|value| value.parse().ok())
        .unwrap_or(47470);
    let xdpi = argument(&args, "--xdpi").and_then(|value| value.parse().ok());
    let ydpi = argument(&args, "--ydpi").and_then(|value| value.parse().ok());
    Ok(Config {
        data_dir,
        name: argument(&args, "--name")
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Android".into()),
        inject_addr: argument(&args, "--inject-addr").unwrap_or_else(|| "127.0.0.1:47820".into()),
        inject_token,
        control_addr: argument(&args, "--control-addr").unwrap_or_else(|| "127.0.0.1:47830".into()),
        control_token,
        width: width.max(1),
        height: height.max(1),
        xdpi,
        ydpi,
        port,
    })
}

#[derive(Debug)]
struct InjectState {
    stream: Option<TcpStream>,
    mouse_stream: Option<TcpStream>,
    overlay_stream: Option<TcpStream>,
    overlay_retry_at: Option<std::time::Instant>,
    mode: Option<String>,
    cursor: Point,
    last_error: Option<(String, std::time::Instant)>,
}

#[derive(Debug)]
struct AndroidInput {
    addr: SocketAddr,
    mouse_addr: SocketAddr,
    overlay_addr: SocketAddr,
    token: String,
    width: f64,
    height: f64,
    state: Mutex<InjectState>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl AndroidInput {
    fn new(
        addr: SocketAddr,
        mouse_addr: SocketAddr,
        overlay_addr: SocketAddr,
        token: String,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            addr,
            mouse_addr,
            overlay_addr,
            token,
            width: f64::from(width),
            height: f64::from(height),
            state: Mutex::new(InjectState {
                stream: None,
                mouse_stream: None,
                overlay_stream: None,
                overlay_retry_at: None,
                mode: None,
                cursor: Point::new(f64::from(width) / 2.0, f64::from(height) / 2.0),
                last_error: None,
            }),
            worker: Mutex::new(None),
        }
    }

    fn log_once(&self, state: &mut InjectState, message: impl Into<String>) {
        let message = message.into();
        let now = std::time::Instant::now();
        let should_log = match &state.last_error {
            Some((last, at)) => last != &message || now.duration_since(*at) > Duration::from_secs(10),
            None => true,
        };
        if should_log {
            eprintln!("oink-android-node inject: {message}");
            state.last_error = Some((message, now));
        }
    }

    fn connect_locked(&self, state: &mut InjectState) -> Result<(), InputError> {
        let mut stream = TcpStream::connect_timeout(&self.addr, Duration::from_millis(600))
            .map_err(|error| InputError::Platform(format!("connect {}: {error}", self.addr)))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let hello = json!({"t": "hello", "token": self.token});
        writeln!(stream, "{hello}").map_err(|error| InputError::Platform(format!("hello write: {error}")))?;
        stream.flush().ok();
        let mut reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|error| InputError::Platform(error.to_string()))?,
        );
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|error| InputError::Platform(format!("hello read: {error}")))?;
        let reply: Value =
            serde_json::from_str(line.trim()).map_err(|error| InputError::Platform(format!("hello reply: {error}")))?;
        if reply.get("t").and_then(Value::as_str) != Some("hello")
            || !reply.get("ok").and_then(Value::as_bool).unwrap_or(false)
        {
            return Err(InputError::Platform(line.trim().to_string()));
        }
        let mode = reply
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("accessibility")
            .to_string();
        eprintln!("oink-android-node inject: connected mode={mode}");
        state.mode = Some(mode);
        if let (Some(width), Some(height)) = (
            reply.get("width").and_then(Value::as_f64),
            reply.get("height").and_then(Value::as_f64),
        ) {
            if width > 0.0 && height > 0.0 {
                // The helper knows the real screen; keep the cursor in its bounds.
                state.cursor.x = state.cursor.x.clamp(0.0, width - 1.0);
                state.cursor.y = state.cursor.y.clamp(0.0, height - 1.0);
            }
        }
        state.stream = Some(stream);
        Ok(())
    }

    fn connect_mouse_locked(&self, state: &mut InjectState) -> Result<(), InputError> {
        let mut stream = TcpStream::connect_timeout(&self.mouse_addr, Duration::from_millis(250))
            .map_err(|error| InputError::Platform(format!("connect mouse {}: {error}", self.mouse_addr)))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        writeln!(stream, "token {}", self.token)
            .map_err(|error| InputError::Platform(format!("mouse auth write: {error}")))?;
        stream.flush().ok();
        let mut reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|error| InputError::Platform(error.to_string()))?,
        );
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|error| InputError::Platform(format!("mouse auth read: {error}")))?;
        if line.trim() != "ok" {
            return Err(InputError::Platform(format!("mouse auth rejected: {}", line.trim())));
        }
        state.mouse_stream = Some(stream);
        Ok(())
    }

    fn mouse_send_locked(&self, state: &mut InjectState, line: &str) -> Result<(), InputError> {
        if state.mouse_stream.is_none() {
            self.connect_mouse_locked(state)?;
        }
        let write = |stream: &mut TcpStream| -> std::io::Result<()> {
            stream.write_all(format!("{line}\n").as_bytes())?;
            stream.flush()
        };
        let result = write(state.mouse_stream.as_mut().expect("mouse connected"));
        if result.is_ok() {
            return Ok(());
        }
        state.mouse_stream = None;
        self.connect_mouse_locked(state)?;
        write(state.mouse_stream.as_mut().expect("mouse connected"))
            .map_err(|error| InputError::Platform(format!("mouse write: {error}")))
    }

    fn update_overlay_locked(&self, state: &mut InjectState, x: f64, y: f64) {
        if state.overlay_stream.is_none() {
            let now = std::time::Instant::now();
            if state.overlay_retry_at.is_some_and(|at| now < at) {
                return;
            }
            match TcpStream::connect_timeout(&self.overlay_addr, Duration::from_millis(50)) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    state.overlay_stream = Some(stream);
                }
                Err(_) => {
                    state.overlay_retry_at = Some(now + Duration::from_secs(1));
                    return;
                }
            }
        }
        let ok = state.overlay_stream.as_mut().is_some_and(|stream| {
            stream
                .write_all(format!("{x:.2} {y:.2}\n").as_bytes())
                .and_then(|()| stream.flush())
                .is_ok()
        });
        if !ok {
            state.overlay_stream = None;
            state.overlay_retry_at = Some(std::time::Instant::now() + Duration::from_millis(250));
        }
    }

    fn send_locked(&self, state: &mut InjectState, line: &str) -> Result<(), InputError> {
        if state.stream.is_none() {
            self.connect_locked(state)?;
        }
        let result = state
            .stream
            .as_mut()
            .expect("connected")
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|()| state.stream.as_mut().expect("connected").flush());
        if result.is_ok() {
            return Ok(());
        }
        state.stream = None;
        // Reconnect once, but do not replay this write. `move_to` precomputes a
        // relative delta for root mode; replaying it after the fresh connection
        // has homed the pointer to the center would move the real cursor away
        // from the node's cursor again. The caller can retry with a fresh delta.
        self.connect_locked(state)?;
        Err(InputError::Platform("inject connection reset".into()))
    }

    fn send(&self, line: &str) -> Result<(), InputError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| InputError::Platform("inject lock poisoned".into()))?;
        match self.send_locked(&mut state, line) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.log_once(&mut state, error.to_string());
                Err(error)
            }
        }
    }

    fn move_to(&self, pos: Point) -> Result<(), InputError> {
        let x = pos.x.clamp(0.0, self.width - 1.0);
        let y = pos.y.clamp(0.0, self.height - 1.0);
        let mut state = self
            .state
            .lock()
            .map_err(|_| InputError::Platform("inject lock poisoned".into()))?;
        if state.mode.is_none() {
            self.connect_locked(&mut state)?;
        }
        let mode = state.mode.clone();
        let result = if mode.as_deref() == Some("root") {
            self.update_overlay_locked(&mut state, x, y);
            let line = format!("move {x:.2} {y:.2}");
            self.mouse_send_locked(&mut state, &line)
        } else {
            let line = format!("{{\"t\":\"move_to\",\"x\":{x:.2},\"y\":{y:.2}}}");
            self.send_locked(&mut state, &line)
        };
        if result.is_ok() {
            state.cursor = Point::new(x, y);
        } else if let Err(error) = &result {
            self.log_once(&mut state, error.to_string());
        }
        result
    }

    fn button_name(button: MouseButton) -> Option<&'static str> {
        Some(match button {
            MouseButton::Left => "left",
            MouseButton::Right => "right",
            MouseButton::Middle => "middle",
            MouseButton::Back => "back",
            MouseButton::Forward => "forward",
            MouseButton::Other(_) => return None,
        })
    }

    fn key_usage(code: KeyCode) -> Option<u16> {
        match (code.page(), code.usage()) {
            (KeyCode::PAGE_KEYBOARD, usage) => Some(usage),
            (KeyCode::PAGE_CONSUMER, 0xE2) => Some(0x7F),
            (KeyCode::PAGE_CONSUMER, 0xE9) => Some(0x80),
            (KeyCode::PAGE_CONSUMER, 0xEA) => Some(0x81),
            _ => None,
        }
    }

    fn phase_name(phase: GesturePhase) -> &'static str {
        match phase {
            GesturePhase::Began => "began",
            GesturePhase::Changed => "changed",
            GesturePhase::Ended => "ended",
            GesturePhase::Cancelled => "cancelled",
        }
    }

    fn gesture(gesture: &Gesture) -> Option<String> {
        match gesture {
            Gesture::DockSwipe {
                axis,
                phase,
                progress,
                velocity,
            } => {
                let axis = match axis {
                    oink_foundation::input::SwipeAxis::Horizontal => "horizontal",
                    oink_foundation::input::SwipeAxis::Vertical => "vertical",
                    oink_foundation::input::SwipeAxis::Pinch => "pinch",
                };
                Some(format!(
                    "{{\"t\":\"gesture\",\"g\":\"swipe\",\"axis\":\"{axis}\",\"phase\":\"{}\",\"progress\":{progress:.4},\"velocity\":{velocity:.4}}}",
                    Self::phase_name(*phase)
                ))
            }
            Gesture::Magnify { phase, amount } => Some(format!(
                "{{\"t\":\"gesture\",\"g\":\"magnify\",\"phase\":\"{}\",\"amount\":{amount:.4}}}",
                Self::phase_name(*phase)
            )),
            Gesture::Rotate { phase, degrees } => Some(format!(
                "{{\"t\":\"gesture\",\"g\":\"rotate\",\"phase\":\"{}\",\"degrees\":{degrees:.4}}}",
                Self::phase_name(*phase)
            )),
            Gesture::SmartMagnify => Some("{\"t\":\"gesture\",\"g\":\"smart_magnify\"}".into()),
        }
    }
}

impl InputBackend for AndroidInput {
    fn start(&self, _handler: EventHandler) -> Result<(), InputError> {
        // Android is a destination only; there is no local mouse/keyboard to capture.
        Ok(())
    }

    fn start_loop(&self, mut owner: Box<dyn oink_input::capture_loop::CaptureLoop>) -> Result<(), InputError> {
        // The input owner needs a live poll loop even though this device has no
        // local capture. The loop only drives remote injection and routing.
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("oink-android-input".into())
            .spawn(move || {
                let thread = std::thread::current();
                owner.set_wake(Arc::new(move || thread.unpark()));
                owner.capture_available(false);
                let _ = ready.send(());
                loop {
                    let now = std::time::Instant::now();
                    let due = owner.poll(now);
                    if owner.stopped() {
                        break;
                    }
                    match due {
                        Some(due) => {
                            std::thread::park_timeout(due.saturating_duration_since(std::time::Instant::now()))
                        }
                        None => std::thread::park(),
                    }
                }
            })
            .map_err(|error| InputError::Platform(format!("input worker: {error}")))?;
        *self
            .worker
            .lock()
            .map_err(|_| InputError::Platform("input worker lock poisoned".into()))? = Some(worker);
        started
            .recv()
            .map_err(|_| InputError::Platform("input worker failed during startup".into()))?;
        Ok(())
    }

    fn stop(&self) {
        if let Ok(mut state) = self.state.lock() {
            if let Some(stream) = state.stream.as_mut() {
                let _ = stream.write_all(b"{\"t\":\"reset\"}\n");
                let _ = stream.flush();
            }
            if let Some(stream) = state.mouse_stream.as_mut() {
                let _ = stream.write_all(b"reset\n");
                let _ = stream.flush();
            }
            if let Some(stream) = state.overlay_stream.as_mut() {
                let _ = stream.write_all(b"hide\n");
                let _ = stream.flush();
            }
            state.stream = None;
            state.mouse_stream = None;
            state.overlay_stream = None;
        }
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(worker) = worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn capture_active(&self) -> Option<bool> {
        Some(false)
    }

    fn set_mode(&self, _mode: CaptureMode) -> Result<(), InputError> {
        Ok(())
    }

    fn inject(&self, event: &InjectEvent) -> Result<(), InputError> {
        match event {
            InjectEvent::MoveTo { pos } | InjectEvent::MoveToWithDelta { pos, .. } => self.move_to(*pos),
            InjectEvent::MoveRelative { dx, dy } => {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| InputError::Platform("inject lock poisoned".into()))?;
                if state.mode.is_none() {
                    self.connect_locked(&mut state)?;
                }
                state.cursor.x = (state.cursor.x + dx).clamp(0.0, self.width - 1.0);
                state.cursor.y = (state.cursor.y + dy).clamp(0.0, self.height - 1.0);
                let root = state.mode.as_deref() == Some("root");
                let result = if root {
                    let x = state.cursor.x;
                    let y = state.cursor.y;
                    self.update_overlay_locked(&mut state, x, y);
                    self.mouse_send_locked(&mut state, &format!("move {x:.2} {y:.2}"))
                } else {
                    let line = format!("{{\"t\":\"move\",\"dx\":{dx:.4},\"dy\":{dy:.4}}}");
                    self.send_locked(&mut state, &line)
                };
                match result {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        self.log_once(&mut state, error.to_string());
                        Err(error)
                    }
                }
            }
            InjectEvent::Button { button, pressed } => {
                let Some(name) = Self::button_name(*button) else {
                    return Ok(());
                };
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| InputError::Platform("inject lock poisoned".into()))?;
                if state.mode.is_none() {
                    self.connect_locked(&mut state)?;
                }
                let result = if state.mode.as_deref() == Some("root") {
                    let x = state.cursor.x;
                    let y = state.cursor.y;
                    self.update_overlay_locked(&mut state, x, y);
                    let action = if *pressed { "down" } else { "up" };
                    self.mouse_send_locked(&mut state, &format!("{action} {name} {x:.2} {y:.2}"))
                } else {
                    self.send_locked(
                        &mut state,
                        &format!("{{\"t\":\"button\",\"b\":\"{name}\",\"p\":{pressed}}}"),
                    )
                };
                match result {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        self.log_once(&mut state, error.to_string());
                        Err(error)
                    }
                }
            }
            InjectEvent::Scroll { dx, dy, unit, .. } => {
                let factor = match unit {
                    ScrollUnit::Pixel => 1.0 / 25.0,
                    ScrollUnit::Line => 1.0,
                };
                let (dx, dy) = (dx * factor, dy * factor);
                if dx == 0.0 && dy == 0.0 {
                    return Ok(());
                }
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| InputError::Platform("inject lock poisoned".into()))?;
                if state.mode.is_none() {
                    self.connect_locked(&mut state)?;
                }
                let result = if state.mode.as_deref() == Some("root") {
                    self.mouse_send_locked(&mut state, &format!("scroll {dx:.4} {dy:.4}"))
                } else {
                    self.send_locked(
                        &mut state,
                        &format!("{{\"t\":\"scroll\",\"dx\":{dx:.4},\"dy\":{dy:.4}}}"),
                    )
                };
                match result {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        self.log_once(&mut state, error.to_string());
                        Err(error)
                    }
                }
            }
            InjectEvent::Key { code, pressed } | InjectEvent::KeyWithoutLock { code, pressed } => {
                let Some(usage) = Self::key_usage(*code) else {
                    return Ok(());
                };
                self.send(&format!("{{\"t\":\"key\",\"k\":{usage},\"p\":{pressed}}}"))
            }
            InjectEvent::Volume { code, pressed, .. } => {
                let Some(usage) = Self::key_usage(*code) else {
                    return Ok(());
                };
                self.send(&format!("{{\"t\":\"key\",\"k\":{usage},\"p\":{pressed}}}"))
            }
            InjectEvent::Gesture(gesture) => match Self::gesture(gesture) {
                Some(line) => self.send(&line),
                None => Ok(()),
            },
            InjectEvent::TouchpadContacts(_) | InjectEvent::TouchpadScroll { .. } => Ok(()),
        }
    }

    fn cursor_position(&self) -> Result<Point, InputError> {
        let state = self
            .state
            .lock()
            .map_err(|_| InputError::Platform("inject lock poisoned".into()))?;
        Ok(state.cursor)
    }

    fn permissions(&self) -> InputPermissions {
        InputPermissions {
            accessibility: PermissionState::Granted,
            input_monitoring: PermissionState::Granted,
            secure_input_active: false,
        }
    }

    fn injection_available(&self) -> Option<bool> {
        Some(true)
    }

    fn feel_profile(&self) -> FeelProfile {
        FeelProfile::default()
    }
}

async fn serve_control(listener: TcpListener, node: Node, token: String) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            break;
        };
        let node = node.clone();
        let token = token.clone();
        tokio::spawn(async move {
            if let Err(error) = handle_control(stream, node, token).await {
                eprintln!("oink-android-node control: {error}");
            }
        });
    }
}

async fn write_json_line(writer: &mut tokio::net::tcp::OwnedWriteHalf, value: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    line.push(b'\n');
    writer.write_all(&line).await?;
    writer.flush().await
}

async fn handle_control(stream: tokio::net::TcpStream, node: Node, token: String) -> anyhow::Result<()> {
    let _ = stream.set_nodelay(true);
    let (reader, mut writer) = stream.into_split();
    let mut lines = TokioBufReader::new(reader).lines();
    let Some(first) = lines.next_line().await? else {
        return Ok(());
    };
    let first: Value = serde_json::from_str(&first).unwrap_or(Value::Null);
    if first.get("token").and_then(Value::as_str) != Some(token.as_str()) {
        write_json_line(&mut writer, &json!({"ok": false, "error": {"code": "unauthorized"}})).await?;
        return Ok(());
    }
    write_json_line(
        &mut writer,
        &json!({
            "ok": true,
            "device_id": node.id().to_hex(),
            "device_name": node.device_name(node.id()),
        }),
    )
    .await?;
    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Request>(line) {
            Ok(request) => match api::dispatch(&node, request) {
                Ok(reply) => json!({"ok": true, "reply": serde_json::to_value(reply).unwrap_or(Value::Null)}),
                Err(error) => json!({"ok": false, "error": serde_json::to_value(error).unwrap_or(Value::Null)}),
            },
            Err(error) => json!({
                "ok": false,
                "error": {"code": "invalid_argument", "message": format!("invalid request: {error}")}
            }),
        };
        write_json_line(&mut writer, &reply).await?;
    }
    Ok(())
}

async fn wait_for_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).ok();
        let mut interrupt = signal(SignalKind::interrupt()).ok();
        tokio::select! {
            _ = async {
                if let Some(signal) = terminate.as_mut() {
                    signal.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(signal) = interrupt.as_mut() {
                    signal.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn run(config: Config) -> anyhow::Result<()> {
    std::fs::create_dir_all(&config.data_dir)
        .with_context(|| format!("create data dir {}", config.data_dir.display()))?;
    let inject_addr: SocketAddr = config
        .inject_addr
        .parse()
        .with_context(|| format!("parse inject address {}", config.inject_addr))?;
    let clipboard_token = config.inject_token.clone();
    let input = Arc::new(AndroidInput::new(
        inject_addr,
        "127.0.0.1:47821".parse().context("parse mouse injector address")?,
        "127.0.0.1:47841".parse().context("parse cursor overlay address")?,
        config.inject_token,
        config.width,
        config.height,
    ));
    let reference_extent = match (config.xdpi, config.ydpi) {
        (Some(xdpi), Some(ydpi)) if xdpi > 1.0 && ydpi > 1.0 => Some(oink_foundation::Size::new(
            f64::from(config.width) / xdpi * 0.0254 / 0.686,
            f64::from(config.height) / ydpi * 0.0254 / 0.686,
        )),
        _ => None,
    };
    let displays = vec![DisplayInfo {
        key: "android".into(),
        name: "Android".into(),
        bounds: Rect::new(0.0, 0.0, f64::from(config.width), f64::from(config.height)),
        pixel_width: config.width,
        pixel_height: config.height,
        reference_extent,
        rotation_deg: 0,
        is_primary: true,
        is_builtin: true,
        is_virtual: false,
    }];
    let net = NetworkConfig {
        data_dir: config.data_dir.clone(),
        device_name: config.name.clone(),
        os: "other".into(),
        bind_ip: std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        port: config.port,
        bulk_port: config.port.saturating_add(2),
        bulk_pacing: true,
        mdns: MdnsMode::Builtin,
        beacon: true,
        beacon_ports: vec![config.port.saturating_add(1)],
        unicast_beacons: true,
    };
    eprintln!(
        "oink-android-node interfaces={:?}",
        oink_network::discovery::local_ipv4()
    );
    let display_backend: std::sync::Arc<dyn oink_display::DisplayBackend> = std::sync::Arc::new(
        display::AndroidDisplay::new(displays[0].clone(), config.data_dir.clone()),
    );
    let clipboard: std::sync::Arc<dyn oink_clipboard::ClipboardBackend> =
        std::sync::Arc::new(clipboard::AndroidClipboard::new(clipboard_token));
    let options = NodeOptions {
        net,
        input,
        displays,
        display_backend: Some(display_backend),
        clipboard: Some(clipboard),
        mode_switch_in_callback: false,
        capture_reports_key_repeat: false,
        cursor_trail: true,
    };
    let node = Node::start_mobile(options).await.context("start Oink mobile node")?;
    eprintln!(
        "oink-android-node ready: name={} id={} control={}",
        config.name,
        node.id().to_hex(),
        config.control_addr
    );
    let listener = TcpListener::bind(&config.control_addr)
        .await
        .with_context(|| format!("bind control {}", config.control_addr))?;
    let serve = tokio::spawn(serve_control(listener, node.clone(), config.control_token));
    wait_for_stop().await;
    serve.abort();
    node.shutdown().await;
    Ok(())
}

fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();
    let config = match parse_config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("oink-android-node: {error}");
            std::process::exit(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    if let Err(error) = runtime.block_on(run(config)) {
        eprintln!("oink-android-node: {error:#}");
        std::process::exit(1);
    }
}
