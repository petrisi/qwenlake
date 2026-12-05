//! Images for vision models: file → downscaled JPEG data URI (cached per path + mtime).

use base64::Engine;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
const MAX_SIDE: u32 = 1280;

pub fn is_image(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Dimensions of an image file (for the text part of a `read` result).
pub fn dimensions(path: &str) -> Option<(u32, u32)> {
    image::image_dimensions(path).ok()
}

fn cache() -> &'static Mutex<HashMap<String, (std::time::SystemTime, String)>> {
    static C: std::sync::OnceLock<Mutex<HashMap<String, (std::time::SystemTime, String)>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// Data URI for the model: images larger than 1280 px are downscaled; everything becomes JPEG.
pub fn data_uri(path: &str) -> Result<String, String> {
    if path.starts_with("data:") || path.starts_with("http://") || path.starts_with("https://") {
        return Ok(path.to_string());
    }
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).map_err(|e| format!("{path}: {e}"))?;
    if let Some((t, uri)) = cache().lock().unwrap().get(path) {
        if *t == mtime {
            return Ok(uri.clone());
        }
    }
    let img = image::open(path).map_err(|e| format!("{path}: {e}"))?;
    let img = if img.width().max(img.height()) > MAX_SIDE { img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle) } else { img };
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut buf, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
    let uri = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(buf.into_inner()));
    cache().lock().unwrap().insert(path.to_string(), (mtime, uri.clone()));
    Ok(uri)
}

/// Turn image paths in messages into data URIs (vision models) or a text note (others).
pub fn prepare(messages: &mut [ql_provider::Message], vision: bool) {
    for m in messages.iter_mut().filter(|m| !m.images.is_empty()) {
        if !vision {
            let n = m.images.len();
            m.images.clear();
            m.content.push_str(&format!(
                "\n[{n} image(s) not shown: the current model has no vision. Switch to a vision model (/model qwen4-max) \
                 or delegate to a subagent.]"
            ));
            continue;
        }
        let mut ok = vec![];
        for p in std::mem::take(&mut m.images) {
            match data_uri(&p) {
                Ok(u) => ok.push(u),
                Err(e) => m.content.push_str(&format!("\n[image unavailable: {e}]")),
            }
        }
        m.images = ok;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_uri_downscales_and_caches() {
        let p = std::env::temp_dir().join(format!("ql-img-{}.png", std::process::id()));
        image::RgbImage::from_pixel(3000, 1000, image::Rgb([200, 30, 30])).save(&p).unwrap();
        let path = p.to_str().unwrap();
        assert!(is_image(path));
        let u = data_uri(path).unwrap();
        assert!(u.starts_with("data:image/jpeg;base64,"));
        let bytes = base64::engine::general_purpose::STANDARD.decode(&u[23..]).unwrap();
        let img = image::load_from_memory(&bytes).unwrap();
        assert_eq!((img.width(), img.height()), (1280, 427));
        let mut msgs = vec![ql_provider::Message::user("x")];
        msgs[0].images = vec![path.to_string()];
        prepare(&mut msgs, false);
        assert!(msgs[0].images.is_empty() && msgs[0].content.contains("no vision"));
        let _ = std::fs::remove_file(p);
    }
}
