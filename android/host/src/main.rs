//! Oink Android 宿主端：用 `oink-input` 截获本机键鼠，转发到 Android 设备的
//! oink-injector / 无障碍服务（TCP + NDJSON），支持自动发现与多设备切换。
//!
//! 热键：
//! - F8：在「本机」与「当前 Android 设备」之间切换接管
//! - F7：在多台 Android 设备之间切换当前设备
//!
//! 用法：
//! - 自动发现：        `oink-kbshare-host --token 123456`
//! - 仅列出设备：      `oink-kbshare-host --discover`
//! - 手动多设备：      `oink-kbshare-host --device 192.168.21.50:47820:123456 --device 192.168.21.51:47820:654321`
//! - 单设备兼容：      `oink-kbshare-host --addr 192.168.1.50:47820 --token 123456`
//! - ADB（可多台）：   `oink-kbshare-host --adb --token 123456`

#[path = "../../injector/src/json.rs"]
mod json;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oink_input::{
    CapturedEvent, Disposition, Gesture, GesturePhase, InputEvent, KeyCode, MouseButton, ScrollUnit,
    SwipeAxis,
};

const DEFAULT_PORT: u16 = 47820;
const DISCOVERY_PORT: u16 = 47820;
const TOGGLE_USAGE: u16 = 0x41; // F8
const SWITCH_USAGE: u16 = 0x40; // F7

#[derive(Clone)]
struct RawConfig {
    addr: Option<String>,
    devices: Vec<String>,
    token: Option<String>,
    scale: f64,
    scroll_scale: f64,
    discover_only: bool,
    discover_timeout_ms: u64,
    adb: bool,
    serial: Option<String>,
}

impl RawConfig {
    fn parse() -> Self {
        let args: Vec<String> = env::args().collect();
        let mut cfg = Self {
            addr: None,
            devices: Vec::new(),
            token: None,
            scale: 1.0,
            scroll_scale: 1.0,
            discover_only: false,
            discover_timeout_ms: 1500,
            adb: false,
            serial: None,
        };
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--addr" => {
                    if let Some(v) = args.get(i + 1) {
                        cfg.addr = Some(v.clone());
                        i += 1;
                    }
                }
                "--device" => {
                    if let Some(v) = args.get(i + 1) {
                        cfg.devices.push(v.clone());
                        i += 1;
                    }
                }
                "--token" => {
                    if let Some(v) = args.get(i + 1) {
                        cfg.token = Some(v.clone());
                        i += 1;
                    }
                }
                "--scale" => {
                    if let Some(v) = args.get(i + 1) {
                        if let Ok(s) = v.parse::<f64>() {
                            cfg.scale = s;
                        }
                        i += 1;
                    }
                }
                "--scroll-scale" => {
                    if let Some(v) = args.get(i + 1) {
                        if let Ok(s) = v.parse::<f64>() {
                            cfg.scroll_scale = s;
                        }
                        i += 1;
                    }
                }
                "--discover" => cfg.discover_only = true,
                "--discover-timeout" => {
                    if let Some(v) = args.get(i + 1) {
                        if let Ok(ms) = v.parse::<u64>() {
                            cfg.discover_timeout_ms = ms;
                        }
                        i += 1;
                    }
                }
                "--adb" => cfg.adb = true,
                "--serial" => {
                    if let Some(v) = args.get(i + 1) {
                        cfg.serial = Some(v.clone());
                        cfg.adb = true;
                        i += 1;
                    }
                }
                "--help" | "-h" => {
                    println!(
                        "用法: oink-kbshare-host [选项]\n\
                         \n\
                         --addr HOST:PORT             单设备（配合 --token）\n\
                         --device HOST:PORT[:TOKEN]   可重复，多设备\n\
                         --token TOKEN                全局/发现设备令牌（首次连接后自动缓存）\n\
                         --discover                   发现局域网设备并退出\n\
                         --discover-timeout MS        发现超时，默认 1500\n\
                         --adb [--serial SERIAL]      通过 ADB 转发（不指定 serial 时转发全部在线设备）\n\
                         --scale N                    指针缩放，默认 1.0\n\
                         --scroll-scale N             滚轮缩放，默认 1.0\n\
                         \n\
                         热键：F8 切换本机 / Android 接管；F7 在多台 Android 设备间切换。"
                    );
                    std::process::exit(0);
                }
                other => {
                    eprintln!("忽略未知参数：{other}");
                }
            }
            i += 1;
        }
        cfg
    }
}

#[derive(Clone)]
struct TargetSpec {
    host: String,
    port: u16,
    token: Option<String>,
    label: String,
    discovery_id: Option<String>,
    cache_key: Option<String>,
}

#[derive(Clone)]
struct Discovered {
    id: String,
    name: String,
    addr: String,
    port: u16,
    mode: String,
    token_required: bool,
}

fn parse_host_port(s: &str) -> (String, u16) {
    if let Some((h, p)) = s.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return (h.to_string(), port);
        }
    }
    (s.to_string(), DEFAULT_PORT)
}

fn parse_device_spec(spec: &str, global_token: Option<&str>) -> TargetSpec {
    let parts: Vec<&str> = spec.split(':').collect();
    let host = parts.first().copied().unwrap_or("").to_string();
    let mut port = DEFAULT_PORT;
    let mut token = None;
    if parts.len() >= 2 && !parts[1].is_empty() {
        if let Ok(p) = parts[1].parse::<u16>() {
            port = p;
        } else {
            token = Some(parts[1].to_string());
        }
    }
    if parts.len() >= 3 && !parts[2].is_empty() {
        token = Some(parts[2].to_string());
    }
    let token = token.or_else(|| global_token.map(str::to_string));
    TargetSpec {
        label: format!("{host}:{port}"),
        host,
        port,
        token,
        discovery_id: None,
        cache_key: None,
    }
}

struct Cache {
    path: PathBuf,
    map: HashMap<String, String>,
}

impl Cache {
    fn load() -> Self {
        let path = cache_path();
        let mut map = HashMap::new();
        if let Ok(text) = fs::read_to_string(&path) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('\t') {
                    if !k.is_empty() && !v.is_empty() {
                        map.insert(k.to_string(), v.to_string());
                    }
                }
            }
        }
        Self { path, map }
    }

    fn get(&self, keys: &[String]) -> Option<String> {
        keys.iter().find_map(|k| self.map.get(k).cloned())
    }

    fn save(&mut self, keys: &[String], token: &str) {
        let mut changed = false;
        for key in keys {
            let key = key.replace(['\t', '\n', '\r'], "_");
            if key.is_empty() {
                continue;
            }
            if self.map.get(&key).map(String::as_str) != Some(token) {
                self.map.insert(key, token.to_string());
                changed = true;
            }
        }
        if changed {
            self.write();
        }
    }

    fn write(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut out = String::new();
        for (k, v) in &self.map {
            out.push_str(k);
            out.push('\t');
            out.push_str(v);
            out.push('\n');
        }
        let _ = fs::write(&self.path, out);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600));
        }
    }
}

fn cache_path() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("oink-kbshare").join("devices.tsv");
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config").join("oink-kbshare").join("devices.tsv")
}

fn local_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    }
}

fn subnet_broadcast(ip: Ipv4Addr) -> Ipv4Addr {
    let o = ip.octets();
    Ipv4Addr::new(o[0], o[1], o[2], 255)
}

fn subnet_unicast_targets(ip: Ipv4Addr) -> Vec<Ipv4Addr> {
    let o = ip.octets();
    (1u8..=254)
        .map(|host| Ipv4Addr::new(o[0], o[1], o[2], host))
        .filter(|target| *target != ip)
        .collect()
}

fn discover(timeout_ms: u64) -> Vec<Discovered> {
    let mut found: Vec<Discovered> = Vec::new();
    let sock = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(e) => {
            eprintln!("无法创建 UDP 发现套接字：{e}");
            return found;
        }
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(150)));
    let local = local_ipv4();
    let sweep = local.map(subnet_unicast_targets).unwrap_or_default();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_send: Option<Instant> = None;
    let msg = b"{\"t\":\"discover\"}";
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if last_send.map_or(true, |t| t.elapsed() >= Duration::from_millis(400)) {
            let _ = sock.send_to(msg, ("255.255.255.255", DISCOVERY_PORT));
            if let Some(ip) = local {
                let _ = sock.send_to(msg, (subnet_broadcast(ip), DISCOVERY_PORT));
            }
            for target in &sweep {
                let _ = sock.send_to(msg, (*target, DISCOVERY_PORT));
            }
            last_send = Some(now);
        }
        let mut buf = [0u8; 2048];
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                let Ok(v) = json::parse(text.trim()) else {
                    continue;
                };
                if v.get("t").and_then(|x| x.as_str()) != Some("oink") {
                    continue;
                }
                let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let mode = v.get("mode").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let port = v.get("port").and_then(|x| x.as_f64()).unwrap_or(DISCOVERY_PORT as f64) as u16;
                let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let id = if id.is_empty() {
                    format!("{}:{}", src.ip(), port)
                } else {
                    id
                };
                let token_required = v.get("token_required").and_then(|x| x.as_bool()).unwrap_or(true);
                let item = Discovered {
                    id: id.clone(),
                    name,
                    addr: src.ip().to_string(),
                    port,
                    mode,
                    token_required,
                };
                if let Some(existing) = found.iter_mut().find(|d| d.id == id) {
                    *existing = item;
                } else {
                    found.push(item);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => {}
        }
    }
    found
}

fn print_discovered(list: &[Discovered]) {
    if list.is_empty() {
        println!("未发现设备（请确认手机与电脑在同一局域网，并允许 UDP 47820；当前仅支持 IPv4）");
        return;
    }
    println!("发现 {} 台 Android 设备：", list.len());
    for (i, d) in list.iter().enumerate() {
        println!(
            "  {}. {}  {}:{}  模式={}  {}",
            i + 1,
            if d.name.is_empty() { "Android" } else { &d.name },
            d.addr,
            d.port,
            if d.mode.is_empty() { "未知" } else { &d.mode },
            if d.token_required { "需要令牌" } else { "免令牌" }
        );
    }
}

fn adb_devices() -> Vec<String> {
    let output = match Command::new("adb").arg("devices").output() {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            eprintln!("adb devices 失败：{}", String::from_utf8_lossy(&o.stderr).trim());
            return Vec::new();
        }
        Err(e) => {
            eprintln!("无法执行 adb：{e}");
            return Vec::new();
        }
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let serial = parts.next()?;
            let state = parts.next().unwrap_or("");
            if state == "device" {
                Some(serial.to_string())
            } else {
                None
            }
        })
        .collect()
}

struct Target {
    label: String,
    host: String,
    port: u16,
    token: Option<String>,
    mode: String,
    name: String,
    discovery_id: Option<String>,
    cache_key: Option<String>,
    stream: Option<TcpStream>,
}

impl Target {
    fn from_spec(spec: &TargetSpec) -> Self {
        Self {
            label: spec.label.clone(),
            host: spec.host.clone(),
            port: spec.port,
            token: spec.token.clone(),
            mode: String::new(),
            name: String::new(),
            discovery_id: spec.discovery_id.clone(),
            cache_key: spec.cache_key.clone(),
            stream: None,
        }
    }
}

fn connect_target(target: &mut Target, cache: &mut Cache) -> bool {
    let addr_str = format!("{}:{}", target.host, target.port);
    let addr: SocketAddr = match addr_str.to_socket_addrs().ok().and_then(|mut a| a.next()) {
        Some(a) => a,
        None => {
            eprintln!("无法解析地址：{addr_str}");
            return false;
        }
    };
    let stream = match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("连接 {addr_str} 失败：{e}");
            return false;
        }
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let hello = match &target.token {
        Some(token) => format!("{{\"t\":\"hello\",\"token\":\"{}\"}}", json_escape(token)),
        None => String::from("{\"t\":\"hello\"}"),
    };
    if let Err(e) = stream
        .try_clone()
        .and_then(|mut w| {
            w.write_all(hello.as_bytes())?;
            w.write_all(b"\n")
        })
    {
        eprintln!("发送 hello 到 {addr_str} 失败：{e}");
        return false;
    }
    let mut reply = String::new();
    let read_result = match stream.try_clone() {
        Ok(reader_stream) => {
            let mut reader = BufReader::new(reader_stream);
            reader.read_line(&mut reply)
        }
        Err(e) => Err(e),
    };
    match read_result {
        Ok(_) if reply.contains("\"ok\":true") => {}
        Ok(_) => {
            eprintln!("设备 {addr_str} 握手被拒绝：{}", reply.trim());
            return false;
        }
        Err(e) => {
            eprintln!("读取 {addr_str} 握手响应失败：{e}");
            return false;
        }
    }
    let parsed = json::parse(reply.trim()).ok();
    let name = parsed
        .as_ref()
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mode = parsed
        .as_ref()
        .and_then(|v| v.get("mode"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !name.is_empty() {
        target.name = name.clone();
        target.label = name;
    }
    if !mode.is_empty() {
        target.mode = mode;
    }
    if let Some(token) = &target.token {
        let mut keys = vec![
            format!("{}:{}", target.host, target.port),
            target.host.clone(),
        ];
        if !target.name.is_empty() {
            keys.push(target.name.clone());
        }
        if let Some(id) = &target.discovery_id {
            keys.push(id.clone());
        }
        if let Some(key) = &target.cache_key {
            keys.push(key.clone());
        }
        cache.save(&keys, token);
    }
    let mode_text = if target.mode.is_empty() {
        "未知模式"
    } else {
        &target.mode
    };
    println!(
        "已连接设备「{}」 {}:{}（{}）",
        target.label, target.host, target.port, mode_text
    );
    target.stream = Some(stream);
    true
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn phase_name(phase: GesturePhase) -> &'static str {
    match phase {
        GesturePhase::Began => "began",
        GesturePhase::Changed => "changed",
        GesturePhase::Ended => "ended",
        GesturePhase::Cancelled => "cancelled",
    }
}

fn gesture_json(gesture: &Gesture) -> Option<String> {
    match gesture {
        Gesture::DockSwipe {
            axis,
            phase,
            progress,
            velocity,
        } => {
            let axis = match axis {
                SwipeAxis::Horizontal => "horizontal",
                SwipeAxis::Vertical => "vertical",
                SwipeAxis::Pinch => "pinch",
            };
            Some(format!(
                "{{\"t\":\"gesture\",\"g\":\"swipe\",\"axis\":\"{axis}\",\"phase\":\"{}\",\"progress\":{progress:.4},\"velocity\":{velocity:.4}}}",
                phase_name(*phase)
            ))
        }
        Gesture::Magnify { phase, amount } => Some(format!(
            "{{\"t\":\"gesture\",\"g\":\"magnify\",\"phase\":\"{}\",\"amount\":{amount:.4}}}",
            phase_name(*phase)
        )),
        Gesture::Rotate { phase, degrees } => Some(format!(
            "{{\"t\":\"gesture\",\"g\":\"rotate\",\"phase\":\"{}\",\"degrees\":{degrees:.4}}}",
            phase_name(*phase)
        )),
        Gesture::SmartMagnify => Some(String::from("{\"t\":\"gesture\",\"g\":\"smart_magnify\"}")),
    }
}

struct Host {
    targets: Vec<Target>,
    active: usize,
    captured: bool,
    scale: f64,
    scroll_scale: f64,
    toggle_down: bool,
    switch_down: bool,
    cache: Cache,
}

impl Host {
    fn new(targets: Vec<Target>, scale: f64, scroll_scale: f64, cache: Cache) -> Self {
        Self {
            targets,
            active: 0,
            captured: false,
            scale,
            scroll_scale,
            toggle_down: false,
            switch_down: false,
            cache,
        }
    }

    fn active_name(&self) -> String {
        self.targets
            .get(self.active)
            .map(|t| t.label.clone())
            .unwrap_or_else(|| "无".to_string())
    }

    fn active_connected(&self) -> bool {
        self.targets
            .get(self.active)
            .map_or(false, |t| t.stream.is_some())
    }

    fn ensure_active_connected(&mut self) -> bool {
        let Some(target) = self.targets.get_mut(self.active) else {
            return false;
        };
        if target.stream.is_some() {
            return true;
        }
        connect_target(target, &mut self.cache)
    }

    fn close_active_stream(&mut self) {
        if let Some(target) = self.targets.get_mut(self.active) {
            if let Some(stream) = target.stream.take() {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    fn send_active(&mut self, line: &str) -> std::io::Result<()> {
        let Some(target) = self.targets.get_mut(self.active) else {
            return Ok(());
        };
        let Some(stream) = target.stream.as_mut() else {
            return Ok(());
        };
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\n")?;
        stream.flush()
    }

    fn send_reset(&mut self) {
        let _ = self.send_active("{\"t\":\"reset\"}");
    }

    fn send_event(&mut self, event: &InputEvent) -> std::io::Result<()> {
        match event {
            InputEvent::PointerDelta { dx, dy } => {
                if *dx == 0.0 && *dy == 0.0 {
                    return Ok(());
                }
                let line = format!(
                    "{{\"t\":\"move\",\"dx\":{:.4},\"dy\":{:.4}}}",
                    dx * self.scale,
                    dy * self.scale
                );
                self.send_active(&line)
            }
            InputEvent::Button { button, pressed } => {
                let name = match button {
                    MouseButton::Left => "left",
                    MouseButton::Right => "right",
                    MouseButton::Middle => "middle",
                    MouseButton::Back => "back",
                    MouseButton::Forward => "forward",
                    MouseButton::Other(_) => return Ok(()),
                };
                let line = format!("{{\"t\":\"button\",\"b\":\"{name}\",\"p\":{pressed}}}");
                self.send_active(&line)
            }
            InputEvent::Scroll { dx, dy, unit, .. } => {
                let factor = match unit {
                    ScrollUnit::Pixel => self.scroll_scale / 25.0,
                    ScrollUnit::Line => self.scroll_scale,
                };
                let (sx, sy) = (dx * factor, dy * factor);
                if sx == 0.0 && sy == 0.0 {
                    return Ok(());
                }
                let line = format!("{{\"t\":\"scroll\",\"dx\":{sx:.4},\"dy\":{sy:.4}}}");
                self.send_active(&line)
            }
            InputEvent::Key { code, pressed } => {
                let usage = match (code.page(), code.usage()) {
                    (KeyCode::PAGE_KEYBOARD, u) => u,
                    (KeyCode::PAGE_CONSUMER, 0xE2) => 0x7F,
                    (KeyCode::PAGE_CONSUMER, 0xE9) => 0x80,
                    (KeyCode::PAGE_CONSUMER, 0xEA) => 0x81,
                    _ => return Ok(()),
                };
                let line = format!("{{\"t\":\"key\",\"k\":{usage},\"p\":{pressed}}}");
                self.send_active(&line)
            }
            InputEvent::Gesture(gesture) => {
                let Some(line) = gesture_json(gesture) else {
                    return Ok(());
                };
                self.send_active(&line)
            }
            _ => Ok(()),
        }
    }

    fn toggle_capture(&mut self) {
        if self.captured {
            self.send_reset();
            self.captured = false;
            println!("已交还本机（{} 已释放按键/按钮）", self.active_name());
        } else if self.ensure_active_connected() {
            self.captured = true;
            println!("已接管 Android 设备「{}」", self.active_name());
        } else {
            eprintln!("无法连接到活动设备，接管未开启");
        }
    }

    fn cycle_target(&mut self) {
        let count = self.targets.len();
        if count <= 1 {
            println!("只有一个设备（{}），没有可切换的目标", self.active_name());
            return;
        }
        if self.captured {
            self.send_reset();
        }
        let old = self.active;
        let mut chosen = None;
        for step in 1..=count {
            let idx = (old + step) % count;
            let ok = self.targets[idx].stream.is_some()
                || connect_target(&mut self.targets[idx], &mut self.cache);
            if ok {
                chosen = Some(idx);
                break;
            }
        }
        if let Some(idx) = chosen {
            self.active = idx;
            println!(
                "当前设备：{}/{}「{}」{}",
                self.active + 1,
                count,
                self.active_name(),
                if self.captured { "（接管中）" } else { "" }
            );
        } else {
            eprintln!("没有其他可连接的设备，保持当前设备「{}」", self.active_name());
        }
    }

    fn handle(&mut self, captured: &CapturedEvent) -> Disposition {
        if let InputEvent::Key { code, pressed } = &captured.event {
            if code.page() == KeyCode::PAGE_KEYBOARD {
                let usage = code.usage();
                if usage == TOGGLE_USAGE {
                    if *pressed {
                        if !self.toggle_down {
                            self.toggle_down = true;
                            self.toggle_capture();
                        }
                    } else {
                        self.toggle_down = false;
                    }
                    return Disposition::Swallow;
                }
                if usage == SWITCH_USAGE {
                    if *pressed {
                        if !self.switch_down {
                            self.switch_down = true;
                            self.cycle_target();
                        }
                    } else {
                        self.switch_down = false;
                    }
                    return Disposition::Swallow;
                }
            }
        }
        if !self.captured {
            return Disposition::Pass;
        }
        if let Err(e) = self.send_event(&captured.event) {
            eprintln!("转发失败：{e}");
            self.close_active_stream();
            self.captured = false;
            println!("已交还本机（与「{}」的连接已断开）", self.active_name());
            return Disposition::Pass;
        }
        Disposition::Swallow
    }
}

fn dedup_targets(targets: Vec<TargetSpec>) -> Vec<TargetSpec> {
    let mut out: Vec<TargetSpec> = Vec::new();
    for t in targets {
        if !out.iter().any(|x| x.host == t.host && x.port == t.port) {
            out.push(t);
        }
    }
    out
}

fn main() {
    let raw = RawConfig::parse();
    let mut cache = Cache::load();

    if raw.discover_only {
        let found = discover(raw.discover_timeout_ms);
        print_discovered(&found);
        return;
    }

    let mut specs: Vec<TargetSpec> = Vec::new();
    if let Some(addr) = &raw.addr {
        let (host, port) = parse_host_port(addr);
        specs.push(TargetSpec {
            label: format!("{host}:{port}"),
            host,
            port,
            token: raw.token.clone(),
            discovery_id: None,
            cache_key: None,
        });
    }
    for spec in &raw.devices {
        specs.push(parse_device_spec(spec, raw.token.as_deref()));
    }

    if raw.adb {
        let mut serials = adb_devices();
        if let Some(want) = &raw.serial {
            serials.retain(|s| s == want);
            if serials.is_empty() {
                eprintln!("未找到在线的 adb 设备：{want}");
            }
        }
        if serials.is_empty() {
            if raw.serial.is_none() {
                eprintln!("没有在线的 adb 设备");
            }
        } else {
            for (i, serial) in serials.iter().enumerate() {
                let local_port = DEFAULT_PORT + i as u16;
                let status = Command::new("adb")
                    .args([
                        "-s",
                        serial,
                        "forward",
                        &format!("tcp:{local_port}"),
                        &format!("tcp:{DEFAULT_PORT}"),
                    ])
                    .status();
                match status {
                    Ok(s) if s.success() => {
                        let key = format!("adb:{serial}");
                        let token = raw.token.clone().or_else(|| {
                            cache.get(&[
                                key.clone(),
                                format!("127.0.0.1:{local_port}"),
                                "127.0.0.1".to_string(),
                            ])
                        });
                        if token.is_none() {
                            eprintln!(
                                "adb 设备 {serial} 没有已知令牌：首次使用请加 --token <令牌>，或指定 --device 127.0.0.1:{local_port}:<令牌>"
                            );
                        }
                        specs.push(TargetSpec {
                            label: serial.clone(),
                            host: "127.0.0.1".to_string(),
                            port: local_port,
                            token,
                            discovery_id: None,
                            cache_key: Some(key),
                        });
                    }
                    Ok(s) => eprintln!("adb forward（{serial}）失败，退出码 {s}"),
                    Err(e) => eprintln!("无法执行 adb forward（{serial}）：{e}"),
                }
            }
        }
    }

    let has_explicit = raw.addr.is_some() || !raw.devices.is_empty() || raw.adb;
    if !has_explicit {
        let found = discover(raw.discover_timeout_ms);
        if found.is_empty() {
            print_discovered(&found);
            std::process::exit(1);
        }
        print_discovered(&found);
        for d in &found {
            let keys = vec![
                d.id.clone(),
                d.name.clone(),
                format!("{}:{}", d.addr, d.port),
                d.addr.clone(),
            ];
            let token = raw.token.clone().or_else(|| cache.get(&keys));
            if d.token_required && token.is_none() {
                eprintln!(
                    "跳过 {}（{}:{}）：缺少令牌；请使用 --token <令牌> 或 --device {}:{}:<令牌>",
                    if d.name.is_empty() { "Android" } else { &d.name },
                    d.addr,
                    d.port,
                    d.addr,
                    d.port
                );
                continue;
            }
            specs.push(TargetSpec {
                label: if d.name.is_empty() {
                    format!("{}:{}", d.addr, d.port)
                } else {
                    d.name.clone()
                },
                host: d.addr.clone(),
                port: d.port,
                token,
                discovery_id: Some(d.id.clone()),
                cache_key: None,
            });
        }
    }

    let specs = dedup_targets(specs);
    if specs.is_empty() {
        eprintln!("没有可连接的 Android 设备。使用 --help 查看用法。");
        std::process::exit(1);
    }

    let mut targets: Vec<Target> = specs.iter().map(Target::from_spec).collect();
    let mut connected = 0usize;
    for target in &mut targets {
        if connect_target(target, &mut cache) {
            connected += 1;
        }
    }
    if connected == 0 {
        eprintln!("没有成功连接的设备，退出");
        std::process::exit(1);
    }

    println!();
    println!("设备列表（F7 切换，F8 接管/交还）：");
    for (i, t) in targets.iter().enumerate() {
        println!(
            "  {}. {} {}:{} 模式={} 状态={}",
            i + 1,
            t.label,
            t.host,
            t.port,
            if t.mode.is_empty() { "未知" } else { &t.mode },
            if t.stream.is_some() { "已连接" } else { "未连接" }
        );
    }
    println!();

    let host = Arc::new(Mutex::new(Host::new(
        targets,
        raw.scale,
        raw.scroll_scale,
        cache,
    )));
    let backend = match oink_input::platform_backend() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("无法创建本机输入 backend：{e}");
            std::process::exit(1);
        }
    };
    println!("权限状态：{:?}", backend.permissions());
    let handler_host = Arc::clone(&host);
    let handler: oink_input::EventHandler = Arc::new(move |captured: &CapturedEvent| {
        let mut h = handler_host.lock().unwrap_or_else(|e| e.into_inner());
        h.handle(captured)
    });
    if let Err(e) = backend.start(handler) {
        eprintln!("启动截获失败：{e}");
        std::process::exit(1);
    }
    println!("Oink Android 宿主已启动：按 F8 接管/交还，F7 切换设备，Ctrl+C 退出");
    let _keep = Arc::clone(&host);
    oink_input::run_with_main_run_loop(move || {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}
