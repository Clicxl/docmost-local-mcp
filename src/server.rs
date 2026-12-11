use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{ErrorData, ServerCapabilities, ServerInfo},
    tool_handler,
};

use crate::docmost_client::DocmostClient;

mod render;
mod tools;
mod tools_html_page;
mod tools_html_page_lock;
mod tools_page_write;
mod tools_upload;
mod tools_write;

#[derive(Debug, Clone)]
pub struct DocmostMcpServer {
    client: DocmostClient,
    tool_router: ToolRouter<Self>,
}

#[tool_handler]
impl ServerHandler for DocmostMcpServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            instructions: Some(
                "Docmost MCP server for listing spaces, searching docs, and fetching pages, plus creating and updating pages from Markdown or HTML (format html; CSS is dropped, use the HTML page tools for styled documents), organizing pages (duplicate, move, copy or move between spaces, and move to the trash with delete_page, which is always recoverable), creating or updating spaces, adding or updating page comments, and creating or replacing HTML pages (self-contained HTML documents with their own CSS) with create_html_page and replace_html_page, and locking or unlocking an HTML page so only its author and admins can change it with lock_html_page and unlock_html_page, attaching a local file to a regular page with upload_file, and importing a local .md, .html, .docx or .pdf file as a new page with import_page."
                    .into(),
            ),
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            ..Default::default()
        }
    }
}

fn internal_error(error: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(error.to_string(), None)
}
