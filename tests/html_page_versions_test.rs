mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

#[tokio::test]
async fn list_versions_sends_page_id_and_renders_id_time_and_creator() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/versions",
        200,
        json!({ "data": [
            { "id": "ver-2", "createdAt": "2026-02-02T10:00:00Z", "createdById": "u1", "createdByName": "Ada" },
            { "id": "ver-1", "createdAt": "2026-01-01T09:00:00Z", "createdById": null, "createdByName": null }
        ], "success": true }),
    );

    let result = harness
        .call("list_html_page_versions", json!({ "page_id": "page-7" }))
        .await;

    let requests = harness.mock.requests_to("/api/html-pages/versions");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].json(), json!({ "pageId": "page-7" }));
    let text = result.text();
    assert!(
        text.contains("`ver-2` · 2026-02-02T10:00:00Z · Ada"),
        "{text}"
    );
    assert!(
        text.contains("`ver-1` · 2026-01-01T09:00:00Z · unknown"),
        "{text}"
    );
    assert!(
        text.find("ver-2").unwrap() < text.find("ver-1").unwrap(),
        "{text}"
    );
}

#[tokio::test]
async fn restore_sends_page_and_version_ids_and_confirms() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/restore",
        200,
        json!({ "data": { "html": "<p>old</p>", "lockedById": null, "canManageLock": true }, "success": true }),
    );

    let result = harness
        .call(
            "restore_html_page_version",
            json!({ "page_id": "page-7", "version_id": "ver-1" }),
        )
        .await;

    let requests = harness.mock.requests_to("/api/html-pages/restore");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].json(),
        json!({ "pageId": "page-7", "versionId": "ver-1" })
    );
    assert_eq!(
        result.text(),
        "Restored HTML page `page-7` to version `ver-1`."
    );
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn restore_403_says_the_page_is_locked() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/html-pages/restore",
        403,
        json!({ "message": "This page is locked" }),
    );

    let result = harness
        .call(
            "restore_html_page_version",
            json!({ "page_id": "page-7", "version_id": "ver-1" }),
        )
        .await;

    assert_eq!(
        result.text(),
        "Page page-7 is locked. Only its author or a workspace admin can change it."
    );
    assert_eq!(result.is_error, Some(true));
}
