//! Blitz net provider for local images: serves `file://` URLs under one directory (the
//! clipboard history blobs, `<state>/clipboard`) and nothing else (every other URL errors, as
//! with no provider). The image is decoded and shrunk to a thumbnail here (≤ [`THUMB_W`] ×
//! [`THUMB_H`], re-encoded as PNG) because Blitz keeps every decoded image in a cache it never
//! empties: a full-size screenshot would stay in the daemon's RSS. Synchronous: `fetch` answers
//! before it returns; the caller runs `BaseDocument::handle_messages` right after the mutation.

use std::path::{Path, PathBuf};

use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};

/// Thumbnail bounds in device pixels (the pane shows ≤ 356×220 CSS px). Blitz never evicts a
/// decoded image: each distinct history image previewed keeps ≤ 640×400×4 ≈ 1 MB until the
/// daemon restarts.
pub const THUMB_W: u32 = 640;
pub const THUMB_H: u32 = 400;
/// Larger files are not decoded (the watcher caps at 100 MB too).
const MAX_FILE: u64 = 100 * 1024 * 1024;
/// Larger images (header dimensions) are not decoded: a small file can claim a huge canvas.
const MAX_PIXELS: u64 = 40_000_000;

pub struct FileImages {
    root: PathBuf,
}

impl FileImages {
    pub fn new(root: PathBuf) -> FileImages {
        FileImages { root }
    }

    /// The canonical file for `url` when it is a `file://` URL inside the root.
    pub fn allowed(&self, url: &url::Url) -> Option<PathBuf> {
        if url.scheme() != "file" {
            return None;
        }
        let p = url.to_file_path().ok()?.canonicalize().ok()?;
        let root = self.root.canonicalize().ok()?;
        (p.starts_with(&root) && p.is_file()).then_some(p)
    }
}

/// A PNG thumbnail of the image file (`None`: unreadable, too big or not an image).
pub fn thumbnail(path: &Path) -> Option<Vec<u8>> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let (w, h) = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mut reader = reader;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 4 + (16 << 20));
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let img = if img.width() > THUMB_W || img.height() > THUMB_H {
        img.thumbnail(THUMB_W, THUMB_H)
    } else {
        img
    };
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

impl NetProvider for FileImages {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        match self.allowed(&request.url).and_then(|p| thumbnail(&p)) {
            Some(png) => handler.bytes(url, Bytes::from(png)),
            None => handler.error(url, "not a local history image".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, w: u32, h: u32) {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]));
        img.save(path).unwrap();
    }

    #[test]
    fn only_files_under_the_root() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("clipboard");
        std::fs::create_dir(&root).unwrap();
        let inside = root.join("a.png");
        write_png(&inside, 4, 4);
        let outside = d.path().join("b.png");
        write_png(&outside, 4, 4);
        let f = FileImages::new(root.clone());
        let u = |p: &Path| url::Url::from_file_path(p).unwrap();
        assert!(f.allowed(&u(&inside)).is_some());
        assert!(f.allowed(&u(&outside)).is_none());
        let sneaky = url::Url::parse(&format!("file://{}/../b.png", root.display())).unwrap();
        assert!(f.allowed(&sneaky).is_none());
        assert!(
            f.allowed(&url::Url::parse("https://x.test/a.png").unwrap())
                .is_none()
        );
    }

    #[test]
    fn big_images_are_shrunk() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("big.png");
        write_png(&p, 1920, 1080);
        let t = image::load_from_memory(&thumbnail(&p).unwrap()).unwrap();
        assert_eq!((t.width(), t.height()), (640, 360));
        let s = d.path().join("small.png");
        write_png(&s, 10, 20);
        let t = image::load_from_memory(&thumbnail(&s).unwrap()).unwrap();
        assert_eq!((t.width(), t.height()), (10, 20));
        // a header claiming 20000×20000 is never decoded
        let mut huge = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        huge.extend(20_000u32.to_be_bytes());
        huge.extend(20_000u32.to_be_bytes());
        huge.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(d.path().join("huge.png"), huge).unwrap();
        assert!(thumbnail(&d.path().join("huge.png")).is_none());
        std::fs::write(d.path().join("x.png"), b"nope").unwrap();
        assert!(thumbnail(&d.path().join("x.png")).is_none());
    }
}
