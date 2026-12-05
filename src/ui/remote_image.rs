//! Images from URLs (description image blocks): fetched once on a background
//! thread, kept for the session. The launcher redraws every frame, so a view just
//! asks again until the image is ready.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, LazyLock, Mutex};

use gpui::{Image, ImageFormat};

#[derive(Clone)]
pub enum Remote {
    Loading,
    /// The image and its pixel size (for the aspect ratio).
    Ready(Arc<Image>, (u32, u32)),
    Failed,
}

static IMAGES: LazyLock<Mutex<HashMap<String, Remote>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Largest image accepted, so one bad link can't eat memory.
const MAX_BYTES: u64 = 20 * 1024 * 1024;

/// The image at `url`, starting the download on first ask.
pub fn get(url: &str) -> Remote {
    let mut images = IMAGES.lock().unwrap();
    if let Some(state) = images.get(url) {
        return state.clone();
    }
    images.insert(url.to_string(), Remote::Loading);
    let url = url.to_string();
    std::thread::spawn(move || {
        let state = match load(&url) {
            Ok((image, size)) => Remote::Ready(Arc::new(image), size),
            Err(e) => {
                tracing::warn!("failed to load image {url}: {e}");
                Remote::Failed
            }
        };
        IMAGES.lock().unwrap().insert(url, state);
    });
    Remote::Loading
}

fn load(url: &str) -> anyhow::Result<(Image, (u32, u32))> {
    let bytes = harmoniya_api::http::get_bytes_blocking(&harmoniya_api::services::modpacks::absolute_url(url), MAX_BYTES)?;
    let format = format_of(&bytes);
    let size = if format == ImageFormat::Svg {
        // Not something the image crate measures; SVG previews are rare, assume square.
        (1, 1)
    } else {
        image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?.into_dimensions()?
    };
    Ok((Image::from_bytes(format, bytes), size))
}

fn format_of(bytes: &[u8]) -> ImageFormat {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
    if bytes.starts_with(b"\x89PNG") {
        ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        ImageFormat::Jpeg
    } else if bytes.starts_with(b"GIF8") {
        ImageFormat::Gif
    } else if bytes.starts_with(b"BM") {
        ImageFormat::Bmp
    } else if head.contains("<svg") || head.trim_start().starts_with("<?xml") {
        ImageFormat::Svg
    } else {
        ImageFormat::Webp
    }
}
