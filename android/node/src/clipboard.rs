use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oink_clipboard::content::{self, Provider, ReaderGuard, Translator};
use oink_clipboard::model::{
    ClipId, ContentItem, Inventory, ItemId, NativeFormat, OfferId, Representation, RepresentationData,
    RepresentationId, StandardFormat, Unavailable,
};
use oink_clipboard::{
    CapturedClipboard, ChangeHandler, ClipData, ClipSnapshot, ClipboardBackend, ClipboardError, FileReader, NativeSpec,
    Sensitivity,
};
use oink_foundation::DeviceId;
use oink_foundation::clipboard::ClipPlatform;

const BRIDGE_PORT: u16 = 47822;

/// Clipboard backend that talks to the app-process `ClipboardBridge` over a
/// loopback socket. The native node is not an Android app, so the bridge owns
/// the actual `ClipboardManager` access.
#[derive(Clone)]
pub struct AndroidClipboard {
    inner: Arc<Inner>,
}

struct Inner {
    addr: SocketAddr,
    token: String,
    count: AtomicU64,
    handler: Mutex<Option<ChangeHandler>>,
    watching: AtomicBool,
}

impl AndroidClipboard {
    pub fn new(token: String) -> Self {
        Self {
            inner: Arc::new(Inner {
                addr: SocketAddr::from(([127, 0, 0, 1], BRIDGE_PORT)),
                token,
                count: AtomicU64::new(0),
                handler: Mutex::new(None),
                watching: AtomicBool::new(false),
            }),
        }
    }

    fn request(&self, line: &str) -> Result<Vec<String>, ClipboardError> {
        let mut stream = TcpStream::connect_timeout(&self.inner.addr, Duration::from_millis(500))
            .map_err(|error| ClipboardError::Platform(format!("clipboard bridge connect: {error}")))?;
        stream.set_nodelay(true).ok();
        let _ = stream.set_read_timeout(Some(Duration::from_millis(3000)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));
        writeln!(stream, "token {}", self.inner.token)
            .map_err(|error| ClipboardError::Platform(format!("clipboard bridge auth: {error}")))?;
        stream.flush().ok();

        let mut reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|error| ClipboardError::Platform(error.to_string()))?,
        );
        let mut auth = String::new();
        reader
            .read_line(&mut auth)
            .map_err(|error| ClipboardError::Platform(format!("clipboard bridge auth read: {error}")))?;
        if auth.trim() != "ok" {
            return Err(ClipboardError::Platform("clipboard bridge rejected token".into()));
        }
        writeln!(stream, "{line}").map_err(|error| ClipboardError::Platform(error.to_string()))?;
        stream.flush().ok();

        let mut lines = Vec::new();
        loop {
            let mut response = String::new();
            match reader.read_line(&mut response) {
                Ok(0) => break,
                Ok(_) => {
                    let response = response.trim().to_string();
                    if response == "end" {
                        break;
                    }
                    if let Some(error) = response.strip_prefix("err ") {
                        return Err(ClipboardError::Platform(error.to_string()));
                    }
                    lines.push(response);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::TimedOut => {
                    break;
                }
                Err(error) => return Err(ClipboardError::Platform(error.to_string())),
            }
        }
        Ok(lines)
    }

    fn parse_count(lines: &[String]) -> Option<u64> {
        lines
            .iter()
            .find_map(|line| line.strip_prefix("count ").and_then(|value| value.parse().ok()))
    }

    fn read_snapshot(&self) -> Result<ClipSnapshot, ClipboardError> {
        let lines = self.request("get")?;
        let count = Self::parse_count(&lines).unwrap_or_else(|| self.inner.count.load(Ordering::Relaxed));
        self.inner.count.store(count, Ordering::Relaxed);
        let mut items = Vec::new();
        for line in &lines {
            if let Some(encoded) = line.strip_prefix("text ") {
                let bytes = STANDARD
                    .decode(encoded)
                    .map_err(|error| ClipboardError::Platform(format!("clipboard text decode: {error}")))?;
                let text = String::from_utf8(bytes)
                    .map_err(|_| ClipboardError::Platform("clipboard text is not UTF-8".into()))?;
                items.push(ClipData::Text(text));
            } else if let Some(encoded) = line.strip_prefix("png ") {
                let bytes = STANDARD
                    .decode(encoded)
                    .map_err(|error| ClipboardError::Platform(format!("clipboard png decode: {error}")))?;
                items.push(ClipData::Png(bytes));
            }
        }
        Ok(ClipSnapshot {
            items,
            sensitivity: Sensitivity::Normal,
            change_count: count,
        })
    }

    fn set_text(&self, text: &str) -> Result<u64, ClipboardError> {
        let encoded = STANDARD.encode(text.as_bytes());
        let lines = self.request(&format!("set {encoded}"))?;
        let count = Self::parse_count(&lines)
            .ok_or_else(|| ClipboardError::Platform("clipboard bridge returned no count".into()))?;
        self.inner.count.store(count, Ordering::Relaxed);
        Ok(count)
    }

    fn snapshot_bytes(snapshot: &ClipSnapshot) -> (Vec<(NativeFormat, StandardFormat, Vec<u8>)>, u64) {
        let mut captures = Vec::new();
        for item in &snapshot.items {
            match item {
                ClipData::Text(text) => captures.push((
                    NativeFormat::Unknown("android:text".into()),
                    StandardFormat::Text,
                    text.as_bytes().to_vec(),
                )),
                ClipData::Png(bytes) => captures.push((
                    NativeFormat::Unknown("android:png".into()),
                    StandardFormat::Png,
                    bytes.clone(),
                )),
                _ => {}
            }
        }
        (captures, snapshot.change_count)
    }

    fn captured(&self, snapshot: ClipSnapshot) -> CapturedClipboard {
        let (captures, count) = Self::snapshot_bytes(&snapshot);
        if captures.is_empty() {
            return CapturedClipboard {
                snapshot,
                content: None,
            };
        }
        let mut representations = Vec::new();
        for (index, (format, standard, bytes)) in captures.into_iter().enumerate() {
            representations.push(Representation {
                id: RepresentationId((index + 1) as u32),
                format,
                medium: oink_clipboard::model::Medium::Bytes,
                aspect: 1,
                index: -1,
                standard: Some(standard),
                data: RepresentationData::Inline(bytes),
            });
        }
        let inventory = Inventory {
            id: OfferId {
                clip: ClipId {
                    origin: DeviceId([0; 32]),
                    seq: count,
                },
                generation: count,
            },
            platform: ClipPlatform::Unknown,
            items: vec![ContentItem {
                id: ItemId(1),
                virtual_files: false,
                file: None,
                representations,
            }],
            roots: Vec::new(),
        };
        let content: Arc<dyn Provider> = Arc::new(AndroidProvider {
            inventory: inventory.clone(),
        });
        CapturedClipboard {
            snapshot,
            content: Some(content),
        }
    }
}

struct AndroidProvider {
    inventory: Inventory,
}

impl Provider for AndroidProvider {
    fn inventory(&self) -> Inventory {
        self.inventory.clone()
    }

    fn open(&self, representation: RepresentationId) -> io::Result<FileReader> {
        let rep = self
            .inventory
            .items
            .iter()
            .flat_map(|item| &item.representations)
            .find(|rep| rep.id == representation)
            .ok_or_else(|| content::unavailable(Unavailable::NoSuchItem))?;
        match &rep.data {
            RepresentationData::Inline(bytes) => Ok(Box::new(io::Cursor::new(bytes.clone())) as FileReader),
            RepresentationData::Unavailable(reason) => Err(content::unavailable(*reason)),
            _ => Err(content::unavailable(Unavailable::NoSuchItem)),
        }
    }

    fn translator(&self) -> Arc<dyn Translator> {
        Arc::new(AndroidTranslator)
    }
}

struct AndroidTranslator;

impl Translator for AndroidTranslator {
    fn standard(&self, representation: &Representation, bytes: &[u8]) -> io::Result<Vec<ClipData>> {
        content::decode_standard(representation, bytes)
    }
}

impl ClipboardBackend for AndroidClipboard {
    fn change_count(&self) -> u64 {
        match self.request("count").and_then(|lines| {
            Self::parse_count(&lines)
                .ok_or_else(|| ClipboardError::Platform("clipboard bridge returned no count".into()))
        }) {
            Ok(count) => {
                self.inner.count.store(count, Ordering::Relaxed);
                count
            }
            Err(_) => self.inner.count.load(Ordering::Relaxed),
        }
    }

    fn read(&self) -> Result<ClipSnapshot, ClipboardError> {
        self.read_snapshot()
    }

    fn capture(&self, _data: &std::path::Path) -> Result<CapturedClipboard, ClipboardError> {
        let snapshot = self.read_snapshot()?;
        Ok(self.captured(snapshot))
    }

    fn write_native_guarded(&self, spec: NativeSpec, _guard: ReaderGuard) -> Result<u64, ClipboardError> {
        let text = self.text_from_spec(&spec)?;
        self.set_text(&text)
    }

    fn write_native_cancellable(
        &self,
        spec: NativeSpec,
        guard: ReaderGuard,
        current: ReaderGuard,
    ) -> Result<u64, ClipboardError> {
        current().map_err(|_| ClipboardError::Busy)?;
        let text = self.text_from_spec(&spec)?;
        guard().map_err(|_| ClipboardError::Busy)?;
        self.set_text(&text)
    }

    fn write(&self, items: &[ClipData], _sensitivity: Sensitivity) -> Result<u64, ClipboardError> {
        let text = items
            .iter()
            .find_map(|item| match item {
                ClipData::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .ok_or(ClipboardError::Unsupported)?;
        self.set_text(text)
    }

    fn watch(&self, on_change: ChangeHandler) -> Result<(), ClipboardError> {
        {
            let mut handler = self
                .inner
                .handler
                .lock()
                .map_err(|_| ClipboardError::Platform("clipboard handler lock poisoned".into()))?;
            *handler = Some(on_change);
        }
        if self.inner.watching.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let backend = self.clone();
        std::thread::Builder::new()
            .name("oink-android-clipboard".into())
            .spawn(move || {
                let mut last = backend.change_count();
                loop {
                    std::thread::sleep(Duration::from_millis(120));
                    let count = backend.change_count();
                    if count == last {
                        continue;
                    }
                    last = count;
                    let handler = backend.inner.handler.lock().ok().and_then(|handler| handler.clone());
                    if let Some(handler) = handler {
                        handler();
                    }
                }
            })
            .map_err(|error| ClipboardError::Platform(error.to_string()))?;
        Ok(())
    }
}

impl AndroidClipboard {
    fn text_from_spec(&self, spec: &NativeSpec) -> Result<String, ClipboardError> {
        for item in &spec.inventory.items {
            for rep in &item.representations {
                if rep.standard != Some(StandardFormat::Text) || matches!(rep.data, RepresentationData::Unavailable(_))
                {
                    continue;
                }
                let mut reader = spec
                    .contents
                    .open(rep.id)
                    .map_err(|error| ClipboardError::Platform(error.to_string()))?;
                let mut bytes = Vec::new();
                reader
                    .read_to_end(&mut bytes)
                    .map_err(|error| ClipboardError::Platform(error.to_string()))?;
                return String::from_utf8(bytes)
                    .map_err(|_| ClipboardError::Platform("clipboard text is not UTF-8".into()));
            }
        }
        Err(ClipboardError::Unsupported)
    }
}
