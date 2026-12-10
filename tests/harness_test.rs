mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

#[tokio::test]
async fn harness_create_page_uploads_markdown_import() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/pages/import",
        200,
        json!({
            "data": { "id": "page-42", "slugId": "slug-42", "title": "Release Notes", "spaceId": "space-1" },
            "success": true
        }),
    );

    let result = harness
        .call(
            "create_page",
            json!({ "space_id": "space-1", "title": "Release Notes", "markdown": "Hello **harness**" }),
        )
        .await;

    let imports = harness.mock.requests_to("/api/pages/import");
    assert_eq!(imports.len(), 1);
    assert!(imports[0].content_type.starts_with("multipart/form-data"));
    let body = imports[0].multipart_text();
    assert!(body.contains("filename=\"page.md\""), "body: {body}");
    assert!(
        body.contains("name=\"spaceId\"\r\n\r\nspace-1"),
        "body: {body}"
    );
    assert!(body.contains("Hello **harness**"), "body: {body}");
    assert!(
        result.text().contains("page-42"),
        "result: {}",
        result.text()
    );
}

#[tokio::test]
async fn harness_overrides_default_version_route() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/version",
        200,
        json!({ "data": { "currentVersion": "0.25.3" }, "success": true }),
    );
    harness.mock.on(
        "/api/pages/update",
        200,
        json!({ "data": { "id": "page-1", "slugId": "slug-1", "title": "T", "spaceId": "space-1" }, "success": true }),
    );

    let result = harness
        .call(
            "update_page",
            json!({ "page_id": "page-1", "markdown": "New body" }),
        )
        .await;

    // 0.25.3 predates REST body updates (v0.70.0); the default 0.98.1 would give no note.
    assert!(
        result.text().contains("v0.25.3") && result.text().contains("body was NOT changed"),
        "result: {}",
        result.text()
    );
}

#[tokio::test]
async fn harness_retries_after_401_on_a_registered_route() {
    let harness = spawn_harness().await;
    harness
        .mock
        .on("/api/spaces/info", 401, json!({ "message": "expired" }));
    harness.mock.on(
        "/api/spaces/info",
        200,
        json!({ "data": { "id": "space-1", "name": "Engineering", "slug": "eng" }, "success": true }),
    );

    let result = harness
        .call("get_space", json!({ "space_id": "space-1" }))
        .await;

    assert!(
        result.text().contains("Engineering"),
        "result: {}",
        result.text()
    );
    assert_eq!(harness.mock.requests_to("/api/spaces/info").len(), 2);
    assert_eq!(harness.mock.requests_to("/api/auth/login").len(), 1);
}
