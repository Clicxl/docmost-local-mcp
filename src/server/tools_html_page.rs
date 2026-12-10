//! HTML page write tools: `create_html_page` and `replace_html_page`.
//!
//! In their own `#[tool_router]` impl (a named `html_page_tool_router`, merged into the
//! server's router in `with_client`) to keep each tools file within the size limit.

use once_cell::sync::Lazy;
use regex::{NoExpand, Regex};
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Content, ErrorData},
    tool, tool_router,
};

use crate::{
    docmost_client::PageLockedError,
    server::{
        DocmostMcpServer, internal_error,
        render::{format_created_html_page, format_replaced_html_page},
    },
    types::{CreateHtmlPageInput, ReplaceHtmlPageInput},
};

static TITLE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?is)<title\b[^>]*>.*?</title\s*>").expect("valid title regex"));
static HEAD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)<head\b[^>]*>").expect("valid head regex"));

/// Set the document's `<title>`: replace the first existing one, else insert one right after
/// the opening `<head>`, else prepend it. `&`, `<` and `>` in `title` are escaped.
// shortcut: regex, not an HTML parser, so a `<title>` inside a comment or inline SVG that
// precedes the real one would be picked; upgrade if that ever shows up in real documents.
pub fn set_html_title(html: &str, title: &str) -> String {
    let escaped = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let tag = format!("<title>{escaped}</title>");
    if TITLE_RE.is_match(html) {
        return TITLE_RE.replace(html, NoExpand(&tag)).into_owned();
    }
    if let Some(head) = HEAD_RE.find(html) {
        return format!("{}{tag}{}", &html[..head.end()], &html[head.end()..]);
    }
    format!("{tag}{html}")
}

#[tool_router(router = html_page_tool_router, vis = "pub(crate)")]
impl DocmostMcpServer {
    #[tool(
        name = "create_html_page",
        description = "Create a Docmost HTML page: a self-contained HTML document with its own \
                       CSS, so layout and styling are kept. The page title is set from `title` \
                       (written into the document's <title>). The server's sanitizer strips \
                       scripts, iframes, forms and event handlers; image src must be https: or \
                       data:. Documents over 5 MB are refused.",
        annotations(
            title = "Create Docmost HTML Page",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn create_html_page(
        &self,
        Parameters(input): Parameters<CreateHtmlPageInput>,
    ) -> Result<String, ErrorData> {
        let html = set_html_title(&input.html, &input.title);
        let page = self
            .client
            .create_html_page(&input.space_id, input.parent_page_id.as_deref(), &html)
            .await
            .map_err(internal_error)?;
        Ok(format_created_html_page(&page, &input.title, html.len()))
    }

    #[tool(
        name = "replace_html_page",
        description = "Replace the whole document of an existing Docmost HTML page with new \
                       HTML (its own CSS included). The page title is not changed by this \
                       tool. The server's sanitizer strips scripts, iframes, forms and event \
                       handlers; image src must be https: or data:. Documents over 5 MB are \
                       refused. A locked page can only be changed by its author or a workspace \
                       admin.",
        annotations(
            title = "Replace Docmost HTML Page",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn replace_html_page(
        &self,
        Parameters(input): Parameters<ReplaceHtmlPageInput>,
    ) -> Result<CallToolResult, ErrorData> {
        match self
            .client
            .replace_html_page(&input.page_id, &input.html)
            .await
        {
            Ok(content) => Ok(CallToolResult::success(vec![Content::text(
                format_replaced_html_page(&input.page_id, &content),
            )])),
            Err(error) if error.is::<PageLockedError>() => {
                Ok(CallToolResult::error(vec![Content::text(format!(
                    "Page {} is locked. Only its author or a workspace admin can change it.",
                    input.page_id
                ))]))
            }
            Err(error) => Err(internal_error(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::set_html_title;

    #[test]
    fn replaces_existing_title_case_insensitively() {
        let html = "<head><TITLE lang=x>Old\nname</Title></head><body>x</body>";
        assert_eq!(
            set_html_title(html, "New"),
            "<head><title>New</title></head><body>x</body>"
        );
    }

    #[test]
    fn inserts_after_head_else_prepends() {
        assert_eq!(
            set_html_title("<html><head lang=en><style></style></head></html>", "T"),
            "<html><head lang=en><title>T</title><style></style></head></html>"
        );
        // `<header>` is not `<head>`.
        assert_eq!(
            set_html_title("<header>h</header>", "T"),
            "<title>T</title><header>h</header>"
        );
    }

    #[test]
    fn escapes_title_and_keeps_dollar_signs_literal() {
        assert_eq!(
            set_html_title("<title>x</title>", "A & <B> $1"),
            "<title>A &amp; &lt;B&gt; $1</title>"
        );
    }
}
