mod common;

use common::{CallToolResultExt, spawn_harness};
use serde_json::json;

fn page() -> serde_json::Value {
    json!({ "data": { "id": "page-1", "slugId": "s1", "title": "Plan", "spaceId": "space-1" } })
}

#[tokio::test]
async fn create_page_html_uploads_page_html_with_title_heading() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/import", 200, page());

    let result = harness
        .call(
            "create_page",
            json!({ "space_id": "space-1", "title": "Plan & <Goals>", "markdown": "<p>Hi</p>", "format": "html" }),
        )
        .await;

    let imports = harness.mock.requests_to("/api/pages/import");
    assert_eq!(imports.len(), 1);
    let body = imports[0].multipart_text();
    assert!(body.contains("filename=\"page.html\""), "{body}");
    assert!(
        body.contains("<h1>Plan &amp; &lt;Goals&gt;</h1>\n<p>Hi</p>"),
        "{body}"
    );
    assert_ne!(result.is_error, Some(true));
}

#[tokio::test]
async fn create_page_without_format_still_uploads_markdown() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/import", 200, page());

    harness
        .call(
            "create_page",
            json!({ "space_id": "space-1", "title": "Plan", "markdown": "Hello" }),
        )
        .await;

    let body = harness.mock.requests_to("/api/pages/import")[0].multipart_text();
    assert!(body.contains("filename=\"page.md\""), "{body}");
    assert!(body.contains("# Plan\n\nHello"), "{body}");
}

#[tokio::test]
async fn update_page_html_sends_string_content_format_html_replace() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/update", 200, page());
    harness.mock.on(
        "/api/version",
        200,
        json!({ "data": { "currentVersion": "0.70.0" } }),
    );

    let result = harness
        .call(
            "update_page",
            json!({ "page_id": "page-1", "markdown": "<h2>New</h2>", "format": "html" }),
        )
        .await;

    let sent = harness.mock.requests_to("/api/pages/update")[0].json();
    assert_eq!(
        sent,
        json!({ "pageId": "page-1", "content": "<h2>New</h2>", "operation": "replace", "format": "html" })
    );
    assert!(!result.text().contains("NOT changed"), "{}", result.text());
}

#[tokio::test]
async fn update_page_html_on_old_server_keeps_the_version_note() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/update", 200, page());
    harness.mock.on(
        "/api/version",
        200,
        json!({ "data": { "currentVersion": "0.25.3" } }),
    );

    let result = harness
        .call(
            "update_page",
            json!({ "page_id": "page-1", "markdown": "<p>x</p>", "format": "html" }),
        )
        .await;

    assert!(result.text().contains("NOT changed"), "{}", result.text());
}

#[tokio::test]
async fn update_page_without_format_sends_json_prosemirror() {
    let harness = spawn_harness().await;
    harness.mock.on("/api/pages/update", 200, page());

    harness
        .call(
            "update_page",
            json!({ "page_id": "page-1", "markdown": "Hello" }),
        )
        .await;

    let sent = harness.mock.requests_to("/api/pages/update")[0].json();
    assert_eq!(sent["format"], "json");
    assert_eq!(sent["operation"], "replace");
    assert_eq!(sent["content"]["type"], "doc");
}

#[tokio::test]
async fn tool_descriptions_say_css_is_dropped_and_point_to_html_page_tools() {
    let harness = spawn_harness().await;
    let tools = harness.client.list_tools(None).await.unwrap().tools;
    for (name, styled) in [
        ("create_page", "create_html_page"),
        ("update_page", "replace_html_page"),
    ] {
        let description = tools
            .iter()
            .find(|t| t.name == name)
            .and_then(|t| t.description.as_deref())
            .unwrap_or_default()
            .to_string();
        assert!(
            description.contains("CSS is dropped") && description.contains(styled),
            "{name}: {description}"
        );
    }
}

#[tokio::test]
async fn create_page_with_body_and_parent_moves_the_page_under_the_parent() {
    for format in ["markdown", "html"] {
        let harness = spawn_harness().await;
        harness.mock.on("/api/pages/import", 200, page());
        // move_page reads the page, resolves the parent, then re-reads the moved page.
        for info in [
            json!({ "id": "page-1", "spaceId": "space-1" }),
            json!({ "id": "parent-uuid", "spaceId": "space-1" }),
            json!({ "id": "page-1", "spaceId": "space-1", "parentPageId": "parent-uuid" }),
        ] {
            harness
                .mock
                .on("/api/pages/info", 200, json!({ "data": info }));
        }
        harness.mock.on(
            "/api/pages/sidebar-pages",
            200,
            json!({ "data": { "items": [] } }),
        );
        harness
            .mock
            .on("/api/pages/move", 200, json!({ "data": {} }));

        let result = harness
            .call(
                "create_page",
                json!({
                    "space_id": "space-1",
                    "title": "Plan",
                    "markdown": "<p>Hi</p>",
                    "format": format,
                    "parent_page_id": "parent-uuid"
                }),
            )
            .await;

        let moves = harness.mock.requests_to("/api/pages/move");
        assert_eq!(moves.len(), 1, "{format}");
        let sent = moves[0].json();
        assert_eq!(sent["pageId"], "page-1", "{format}");
        assert_eq!(sent["parentPageId"], "parent-uuid", "{format}");
        assert!(
            result.text().contains("Parent page: `parent-uuid`"),
            "{}",
            result.text()
        );
        assert_ne!(result.is_error, Some(true), "{format}");
    }
}
