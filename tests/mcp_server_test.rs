use anyhow::Result;
use docmost_local_mcp::{server::DocmostMcpServer, types::StartupConfig};
use rmcp::{
    ClientHandler, ServiceExt,
    model::{CallToolRequestParam, ClientInfo},
};

#[derive(Debug, Clone, Default)]
struct DummyClientHandler;

impl ClientHandler for DummyClientHandler {
    fn get_info(&self) -> ClientInfo {
        ClientInfo::default()
    }
}

#[tokio::test]
async fn server_lists_expected_tools() -> Result<()> {
    let (server_transport, client_transport) = tokio::io::duplex(16 * 1024);

    let server_handle = tokio::spawn(async move {
        let server = DocmostMcpServer::new(StartupConfig::default())?;
        server.serve(server_transport).await?.waiting().await?;
        anyhow::Ok(())
    });

    let client = DummyClientHandler.serve(client_transport).await?;
    let tools = client.list_tools(None).await?;
    let tool_names = tools
        .tools
        .iter()
        .map(|tool| tool.name.to_string())
        .collect::<Vec<_>>();

    for expected in [
        "list_spaces",
        "search_docs",
        "search_pages",
        "get_space",
        "get_page",
        "list_pages",
        "list_child_pages",
        "get_comments",
        "list_workspace_members",
        "get_current_user",
        "create_page",
        "update_page",
        "duplicate_page",
        "copy_page_to_space",
        "move_page",
        "move_page_to_space",
        "delete_page",
        "create_space",
        "update_space",
        "create_comment",
        "update_comment",
        "create_html_page",
        "replace_html_page",
        "get_html_page",
        "get_html_page_images",
        "edit_html_page",
        "list_html_page_versions",
        "restore_html_page_version",
        "lock_html_page",
        "unlock_html_page",
        "upload_file",
        "import_page",
    ] {
        assert!(
            tool_names.iter().any(|name| name == expected),
            "missing tool {expected}"
        );
    }

    // Exactly the expected surface: no accidental extra/duplicate registration.
    assert_eq!(
        tool_names.len(),
        32,
        "unexpected tool count: {tool_names:?}"
    );
    let mut unique = tool_names.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        tool_names.len(),
        "duplicate tool names registered"
    );

    client.cancel().await?;
    server_handle.await??;
    Ok(())
}

#[tokio::test]
async fn server_all_tools_expose_object_input_schemas() -> Result<()> {
    let (server_transport, client_transport) = tokio::io::duplex(16 * 1024);

    let server_handle = tokio::spawn(async move {
        let server = DocmostMcpServer::new(StartupConfig::default())?;
        server.serve(server_transport).await?.waiting().await?;
        anyhow::Ok(())
    });

    let client = DummyClientHandler.serve(client_transport).await?;
    let tools = client.list_tools(None).await?;
    for tool in tools.tools {
        assert_eq!(
            tool.input_schema
                .get("type")
                .and_then(|value| value.as_str()),
            Some("object"),
            "tool {} must expose object input schema",
            tool.name
        );
    }

    client.cancel().await?;
    server_handle.await??;
    Ok(())
}

#[tokio::test]
async fn html_page_tools_state_the_alt_text_rule() -> Result<()> {
    let (server_transport, client_transport) = tokio::io::duplex(16 * 1024);

    let server_handle = tokio::spawn(async move {
        let server = DocmostMcpServer::new(StartupConfig::default())?;
        server.serve(server_transport).await?.waiting().await?;
        anyhow::Ok(())
    });

    let client = DummyClientHandler.serve(client_transport).await?;
    let tools = client.list_tools(None).await?;
    for name in ["create_html_page", "replace_html_page"] {
        let description = tools
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .and_then(|tool| tool.description.as_deref())
            .unwrap_or_else(|| panic!("{name} should have a description"));
        assert!(
            description.contains("alt text that describes what's on screen and the key value or action, in at least 5 words and not just the file name"),
            "{name}: {description}"
        );
        assert!(description.contains("5 MiB"), "{name}: {description}");
    }

    client.cancel().await?;
    server_handle.await??;
    Ok(())
}

#[tokio::test]
async fn server_get_page_requires_slug_id_schema() -> Result<()> {
    let (server_transport, client_transport) = tokio::io::duplex(16 * 1024);

    let server_handle = tokio::spawn(async move {
        let server = DocmostMcpServer::new(StartupConfig::default())?;
        server.serve(server_transport).await?.waiting().await?;
        anyhow::Ok(())
    });

    let client = DummyClientHandler.serve(client_transport).await?;
    let tools = client.list_tools(None).await?;
    let get_page = tools
        .tools
        .into_iter()
        .find(|tool| tool.name == "get_page")
        .expect("get_page tool should exist");
    let properties = get_page
        .input_schema
        .get("properties")
        .and_then(|value| value.as_object())
        .expect("get_page tool should expose properties");

    assert!(properties.contains_key("slug_id"));

    let error = client
        .call_tool(CallToolRequestParam {
            name: "get_page".into(),
            arguments: Some(serde_json::Map::new()),
        })
        .await
        .expect_err("missing slug_id should be rejected");
    assert!(error.to_string().contains("slug_id"));

    client.cancel().await?;
    server_handle.await??;
    Ok(())
}

#[tokio::test]
async fn server_required_input_fields_are_present() -> Result<()> {
    let (server_transport, client_transport) = tokio::io::duplex(16 * 1024);

    let server_handle = tokio::spawn(async move {
        let server = DocmostMcpServer::new(StartupConfig::default())?;
        server.serve(server_transport).await?.waiting().await?;
        anyhow::Ok(())
    });

    let client = DummyClientHandler.serve(client_transport).await?;
    let tools = client.list_tools(None).await?;

    for (tool_name, property_name) in [
        ("get_page", "slug_id"),
        ("get_space", "space_id"),
        ("list_pages", "space_id"),
        ("list_child_pages", "page_id"),
        ("get_comments", "page_id"),
        ("search_docs", "query"),
        ("search_pages", "query"),
        ("create_page", "space_id"),
        ("create_page", "title"),
        ("create_page", "format"),
        ("update_page", "format"),
        ("update_page", "page_id"),
        ("duplicate_page", "page_id"),
        ("copy_page_to_space", "page_id"),
        ("copy_page_to_space", "space_id"),
        ("move_page", "page_id"),
        ("move_page_to_space", "page_id"),
        ("move_page_to_space", "space_id"),
        ("delete_page", "page_id"),
        ("create_space", "name"),
        ("create_space", "slug"),
        ("update_space", "space_id"),
        ("create_comment", "page_id"),
        ("create_comment", "markdown"),
        ("update_comment", "comment_id"),
        ("update_comment", "markdown"),
        ("create_html_page", "space_id"),
        ("create_html_page", "title"),
        ("create_html_page", "html"),
        ("replace_html_page", "page_id"),
        ("replace_html_page", "html"),
        ("get_html_page", "page_id"),
        ("get_html_page_images", "page_id"),
        ("edit_html_page", "page_id"),
        ("edit_html_page", "edits"),
        ("list_html_page_versions", "page_id"),
        ("restore_html_page_version", "page_id"),
        ("restore_html_page_version", "version_id"),
        ("lock_html_page", "page_id"),
        ("unlock_html_page", "page_id"),
        ("upload_file", "page_id"),
        ("upload_file", "local_path"),
        ("import_page", "space_id"),
        ("import_page", "local_path"),
        ("import_page", "parent_page_id"),
    ] {
        let tool = tools
            .tools
            .iter()
            .find(|tool| tool.name == tool_name)
            .unwrap_or_else(|| panic!("{tool_name} tool should exist"));
        let properties = tool
            .input_schema
            .get("properties")
            .and_then(|value| value.as_object())
            .unwrap_or_else(|| panic!("{tool_name} should expose properties"));
        assert!(
            properties.contains_key(property_name),
            "{tool_name} should contain property {property_name}"
        );
    }

    // delete_page is soft-delete only: its sole input is page_id (no permanent option).
    let delete_tool = tools
        .tools
        .iter()
        .find(|tool| tool.name == "delete_page")
        .expect("delete_page tool should exist");
    let delete_props = delete_tool.input_schema["properties"].as_object().unwrap();
    assert_eq!(delete_props.keys().collect::<Vec<_>>(), ["page_id"]);

    client.cancel().await?;
    server_handle.await??;
    Ok(())
}
