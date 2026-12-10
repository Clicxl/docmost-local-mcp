mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::{CallToolResultExt, Harness, spawn_harness};
use image::{ImageFormat, Rgb, RgbImage};
use serde_json::{Value, json};
use std::{io::Cursor, path::Path};
use tempfile::TempDir;

fn encoded(width: u32, height: u32, format: ImageFormat, mime: &str) -> String {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_fn(width, height, |x, y| Rgb([x as u8, y as u8, 9]))
        .write_to(&mut bytes, format)
        .unwrap();
    format!("data:{mime};base64,{}", STANDARD.encode(bytes.into_inner()))
}

struct Fixture {
    png: String,
    webp: String,
    html: String,
}

fn fixture() -> Fixture {
    let png = encoded(30, 20, ImageFormat::Png, "image/png");
    let webp = encoded(40, 40, ImageFormat::WebP, "image/webp");
    let html = format!(
        r#"<h1>Totals</h1><p>Old text</p><img alt="Totals chart for the quarter" data-src-name="a.png" src="{png}"><img alt="Trend line across the whole year" src="{webp}">"#
    );
    Fixture { png, webp, html }
}

async fn harness(html: &str) -> Harness {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/info",
        200,
        json!({ "data": { "html": html, "lockedById": null, "canManageLock": false },
            "success": true }),
    );
    harness.mock.on(
        "/api/html-pages/replace",
        200,
        json!({ "data": { "html": "<p>stored</p>", "lockedById": null, "canManageLock": false },
            "success": true }),
    );
    harness
}

fn edit(harness_args: Vec<(&str, &str)>, base_dir: Option<&Path>) -> Value {
    let edits: Vec<Value> = harness_args
        .into_iter()
        .map(|(old, new)| json!({ "old_text": old, "new_text": new }))
        .collect();
    json!({ "page_id": "page-1", "edits": edits, "base_dir": base_dir })
}

fn uploaded(harness: &Harness) -> String {
    let requests = harness.mock.requests_to("/api/html-pages/replace");
    assert_eq!(requests.len(), 1);
    requests[0].multipart_text()
}

#[tokio::test]
async fn d1_d3_text_edits_apply_in_order_and_keep_images_byte_identical() {
    let f = fixture();
    let harness = harness(&f.html).await;

    harness
        .call(
            "edit_html_page",
            edit(
                vec![("Old text", "New text"), ("New text", "Newer text")],
                None,
            ),
        )
        .await;

    let body = uploaded(&harness);
    assert!(body.contains("<p>Newer text</p>"), "{body}");
    assert!(body.contains(&f.png) && body.contains(&f.webp));
    assert!(
        body.contains(&f.html.replace("Old text", "Newer text")),
        "{body}"
    );
}

#[tokio::test]
async fn d2_zero_or_many_matches_name_the_edit_and_send_nothing() {
    let f = fixture();
    let harness = harness(&f.html).await;

    for (edits, needle) in [
        (vec![("Old text", "x"), ("missing words", "y")], "edit 2"),
        (vec![("<img alt", "x")], "edit 1"),
        (vec![("", "x")], "must not be empty"),
    ] {
        let error = harness
            .try_call("edit_html_page", edit(edits, None))
            .await
            .expect_err("bad edit fails the call")
            .to_string();
        assert!(error.contains(needle), "{error}");
    }
    assert!(
        harness
            .mock
            .requests_to("/api/html-pages/replace")
            .is_empty()
    );
}

/// The placeholder token of image `n`, read from the `get_html_page` view.
async fn token(harness: &Harness, n: usize) -> String {
    let view = harness
        .call("get_html_page", json!({ "page_id": "page-1" }))
        .await
        .text();
    let pattern = format!(r"data:…\[img-{n}, [^\]]*\]");
    regex::Regex::new(&pattern)
        .unwrap()
        .find(&view)
        .unwrap_or_else(|| panic!("no token {n} in {view}"))
        .as_str()
        .to_string()
}

#[tokio::test]
async fn d4_local_png_src_is_embedded_as_webp_and_other_images_stay_identical() {
    let f = fixture();
    let dir = TempDir::new().unwrap();
    RgbImage::from_fn(50, 50, |x, y| Rgb([x as u8, y as u8, 200]))
        .save_with_format(dir.path().join("new.png"), ImageFormat::Png)
        .unwrap();
    let harness = harness(&f.html).await;
    let first = token(&harness, 1).await;

    harness
        .call(
            "edit_html_page",
            edit(vec![(&first, "new.png")], Some(dir.path())),
        )
        .await;

    let body = uploaded(&harness);
    assert!(!body.contains(&f.png), "old image must be gone");
    assert!(body.contains(&f.webp), "untouched image must be identical");
    assert!(body.contains(r#"src="data:image/webp;base64,"#), "{body}");
    assert!(body.contains(r#"data-src-name="new.png""#), "{body}");
}

#[tokio::test]
async fn d5_a_partly_deleted_token_fails_as_damaged_and_sends_nothing() {
    let f = fixture();
    let harness = harness(&f.html).await;
    let second = token(&harness, 2).await;
    let (head, _) = second.split_at(second.len() - 6);

    let error = harness
        .try_call("edit_html_page", edit(vec![(&second, head)], None))
        .await
        .expect_err("damaged token fails the call")
        .to_string();

    assert!(error.contains("damaged image placeholder"), "{error}");
    assert!(error.contains("img-2"), "{error}");
    assert!(
        harness
            .mock
            .requests_to("/api/html-pages/replace")
            .is_empty()
    );
}

#[tokio::test]
async fn d6_removing_a_whole_img_tag_drops_that_image() {
    let f = fixture();
    let harness = harness(&f.html).await;
    let first = token(&harness, 1).await;
    let tag =
        format!(r#"<img alt="Totals chart for the quarter" data-src-name="a.png" src="{first}">"#);

    harness
        .call("edit_html_page", edit(vec![(&tag, "")], None))
        .await;

    let body = uploaded(&harness);
    assert!(!body.contains(&f.png));
    assert!(body.contains(&f.webp));
    assert_eq!(body.matches("<img").count(), 1);
}

#[tokio::test]
async fn an_edit_that_splits_a_token_is_refused_and_sends_nothing() {
    let f = fixture();
    let harness = harness(&f.html).await;
    let first = token(&harness, 1).await;
    let cut = first.find("[img-1").unwrap() + "[img-1".len();
    let old = format!(
        r#"<img alt="Totals chart for the quarter" data-src-name="a.png" src="{}"#,
        &first[..cut]
    );

    let error = harness
        .try_call("edit_html_page", edit(vec![(&old, "")], None))
        .await
        .expect_err("split token fails the call")
        .to_string();

    assert!(error.contains("damaged image placeholder"), "{error}");
    assert!(
        error.contains("edit 1") && error.contains("img-1"),
        "{error}"
    );
    assert!(
        harness
            .mock
            .requests_to("/api/html-pages/replace")
            .is_empty()
    );
}

#[tokio::test]
async fn an_empty_edits_list_is_invalid() {
    let harness = harness(&fixture().html).await;
    let error = harness
        .try_call("edit_html_page", edit(vec![], None))
        .await
        .expect_err("empty edits fail")
        .to_string();
    assert!(error.contains("edits must not be empty"), "{error}");
}
