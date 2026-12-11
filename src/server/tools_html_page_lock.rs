//! HTML page lock tools: `lock_html_page` and `unlock_html_page`, in their own
//! `#[tool_router]` impl (merged in `with_client`) to keep each tools file within the size limit.

use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Content, ErrorData},
    tool, tool_router,
};

use crate::{
    docmost_client::LockNotAllowedError,
    server::{DocmostMcpServer, internal_error},
    types::HtmlPageLockInput,
};

impl DocmostMcpServer {
    async fn set_lock(&self, page_id: &str, locked: bool) -> Result<CallToolResult, ErrorData> {
        match self.client.set_html_page_lock(page_id, locked).await {
            Ok(_) => Ok(CallToolResult::success(vec![Content::text(format!(
                "HTML page `{page_id}` is now {}.",
                if locked { "locked" } else { "unlocked" }
            ))])),
            Err(error) if error.is::<LockNotAllowedError>() => {
                Ok(CallToolResult::error(vec![Content::text(format!(
                    "You can't change the lock on page {page_id}. Only its author or a workspace admin can."
                ))]))
            }
            Err(error) => Err(internal_error(error)),
        }
    }
}

#[tool_router(router = html_page_lock_tool_router, vis = "pub(crate)")]
impl DocmostMcpServer {
    #[tool(
        name = "lock_html_page",
        description = "Lock a finished HTML page so only its author and workspace admins can \
                       change it. Only the author or an admin can lock a page.",
        annotations(
            title = "Lock Docmost HTML Page",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn lock_html_page(
        &self,
        Parameters(input): Parameters<HtmlPageLockInput>,
    ) -> Result<CallToolResult, ErrorData> {
        self.set_lock(&input.page_id, true).await
    }

    #[tool(
        name = "unlock_html_page",
        description = "Unlock an HTML page so anyone who can edit it can change it again. \
                       Only the author or a workspace admin can unlock a page.",
        annotations(
            title = "Unlock Docmost HTML Page",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn unlock_html_page(
        &self,
        Parameters(input): Parameters<HtmlPageLockInput>,
    ) -> Result<CallToolResult, ErrorData> {
        self.set_lock(&input.page_id, false).await
    }
}
