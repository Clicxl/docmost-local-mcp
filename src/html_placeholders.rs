//! Fold the embedded `data:image/...` sources of an HTML page into short placeholder tokens, so a
//! reader sees the page without megabytes of base64. Pure: HTML in, view plus originals out.
//!
//! A token reads `data:…[img-3, webp, 1600×900, 240KB]`: 1-based document index, MIME subtype
//! (`svg+xml` shown as `svg`), pixel size read from the image header (`0×0` for SVG or anything
//! undecodable) and the data-URI length. Every other byte of the page is left as written.

use std::io::Cursor;

use base64::{Engine, engine::general_purpose::STANDARD};
use image::ImageReader;

use crate::html_images::{ATTR_RE, IMG_RE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldedImage {
    /// 1-based, in document order.
    pub index: usize,
    /// The placeholder that replaced the `src` value in the view.
    pub token: String,
    /// The original `src` value.
    pub data_uri: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    /// Length of `data_uri`.
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folded {
    pub view: String,
    pub images: Vec<FoldedImage>,
}

/// Replace the `src` value of every `<img>` whose source is a `data:image/...` URI with its token.
pub fn fold(html: &str) -> Folded {
    const NAME_LEN: usize = "<img".len();
    let mut view = String::new();
    let mut images: Vec<FoldedImage> = Vec::new();
    let mut last = 0;
    for tag in IMG_RE.find_iter(html) {
        let body = &tag.as_str()[NAME_LEN..tag.as_str().len() - 1];
        let body = body.strip_suffix('/').unwrap_or(body);
        // Same rule as embedding: the first `src` attribute is the one that counts.
        let src = ATTR_RE
            .captures_iter(body)
            .find(|c| c[1].eq_ignore_ascii_case("src"))
            .and_then(|c| c.get(2).or(c.get(3)).or(c.get(4)));
        let Some(src) = src else { continue };
        let uri = src.as_str();
        let Some(mime) = uri
            .get(.."data:image/".len())
            .filter(|p| p.eq_ignore_ascii_case("data:image/"))
            .map(|_| &uri["data:image/".len()..])
        else {
            continue;
        };
        let subtype = mime.split([';', ',']).next().unwrap_or("").to_lowercase();
        let format = subtype.strip_suffix("+xml").unwrap_or(&subtype).to_string();
        let (width, height) = if format == "svg" {
            (0, 0)
        } else {
            dimensions(uri)
        };
        let index = images.len() + 1;
        let size = match uri.len() {
            n if n < 1024 => format!("{n}B"),
            n => format!("{}KB", (n as f64 / 1024.0).round()),
        };
        let token = format!("data:…[img-{index}, {format}, {width}×{height}, {size}]");
        let start = tag.start() + NAME_LEN + src.start();
        view.push_str(&html[last..start]);
        view.push_str(&token);
        last = tag.start() + NAME_LEN + src.end();
        images.push(FoldedImage {
            index,
            token,
            data_uri: uri.to_string(),
            format,
            width,
            height,
            bytes: uri.len(),
        });
    }
    view.push_str(&html[last..]);
    Folded { view, images }
}

/// Header-only decode; any failure is `0×0` so folding never fails.
fn dimensions(uri: &str) -> (u32, u32) {
    let size = || -> Option<(u32, u32)> {
        let payload = uri.split_once(',')?.1;
        let bytes = STANDARD.decode(payload).ok()?;
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    };
    size().unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::fold;

    #[test]
    fn leaves_other_images_and_text_alone() {
        let html = r#"<p>a</p><img src="https://x.test/a.png" alt="x"><img alt="no src">"#;
        let folded = fold(html);
        assert_eq!(folded.view, html);
        assert!(folded.images.is_empty());
    }

    #[test]
    fn undecodable_data_uri_is_zero_by_zero_and_single_quotes_work() {
        let folded = fold("<img alt='a' src='data:image/PNG;base64,AAAA'/>");
        assert_eq!(
            folded.view,
            "<img alt='a' src='data:…[img-1, png, 0×0, 26B]'/>"
        );
        assert_eq!(folded.images[0].data_uri, "data:image/PNG;base64,AAAA");
    }
}
