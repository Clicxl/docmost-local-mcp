//! Embed local `<img src="./shot.png">` files into an HTML document as `data:` URIs.
//!
//! Pure (no network): HTML plus a base directory in, embedded HTML plus a per-image report out.
//! The Docmost sanitizer drops relative image sources, so images must travel inside the page.
//! PNG, JPEG and BMP are resized to at most [`MAX_WIDTH`] px wide and re-encoded as lossless
//! WebP; SVG and GIF are embedded unchanged; `https:`, `data:` and other URL sources are left
//! alone.

use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageFormat, ImageReader,
    codecs::webp::WebPEncoder, imageops::FilterType, metadata::Orientation,
};
use once_cell::sync::Lazy;
use regex::Regex;

/// Widest embedded raster image; wider ones are scaled down, narrower ones are never enlarged.
const MAX_WIDTH: u32 = 1600;

// shortcut: regex, not an HTML parser; `&amp;` or `%20` in a path are not decoded. Upgrade if real
// documents trip on it. Quoted values may contain `>`.
pub(crate) static IMG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)<img\b(?:[^>"']|"[^"]*"|'[^']*')*>"#).expect("img regex"));
pub(crate) static ATTR_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?"#)
        .expect("attribute regex")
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
/// Any unreadable or undecodable file fails the whole call, naming the path as written, and so
/// does a local image whose alt text is too weak (all such images are listed in one error).
pub fn embed_local_images(html: &str, base_dir: &Path) -> Result<EmbeddedHtml> {
    let mut out = String::with_capacity(html.len());
    let mut images = Vec::new();
    let mut weak_alts = Vec::new();
    let mut last = 0;
    for tag in IMG_RE.find_iter(html) {
        out.push_str(&html[last..tag.start()]);
        last = tag.end();
        out.push_str(&embed_tag(
            tag.as_str(),
            base_dir,
            &mut images,
            &mut weak_alts,
        )?);
    }
    out.push_str(&html[last..]);
    if !weak_alts.is_empty() {
        bail!(
            "every embedded image needs alt text that describes what's on screen and the key \
             value or action, in at least {MIN_ALT_WORDS} words, and is not the file name. \
             Fix the alt text of:\n{}",
            weak_alts.join("\n")
        );
    }
    Ok(EmbeddedHtml { html: out, images })
}

/// Alt text with fewer words than this is too weak to stand in for the image.
const MIN_ALT_WORDS: usize = 5;

/// Missing, too short, or just the file name (with or without its extension).
fn alt_is_weak(alt: Option<&str>, name: &str) -> bool {
    let alt = alt.unwrap_or("").trim();
    let stem = Path::new(name)
        .file_stem()
        .map_or("", |s| s.to_str().unwrap_or(""));
    alt.split_whitespace().count() < MIN_ALT_WORDS
        || alt.eq_ignore_ascii_case(name)
        || alt.eq_ignore_ascii_case(stem)
}

fn embed_tag(
    tag: &str,
    base_dir: &Path,
    images: &mut Vec<ImageReport>,
    weak_alts: &mut Vec<String>,
) -> Result<String> {
    // Attributes sit between `<img` and the closing `>` (and an optional self-closing `/`).
    const NAME_LEN: usize = "<img".len();
    let body = &tag[NAME_LEN..tag.len() - 1];
    let body = body.strip_suffix('/').unwrap_or(body);
    let mut src = None;
    let mut alt = None;
    let mut stale_name = None;
    for caps in ATTR_RE.captures_iter(body) {
        let attr = caps.get(0).expect("whole match");
        let value = caps.get(2).or(caps.get(3)).or(caps.get(4));
        let key = &caps[1];
        if key.eq_ignore_ascii_case("src") && src.is_none() {
            src = Some((attr, value.map_or("", |m| m.as_str())));
        } else if key.eq_ignore_ascii_case("alt") && alt.is_none() {
            alt = Some(value.map_or("", |m| m.as_str()));
        } else if key.eq_ignore_ascii_case("data-src-name") && stale_name.is_none() {
            stale_name = Some(attr);
        }
    }
    let Some((src_attr, raw)) = src else {
        return Ok(tag.to_string());
    };
    let src = raw.trim();
    if src.is_empty() || is_url(src) {
        return Ok(tag.to_string());
    }
    let path = resolve(src, base_dir);
    let name = path
        .file_name()
        .map_or_else(|| src.to_string(), |n| n.to_string_lossy().into_owned());
    if alt_is_weak(alt, &name) {
        weak_alts.push(match alt.map(str::trim).filter(|a| !a.is_empty()) {
            Some(a) => format!("- `{src}` (alt: \"{a}\")"),
            None => format!("- `{src}` (no alt text)"),
        });
    }
    let bytes = std::fs::read(&path)
        .with_context(|| format!("cannot read image `{src}` (looked at {})", path.display()))?;
    let (uri, format, width, height) =
        to_data_uri(&bytes, &path).with_context(|| format!("cannot embed image `{src}`"))?;
    images.push(ImageReport {
        name: name.clone(),
        format,
        width,
        height,
        bytes: uri.len(),
    });

    // Replace only the src attribute and drop a stale `data-src-name` (with its leading space);
    // every other byte of the tag stays as written.
    let attr_name = name.replace('&', "&amp;").replace('"', "&quot;");
    let mut edits = vec![(
        src_attr.start(),
        src_attr.end(),
        format!(r#"src="{uri}" data-src-name="{attr_name}""#),
    )];
    if let Some(stale) = stale_name {
        let lead = body[..stale.start()].trim_end().len();
        edits.push((lead, stale.end(), String::new()));
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::from(&tag[..NAME_LEN]);
    let mut at = 0;
    for (start, end, text) in edits {
        out.push_str(&body[at..start]);
        out.push_str(&text);
        at = end;
    }
    out.push_str(&body[at..]);
    out.push_str(&tag[NAME_LEN + body.len()..]);
    Ok(out)
}

/// A URL scheme or a protocol-relative `//host` means not ours; a lone drive letter (`C:\`, `C:/`)
/// and a `\\server\share` path are local.
fn is_url(src: &str) -> bool {
    src.starts_with("//") || SCHEME_RE.is_match(src)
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
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), fmt).into_decoder()?;
    // Phone photos are stored sideways with an EXIF orientation flag; bake it in before resizing.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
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

    #[test]
    fn protocol_relative_is_a_url_but_unc_is_a_path() {
        assert!(is_url("//cdn.x/a.png"));
        assert!(!is_url(r"\\server\share\a.png"));
        let html = r#"<img src="//cdn.x/a.png"><img src="  "><img src=" https://x/a.png">"#;
        let out = embed_local_images(html, Path::new(".")).unwrap();
        assert_eq!(out.html, html);
        assert!(out.images.is_empty());
    }

    fn png(dir: &Path, name: &str) {
        image::RgbImage::new(2, 2).save(dir.join(name)).unwrap();
    }

    fn embed_one(html: &str, dir: &Path) -> String {
        let out = embed_local_images(html, dir).unwrap();
        assert_eq!(out.images.len(), 1, "{}", out.html);
        out.html
    }

    #[test]
    fn gt_inside_a_quoted_attribute_does_not_end_the_tag() {
        let dir = tempfile::TempDir::new().unwrap();
        png(dir.path(), "a.png");
        let html = embed_one(
            r#"<img alt="Settings > Users page with the filter open" src="a.png">"#,
            dir.path(),
        );
        assert!(html.starts_with(
            r#"<img alt="Settings > Users page with the filter open" src="data:image/webp;base64,"#
        ));
        assert!(html.ends_with(r#"" data-src-name="a.png">"#), "{html}");
    }

    #[test]
    fn src_is_read_by_attribute_name_not_by_text() {
        let dir = tempfile::TempDir::new().unwrap();
        png(dir.path(), "a.png");
        // `src=` inside another attribute's value is not the src.
        let html = embed_one(
            r#"<img alt="x src='zz.png' and four more words" src="a.png">"#,
            dir.path(),
        );
        assert!(
            html.starts_with(r#"<img alt="x src='zz.png' and four more words" src="data:"#),
            "{html}"
        );
        // Unquoted, uppercase, self-closing, and a stale data-src-name before the src.
        let html = embed_one(
            r#"<IMG data-src-name=old ALT="five words of alt text" SRC=a.png />"#,
            dir.path(),
        );
        assert!(
            html.starts_with(r#"<IMG ALT="five words of alt text" src="data:image/webp;base64,"#)
                && html.ends_with(r#"" data-src-name="a.png" />"#)
                && !html.contains("old"),
            "{html}"
        );
        let html = embed_one(
            r#"<img alt="five words of alt text" src=a.png/>"#,
            dir.path(),
        );
        assert!(html.ends_with(r#"data-src-name="a.png"/>"#), "{html}");
    }

    #[test]
    fn src_is_trimmed_and_a_missing_file_says_where_it_looked() {
        let dir = tempfile::TempDir::new().unwrap();
        png(dir.path(), "a.png");
        embed_one(
            r#"<img alt="five words of alt text" src="  a.png ">"#,
            dir.path(),
        );
        let err = embed_local_images(
            r#"<img alt="five words of alt text" src="gone.png">"#,
            dir.path(),
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("gone.png") && msg.contains("looked at"),
            "{msg}"
        );
    }

    #[test]
    fn weak_alt_text_is_rejected_for_local_images_only_and_all_are_listed() {
        let dir = tempfile::TempDir::new().unwrap();
        png(dir.path(), "step3.png");
        let weak = [
            r#"<img src="step3.png">"#,
            r#"<img alt="" src="step3.png">"#,
            r#"<img alt="only four words here" src="step3.png">"#,
            r#"<img alt="Step3.PNG" src="step3.png">"#,
            r#"<img alt=" STEP3 " src="step3.png">"#,
        ];
        for html in weak {
            let msg = format!("{:#}", embed_local_images(html, dir.path()).unwrap_err());
            assert!(
                msg.contains("step3.png") && msg.contains("at least 5 words"),
                "{html}: {msg}"
            );
        }
        let both = format!("{}{}", weak[0], weak[2]);
        let msg = format!("{:#}", embed_local_images(&both, dir.path()).unwrap_err());
        assert!(
            msg.contains("no alt text") && msg.contains("only four words"),
            "{msg}"
        );
        // Remote and data: images are not checked.
        embed_local_images(
            r#"<img src="https://x/a.png"><img src="data:image/png;base64,AA==">"#,
            dir.path(),
        )
        .unwrap();
        embed_one(
            r#"<img alt="Users table with the Admin role selected" src="step3.png">"#,
            dir.path(),
        );
    }
}
