mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

#[tokio::test]
async fn delete_page_sends_only_page_id_and_confirms_trash() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/delete", 200, json!({}));

    let result = harness
        .call("delete_page", json!({ "page_id": "page-7" }))
        .await;

    let requests = harness.mock.requests_to("/api/pages/delete");
    assert_eq!(requests.len(), 1);
    let body = requests[0].json();
    assert_eq!(body, json!({ "pageId": "page-7" }));
    assert!(body.get("permanentlyDelete").is_none());
    let text = result.text();
    assert!(text.contains("to the trash"), "{text}");
    assert!(text.contains("restored from Docmost's trash"), "{text}");
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn delete_page_ignores_a_permanent_flag_from_the_caller() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/delete", 200, json!({}));

    harness
        .call(
            "delete_page",
            json!({ "page_id": "page-7", "permanently_delete": true, "permanentlyDelete": true }),
        )
        .await;

    let requests = harness.mock.requests_to("/api/pages/delete");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].json(), json!({ "pageId": "page-7" }));
}

#[tokio::test]
async fn delete_page_403_surfaces_the_server_message() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/pages/delete",
        403,
        json!({ "message": "This page is locked" }),
    );

    let error = harness
        .try_call("delete_page", json!({ "page_id": "page-7" }))
        .await
        .expect_err("a 403 must fail the call");

    assert!(error.to_string().contains("This page is locked"), "{error}");
}

#[tokio::test]
async fn get_page_marks_a_trashed_page() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/pages/info",
        200,
        json!({ "data": { "id": "page-1", "slugId": "s1", "title": "Old", "deletedAt": "2026-12-12T10:00:00.000Z" } }),
    );

    let text = harness
        .call("get_page", json!({ "slug_id": "s1" }))
        .await
        .text();

    assert!(text.contains("In trash: yes, since 2026-12-12"), "{text}");
}

#[tokio::test]
async fn get_page_does_not_mark_a_live_page() {
    let harness = spawn_harness().await;
    harness.mock.on(
        "/api/pages/info",
        200,
        json!({ "data": { "id": "page-1", "slugId": "s1", "title": "Live" } }),
    );

    let text = harness
        .call("get_page", json!({ "slug_id": "s1" }))
        .await
        .text();

    assert!(!text.contains("In trash"), "{text}");
}
