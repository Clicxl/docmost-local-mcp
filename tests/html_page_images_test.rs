mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::{CallToolResultExt, Harness, spawn_harness};
use image::{ImageFormat, Rgb, RgbImage};
use serde_json::json;
use std::path::Path;
use tempfile::TempDir;

const PAGE_ROW: &str = r#"{ "data": { "id": "page-7", "slugId": "slug-7", "title": "T", "spaceId": "space-1" }, "success": true }"#;
// The classic 1x1 GIF89a.
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"></svg>";

fn write_png(dir: &Path, name: &str, width: u32, height: u32) {
    let img = RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x % 251) as u8, (y % 241) as u8, 7])
    });
    img.save_with_format(dir.join(name), ImageFormat::Png)
        .unwrap();
}

async fn harness() -> Harness {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/create",
        200,
        serde_json::from_str(PAGE_ROW).unwrap(),
    );
    harness
}

fn create_args(html: &str, base_dir: &Path) -> serde_json::Value {
    json!({ "space_id": "space-1", "title": "T", "html": html, "base_dir": base_dir })
}

/// The uploaded document, the `src` values of its `<img>` tags, and the full `<img>` tags.
fn uploaded(harness: &Harness) -> (String, Vec<String>) {
    let body = harness.mock.requests_to("/api/html-pages/create")[0].multipart_text();
    let srcs = regex::Regex::new(r#"<img(?:[^>"]|"[^"]*")* src="([^"]*)""#)
        .unwrap()
        .captures_iter(&body)
        .map(|c| c[1].to_string())
        .collect();
    (body, srcs)
}

fn decode(uri: &str, prefix: &str) -> Vec<u8> {
    STANDARD
        .decode(uri.strip_prefix(prefix).expect(uri))
        .unwrap()
}

#[tokio::test]
async fn d1_wide_png_becomes_1600px_webp_with_source_name() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "wide.png", 3000, 200);
    let harness = harness().await;

    let result = harness
        .call(
            "create_html_page",
            create_args(
                r#"<p>x</p><img alt="Totals &amp; trends chart for the quarter" src="wide.png" class="c">"#,
                dir.path(),
            ),
        )
        .await;

    let (body, srcs) = uploaded(&harness);
    let bytes = decode(&srcs[0], "data:image/webp;base64,");
    let img = image::load_from_memory_with_format(&bytes, ImageFormat::WebP).unwrap();
    assert_eq!((img.width(), img.height()), (1600, 107));
    assert!(body.contains(r#"data-src-name="wide.png""#), "{body}");
    // Other attributes are untouched.
    assert!(
        body.contains(r#"<img alt="Totals &amp; trends chart for the quarter" src="data:"#)
            && body.contains(r#"" class="c">"#),
        "{body}"
    );
    assert!(
        result.text().contains("Embedded images: 1,"),
        "{}",
        result.text()
    );
}

#[tokio::test]
async fn d2_narrow_png_keeps_its_width_and_stale_source_name_is_replaced() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "small.png", 800, 100);
    let harness = harness().await;

    harness
        .call(
            "create_html_page",
            create_args(
                r#"<img data-src-name="old.png" alt="Small banner with the product logo" src='small.png'>"#,
                dir.path(),
            ),
        )
        .await;

    let (body, srcs) = uploaded(&harness);
    let img = image::load_from_memory(&decode(&srcs[0], "data:image/webp;base64,")).unwrap();
    assert_eq!(img.width(), 800);
    assert!(
        body.contains(r#"data-src-name="small.png""#) && !body.contains("old.png"),
        "{body}"
    );
}

#[tokio::test]
async fn d3_svg_and_gif_keep_bytes_and_urls_are_untouched() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("icon.svg"), SVG).unwrap();
    std::fs::write(dir.path().join("dot.gif"), GIF).unwrap();
    let harness = harness().await;
    let html = r#"<img alt="Vector icon of the settings gear" src="icon.svg"><img alt="Single pixel placeholder for the loading state" src="dot.gif"><img src="https://x.test/a.png"><img src="data:image/png;base64,AAAA">"#;

    harness
        .call("create_html_page", create_args(html, dir.path()))
        .await;

    let (_, srcs) = uploaded(&harness);
    assert_eq!(decode(&srcs[0], "data:image/svg+xml;base64,"), SVG);
    assert_eq!(decode(&srcs[1], "data:image/gif;base64,"), GIF);
    assert_eq!(srcs[2], "https://x.test/a.png");
    assert_eq!(srcs[3], "data:image/png;base64,AAAA");
}

#[tokio::test]
async fn d4_missing_file_fails_naming_it_and_sends_nothing() {
    let dir = TempDir::new().unwrap();
    let harness = harness().await;

    let error = harness
        .try_call(
            "create_html_page",
            create_args(
                r#"<img alt="Step one screenshot of the login form" src="shots/gone.png">"#,
                dir.path(),
            ),
        )
        .await
        .expect_err("a missing image fails the call");

    assert!(error.to_string().contains("shots/gone.png"), "{error}");
    assert!(error.to_string().contains("looked at"), "{error}");
    assert!(
        harness
            .mock
            .requests_to("/api/html-pages/create")
            .is_empty()
    );
}

#[tokio::test]
async fn d4_undecodable_image_fails_naming_it() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("bad.png"), b"\x89PNG\r\n\x1a\nnope").unwrap();
    let harness = harness().await;

    let error = harness
        .try_call(
            "create_html_page",
            create_args(
                r#"<img alt="Step one screenshot of the login form" src="bad.png">"#,
                dir.path(),
            ),
        )
        .await
        .expect_err("a corrupt image fails the call");

    assert!(error.to_string().contains("bad.png"), "{error}");
    assert!(
        harness
            .mock
            .requests_to("/api/html-pages/create")
            .is_empty()
    );
}

#[tokio::test]
async fn d5_base_dir_resolves_relative_paths_for_create_and_replace() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("shots")).unwrap();
    write_png(&dir.path().join("shots"), "step1.png", 40, 20);
    let html = r#"<img src="./shots/step1.png" alt="Step one screenshot of the login form">"#;

    let harness = harness().await;
    harness
        .call("create_html_page", create_args(html, dir.path()))
        .await;
    let (body, srcs) = uploaded(&harness);
    assert!(srcs[0].starts_with("data:image/webp;base64,"), "{body}");
    assert!(body.contains(r#"data-src-name="step1.png""#), "{body}");

    harness.mock.on(
        "/api/html-pages/replace",
        200,
        json!({ "data": { "html": "<p>ok</p>", "updatedAt": "2026-01-01T00:00:00Z" }, "success": true }),
    );
    let result = harness
        .call(
            "replace_html_page",
            json!({ "page_id": "page-7", "html": html, "base_dir": dir.path() }),
        )
        .await;
    let body = harness.mock.requests_to("/api/html-pages/replace")[0].multipart_text();
    assert!(body.contains(r#"src="data:image/webp;base64,"#), "{body}");
    assert!(
        result.text().contains("Embedded images: 1,"),
        "{}",
        result.text()
    );
}

#[tokio::test]
async fn d6_alt_containing_gt_before_src_still_embeds() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "a.png", 10, 10);
    let harness = harness().await;

    harness
        .call(
            "create_html_page",
            create_args(
                r#"<img alt="Settings > Users page with the filter open" src="a.png">"#,
                dir.path(),
            ),
        )
        .await;

    let (body, srcs) = uploaded(&harness);
    assert!(srcs[0].starts_with("data:image/webp;base64,"), "{body}");
    assert!(
        body.contains(r#"alt="Settings > Users page with the filter open""#),
        "{body}"
    );
}

const GOOD_ALT: &str = "Users table with the Admin role selected";

async fn assert_refused_with(harness: &Harness, html: &str, dir: &Path, needles: &[&str]) {
    let error = harness
        .try_call("create_html_page", create_args(html, dir))
        .await
        .expect_err("the call is refused");
    let text = error.to_string();
    for needle in needles {
        assert!(text.contains(needle), "missing {needle:?} in {text}");
    }
    assert!(harness.mock.requests().is_empty());
}

#[tokio::test]
async fn e1_weak_alt_text_is_refused_naming_each_image_and_sends_nothing() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "step3.png", 10, 10);
    let harness = harness().await;

    for (alt, shown) in [
        ("", "no alt text"),
        (r#" alt="""#, "no alt text"),
        (r#" alt="Step three of it""#, "Step three of it"),
        (r#" alt="step3.png""#, "step3.png"),
        (r#" alt="Step3""#, "Step3"),
    ] {
        let html = format!(r#"<img{alt} src="step3.png">"#);
        assert_refused_with(
            &harness,
            &html,
            dir.path(),
            &["step3.png", shown, "at least 5 words"],
        )
        .await;
    }

    let both = r#"<img alt="short" src="step3.png"><img src="./step3.png">"#;
    assert_refused_with(
        &harness,
        both,
        dir.path(),
        &["(alt: \"short\")", "(no alt text)"],
    )
    .await;
}

#[tokio::test]
async fn e2_five_descriptive_words_pass_and_remote_images_are_not_checked() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "step3.png", 10, 10);
    let harness = harness().await;
    let html = format!(
        r#"<img alt="{GOOD_ALT}" src="step3.png"><img src="https://x.test/a.png"><img src="data:image/png;base64,AAAA">"#
    );

    harness
        .call("create_html_page", create_args(&html, dir.path()))
        .await;

    assert_eq!(harness.mock.requests_to("/api/html-pages/create").len(), 1);
}

fn write_svg(dir: &Path, name: &str, padding: usize) {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><!--{}--></svg>"#,
        " ".repeat(padding)
    );
    std::fs::write(dir.join(name), svg).unwrap();
}

#[tokio::test]
async fn e3_page_over_5_mib_is_refused_listing_largest_images_first() {
    let dir = TempDir::new().unwrap();
    // SVGs embed byte-for-byte (then base64), so 4.5 MB of files is over the cap cheaply.
    write_svg(dir.path(), "small.svg", 1_000_000);
    write_svg(dir.path(), "huge.svg", 2_000_000);
    write_svg(dir.path(), "mid.svg", 1_500_000);
    let harness = harness().await;
    let html: String = ["small", "huge", "mid"]
        .iter()
        .map(|n| format!(r#"<img alt="{GOOD_ALT}" src="{n}.svg">"#))
        .collect();

    let error = harness
        .try_call("create_html_page", create_args(&html, dir.path()))
        .await
        .expect_err("an oversized page is refused");

    let text = error.to_string();
    assert!(
        text.contains("over the 5242880 byte (5 MiB) limit"),
        "{text}"
    );
    let at = |name: &str| {
        text.find(name)
            .unwrap_or_else(|| panic!("{name} in {text}"))
    };
    assert!(
        at("huge.svg") < at("mid.svg") && at("mid.svg") < at("small.svg"),
        "{text}"
    );
    assert!(text.contains("huge.svg ("), "{text}");
    assert!(harness.mock.requests().is_empty());

    harness
        .try_call(
            "replace_html_page",
            json!({ "page_id": "page-7", "html": html, "base_dir": dir.path() }),
        )
        .await
        .expect_err("replace enforces the same cap");
    assert!(harness.mock.requests().is_empty());
}
