//! Android layout-projection renderer.
//!
//! The desktop platforms draw projection frames into native windows. Android
//! has no native window API here, so frames are sent to the app's transparent
//! overlay service over localhost TCP. The service owns the Android window and
//! only uploads the pixels; all annotation geometry is rendered in this crate.

use std::io::Write as _;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oink_foundation::Rect;

use crate::diagnostics::Health;

use super::Frame;

const PORT: u16 = 47842;

pub(super) struct Backend {
    stream: Option<TcpStream>,
    retry_at: Instant,
    frame: Vec<u8>,
}

impl Backend {
    pub(super) fn new(_: Arc<Health>) -> Option<Self> {
        Some(Self {
            stream: None,
            retry_at: Instant::now(),
            frame: Vec::new(),
        })
    }

    pub(super) fn present(&mut self, frames: Vec<Frame>) {
        let mut frame = std::mem::take(&mut self.frame);
        frame.clear();
        let layers: Vec<&Frame> = frames
            .iter()
            .filter(|f| f.width > 0 && f.height > 0 && f.pixels.len() == f.width * f.height)
            .collect();
        if layers.is_empty() {
            self.frame = frame;
            self.hide();
            return;
        }
        frame.extend_from_slice(&(layers.len() as u32).to_be_bytes());
        // Android's desktop pixels are physical panel pixels for the Android
        // node (pixels_per_unit == 1), so projection frames are drawn 1:1.
        frame.extend_from_slice(&1u32.to_be_bytes());
        for layer in layers {
            let x = layer.bounds.x.round().max(0.0) as i32;
            let y = layer.bounds.y.round().max(0.0) as i32;
            let w = layer.width as u32;
            let h = layer.height as u32;
            frame.extend_from_slice(&x.to_be_bytes());
            frame.extend_from_slice(&y.to_be_bytes());
            frame.extend_from_slice(&w.to_be_bytes());
            frame.extend_from_slice(&h.to_be_bytes());
            // The shared rasterizer emits premultiplied 0xAARRGGBB u32 values.
            // Swap red and blue to match ARGB_8888 bytes on little-endian
            // Android, matching the cursor-trail backend.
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
            self.retry_at = Instant::now() + Duration::from_millis(500);
        }
    }

    pub(super) fn hide(&mut self) {
        let Some(stream) = self.connection() else {
            return;
        };
        let frame = 0u32.to_be_bytes();
        if write_frame(stream, &frame).is_err() {
            self.stream = None;
            self.retry_at = Instant::now() + Duration::from_millis(500);
        }
    }

    pub(super) fn pump(&mut self) {}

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
                    self.retry_at = Instant::now() + Duration::from_millis(500);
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

pub(super) fn annotation_unit(_screen: Rect) -> f64 {
    1.0
}
