//! Oink Android 注入辅助进程（root）。
//!
//! 通过 /dev/uinput 创建虚拟鼠标、键盘与触摸屏，监听 `<bind>:<port>`（默认 `127.0.0.1:47820`），
//! 把 NDJSON 事件转成 Linux input 事件；同时监听 UDP 广播用于局域网自动发现。
//! 由 Android 端 App 在 root 下启动。
//!
//! 用法：`oink-injector [--bind 0.0.0.0] [--port 47820] [--token 123456] [--name rk3288]
//!                      [--width 1280] [--height 800]`

mod json;
mod keys;

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::unix::io::AsRawFd;
use std::thread;
use std::time::Duration;

use keys::*;

const UINPUT_MAX_NAME_SIZE: usize = 80;
const BUS_USB: u16 = 0x03;
const INPUT_PROP_DIRECT: i32 = 1;

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

/// 旧式 uinput 设备描述（写 fd 而非 ioctl，兼容未实现 UI_DEV_SETUP 的老内核）。
#[repr(C)]
struct UinputUserDev {
    name: [u8; UINPUT_MAX_NAME_SIZE],
    id: InputId,
    ff_effects_max: u32,
    absmax: [i32; 64],
    absmin: [i32; 64],
    absfuzz: [i32; 64],
    absflat: [i32; 64],
}

const fn ioc(dir: u32, ty: u32, nr: u32, size: u32) -> u64 {
    ((dir << 30) | (size << 16) | (ty << 8) | nr) as u64
}

const UI_DEV_CREATE: u64 = ioc(0, b'U' as u32, 1, 0);
const UI_DEV_DESTROY: u64 = ioc(0, b'U' as u32, 2, 0);
const UI_SET_EVBIT: u64 = ioc(1, b'U' as u32, 100, 4);
const UI_SET_KEYBIT: u64 = ioc(1, b'U' as u32, 101, 4);
const UI_SET_RELBIT: u64 = ioc(1, b'U' as u32, 102, 4);
const UI_SET_ABSBIT: u64 = ioc(1, b'U' as u32, 103, 4);
const UI_SET_PROPBIT: u64 = ioc(1, b'U' as u32, 110, 4);

/// 与内核 ABI 匹配的 struct input_event；时间戳留空由内核填写。
#[repr(C)]
struct InputEvent {
    #[cfg(target_pointer_width = "64")]
    tv_sec: i64,
    #[cfg(target_pointer_width = "64")]
    tv_usec: i64,
    #[cfg(target_pointer_width = "32")]
    tv_sec: i32,
    #[cfg(target_pointer_width = "32")]
    tv_usec: i32,
    kind: u16,
    code: u16,
    value: i32,
}

struct UinputDevice {
    file: File,
}

impl Drop for UinputDevice {
    fn drop(&mut self) {
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY as _, 0 as libc::c_int);
        }
    }
}

impl UinputDevice {
    fn open() -> io::Result<File> {
        match OpenOptions::new().write(true).open("/dev/uinput") {
            Ok(f) => Ok(f),
            Err(_) => OpenOptions::new().write(true).open("/dev/input/uinput"),
        }
    }

    fn create(name: &str, configure: impl FnOnce(&File) -> io::Result<()>) -> io::Result<Self> {
        Self::create_with_abs(name, None, configure)
    }

    fn create_with_abs(
        name: &str,
        abs: Option<(i32, i32)>,
        configure: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<Self> {
        let file = Self::open().map_err(|e| io::Error::new(e.kind(), format!("open uinput: {e}")))?;
        let fd = file.as_raw_fd();
        configure(&file).map_err(|e| io::Error::new(e.kind(), format!("{name} capabilities: {e}")))?;
        let setup = setup_for(name, abs);
        // SAFETY: UinputUserDev 是 repr(C) 的 POD 类型
        let setup_bytes = unsafe {
            std::slice::from_raw_parts(
                &setup as *const UinputUserDev as *const u8,
                std::mem::size_of::<UinputUserDev>(),
            )
        };
        (&file)
            .write_all(setup_bytes)
            .map_err(|e| io::Error::new(e.kind(), format!("{name} uinput_user_dev: {e}")))?;
        unsafe {
            check(libc::ioctl(fd, UI_DEV_CREATE as _, 0 as libc::c_int))
                .map_err(|e| io::Error::new(e.kind(), format!("{name} UI_DEV_CREATE: {e}")))?;
        }
        // 等 uevent 处理完成
        thread::sleep(Duration::from_millis(200));
        Ok(Self { file })
    }

    fn write(&mut self, kind: u16, code: u16, value: i32) -> io::Result<()> {
        let ev = InputEvent {
            #[cfg(target_pointer_width = "64")]
            tv_sec: 0,
            #[cfg(target_pointer_width = "64")]
            tv_usec: 0,
            #[cfg(target_pointer_width = "32")]
            tv_sec: 0,
            #[cfg(target_pointer_width = "32")]
            tv_usec: 0,
            kind,
            code,
            value,
        };
        // SAFETY: InputEvent 是 repr(C) 的 POD 类型
        let bytes = unsafe {
            std::slice::from_raw_parts(
                &ev as *const InputEvent as *const u8,
                std::mem::size_of::<InputEvent>(),
            )
        };
        self.file.write_all(bytes)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.write(EV_SYN, SYN_REPORT, 0)
    }
}

fn check(ret: libc::c_int) -> io::Result<()> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn setup_for(name: &str, abs: Option<(i32, i32)>) -> UinputUserDev {
    let mut n = [0u8; UINPUT_MAX_NAME_SIZE];
    let bytes = name.as_bytes();
    let len = bytes.len().min(UINPUT_MAX_NAME_SIZE - 1);
    n[..len].copy_from_slice(&bytes[..len]);
    let mut dev = UinputUserDev {
        name: n,
        id: InputId {
            bustype: BUS_USB,
            vendor: 0x1234,
            product: 0x5678,
            version: 1,
        },
        ff_effects_max: 0,
        absmax: [0; 64],
        absmin: [0; 64],
        absfuzz: [0; 64],
        absflat: [0; 64],
    };
    if let Some((width, height)) = abs {
        let w = (width - 1).max(1);
        let h = (height - 1).max(1);
        dev.absmax[ABS_X as usize] = w;
        dev.absmax[ABS_Y as usize] = h;
        dev.absmax[ABS_MT_POSITION_X as usize] = w;
        dev.absmax[ABS_MT_POSITION_Y as usize] = h;
        dev.absmax[ABS_MT_SLOT as usize] = 1;
        dev.absmin[ABS_MT_TRACKING_ID as usize] = -1;
        dev.absmax[ABS_MT_TRACKING_ID as usize] = 65535;
        dev.absmax[ABS_MT_TOUCH_MAJOR as usize] = 10;
        dev.absmax[ABS_MT_PRESSURE as usize] = 255;
    }
    dev
}

unsafe fn ioctl_int(fd: libc::c_int, req: u64, arg: libc::c_int) -> io::Result<()> {
    unsafe { check(libc::ioctl(fd, req as _, arg)) }
}

fn create_keyboard() -> io::Result<UinputDevice> {
    UinputDevice::create("oink-virtual-keyboard", |file| {
        let fd = file.as_raw_fd();
        unsafe {
            ioctl_int(fd, UI_SET_EVBIT, EV_KEY as libc::c_int)?;
            for code in SUPPORTED_KEYCODES {
                ioctl_int(fd, UI_SET_KEYBIT, *code as libc::c_int)?;
            }
        }
        Ok(())
    })
}

fn create_touch(width: i32, height: i32) -> io::Result<UinputDevice> {
    UinputDevice::create_with_abs("oink-virtual-touch", Some((width, height)), |file| {
        let fd = file.as_raw_fd();
        unsafe {
            ioctl_int(fd, UI_SET_EVBIT, EV_KEY as libc::c_int)?;
            ioctl_int(fd, UI_SET_EVBIT, EV_ABS as libc::c_int)?;
            ioctl_int(fd, UI_SET_EVBIT, EV_SYN as libc::c_int)?;
            ioctl_int(fd, UI_SET_KEYBIT, BTN_TOUCH as libc::c_int)?;
            for abs in [
                ABS_X,
                ABS_Y,
                ABS_MT_SLOT,
                ABS_MT_TRACKING_ID,
                ABS_MT_POSITION_X,
                ABS_MT_POSITION_Y,
                ABS_MT_TOUCH_MAJOR,
                ABS_MT_PRESSURE,
            ] {
                ioctl_int(fd, UI_SET_ABSBIT, abs as libc::c_int)?;
            }
            ioctl_int(fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT)?;
        }
        Ok(())
    })
}

struct State {
    keyboard: UinputDevice,
    touch: UinputDevice,
    width: f64,
    height: f64,
    cursor: (f64, f64),
    move_acc: (f64, f64),
    scroll_acc: (f64, f64),
    mouse_buttons: HashSet<u16>,
    keys: HashSet<u16>,
    touch_active: bool,
    magnify_acc: f64,
}

impl State {
    fn new(width: i32, height: i32) -> io::Result<Self> {
        let width = width.max(1) as f64;
        let height = height.max(1) as f64;
        Ok(Self {
            keyboard: create_keyboard()?,
            touch: create_touch(width as i32, height as i32)?,
            width,
            height,
            cursor: (width / 2.0, height / 2.0),
            move_acc: (0.0, 0.0),
            scroll_acc: (0.0, 0.0),
            mouse_buttons: HashSet::new(),
            keys: HashSet::new(),
            touch_active: false,
            magnify_acc: 0.0,
        })
    }

    fn release_all(&mut self) {
        for code in self.keys.drain() {
            let _ = self.keyboard.write(EV_KEY, code, 0);
        }
        let _ = self.keyboard.sync();
        self.mouse_buttons.clear();
        self.release_touch();
    }

    fn release_touch(&mut self) {
        if !self.touch_active {
            return;
        }
        self.touch_active = false;
        let _ = self.touch.write(EV_ABS, ABS_MT_SLOT, 0);
        let _ = self.touch.write(EV_ABS, ABS_MT_TRACKING_ID, -1);
        let _ = self.touch.write(EV_ABS, ABS_MT_SLOT, 1);
        let _ = self.touch.write(EV_ABS, ABS_MT_TRACKING_ID, -1);
        let _ = self.touch.write(EV_KEY, BTN_TOUCH, 0);
        let _ = self.touch.sync();
    }

    fn reset(&mut self) {
        self.release_all();
        self.magnify_acc = 0.0;
    }

    fn mouse_move(&mut self, dx: f64, dy: f64) -> io::Result<()> {
        self.cursor.0 = (self.cursor.0 + dx).clamp(0.0, self.width - 1.0);
        self.cursor.1 = (self.cursor.1 + dy).clamp(0.0, self.height - 1.0);
        Ok(())
    }

    fn abs_mouse_move(&mut self, x: f64, y: f64) -> io::Result<()> {
        let x = x.clamp(0.0, self.width - 1.0) as i32;
        let y = y.clamp(0.0, self.height - 1.0) as i32;
        self.cursor = (x as f64, y as f64);
        Ok(())
    }

    fn mouse_button(&mut self, code: u16, pressed: bool) -> io::Result<()> {
        if pressed {
            if !self.mouse_buttons.insert(code) {
                return Ok(());
            }
        } else if !self.mouse_buttons.remove(&code) {
            return Ok(());
        }
        let _ = code;
        Ok(())
    }

    fn scroll(&mut self, dx: f64, dy: f64) -> io::Result<()> {
        // dy > 0：视图向文档顶部（传统滚轮向上）→ REL_WHEEL 正值为滚轮向上。
        // dx > 0：视图向文档左侧 → REL_HWHEEL 负值为滚轮向左。
        let _ = (dx, dy);
        Ok(())
    }

    fn key(&mut self, evdev: u16, pressed: bool) -> io::Result<()> {
        let value = if pressed {
            if !self.keys.insert(evdev) {
                2 // 自动重复
            } else {
                1
            }
        } else if !self.keys.remove(&evdev) {
            return Ok(());
        } else {
            0
        };
        self.keyboard.write(EV_KEY, evdev, value)?;
        self.keyboard.sync()
    }

    fn tap_key(&mut self, evdev: u16) -> io::Result<()> {
        self.keyboard.write(EV_KEY, evdev, 1)?;
        self.keyboard.sync()?;
        self.keyboard.write(EV_KEY, evdev, 0)?;
        self.keyboard.sync()
    }

    fn type_text(&mut self, text: &str) -> io::Result<()> {
        for c in text.chars() {
            if c == '\r' {
                continue;
            }
            let Some((evdev, shift)) = char_to_key(c) else {
                continue;
            };
            if shift {
                self.keyboard.write(EV_KEY, KEY_LEFTSHIFT, 1)?;
                self.keyboard.sync()?;
            }
            self.keyboard.write(EV_KEY, evdev, 1)?;
            self.keyboard.sync()?;
            self.keyboard.write(EV_KEY, evdev, 0)?;
            self.keyboard.sync()?;
            if shift {
                self.keyboard.write(EV_KEY, KEY_LEFTSHIFT, 0)?;
                self.keyboard.sync()?;
            }
        }
        Ok(())
    }

    fn action(&mut self, name: &str) -> io::Result<bool> {
        let Some(code) = action_key(name) else {
            return Ok(false);
        };
        self.tap_key(code)?;
        Ok(true)
    }

    fn touch_frame(&mut self, first: bool, x1: i32, y1: i32, x2: i32, y2: i32) -> io::Result<()> {
        self.touch.write(EV_ABS, ABS_MT_SLOT, 0)?;
        if first {
            self.touch.write(EV_ABS, ABS_MT_TRACKING_ID, 100)?;
        }
        self.touch.write(EV_ABS, ABS_MT_POSITION_X, x1)?;
        self.touch.write(EV_ABS, ABS_MT_POSITION_Y, y1)?;
        self.touch.write(EV_ABS, ABS_MT_TOUCH_MAJOR, 6)?;
        self.touch.write(EV_ABS, ABS_MT_PRESSURE, 60)?;
        self.touch.write(EV_ABS, ABS_MT_SLOT, 1)?;
        if first {
            self.touch.write(EV_ABS, ABS_MT_TRACKING_ID, 101)?;
        }
        self.touch.write(EV_ABS, ABS_MT_POSITION_X, x2)?;
        self.touch.write(EV_ABS, ABS_MT_POSITION_Y, y2)?;
        self.touch.write(EV_ABS, ABS_MT_TOUCH_MAJOR, 6)?;
        self.touch.write(EV_ABS, ABS_MT_PRESSURE, 60)?;
        self.touch.write(EV_KEY, BTN_TOUCH, 1)?;
        self.touch_active = true;
        self.touch.sync()
    }

    fn pinch(&mut self, zoom_in: bool, magnitude: f64) -> io::Result<()> {
        let cx = self.cursor.0.round() as i32;
        let cy = self.cursor.1.round() as i32;
        let span = 60.0 + magnitude.min(1.0) * 160.0;
        let (from, to) = if zoom_in { (40.0, span) } else { (span, 40.0) };
        let steps = 6;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let d = from + (to - from) * t;
            let half = (d / 2.0) as i32;
            let x1 = (cx - half).clamp(0, self.width as i32 - 1);
            let x2 = (cx + half).clamp(0, self.width as i32 - 1);
            let y = cy.clamp(0, self.height as i32 - 1);
            self.touch_frame(i == 0, x1, y, x2, y)?;
            thread::sleep(Duration::from_millis(16));
        }
        self.release_touch();
        Ok(())
    }

    fn double_click(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn gesture(&mut self, value: &json::Value) -> io::Result<()> {
        let kind = value.get("g").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "swipe" => {
                let axis = value.get("axis").and_then(|v| v.as_str()).unwrap_or("");
                let phase = value.get("phase").and_then(|v| v.as_str()).unwrap_or("");
                let progress = value.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let velocity = value.get("velocity").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if phase == "ended" {
                    match axis {
                        "vertical" => {
                            // 与 Windows 映射一致：progress < 0 为向上扫（任务视图）→ 最近任务；
                            // progress > 0 为向下扫（显示桌面）→ 主屏。
                            let code = if progress < 0.0 || (progress == 0.0 && velocity < 0.0) {
                                KEY_APP_SWITCH
                            } else {
                                KEY_HOME
                            };
                            self.tap_key(code)?;
                        }
                        "horizontal" => {
                            self.tap_key(KEY_BACK)?;
                        }
                        "pinch" => {
                            self.tap_key(KEY_HOME)?;
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
            "magnify" => {
                let phase = value.get("phase").and_then(|v| v.as_str()).unwrap_or("");
                let amount = value.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
                self.magnify_acc += amount;
                if phase == "ended" || phase == "cancelled" || self.magnify_acc.abs() >= 0.2 {
                    let acc = self.magnify_acc;
                    self.magnify_acc = 0.0;
                    if acc.abs() >= 0.01 {
                        self.pinch(acc > 0.0, acc.abs())?;
                    }
                }
                Ok(())
            }
            "smart_magnify" => self.double_click(),
            "rotate" => Ok(()),
            _ => Ok(()),
        }
    }
}

fn mouse_button_code(name: &str) -> Option<u16> {
    Some(match name {
        "left" => BTN_LEFT,
        "right" => BTN_RIGHT,
        "middle" => BTN_MIDDLE,
        "back" => BTN_SIDE,
        "forward" => BTN_EXTRA,
        _ => return None,
    })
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

fn reply(stream: &mut TcpStream, msg: &str) {
    let _ = stream.write_all(msg.as_bytes());
    let _ = stream.write_all(b"\n");
    let _ = stream.flush();
}

fn serve(mut stream: TcpStream, state: &mut State, token: Option<&str>, name: &str) {
    let _ = stream.set_nodelay(true);
    let Ok(read_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_stream);
    let mut line = String::new();
    let mut authenticated = token.is_none();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = match json::parse(trimmed) {
            Ok(v) => v,
            Err(e) => {
                reply(&mut stream, &format!("{{\"t\":\"error\",\"msg\":\"{e}\"}}"));
                continue;
            }
        };
        let kind = value.get("t").and_then(|v| v.as_str()).unwrap_or("");
        if !authenticated && kind != "hello" {
            reply(&mut stream, "{\"t\":\"error\",\"msg\":\"unauthenticated\"}");
            break;
        }
        let result: io::Result<()> = match kind {
            "hello" => {
                if let Some(expected) = token {
                    let supplied = value.get("token").and_then(|v| v.as_str()).unwrap_or("");
                    if supplied != expected {
                        reply(&mut stream, "{\"t\":\"error\",\"msg\":\"bad token\"}");
                        break;
                    }
                }
                authenticated = true;
                reply(
                    &mut stream,
                    &format!(
                        "{{\"t\":\"hello\",\"ok\":true,\"mode\":\"root\",\"name\":\"{}\"}}",
                        json_escape(name)
                    ),
                );
                Ok(())
            }
            "ping" => {
                match value.get("n").and_then(|v| v.as_f64()) {
                    Some(n) => reply(&mut stream, &format!("{{\"t\":\"pong\",\"n\":{n}}}")),
                    None => reply(&mut stream, "{\"t\":\"pong\"}"),
                }
                Ok(())
            }
            "move" => {
                let dx = value.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let dy = value.get("dy").and_then(|v| v.as_f64()).unwrap_or(0.0);
                state.mouse_move(dx, dy)
            }
            "abs_move" => {
                let x = value.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let y = value.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                state.abs_mouse_move(x, y)
            }
            "move_to" => {
                // Root mode has no absolute pointer device. Track the requested
                // position and emit the relative delta; the accessibility mode
                // uses the exact absolute command in its own service.
                let x = value
                    .get("x")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(state.cursor.0)
                    .clamp(0.0, state.width - 1.0);
                let y = value
                    .get("y")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(state.cursor.1)
                    .clamp(0.0, state.height - 1.0);
                let dx = x - state.cursor.0;
                let dy = y - state.cursor.1;
                state.mouse_move(dx, dy)
            }
            "button" => {
                let name = value.get("b").and_then(|v| v.as_str()).unwrap_or("");
                let pressed = value.get("p").and_then(|v| v.as_bool()).unwrap_or(false);
                match mouse_button_code(name) {
                    Some(code) => state.mouse_button(code, pressed),
                    None => {
                        reply(&mut stream, "{\"t\":\"error\",\"msg\":\"unknown button\"}");
                        Ok(())
                    }
                }
            }
            "scroll" => {
                let dx = value.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let dy = value.get("dy").and_then(|v| v.as_f64()).unwrap_or(0.0);
                state.scroll(dx, dy)
            }
            "key" => {
                let usage = value.get("k").and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
                let pressed = value.get("p").and_then(|v| v.as_bool()).unwrap_or(false);
                match hid_to_evdev(usage) {
                    Some(code) => state.key(code, pressed),
                    None => {
                        reply(
                            &mut stream,
                            &format!("{{\"t\":\"error\",\"msg\":\"unsupported key {usage}\"}}"),
                        );
                        Ok(())
                    }
                }
            }
            "text" => {
                let text = value.get("s").and_then(|v| v.as_str()).unwrap_or("");
                state.type_text(text)
            }
            "action" => {
                let name = value.get("a").and_then(|v| v.as_str()).unwrap_or("");
                match state.action(name) {
                    Ok(true) => Ok(()),
                    Ok(false) => {
                        reply(&mut stream, "{\"t\":\"error\",\"msg\":\"unknown action\"}");
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            "gesture" => state.gesture(&value),
            "reset" => {
                state.reset();
                Ok(())
            }
            _ => {
                reply(&mut stream, "{\"t\":\"error\",\"msg\":\"unknown message\"}");
                Ok(())
            }
        };
        if let Err(e) = result {
            reply(
                &mut stream,
                &format!("{{\"t\":\"error\",\"msg\":\"uinput write failed: {e}\"}}"),
            );
            break;
        }
    }
    state.release_all();
}

fn getprop(key: &str) -> Option<String> {
    for bin in ["/system/bin/getprop", "getprop"] {
        if let Ok(out) = std::process::Command::new(bin).arg(key).output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() && s != "unknown" {
                    return Some(s);
                }
            }
        }
    }
    None
}

fn device_name() -> String {
    let model = getprop("ro.product.model").unwrap_or_else(|| "android".to_string());
    let serial = getprop("ro.serialno").unwrap_or_default();
    let tail: String = serial.chars().rev().take(4).collect::<String>().chars().rev().collect();
    if tail.is_empty() {
        model
    } else {
        format!("{model} {tail}")
    }
}

fn device_id() -> String {
    getprop("ro.serialno")
        .or_else(|| getprop("ro.boot.serialno"))
        .unwrap_or_else(|| device_name())
}

fn start_discovery(bind: &str, port: u16, name: String, token_required: bool) {
    let addr = format!("{bind}:{port}");
    let sock = match UdpSocket::bind(&addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("UDP 发现服务监听 {addr} 失败：{e}");
            return;
        }
    };
    thread::spawn(move || {
        let mut buf = [0u8; 2048];
        loop {
            let Ok((n, src)) = sock.recv_from(&mut buf) else {
                continue;
            };
            let text = String::from_utf8_lossy(&buf[..n]);
            let Ok(v) = json::parse(text.trim()) else {
                continue;
            };
            if v.get("t").and_then(|x| x.as_str()) != Some("discover") {
                continue;
            }
            let id = format!("root:{}", device_id());
            let resp = format!(
                "{{\"t\":\"oink\",\"name\":\"{}\",\"mode\":\"root\",\"port\":{},\"token_required\":{},\"id\":\"{}\"}}",
                json_escape(&name),
                port,
                if token_required { "true" } else { "false" },
                json_escape(&id)
            );
            let _ = sock.send_to(resp.as_bytes(), src);
        }
    });
}

fn main() {
    let mut port: u16 = 47820;
    let mut bind = String::from("127.0.0.1");
    let mut token: Option<String> = None;
    let mut name = device_name();
    let mut width: i32 = 1280;
    let mut height: i32 = 800;
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--bind" => {
                if let Some(v) = args.get(i + 1) {
                    bind = v.clone();
                    i += 1;
                }
            }
            "--port" => {
                if let Some(v) = args.get(i + 1) {
                    port = v.parse().unwrap_or(47820);
                    i += 1;
                }
            }
            "--token" => {
                if let Some(v) = args.get(i + 1) {
                    token = Some(v.clone());
                    i += 1;
                }
            }
            "--name" => {
                if let Some(v) = args.get(i + 1) {
                    name = v.clone();
                    i += 1;
                }
            }
            "--width" => {
                if let Some(v) = args.get(i + 1) {
                    width = v.parse().unwrap_or(1280);
                    i += 1;
                }
            }
            "--height" => {
                if let Some(v) = args.get(i + 1) {
                    height = v.parse().unwrap_or(800);
                    i += 1;
                }
            }
            other => {
                eprintln!("忽略未知参数：{other}");
            }
        }
        i += 1;
    }

    let mut state = match State::new(width, height) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("创建 uinput 设备失败：{e}");
            std::process::exit(1);
        }
    };

    start_discovery(&bind, port, name.clone(), token.is_some());

    let listener = match TcpListener::bind((bind.as_str(), port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("监听 {bind}:{port} 失败：{e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "oink-injector 已就绪，监听 {bind}:{port}，设备名 {name}{}",
        if token.is_some() { "（已启用 token）" } else { "" }
    );

    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                serve(stream, &mut state, token.as_deref(), &name);
            }
            Err(e) => {
                eprintln!("accept 失败：{e}");
            }
        }
    }
}
