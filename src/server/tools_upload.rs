//! `upload_file`, in its own `#[tool_router]` impl (merged in `with_client`) to keep each
//! tools file within the size limit.

use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Content, ErrorData},
    tool, tool_router,
};

use crate::{
    server::{DocmostMcpServer, internal_error, render::format_uploaded_file},
    types::UploadFileInput,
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
}
