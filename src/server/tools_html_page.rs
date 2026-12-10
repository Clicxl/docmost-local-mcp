//! HTML page write tools: `create_html_page` and `replace_html_page`.
//!
//! In their own `#[tool_router]` impl (a named `html_page_tool_router`, merged into the
//! server's router in `with_client`) to keep each tools file within the size limit.

use std::path::PathBuf;

use once_cell::sync::Lazy;
use regex::Regex;
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Content, ErrorData},
    tool, tool_router,
};

use crate::{
    docmost_client::PageLockedError,
    html_images::{EmbeddedHtml, ImageReport, embed_local_images},
    server::{
        DocmostMcpServer, internal_error,
        render::{format_created_html_page, format_html_page, format_replaced_html_page},
    },
    types::{CreateHtmlPageInput, GetHtmlPageInput, ReplaceHtmlPageInput},
};

static TITLE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?is)<title\b[^>]*>.*?</title\s*>").expect("valid title regex"));
static HEAD_END_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)</head|<body").expect("valid head end regex"));
static HEAD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)<head\b[^>]*>").expect("valid head regex"));

/// Set the document's `<title>`: replace the first existing one in the head region, else insert
/// one right after the opening `<head>`, else prepend it. `&`, `<` and `>` in `title` are escaped.
// shortcut: regex, not an HTML parser; the head region ends at the first `</head` or `<body`, so
// a `<title>` inside a head comment would still be picked; upgrade if that shows up in real documents.
pub fn set_html_title(html: &str, title: &str) -> String {
    let escaped = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let tag = format!("<title>{escaped}</title>");
    let end = HEAD_END_RE.find(html).map_or(html.len(), |m| m.start());
    if let Some(old) = TITLE_RE.find(&html[..end]) {
        return format!("{}{tag}{}", &html[..old.start()], &html[old.end()..]);
    }
    if let Some(head) = HEAD_RE.find(html) {
        return format!("{}{tag}{}", &html[..head.end()], &html[head.end()..]);
    }
    format!("{tag}{html}")
}

/// The Docmost fork's limit on an uploaded HTML page.
const HTML_PAGE_MAX_BYTES: usize = 5 * 1024 * 1024;

/// Refuse a document over [`HTML_PAGE_MAX_BYTES`], listing the largest embedded images, before
/// anything is sent to Docmost. `html` must be exactly what would be uploaded.
fn check_size_cap(html: &str, images: &[ImageReport]) -> Result<(), ErrorData> {
    if html.len() <= HTML_PAGE_MAX_BYTES {
        return Ok(());
    }
    let mut largest: Vec<&ImageReport> = images.iter().collect();
    largest.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    let list: Vec<String> = largest
        .iter()
        .take(5)
        .map(|i| format!("- {} ({} bytes)", i.name, i.bytes))
        .collect();
    let mut message = format!(
        "the page is {} bytes after embedding images, over the {HTML_PAGE_MAX_BYTES} byte (5 MiB) limit.",
        html.len()
    );
    if !list.is_empty() {
        message.push_str(&format!(
            " Shrink or drop the largest images:\n{}",
            list.join("\n")
        ));
    }
    Err(ErrorData::invalid_params(message, None))
}

/// Embed local images off the async runtime (lossless WebP encoding takes 60-190 ms per image).
/// Fails with invalid-params, naming the file, before anything is sent to Docmost.
async fn embed_images(html: &str, base_dir: Option<&str>) -> Result<EmbeddedHtml, ErrorData> {
    let invalid = |message: String| ErrorData::invalid_params(message, None);
    let base_dir = match base_dir {
        Some(dir) => PathBuf::from(dir),
        None => {
            std::env::current_dir().map_err(|e| invalid(format!("no working directory: {e}")))?
        }
    };
    let html = html.to_string();
    tokio::task::spawn_blocking(move || embed_local_images(&html, &base_dir))
        .await
        .map_err(|e| internal_error(anyhow::anyhow!("image embedding failed: {e}")))?
        .map_err(|e| invalid(format!("{e:#}")))
}

#[tool_router(router = html_page_tool_router, vis = "pub(crate)")]
impl DocmostMcpServer {
    #[tool(
        name = "create_html_page",
        description = "Create a Docmost HTML page: a self-contained HTML document with its own \
                       CSS, so layout and styling are kept. The page title is set from `title` \
                       (written into the document's <title>). The server's sanitizer strips \
                       scripts, iframes, forms and event handlers. Local image paths in \
                       <img src> are embedded for you, resolved against `base_dir` (default: \
                       the server's working directory): PNG/JPEG/BMP become lossless WebP at most 1600px wide, \
                       SVG and GIF are kept as they are, https: and data: sources are left \
                       untouched. Every local image needs alt text that describes what's on \
                       screen and the key value or action, in at least 5 words and not just \
                       the file name; weaker alt text is refused. Documents over 5 MiB are \
                       refused with a list of the largest images.",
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
        if input.title.trim().is_empty() {
            return Err(ErrorData::invalid_params(
                "title must not be empty".to_string(),
                None,
            ));
        }
        let embedded = embed_images(&input.html, input.base_dir.as_deref()).await?;
        let html = set_html_title(&embedded.html, &input.title);
        check_size_cap(&html, &embedded.images)?;
        let page = self
            .client
            .create_html_page(&input.space_id, input.parent_page_id.as_deref(), &html)
            .await
            .map_err(internal_error)?;
        Ok(format_created_html_page(
            &page,
            &input.title,
            html.len(),
            &embedded.images,
        ))
    }

    #[tool(
        name = "replace_html_page",
        description = "Replace the whole document of an existing Docmost HTML page with new \
                       HTML (its own CSS included). The page title is not changed by this \
                       tool. The server's sanitizer strips scripts, iframes, forms and event \
                       handlers. Local image paths in <img src> are embedded \
                       for you, resolved against `base_dir` (default: the server's working \
                       directory): PNG/JPEG/BMP become lossless WebP at most 1600px wide, \
                       SVG and GIF are kept as they are, https: and data: sources are left \
                       untouched. Every local image needs alt text that describes what's on \
                       screen and the key value or action, in at least 5 words and not just \
                       the file name; weaker alt text is refused. Documents over 5 MiB are \
                       refused with a list of the largest images. A locked page can only be \
                       changed by its author or a workspace admin.",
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
        let embedded = embed_images(&input.html, input.base_dir.as_deref()).await?;
        check_size_cap(&embedded.html, &embedded.images)?;
        match self
            .client
            .replace_html_page(&input.page_id, &embedded.html)
            .await
        {
            Ok(content) => Ok(CallToolResult::success(vec![Content::text(
                format_replaced_html_page(&input.page_id, &content, &embedded.images),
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

    #[tool(
        name = "get_html_page",
        description = "Read a Docmost HTML page as a cheap placeholder view: every embedded \
                       `data:` image source is replaced by a short token such as \
                       `data:…[img-3, webp, 1600×900, 240KB]` (1-based index, format, size in \
                       pixels, size in bytes), so the base64 never reaches you. `alt` and \
                       `data-src-name` stay next to each token; https: images and everything \
                       else are unchanged. Also says whether the page is locked and whether \
                       you can change the lock.",
        annotations(title = "Get Docmost HTML Page", read_only_hint = true)
    )]
    async fn get_html_page(
        &self,
        Parameters(input): Parameters<GetHtmlPageInput>,
    ) -> Result<String, ErrorData> {
        let content = self
            .client
            .get_html_page(&input.page_id)
            .await
            .map_err(internal_error)?;
        Ok(format_html_page(&input.page_id, &content))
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
    fn ignores_svg_title_in_body_and_adds_head_title() {
        assert_eq!(
            set_html_title(
                "<html><head></head><body><svg><title>icon</title></svg></body></html>",
                "T"
            ),
            "<html><head><title>T</title></head><body><svg><title>icon</title></svg></body></html>"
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
