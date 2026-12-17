//! Android display backend.
//!
//! The app exports the current system wallpaper to the node's data directory
//! (a long-edge thumbnail plus its pixel size). Wallpaper changes are picked up
//! by watching that file; the display itself is fixed by the Activity metrics.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use oink_display::wallpaper::{DisplayWallpaper, Thumbnail};
use oink_display::{ChangeHandler, DisplayBackend, DisplayError};
use oink_foundation::display::DisplayInfo;

#[derive(Clone)]
pub(crate) struct AndroidDisplay {
    display: DisplayInfo,
    data_dir: PathBuf,
}

impl AndroidDisplay {
    pub(crate) fn new(display: DisplayInfo, data_dir: PathBuf) -> Self {
        Self { display, data_dir }
    }

    fn wallpaper_files(&self) -> (PathBuf, PathBuf) {
        (
            self.data_dir.join("wallpaper.jpg"),
            self.data_dir.join("wallpaper.json"),
        )
    }

    fn read_wallpaper(&self) -> Option<Vec<DisplayWallpaper>> {
        let (image_path, meta_path) = self.wallpaper_files();
        let image = std::fs::read(&image_path).ok()?;
        if !image.starts_with(&[0xff, 0xd8]) {
            return None;
        }
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta_path).ok()?).ok()?;
        let width = u16::try_from(meta.get("width")?.as_u64()?).ok()?;
        let height = u16::try_from(meta.get("height")?.as_u64()?).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        Some(vec![DisplayWallpaper {
            key: self.display.key.clone(),
            thumbnail: Thumbnail {
                width,
                height,
                jpeg: image,
            },
        }])
    }
}

fn modified(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

impl DisplayBackend for AndroidDisplay {
    fn displays(&self) -> Result<Vec<DisplayInfo>, DisplayError> {
        Ok(vec![self.display.clone()])
    }

    fn watch(&self, _on_change: ChangeHandler) -> Result<(), DisplayError> {
        // The Activity supplies a fixed size at startup; rotation recreates it.
        Ok(())
    }

    fn wallpapers(&self) -> Option<Vec<DisplayWallpaper>> {
        self.read_wallpaper()
    }

    fn watch_wallpaper(&self, on_change: ChangeHandler) -> Result<(), DisplayError> {
        let backend = self.clone();
        std::thread::Builder::new()
            .name("oink-android-wallpaper".into())
            .spawn(move || {
                let (image, meta) = backend.wallpaper_files();
                let mut seen = (modified(&image), modified(&meta));
                loop {
                    std::thread::sleep(Duration::from_secs(3));
                    let now = (modified(&image), modified(&meta));
                    if now != seen {
                        seen = now;
                        on_change();
                    }
                }
            })
            .map_err(|error| DisplayError::Platform(error.to_string()))?;
        Ok(())
    }
}
