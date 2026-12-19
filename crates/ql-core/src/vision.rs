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

/// An SVG drawing: `read` shows it rendered, and its source as text.
pub fn is_svg(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

/// Open an image file; an SVG is rendered (see `render_svg`).
pub fn open(path: &str) -> Result<image::DynamicImage, String> {
    if is_svg(path) {
        return render_svg(&std::fs::read(path).map_err(|e| format!("{path}: {e}"))?).map_err(|e| format!("{path}: {e}"));
    }
    image::open(path).map_err(|e| format!("{path}: {e}"))
}

/// Render an SVG on white, as large as models get images (1280 px; small labels stay readable),
/// or at 512 px for icons. Only what the file itself
/// contains is drawn: it may come from the web, so links to other files or URLs are ignored.
pub fn render_svg(data: &[u8]) -> Result<image::DynamicImage, String> {
    use resvg::{tiny_skia, usvg};
    static FONTS: std::sync::OnceLock<usvg::FontdbResolver> = std::sync::OnceLock::new();
    let font = FONTS.get_or_init(|| {
        // Loaded at the first text in a drawing.
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            // usvg falls back to the serif family ("Times New Roman"); without it text would vanish.
            let serif = usvg::fontdb::Query { families: &[usvg::fontdb::Family::Serif], ..Default::default() };
            if db.query(&serif).is_none() {
                let any = db.faces().find_map(|f| f.families.first().map(|(n, _)| n.clone()));
                db.set_serif_family(any.unwrap_or_default());
            }
            db
        })
    });
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _, _| None),
        },
        font,
    };
    let tree = usvg::Tree::from_data(data, &usvg::Options::default(), &resolvers).map_err(|e| format!("not a readable SVG ({e})"))?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let side = w.max(h);
    let scale = if side <= 128.0 { 512.0 } else { MAX_SIDE as f32 } / side;
    let px = |v: f32| ((v * scale).round() as u32).clamp(1, MAX_SIDE);
    let mut map = tiny_skia::Pixmap::new(px(w), px(h)).ok_or("the drawing has no size")?;
    map.fill(tiny_skia::Color::WHITE);
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut map.as_mut());
    // Opaque background, so premultiplied and plain colours are the same.
    let img = image::RgbaImage::from_raw(map.width(), map.height(), map.take()).ok_or("rendering failed")?;
    Ok(image::DynamicImage::ImageRgba8(img))
}

/// Dimensions of an image file (for the text part of a `read` result).
/// Width and height, or why the file can't be read as an image (missing file, unknown format…).
pub fn dimensions(path: &str) -> Result<(u32, u32), String> {
    image::image_dimensions(path).map_err(|e| match e {
        image::ImageError::IoError(io) if io.kind() == std::io::ErrorKind::NotFound => "file not found".to_string(),
        image::ImageError::IoError(io) => io.to_string(),
        other => format!("not a readable image ({other})"),
    })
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
    let img = open(path)?;
    let img = if img.width().max(img.height()) > MAX_SIDE { img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle) } else { img };
    let mut buf = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut buf, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
    let uri = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(buf.into_inner()));
    cache().lock().unwrap().insert(path.to_string(), (mtime, uri.clone()));
    Ok(uri)
}

/// Folder (inside a session's artifacts folder) that holds the copies of viewed images.
pub const COPIES_DIR: &str = "images";
const HASH_LEN: usize = 16;
const NAME_MAX: usize = 60;

/// A copy made by `keep_copy`: `<…>/images/<16 hex>-<name>`.
pub fn is_copy(path: &str) -> bool {
    let p = Path::new(path);
    let in_dir = p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == COPIES_DIR);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    in_dir && name.len() > HASH_LEN + 1 && name.as_bytes()[HASH_LEN] == b'-' && name[..HASH_LEN].bytes().all(|b| b.is_ascii_hexdigit())
}

/// The name to show for an image: a copy's original file name, else the path's file name.
pub fn display_name(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if is_copy(path) { name[HASH_LEN + 1..].to_string() } else { name.to_string() }
}

/// File-name-safe, shortened form of an image's name (ASCII letters, digits, `.`, `-`, `_`), so
/// copies stay well inside Windows' 260-character path limit.
fn clean_name(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or("image");
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, e),
        _ => (name, "img"),
    };
    let keep = |c: char| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' };
    let stem: String = stem.chars().map(keep).take(NAME_MAX).collect();
    let ext: String = ext.chars().map(keep).take(8).collect::<String>().to_ascii_lowercase();
    format!("{}.{ext}", if stem.is_empty() { "image" } else { &stem })
}

/// Copy an image file, byte for byte, into `<session_dir>/images/<hash>-<name>` and return the
/// copy's path, so what the model saw stays as it was when the file changes or is deleted later.
/// Identical content is stored once. Kept as they are: data: URIs, http(s) URLs and paths that
/// already are copies. `None` when the file cannot be read or copied (callers keep the path).
pub fn keep_copy(path: &str, session_dir: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    if path.starts_with("data:") || path.starts_with("http://") || path.starts_with("https://") || is_copy(path) {
        return Some(path.to_string());
    }
    let bytes = std::fs::read(path).ok()?;
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let dir = session_dir.join(COPIES_DIR);
    let dest = dir.join(format!("{}-{}", &hash[..HASH_LEN], clean_name(path)));
    if !dest.exists() {
        std::fs::create_dir_all(&dir).ok()?;
        let tmp = dir.join(format!(".{}-{}.tmp", &hash[..HASH_LEN], std::process::id()));
        std::fs::write(&tmp, &bytes).ok()?;
        if std::fs::rename(&tmp, &dest).is_err() {
            let _ = std::fs::remove_file(&tmp);
            if !dest.exists() {
                return None;
            }
        }
    }
    Some(dest.display().to_string())
}

/// Turn image paths in messages into data URIs (vision models) or a text note (others).
/// `tool_images`: the model accepts images inside tool results; when false, each batch of tool
/// results passes its images on in one labelled notice after the batch.
pub fn prepare(messages: &mut Vec<ql_provider::Message>, vision: bool, tool_images: bool) {
    if vision && !tool_images {
        move_tool_images(messages);
    }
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

/// Fallback for models without images in tool results: after each run of tool messages, one
/// user-role notice carries that run's images (labelled as qwenlake's, never the user's).
pub(crate) fn move_tool_images(messages: &mut Vec<ql_provider::Message>) {
    use ql_provider::Role;
    let mut out = Vec::with_capacity(messages.len());
    let mut batch: Vec<String> = vec![];
    let flush = |out: &mut Vec<ql_provider::Message>, batch: &mut Vec<String>| {
        if !batch.is_empty() {
            let names: Vec<String> = batch.iter().map(|p| display_name(p)).collect();
            let mut m = ql_provider::Message::user(format!(
                "{} Images returned by the tools above, as they were when viewed: {}",
                crate::log::NOTICE,
                names.join(", ")
            ));
            m.images = std::mem::take(batch);
            out.push(m);
        }
    };
    for mut m in std::mem::take(messages) {
        if m.role == Role::Tool {
            batch.append(&mut m.images);
        } else {
            flush(&mut out, &mut batch);
        }
        out.push(m);
    }
    flush(&mut out, &mut batch);
    *messages = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The read tool shows why an image can't be read: a missing file is not a format problem.
    #[test]
    fn dimensions_says_why() {
        let d = std::env::temp_dir().join(format!("ql-dims-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(dimensions(&d.join("nope.png").display().to_string()), Err("file not found".to_string()));
        let bad = d.join("bad.png");
        std::fs::write(&bad, b"not a png").unwrap();
        let e = dimensions(&bad.display().to_string()).unwrap_err();
        assert!(e.starts_with("not a readable image ("), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ql-copy-{tag}-{}-{}", std::process::id(), crate::log::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copies_keep_what_was_seen() {
        let d = tmp("seen");
        let session = d.join("session");
        let f = d.join("09-bars.png");
        let fs = f.to_str().unwrap();
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30])).save(&f).unwrap();
        let a = keep_copy(fs, &session).unwrap();
        // same content again: the same copy, one file
        assert_eq!(keep_copy(fs, &session).unwrap(), a);
        // overwritten: a second copy; the first still holds the old image
        image::RgbImage::from_pixel(8, 8, image::Rgb([30, 200, 30])).save(&f).unwrap();
        let b = keep_copy(fs, &session).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read_dir(session.join(COPIES_DIR)).unwrap().count(), 2);
        assert_ne!(data_uri(&a).unwrap(), data_uri(&b).unwrap());
        // deleted: the copies still work
        std::fs::remove_file(&f).unwrap();
        assert!(data_uri(&a).is_ok() && data_uri(&b).is_ok());
        // a copy is recognised and passed on unchanged (e.g. from a subagent)
        assert!(is_copy(&a));
        assert_eq!(keep_copy(&a, &d.join("other-session")).unwrap(), a);
        assert!(!d.join("other-session").exists());
        // the name shown is the original one
        assert_eq!(display_name(&a), "09-bars.png");
        assert_eq!(display_name(fs), "09-bars.png");
        // not copied: URIs, URLs, unreadable files
        assert_eq!(keep_copy("data:image/png;base64,AAAA", &session).unwrap(), "data:image/png;base64,AAAA");
        assert_eq!(keep_copy("https://example.com/a.png", &session).unwrap(), "https://example.com/a.png");
        assert!(keep_copy(d.join("missing.png").to_str().unwrap(), &session).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_is_byte_for_byte() {
        let d = tmp("bytes");
        let f = d.join("photo.JPG");
        image::RgbImage::from_pixel(2000, 10, image::Rgb([1, 2, 3])).save_with_format(&f, image::ImageFormat::Jpeg).unwrap();
        let c = keep_copy(f.to_str().unwrap(), &d.join("s")).unwrap();
        assert_eq!(std::fs::read(&c).unwrap(), std::fs::read(&f).unwrap());
        assert!(c.ends_with("-photo.jpg"), "{c}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_names_are_clean_and_short() {
        // Windows and Unix path forms: only the file name counts
        assert_eq!(clean_name(r"C:\Users\Petri\winter storage\img\09 bars (v2).png"), "09_bars__v2_.png");
        assert_eq!(clean_name("/home/u/img/kuva-ä.webp"), "kuva-_.webp");
        assert_eq!(clean_name("noext"), "noext.img");
        assert_eq!(clean_name(".hidden"), ".hidden.img");
        let long = format!("{}.PNG", "x".repeat(300));
        let n = clean_name(&long);
        assert_eq!(n, format!("{}.png", "x".repeat(NAME_MAX)));
        // a copy's path inside a typical Windows artifacts folder stays far below 260 characters
        let win = format!(r"C:\Users\someone-with-a-long-name\AppData\Local\qwenlake\artifacts\20261209-083820-b01ba1efb4ca\images\{}-{n}", "0".repeat(HASH_LEN));
        assert!(win.len() < 200, "{}", win.len());
        assert!(is_copy(&format!("/x/images/{}-a.png", "0123456789abcdef")));
        assert!(is_copy(&format!(r"C:\x\images\{}-a.png", "0123456789abcdef")) == cfg!(windows));
        assert!(!is_copy("/x/images/a.png") && !is_copy(&format!("/x/other/{}-a.png", "0123456789abcdef")));
    }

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
        prepare(&mut msgs, false, true);
        assert!(msgs[0].images.is_empty() && msgs[0].content.contains("no vision"));
        let _ = std::fs::remove_file(p);
    }

    const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 100 50">BODY</svg>"##;

    #[test]
    fn svg_is_rendered_on_white_and_scaled() {
        let img = render_svg(SVG.replace("BODY", r##"<rect width="50" height="50" fill="#ff0000"/>"##).as_bytes()).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (512, 256));
        assert_eq!((img.get_pixel(100, 100).0, img.get_pixel(400, 100).0), ([255, 0, 0], [255, 255, 255]));
        let big = SVG.replace("0 0 100 50", "0 0 9000 100").replace("BODY", "");
        assert_eq!(render_svg(big.as_bytes()).unwrap().to_rgb8().dimensions().0, 1280);
        let medium = SVG.replace("0 0 100 50", "0 0 600 300").replace("BODY", "");
        assert_eq!(render_svg(medium.as_bytes()).unwrap().to_rgb8().dimensions(), (1280, 640));
        assert!(render_svg(b"<svg").unwrap_err().contains("not a readable SVG"));
    }

    #[test]
    fn svg_text_is_drawn() {
        let img = render_svg(SVG.replace("BODY", r#"<text x="5" y="40" font-size="40" font-family="No Such Font">HI</text>"#).as_bytes()).unwrap().to_rgb8();
        assert!(img.pixels().any(|p| p.0[0] < 100), "no dark pixel: the text is missing");
    }

    #[test]
    fn svg_does_not_load_other_files() {
        let dir = std::env::temp_dir().join(format!("ql-svg-{}", crate::log::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("secret.png");
        image::RgbImage::from_pixel(10, 10, image::Rgb([0, 0, 0])).save(&png).unwrap();
        let abs = png.display().to_string().replace('\\', "/");
        for href in [abs.clone(), format!("file:///{abs}"), "secret.png".into()] {
            let body = format!(r#"<image width="100" height="50" xlink:href="{href}"/>"#);
            let file = dir.join("a.svg");
            std::fs::write(&file, SVG.replace("BODY", &body)).unwrap();
            let img = open(&file.display().to_string()).unwrap().to_rgb8();
            assert!(img.pixels().all(|p| p.0 == [255, 255, 255]), "{href} was loaded");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
