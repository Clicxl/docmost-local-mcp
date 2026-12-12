mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

fn imported() -> serde_json::Value {
    json!({ "data": { "id": "page-new", "slugId": "s-new", "title": "Quarterly Plan", "spaceId": "space-1" }, "success": true })
}

#[tokio::test]
async fn import_sends_real_file_name_and_returns_id_and_title() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/import", 200, imported());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Quarterly Plan.MD");
    std::fs::write(&path, "MD-BYTES-1").unwrap();

    let result = harness
        .call(
            "import_page",
            json!({ "space_id": "space-1", "local_path": path.to_str().unwrap() }),
        )
        .await;

    let imports = harness.mock.requests_to("/api/pages/import");
    assert_eq!(imports.len(), 1);
    assert!(imports[0].content_type.starts_with("multipart/form-data"));
    let body = imports[0].multipart_text();
    assert!(body.contains("name=\"spaceId\"\r\n\r\nspace-1"), "{body}");
    assert!(
        body.contains("name=\"file\"; filename=\"Quarterly Plan.MD\""),
        "{body}"
    );
    assert!(body.contains("MD-BYTES-1"));
    let text = result.text();
    assert!(
        text.contains("page-new") && text.contains("Quarterly Plan"),
        "{text}"
    );
    assert_eq!(harness.mock.requests_to("/api/pages/move").len(), 0);
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn import_with_parent_is_followed_by_a_move_under_that_parent() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/import", 200, imported());
    // move_page reads the page, resolves the parent, then re-reads the moved page.
    for page in [
        json!({ "id": "page-new", "spaceId": "space-1" }),
        json!({ "id": "parent-uuid", "spaceId": "space-1" }),
        json!({ "id": "page-new", "spaceId": "space-1", "parentPageId": "parent-uuid" }),
    ] {
        harness
            .mock
            .on("/api/pages/info", 200, json!({ "data": page }));
    }
    harness.mock.on(
        "/api/pages/sidebar-pages",
        200,
        json!({ "data": { "items": [] } }),
    );
    harness
        .mock
        .on("/api/pages/move", 200, json!({ "data": {} }));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.md");
    std::fs::write(&path, "# Notes").unwrap();

    let result = harness
        .call(
            "import_page",
            json!({
                "space_id": "space-1",
                "local_path": path.to_str().unwrap(),
                "parent_page_id": "parent-uuid"
            }),
        )
        .await;

    let order: Vec<String> = harness
        .mock
        .requests()
        .into_iter()
        .map(|r| r.path)
        .filter(|p| p == "/api/pages/import" || p == "/api/pages/move")
        .collect();
    assert_eq!(order, ["/api/pages/import", "/api/pages/move"]);
    let moves = harness.mock.requests_to("/api/pages/move");
    assert_eq!(moves.len(), 1);
    let sent = moves[0].json();
    assert_eq!(sent["pageId"], "page-new");
    assert_eq!(sent["parentPageId"], "parent-uuid");
    assert!(result.text().contains("page-new"), "{}", result.text());
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn unsupported_extension_fails_listing_allowed_ones_with_no_requests() {
    let harness = spawn_harness().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "plain").unwrap();

    let error = harness
        .try_call(
            "import_page",
            json!({ "space_id": "space-1", "local_path": path.to_str().unwrap() }),
        )
        .await
        .expect_err("a .txt file must fail");

    let message = error.to_string();
    for ext in [".md", ".html"] {
        assert!(message.contains(ext), "{message}");
    }
    assert!(harness.mock.requests().is_empty());
}

#[tokio::test]
async fn missing_file_fails_naming_the_path_with_no_requests() {
    let harness = spawn_harness().await;
    let missing = tempfile::tempdir().unwrap().path().join("gone.md");

    let error = harness
        .try_call(
            "import_page",
            json!({ "space_id": "space-1", "local_path": missing.to_str().unwrap() }),
        )
        .await
        .expect_err("a missing file must fail");

    assert!(error.to_string().contains("gone.md"), "{error}");
    assert!(harness.mock.requests().is_empty());
}

#[tokio::test]
async fn docx_and_pdf_are_refused_naming_the_enterprise_module_with_no_requests() {
    let harness = spawn_harness().await;
    let dir = tempfile::tempdir().unwrap();
    for name in ["plan.docx", "plan.PDF"] {
        let path = dir.path().join(name);
        std::fs::write(&path, "bytes").unwrap();

        let error = harness
            .try_call(
                "import_page",
                json!({ "space_id": "space-1", "local_path": path.to_str().unwrap() }),
            )
            .await
            .expect_err("docx/pdf must be refused");

        let message = error.to_string();
        assert!(message.contains("enterprise module"), "{message}");
        assert!(message.contains(".md or .html"), "{message}");
    }
    assert!(harness.mock.requests().is_empty());
}
