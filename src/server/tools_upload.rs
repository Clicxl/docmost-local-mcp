//! `upload_file` and `import_page`, in its own `#[tool_router]` impl (merged in `with_client`) to keep each
//! tools file within the size limit.

use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Content, ErrorData},
    tool, tool_router,
};

use crate::{
    server::{
        DocmostMcpServer, internal_error,
        render::{format_created_page, format_uploaded_file},
    },
    types::{ImportPageInput, UploadFileInput},
};

#[tool_router(router = upload_tool_router, vis = "pub(crate)")]
impl DocmostMcpServer {
    #[tool(
        name = "upload_file",
        description = "Attach a local file to a regular Docmost page. Returns the attachment ID \
                       and a file URL to reference in that page's content. For regular pages \
                       only: HTML pages strip relative /api/files sources, so embed their images \
                       through the HTML page tools (create_html_page, replace_html_page, \
                       edit_html_page) instead.",
        annotations(
            title = "Upload File To Docmost Page",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn upload_file(
        &self,
        Parameters(input): Parameters<UploadFileInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let file = self
            .client
            .upload_file(&input.page_id, &input.local_path)
            .await
            .map_err(internal_error)?;
        Ok(CallToolResult::success(vec![Content::text(
            format_uploaded_file(&input.page_id, &file),
        )]))
    }

    #[tool(
        name = "import_page",
        description = "Import a local .md, .html, .docx or .pdf file as a new Docmost page in a \
                       space, optionally nested under a parent page. Returns the new page ID and \
                       title. Other file types and missing files fail before anything is sent.",
        annotations(
            title = "Import Local File As Docmost Page",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn import_page(
        &self,
        Parameters(input): Parameters<ImportPageInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let page = self
            .client
            .import_page(
                &input.space_id,
                &input.local_path,
                input.parent_page_id.as_deref(),
            )
            .await
            .map_err(internal_error)?;
        let name = std::path::Path::new(&input.local_path)
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let mut text = format_created_page(&page, &name);
        if let Some(parent) = &input.parent_page_id {
            text.push_str(&format!("\nParent page: `{parent}`"));
        }
        Ok(CallToolResult::success(vec![Content::text(text)]))
    }
}
