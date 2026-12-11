mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

fn content(locked_by: serde_json::Value) -> serde_json::Value {
    json!({ "data": { "html": "<p>x</p>", "lockedById": locked_by, "canManageLock": true }, "success": true })
}

#[tokio::test]
async fn lock_sends_page_id_and_reports_locked() {
    let harness = spawn_harness().await;
    harness
        .mock
        .on("/api/html-pages/lock", 200, content(json!("u1")));

    let result = harness
        .call("lock_html_page", json!({ "page_id": "page-7" }))
        .await;

    let requests = harness.mock.requests_to("/api/html-pages/lock");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].json(), json!({ "pageId": "page-7" }));
    assert_eq!(result.text(), "HTML page `page-7` is now locked.");
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn unlock_sends_page_id_and_reports_unlocked() {
    let harness = spawn_harness().await;
    harness
        .mock
        .on("/api/html-pages/unlock", 200, content(json!(null)));

    let result = harness
        .call("unlock_html_page", json!({ "page_id": "page-7" }))
        .await;

    let requests = harness.mock.requests_to("/api/html-pages/unlock");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].json(), json!({ "pageId": "page-7" }));
    assert_eq!(result.text(), "HTML page `page-7` is now unlocked.");
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn lock_and_unlock_403_say_you_cannot_change_the_lock() {
    let harness = spawn_harness().await;
    for (tool, endpoint) in [
        ("lock_html_page", "/api/html-pages/lock"),
        ("unlock_html_page", "/api/html-pages/unlock"),
    ] {
        harness.mock.on(
            endpoint,
            403,
            json!({ "message": "Only the page author or an admin can lock this page" }),
        );
        let result = harness.call(tool, json!({ "page_id": "page-7" })).await;
        assert_eq!(
            result.text(),
            "You can't change the lock on page page-7. Only its author or a workspace admin can."
        );
        assert_eq!(result.is_error, Some(true));
    }
}
