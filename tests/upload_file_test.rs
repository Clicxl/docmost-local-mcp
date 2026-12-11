mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

fn record(url: Option<&str>) -> serde_json::Value {
    let mut body = json!({ "id": "att-1", "fileName": "my report.pdf", "pageId": "page-7" });
    if let Some(url) = url {
        body["url"] = json!(url);
    }
    body
}

#[tokio::test]
async fn upload_sends_page_id_then_file_and_returns_id_and_url() {
    let harness = spawn_harness().await;
    // The controller replies with the bare record, not a `{ data }` envelope.
    harness.mock.on(
        "/api/files/upload",
        200,
        record(Some("https://docs.test/api/files/att-1/my%20report.pdf")),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my report.pdf");
    std::fs::write(&path, "PDF-BYTES-123").unwrap();

    let result = harness
        .call(
            "upload_file",
            json!({ "page_id": "page-7", "local_path": path.to_str().unwrap() }),
        )
        .await;

    let requests = harness.mock.requests_to("/api/files/upload");
    assert_eq!(requests.len(), 1);
    assert!(requests[0].content_type.starts_with("multipart/form-data"));
    let body = requests[0].multipart_text();
    assert!(body.contains("name=\"pageId\"\r\n\r\npage-7"));
    assert!(body.contains("name=\"file\"; filename=\"my report.pdf\""));
    assert!(body.contains("PDF-BYTES-123"));
    assert!(
        body.find("name=\"pageId\"") < body.find("name=\"file\""),
        "pageId must come before the file"
    );
    let text = result.text();
    assert!(text.contains("`att-1`"), "{text}");
    assert!(
        text.contains("https://docs.test/api/files/att-1/my%20report.pdf"),
        "{text}"
    );
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn upload_builds_the_api_url_when_the_server_sends_none() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/files/upload", 200, record(None));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    std::fs::write(&path, "x").unwrap();

    let result = harness
        .call(
            "upload_file",
            json!({ "page_id": "page-7", "local_path": path.to_str().unwrap() }),
        )
        .await;

    assert!(
        result.text().contains("/api/files/att-1/my%20report.pdf"),
        "{}",
        result.text()
    );
}

#[tokio::test]
async fn missing_local_file_fails_naming_the_path_with_no_requests() {
    let harness = spawn_harness().await;
    let missing = tempfile::tempdir().unwrap().path().join("nope.png");
    let missing = missing.to_str().unwrap().to_string();

    let error = harness
        .try_call(
            "upload_file",
            json!({ "page_id": "page-7", "local_path": missing }),
        )
        .await
        .expect_err("a missing file must fail");

    assert!(error.to_string().contains("nope.png"), "{error}");
    assert!(harness.mock.requests().is_empty());
}

#[tokio::test]
async fn upload_file_description_says_regular_pages_and_points_html_pages_at_html_tools() {
    let harness = spawn_harness().await;
    let tools = harness.client.list_tools(None).await.unwrap().tools;
    let tool = tools.iter().find(|t| t.name == "upload_file").unwrap();
    let description = tool.description.as_deref().unwrap();
    assert!(description.contains("regular"), "{description}");
    assert!(description.contains("HTML pages"), "{description}");
    assert!(description.contains("create_html_page"), "{description}");
}
