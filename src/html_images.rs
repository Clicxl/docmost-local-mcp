//! Embed local `<img src="./shot.png">` files into an HTML document as `data:` URIs.
//!
//! Pure (no network): HTML plus a base directory in, embedded HTML plus a per-image report out.
//! The Docmost sanitizer drops relative image sources, so images must travel inside the page.
//! PNG, JPEG and BMP are resized to at most [`MAX_WIDTH`] px wide and re-encoded as lossless
//! WebP; SVG and GIF are embedded unchanged; `https:`, `data:` and other URL sources are left
//! alone.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ExtendedColorType, ImageFormat, codecs::webp::WebPEncoder, imageops::FilterType};
use once_cell::sync::Lazy;
use regex::Regex;

/// Widest embedded raster image; wider ones are scaled down, narrower ones are never enlarged.
const MAX_WIDTH: u32 = 1600;

// shortcut: regex, not an HTML parser; a `>` inside an attribute value ends the tag early and
// `&amp;` or `%20` in a path are not decoded. Upgrade if real documents trip on it.
static IMG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<img\b[^>]*>").expect("img regex"));
static SRC_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)(\s)src\s*=\s*(?:"([^"]*)"|'([^']*)')"#).expect("src regex"));
static SRC_NAME_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)\sdata-src-name\s*=\s*(?:"[^"]*"|'[^']*')"#).expect("data-src-name regex")
});
static SCHEME_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]+:").expect("scheme regex"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddedFormat {
    Webp,
    Svg,
    Gif,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageReport {
    /// The file name (no directory), as written to `data-src-name`.
    pub name: String,
    pub format: EmbeddedFormat,
    /// Pixel size of what was embedded; 0 x 0 for SVG, which has no pixel size.
    pub width: u32,
    pub height: u32,
    /// Length of the `data:` URI written into the HTML (what counts toward the page size).
    pub bytes: usize,
}

#[derive(Debug, Clone)]
pub struct EmbeddedHtml {
    pub html: String,
    pub images: Vec<ImageReport>,
}

/// Replace every local `<img src>` in `html` with an embedded `data:` URI and set
/// `data-src-name` to the file name. Relative paths resolve against `base_dir`.
/// Any unreadable or undecodable file fails the whole call, naming the path as written.
pub fn embed_local_images(html: &str, base_dir: &Path) -> Result<EmbeddedHtml> {
    let mut out = String::with_capacity(html.len());
    let mut images = Vec::new();
    let mut last = 0;
    for tag in IMG_RE.find_iter(html) {
        out.push_str(&html[last..tag.start()]);
        last = tag.end();
        out.push_str(&embed_tag(tag.as_str(), base_dir, &mut images)?);
    }
    out.push_str(&html[last..]);
    Ok(EmbeddedHtml { html: out, images })
}

fn embed_tag(tag: &str, base_dir: &Path, images: &mut Vec<ImageReport>) -> Result<String> {
    let Some(caps) = SRC_RE.captures(tag) else {
        return Ok(tag.to_string());
    };
    let src = caps.get(2).or(caps.get(3)).map_or("", |m| m.as_str());
    if src.is_empty() || is_url(src) {
        return Ok(tag.to_string());
    }
    let path = resolve(src, base_dir);
    let name = path
        .file_name()
        .map_or_else(|| src.to_string(), |n| n.to_string_lossy().into_owned());
    let bytes = std::fs::read(&path).with_context(|| format!("cannot read image `{src}`"))?;
    let (uri, format, width, height) =
        to_data_uri(&bytes, &path).with_context(|| format!("cannot embed image `{src}`"))?;
    images.push(ImageReport {
        name: name.clone(),
        format,
        width,
        height,
        bytes: uri.len(),
    });

    // Drop a stale `data-src-name`, then swap the src attribute in place.
    let tag = SRC_NAME_RE.replace(tag, "");
    let at = SRC_RE.find(&tag).expect("src still present");
    let attr_name = name.replace('&', "&amp;").replace('"', "&quot;");
    Ok(format!(
        r#"{}{}src="{uri}" data-src-name="{attr_name}"{}"#,
        &tag[..at.start()],
        &caps[1],
        &tag[at.end()..]
    ))
}

/// A URL scheme means not ours; a lone drive letter (`C:\`, `C:/`) is a Windows path.
fn is_url(src: &str) -> bool {
    SCHEME_RE.is_match(src)
}

fn resolve(src: &str, base_dir: &Path) -> PathBuf {
    let path = Path::new(src);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

fn to_data_uri(bytes: &[u8], path: &Path) -> Result<(String, EmbeddedFormat, u32, u32)> {
    let is_svg = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    match image::guess_format(bytes) {
        Ok(ImageFormat::Gif) => {
            // GIF header: "GIF89a", then width and height as little-endian u16.
            let dim = |at: usize| {
                bytes
                    .get(at..at + 2)
                    .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
            };
            let uri = format!("data:image/gif;base64,{}", STANDARD.encode(bytes));
            Ok((uri, EmbeddedFormat::Gif, dim(6).into(), dim(8).into()))
        }
        Ok(fmt @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Bmp)) => {
            let (data, w, h) = encode_webp(bytes, fmt)?;
            let uri = format!("data:image/webp;base64,{}", STANDARD.encode(data));
            Ok((uri, EmbeddedFormat::Webp, w, h))
        }
        Err(_) if is_svg => {
            let uri = format!("data:image/svg+xml;base64,{}", STANDARD.encode(bytes));
            Ok((uri, EmbeddedFormat::Svg, 0, 0))
        }
        Ok(other) => bail!("unsupported image format {other:?} (use PNG, JPEG, BMP, GIF or SVG)"),
        Err(_) => bail!("unrecognized image format (use PNG, JPEG, BMP, GIF or SVG)"),
    }
}

fn encode_webp(bytes: &[u8], fmt: ImageFormat) -> Result<(Vec<u8>, u32, u32)> {
    let mut img = image::load_from_memory_with_format(bytes, fmt)?;
    if img.width() > MAX_WIDTH {
        let (w, h) = (u64::from(img.width()), u64::from(img.height()));
        let height = ((h * u64::from(MAX_WIDTH) + w / 2) / w).max(1) as u32;
        img = img.resize_exact(MAX_WIDTH, height, FilterType::Lanczos3);
    }
    let (w, h) = (img.width(), img.height());
    let (raw, color) = if img.color().has_alpha() {
        (img.into_rgba8().into_raw(), ExtendedColorType::Rgba8)
    } else {
        (img.into_rgb8().into_raw(), ExtendedColorType::Rgb8)
    };
    let mut out = Vec::new();
    WebPEncoder::new_lossless(&mut out).encode(&raw, w, h, color)?;
    Ok((out, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_urls_and_srcless_tags_alone() {
        let html =
            r#"<img src="https://x/a.png"><img src='data:image/png;base64,AA=='><img alt="x">"#;
        let out = embed_local_images(html, Path::new(".")).unwrap();
        assert_eq!(out.html, html);
        assert!(out.images.is_empty());
    }

    #[test]
    fn windows_drive_letter_is_a_path_not_a_scheme() {
        assert!(!is_url(r"C:\shots\a.png"));
        assert!(!is_url("C:/shots/a.png"));
        assert!(is_url("file:///a.png"));
    }
}
