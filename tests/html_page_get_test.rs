mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::{CallToolResultExt, spawn_harness};
use image::{ImageFormat, Rgb, RgbImage};
use serde_json::json;
use std::io::Cursor;

fn encoded(width: u32, height: u32, format: ImageFormat, mime: &str) -> String {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_fn(width, height, |x, y| Rgb([x as u8, y as u8, 9]))
        .write_to(&mut bytes, format)
        .unwrap();
    format!("data:{mime};base64,{}", STANDARD.encode(bytes.into_inner()))
}

fn svg(padding: usize) -> String {
    let body = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><!--{}--></svg>",
        "x".repeat(padding)
    );
    format!("data:image/svg+xml;base64,{}", STANDARD.encode(body))
}

async fn get(html: &str, locked_by: Option<&str>, can_manage: bool) -> String {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/info",
        200,
        json!({ "data": { "html": html, "lockedById": locked_by, "canManageLock": can_manage },
            "success": true }),
    );
    let result = harness
        .call("get_html_page", json!({ "page_id": "page-1" }))
        .await;
    assert_eq!(
        harness.mock.requests_to("/api/html-pages/info")[0].json(),
        json!({ "pageId": "page-1" })
    );
    result.text()
}

#[tokio::test]
async fn d1_d2_three_images_fold_to_tokens_and_keep_alt_and_source_name() {
    let png = encoded(3, 2, ImageFormat::Png, "image/png");
    let webp = encoded(4, 4, ImageFormat::WebP, "image/webp");
    let svg = svg(10);
    let html = format!(
        r#"<p>t</p><img alt="Shot of the totals" data-src-name="a.png" src="{png}"><img src='{webp}' alt="b"><img class="c" src="{svg}"/>"#
    );

    let text = get(&html, None, false).await;

    let png_size = format!("{}B", png.len());
    let webp_size = format!("{}B", webp.len());
    let svg_size = format!("{}B", svg.len());
    for expected in [
        format!(
            r#"<img alt="Shot of the totals" data-src-name="a.png" src="data:…[img-1, png, 3×2, {png_size}]">"#
        ),
        format!(r#"<img src='data:…[img-2, webp, 4×4, {webp_size}]' alt="b">"#),
        format!(r#"<img class="c" src="data:…[img-3, svg, 0×0, {svg_size}]"/>"#),
    ] {
        assert!(text.contains(&expected), "{expected}\n{text}");
    }
    assert!(text.contains("Images: 3"), "{text}");
    assert!(!text.contains("base64"), "{text}");
}

#[tokio::test]
async fn d3_https_images_and_plain_pages_are_unchanged() {
    let html = r#"<h1>Hi &amp; bye</h1><img alt="x" src="https://x.test/a.png"><p>no image</p>"#;
    let text = get(html, None, false).await;
    assert!(text.contains(&format!("```html\n{html}\n```")), "{text}");
    assert!(text.contains("Images: 0"), "{text}");
}

#[tokio::test]
async fn d4_lock_state_and_can_manage_lock_are_shown() {
    let locked = get("<p>x</p>", Some("user-2"), true).await;
    assert!(locked.contains("Page ID: `page-1`"), "{locked}");
    assert!(locked.contains("Locked: yes"), "{locked}");
    assert!(locked.contains("Can change lock: yes"), "{locked}");

    let open = get("<p>x</p>", None, false).await;
    assert!(open.contains("Locked: no"), "{open}");
    assert!(open.contains("Can change lock: no"), "{open}");
}

#[tokio::test]
async fn d5_two_megabytes_of_images_stay_under_20kb() {
    let images: String = (0..4)
        .map(|i| format!(r#"<img alt="Big {i}" src="{}">"#, svg(500_000)))
        .collect();
    assert!(images.len() > 2_000_000);

    let text = get(&images, None, false).await;

    assert!(text.len() < 20_000, "{} bytes", text.len());
    assert!(text.contains("Images: 4"), "{text}");
}
