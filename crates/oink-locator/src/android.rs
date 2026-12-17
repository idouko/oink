//! Android cursor trail renderer.
//!
//! The trail itself is rendered here to the same premultiplied BGRA cells as
//! the desktop platforms. Frames are sent to the app's transparent overlay
//! service over a localhost TCP connection instead of a native window.

use std::io::Write as _;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oink_foundation::display::DisplayInfo;

use crate::diagnostics::Health;
use crate::effect::{CellRect, cells_of};

const PORT: u16 = 47840;

pub(crate) fn available() -> bool {
    true
}

pub(crate) struct Layer {
    pub surface: usize,
    pub rect: CellRect,
    pub pixels: Vec<u32>,
}

pub(crate) struct Backend {
    displays: Vec<DisplayInfo>,
    stream: Option<TcpStream>,
    retry_at: Instant,
    frame: Vec<u8>,
}

impl Backend {
    pub(crate) fn new(_: Arc<Health>) -> Option<Self> {
        Some(Self {
            displays: Vec::new(),
            stream: None,
            retry_at: Instant::now(),
            frame: Vec::new(),
        })
    }

    pub(crate) fn set_displays(&mut self, displays: &[DisplayInfo]) {
        self.displays = displays.to_vec();
    }

    pub(crate) fn regions(&self, bounds: CellRect, cell: f64) -> Vec<(usize, CellRect)> {
        let mut out = Vec::new();
        for (index, display) in self.displays.iter().enumerate() {
            let r = bounds.intersect(&cells_of(display.bounds, cell));
            if !r.is_empty() {
                out.push((index, r));
            }
        }
        out
    }

    pub(crate) fn present(&mut self, cell: f64, layers: Vec<Layer>) {
        if layers.is_empty() {
            self.hide();
            return;
        }
        if self.connection().is_none() {
            return;
        }
        let k = cell.round().max(1.0) as u32;
        let mut frame = std::mem::take(&mut self.frame);
        frame.clear();
        frame.extend_from_slice(&(layers.len() as u32).to_be_bytes());
        // The overlay draws the cell-resolution bitmap at this scale. Doing
        // the upscale on Android's canvas keeps the frame four times smaller
        // for the usual 2px cells and avoids upscaling every pixel on the
        // node's CPU.
        frame.extend_from_slice(&k.to_be_bytes());
        for layer in &layers {
            let w = layer.rect.w;
            let h = layer.rect.h;
            let x = layer.rect.x as i32;
            let y = layer.rect.y as i32;
            frame.extend_from_slice(&x.to_be_bytes());
            frame.extend_from_slice(&y.to_be_bytes());
            frame.extend_from_slice(&w.to_be_bytes());
            frame.extend_from_slice(&h.to_be_bytes());
            // The shared rasterizer produces premultiplied 0xAARRGGBB u32
            // values. Android's ARGB_8888 Bitmap stores its bytes as R,G,B,A
            // on little-endian devices, so swap the R and B channels. The app
            // then copies the whole buffer into the Bitmap in one call instead
            // of converting one pixel at a time in Java.
            for pixel in &layer.pixels {
                let rgba = (pixel & 0xff000000)
                    | ((pixel & 0x000000ff) << 16)
                    | (pixel & 0x0000ff00)
                    | ((pixel & 0x00ff0000) >> 16);
                frame.extend_from_slice(&rgba.to_le_bytes());
            }
        }
        let Some(stream) = self.connection() else {
            self.frame = frame;
            return;
        };
        let result = write_frame(stream, &frame);
        self.frame = frame;
        if result.is_err() {
            self.stream = None;
            self.retry_at = Instant::now() + Duration::from_secs(2);
        }
    }

    pub(crate) fn hide(&mut self) {
        let Some(stream) = self.stream.as_mut() else {
            return;
        };
        let frame = 0u32.to_be_bytes();
        if write_frame(stream, &frame).is_err() {
            self.stream = None;
            self.retry_at = Instant::now() + Duration::from_secs(2);
        }
    }

    pub(crate) fn wait_frame(&mut self, frame_start: Instant) {
        let elapsed = frame_start.elapsed();
        let target = crate::DEFAULT_FRAME;
        if elapsed < target {
            std::thread::sleep(target - elapsed);
        }
    }

    fn connection(&mut self) -> Option<&mut TcpStream> {
        if self.stream.is_none() && Instant::now() >= self.retry_at {
            let addr = std::net::SocketAddr::from(([127, 0, 0, 1], PORT));
            match TcpStream::connect_timeout(&addr, Duration::from_millis(80)) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(150)));
                    self.stream = Some(stream);
                }
                Err(_) => {
                    self.retry_at = Instant::now() + Duration::from_secs(2);
                    return None;
                }
            }
        }
        self.stream.as_mut()
    }
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) -> std::io::Result<()> {
    stream.write_all(frame)?;
    stream.flush()
}
