//! Album art: download (cached on disk), decode off the UI thread, and
//! render with the best graphics protocol the terminal supports.

use image::DynamicImage;
use ratatui::layout::{Rect, Size};
use ratatui_image::{Resize, picker::Picker, protocol::Protocol};
use std::path::PathBuf;
use std::sync::Arc;

pub struct Art {
    picker: Picker,
    /// URL of the image we want (current track).
    pub wanted: String,
    pub img: Option<(String, Arc<DynamicImage>)>,
    proto: Option<(Size, Protocol)>,
}

impl Art {
    pub fn new(picker: Picker) -> Self {
        Self { picker, wanted: String::new(), img: None, proto: None }
    }

    pub fn protocol_name(&self) -> String {
        format!("{:?}", self.picker.protocol_type()).to_lowercase()
    }

    pub fn set_image(&mut self, url: String, img: Arc<DynamicImage>) {
        if url == self.wanted {
            self.img = Some((url, img));
            self.proto = None;
        }
    }

    pub fn clear(&mut self) {
        self.img = None;
        self.proto = None;
    }

    /// The image at the current track's URL, sized for `area`.
    pub fn protocol_for(&mut self, area: Rect) -> Option<&Protocol> {
        let (_, img) = self.img.as_ref()?;
        let size = Size::new(area.width, area.height);
        if self.proto.as_ref().is_none_or(|(s, _)| *s != size) {
            let p = self.picker.new_protocol((**img).clone(), size, Resize::Fit(None)).ok()?;
            self.proto = Some((size, p));
        }
        self.proto.as_ref().map(|(_, p)| p)
    }

    /// Cell aspect: how many rows a square image needs per column.
    pub fn rows_per_col(&self) -> f32 {
        let fs = self.picker.font_size();
        if fs.width == 0 { 0.5 } else { fs.width as f32 / fs.height as f32 }
    }
}

fn cache_path(url: &str) -> Option<PathBuf> {
    let name = url.rsplit('/').next().filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric()))?;
    Some(soloplay_core::config::cache_dir().ok()?.join("art").join(format!("{name}.jpg")))
}

/// Fetch (or read from cache) and decode. Returns the image and its file.
pub async fn load(url: String) -> Option<(Arc<DynamicImage>, PathBuf)> {
    let path = cache_path(&url)?;
    let bytes = match tokio::fs::read(&path).await {
        Ok(b) => b,
        Err(_) => {
            let b = reqwest::get(&url).await.ok()?.error_for_status().ok()?.bytes().await.ok()?.to_vec();
            if let Some(dir) = path.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let _ = tokio::fs::write(&path, &b).await;
            b
        }
    };
    let img = tokio::task::spawn_blocking(move || image::load_from_memory(&bytes).ok()).await.ok()??;
    Some((Arc::new(img), path))
}
