mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::{CallToolResultExt, Harness, spawn_harness};
use image::{ImageFormat, Rgb, RgbImage};
use rmcp::model::RawContent;
use serde_json::{Value, json};
use std::io::Cursor;

fn encoded(width: u32, height: u32, format: ImageFormat, mime: &str) -> String {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_fn(width, height, |x, y| Rgb([x as u8, y as u8, 9]))
        .write_to(&mut bytes, format)
        .unwrap();
    format!("data:{mime};base64,{}", STANDARD.encode(bytes.into_inner()))
}

/// Four images: 1200 wide, 300 wide, 1000 wide (WebP), 600 wide.
async fn harness_with_page(extra: &str) -> Harness {
    let big = encoded(1200, 600, ImageFormat::Png, "image/png");
    let small = encoded(300, 200, ImageFormat::Png, "image/png");
    let webp = encoded(1000, 500, ImageFormat::WebP, "image/webp");
    let mid = encoded(600, 300, ImageFormat::Png, "image/png");
    let html = format!(
        r#"<img alt="Big shot" data-src-name="big.png" src="{big}"><img src="{small}"><img alt="Web" src="{webp}"><img data-src-name="mid.png" src="{mid}">{extra}"#
    );
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/info",
        200,
        json!({ "data": { "html": html, "lockedById": null, "canManageLock": false },
            "success": true }),
    );
    harness
}

/// Text labels and decoded image widths, in the order returned.
async fn call(harness: &Harness, args: Value) -> (Vec<String>, Vec<u32>) {
    let result = harness.call("get_html_page_images", args).await;
    let mut labels = Vec::new();
    let mut widths = Vec::new();
    for content in &result.content {
        match &content.raw {
            RawContent::Text(t) => labels.push(t.text.clone()),
            RawContent::Image(i) => {
                assert_eq!(i.mime_type, "image/png");
                let bytes = STANDARD.decode(&i.data).unwrap();
                widths.push(image::load_from_memory(&bytes).unwrap().width());
            }
            _ => panic!("unexpected content"),
        }
    }
    (labels, widths)
}

#[tokio::test]
async fn d1_all_images_in_order_with_labels() {
    let harness = harness_with_page("").await;
    let (labels, widths) = call(&harness, json!({ "page_id": "p" })).await;
    assert_eq!(
        labels,
        [
            "img-1 · big.png · Big shot",
            "img-2 · - · -",
            "img-3 · - · Web",
            "img-4 · mid.png · -"
        ]
    );
    assert_eq!(widths, [800, 300, 800, 600]);
}

#[tokio::test]
async fn d2_only_the_requested_indexes_in_the_order_given() {
    let harness = harness_with_page("").await;
    let (labels, widths) = call(&harness, json!({ "page_id": "p", "indexes": [4, 2] })).await;
    assert_eq!(labels, ["img-4 · mid.png · -", "img-2 · - · -"]);
    assert_eq!(widths, [600, 300]);
}

#[tokio::test]
async fn d3_wide_images_shrink_narrow_ones_keep_their_size() {
    let harness = harness_with_page("").await;
    let (_, widths) = call(&harness, json!({ "page_id": "p", "max_width": 400 })).await;
    assert_eq!(widths, [400, 300, 400, 400]);
}

#[tokio::test]
async fn d4_out_of_range_index_names_the_valid_range() {
    let harness = harness_with_page("").await;
    for bad in [5, 0] {
        let error = harness
            .try_call(
                "get_html_page_images",
                json!({ "page_id": "p", "indexes": [1, bad] }),
            )
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains(&format!("index {bad} is out of range"))
                && message.contains("images 1-4"),
            "{message}"
        );
    }
}

#[tokio::test]
async fn svg_is_labelled_not_previewed_and_no_images_says_so() {
    let svg = format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode("<svg xmlns=\"http://www.w3.org/2000/svg\"/>")
    );
    let harness = harness_with_page(&format!(r#"<img alt="Logo" src="{svg}">"#)).await;
    let (labels, widths) = call(&harness, json!({ "page_id": "p", "indexes": [5] })).await;
    assert!(widths.is_empty());
    assert!(
        labels[0].starts_with("img-5 · - · Logo\nSVG, not previewed"),
        "{labels:?}"
    );

    let empty = spawn_harness().await;
    empty.mock.on(
        "/api/html-pages/info",
        200,
        json!({ "data": { "html": "<p>x</p>", "lockedById": null, "canManageLock": false },
            "success": true }),
    );
    let result = empty
        .call("get_html_page_images", json!({ "page_id": "p" }))
        .await;
    assert!(result.text().contains("no embedded images"));
}

#[tokio::test]
async fn gif_is_previewed_as_png() {
    let gif = encoded(40, 30, ImageFormat::Gif, "image/gif");
    let harness = harness_with_page(&format!(r#"<img alt="Spinner" src="{gif}">"#)).await;
    let (labels, widths) = call(&harness, json!({ "page_id": "p", "indexes": [5] })).await;
    assert_eq!(widths, vec![40]);
    assert!(labels[0].starts_with("img-5 · - · Spinner"), "{labels:?}");
}
