mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

const PAGE_ROW: &str = r#"{ "data": { "id": "page-7", "slugId": "slug-7", "title": "Click Through", "spaceId": "space-1" }, "success": true }"#;

fn page_row() -> serde_json::Value {
    serde_json::from_str(PAGE_ROW).unwrap()
}

#[tokio::test]
async fn create_html_page_uploads_html_with_title_and_ids() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/html-pages/create", 200, page_row());

    let html = "<html><head><title>Old Title</title></head><body>Hi</body></html>";
    let result = harness
        .call(
            "create_html_page",
            json!({ "space_id": "space-1", "title": "Click Through", "html": html, "parent_page_id": "parent-1" }),
        )
        .await;

    let requests = harness.mock.requests_to("/api/html-pages/create");
    assert_eq!(requests.len(), 1);
    assert!(requests[0].content_type.starts_with("multipart/form-data"));
    let body = requests[0].multipart_text();
    assert!(
        body.contains("name=\"file\"; filename=\"page.html\""),
        "{body}"
    );
    assert!(body.contains("name=\"spaceId\"\r\n\r\nspace-1"), "{body}");
    assert!(
        body.contains("name=\"parentPageId\"\r\n\r\nparent-1"),
        "{body}"
    );
    // Text fields must precede the file part (@fastify/multipart only sees earlier fields).
    let file_at = body.find("name=\"file\"").unwrap();
    assert!(body.find("name=\"spaceId\"").unwrap() < file_at, "{body}");
    assert!(
        body.find("name=\"parentPageId\"").unwrap() < file_at,
        "{body}"
    );
    // The title arg wins over the document's own <title>.
    assert!(body.contains("<title>Click Through</title>"), "{body}");
    assert!(!body.contains("Old Title"), "{body}");

    // D3: page ID, slug ID and the uploaded size (the document after the title was set).
    let text = result.text();
    let uploaded = "<html><head><title>Click Through</title></head><body>Hi</body></html>".len();
    assert!(
        text.contains("`page-7`") && text.contains("`slug-7`"),
        "{text}"
    );
    assert!(text.contains(&format!("{uploaded} bytes")), "{text}");
}

#[tokio::test]
async fn create_html_page_omits_parent_and_adds_title_when_missing() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/html-pages/create", 200, page_row());

    harness
        .call(
            "create_html_page",
            json!({ "space_id": "space-1", "title": "Click Through", "html": "<html><head></head><body>Hi</body></html>" }),
        )
        .await;

    let body = harness.mock.requests_to("/api/html-pages/create")[0].multipart_text();
    assert!(!body.contains("parentPageId"), "{body}");
    assert!(
        body.contains("<head><title>Click Through</title></head>"),
        "{body}"
    );
}

#[tokio::test]
async fn replace_html_page_uploads_file_and_reports_size_and_lock() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/replace",
        200,
        json!({ "data": { "html": "<p>stored!</p>", "updatedAt": "2026-01-01T00:00:00Z",
            "updatedById": "u1", "lockedById": "u2", "lockedAt": "2026-01-01T00:00:00Z",
            "canManageLock": true }, "success": true }),
    );

    let result = harness
        .call(
            "replace_html_page",
            json!({ "page_id": "page-7", "html": "<p>new body</p>" }),
        )
        .await;

    let requests = harness.mock.requests_to("/api/html-pages/replace");
    assert_eq!(requests.len(), 1);
    let body = requests[0].multipart_text();
    assert!(
        body.contains("name=\"file\"; filename=\"page.html\""),
        "{body}"
    );
    assert!(body.contains("<p>new body</p>"), "{body}");
    assert!(body.contains("name=\"pageId\"\r\n\r\npage-7"), "{body}");
    assert!(
        body.find("name=\"pageId\"").unwrap() < body.find("name=\"file\"").unwrap(),
        "{body}"
    );

    let text = result.text();
    assert!(text.contains("`page-7`"), "{text}");
    assert!(text.contains("14 bytes"), "{text}"); // "<p>stored!</p>"
    assert!(text.contains("Locked by user `u2`"), "{text}");
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn replace_html_page_403_says_the_page_is_locked() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/replace",
        403,
        json!({ "message": "This page is locked" }),
    );

    let result = harness
        .call(
            "replace_html_page",
            json!({ "page_id": "page-7", "html": "<p>x</p>" }),
        )
        .await;

    assert_eq!(
        result.text(),
        "Page page-7 is locked. Only its author or a workspace admin can change it."
    );
}

#[tokio::test]
async fn replace_html_page_other_403_is_a_normal_error() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/replace",
        403,
        json!({ "message": "Forbidden" }),
    );

    let error = harness
        .try_call(
            "replace_html_page",
            json!({ "page_id": "page-7", "html": "<p>x</p>" }),
        )
        .await
        .expect_err("a non-lock 403 is a tool error");
    assert!(error.to_string().contains("403"), "{error}");
}

#[tokio::test]
async fn create_html_page_rejects_a_blank_title_without_calling_docmost() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/html-pages/create", 200, page_row());

    let error = harness
        .try_call(
            "create_html_page",
            json!({ "space_id": "space-1", "title": "  ", "html": "<p>x</p>" }),
        )
        .await
        .expect_err("a blank title is invalid");
    assert!(
        error.to_string().contains("title must not be empty"),
        "{error}"
    );
    assert!(
        harness
            .mock
            .requests_to("/api/html-pages/create")
            .is_empty()
    );
}
