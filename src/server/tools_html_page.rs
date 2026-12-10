//! HTML page tools: `create_html_page`, `replace_html_page`, `edit_html_page`, `get_html_page` and the version tools.
//!
//! In their own `#[tool_router]` impl (a named `html_page_tool_router`, merged into the
//! server's router in `with_client`) to keep each tools file within the size limit.

use std::path::PathBuf;

use anyhow::Context;
use base64::{Engine, engine::general_purpose::STANDARD};
use once_cell::sync::Lazy;
use regex::Regex;
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Content, ErrorData},
    tool, tool_router,
};

use crate::{
    docmost_client::{DocmostClient, PageLockedError},
    html_images::{EmbeddedHtml, ImageReport, embed_local_images},
    html_placeholders::{fold, unfold},
    server::{
        DocmostMcpServer, internal_error,
        render::{
            format_created_html_page, format_html_page, format_html_page_versions,
            format_replaced_html_page,
        },
    },
    types::{
        CreateHtmlPageInput, EditHtmlPageInput, GetHtmlPageImagesInput, GetHtmlPageInput,
        ListHtmlPageVersionsInput, ReplaceHtmlPageInput, RestoreHtmlPageVersionInput,
    },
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
fn check_size_cap(
    html: &str,
    images: &[ImageReport],
    kept: &[(String, usize)],
) -> Result<(), ErrorData> {
    if html.len() <= HTML_PAGE_MAX_BYTES {
        return Ok(());
    }
    let mut largest: Vec<(&str, usize)> = images
        .iter()
        .map(|i| (i.name.as_str(), i.bytes))
        .chain(kept.iter().map(|(name, bytes)| (name.as_str(), *bytes)))
        .collect();
    largest.sort_by_key(|i| std::cmp::Reverse(i.1));
    let list: Vec<String> = largest
        .iter()
        .take(5)
        .map(|(name, bytes)| format!("- {name} ({bytes} bytes)"))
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

fn locked_message(page_id: &str) -> String {
    format!("Page {page_id} is locked. Only its author or a workspace admin can change it.")
}

/// Send `embedded` to `html-pages/replace` and format the result; a lock refusal is a tool error.
async fn upload_replacement(
    client: &DocmostClient,
    page_id: &str,
    embedded: &EmbeddedHtml,
) -> Result<CallToolResult, ErrorData> {
    match client.replace_html_page(page_id, &embedded.html).await {
        Ok(content) => Ok(CallToolResult::success(vec![Content::text(
            format_replaced_html_page(page_id, &content, &embedded.images),
        )])),
        Err(error) if error.is::<PageLockedError>() => {
            Ok(CallToolResult::error(vec![Content::text(locked_message(
                page_id,
            ))]))
        }
        Err(error) => Err(internal_error(error)),
    }
}

/// Decode one folded image and return it as a PNG no wider than `max_width`.
fn preview_png(data_uri: &str, max_width: u32) -> anyhow::Result<Vec<u8>> {
    let payload = data_uri.split_once(',').context("malformed data URI")?.1;
    let bytes = STANDARD.decode(payload).context("invalid base64")?;
    let mut img = image::load_from_memory(&bytes).context("undecodable image")?;
    if img.width() > max_width {
        // `max(1)` keeps an extreme aspect ratio from rounding to a zero height.
        let height =
            (u64::from(img.height()) * u64::from(max_width) / u64::from(img.width())).max(1) as u32;
        img = img.resize_exact(max_width, height, image::imageops::FilterType::Triangle);
    }
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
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
        check_size_cap(&html, &embedded.images, &[])?;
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
        check_size_cap(&embedded.html, &embedded.images, &[])?;
        upload_replacement(&self.client, &input.page_id, &embedded).await
    }

    #[tool(
        name = "edit_html_page",
        description = "Fix an existing Docmost HTML page with small exact find-and-replace edits \
                       instead of resending the whole page. Edit the placeholder view that \
                       `get_html_page` returns: each `old_text` must occur exactly once at the \
                       point it is applied (edits run in order), or nothing is sent. Leave the \
                       `data:…[img-N, …]` placeholder tokens intact: untouched images are \
                       stored byte for byte; an edited or partly deleted token is refused as a \
                       damaged image placeholder. To swap an image, set its `src` to a local \
                       file path (embedded like in `replace_html_page`, resolved against \
                       `base_dir`, and the same alt text rule applies). To remove an image, \
                       delete its whole <img> tag. The 5 MiB limit and page lock rules are the \
                       same as for `replace_html_page`.",
        annotations(
            title = "Edit Docmost HTML Page",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn edit_html_page(
        &self,
        Parameters(input): Parameters<EditHtmlPageInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let invalid = |message: String| ErrorData::invalid_params(message, None);
        if input.edits.is_empty() {
            return Err(invalid("edits must not be empty".into()));
        }
        let stored = self
            .client
            .get_html_page(&input.page_id)
            .await
            .map_err(internal_error)?;
        let folded = fold(&stored.html);
        let mut view = folded.view.clone();
        for (n, edit) in input.edits.iter().enumerate() {
            let label = || {
                let excerpt: String = edit.old_text.chars().take(40).collect();
                format!("edit {} (`{excerpt}`)", n + 1)
            };
            if edit.old_text.is_empty() {
                return Err(invalid(format!("{}: old_text must not be empty", label())));
            }
            let first = view.find(&edit.old_text);
            // Overlapping hits count too, so "aa" in "aaa" is ambiguous.
            let second = first.and_then(|at| {
                let step = view[at..].chars().next().map_or(1, char::len_utf8);
                view[at + step..].find(&edit.old_text)
            });
            let Some(at) = first else {
                return Err(invalid(format!(
                    "{} matched 0 times; old_text must match the get_html_page view exactly once",
                    label()
                )));
            };
            if second.is_some() {
                return Err(invalid(format!(
                    "{} matched more than once; add surrounding text so it matches exactly once",
                    label()
                )));
            }
            let end = at + edit.old_text.len();
            for image in &folded.images {
                if let Some(s) = view.find(&image.token) {
                    let e = s + image.token.len();
                    if at < e && s < end && !(at <= s && e <= end) {
                        return Err(invalid(format!(
                            "{} is a damaged image placeholder (img-{}): an edit must cover a whole token or none of it",
                            label(),
                            image.index
                        )));
                    }
                }
            }
            view.replace_range(at..at + edit.old_text.len(), &edit.new_text);
        }
        let html = unfold(&view, &folded).map_err(|e| invalid(format!("{e:#}")))?;
        let embedded = embed_images(&html, input.base_dir.as_deref()).await?;
        let kept: Vec<(String, usize)> = folded
            .images
            .iter()
            .filter(|i| embedded.html.contains(&i.data_uri))
            .map(|i| (format!("img-{}", i.index), i.bytes))
            .collect();
        check_size_cap(&embedded.html, &embedded.images, &kept)?;
        upload_replacement(&self.client, &input.page_id, &embedded).await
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

    #[tool(
        name = "list_html_page_versions",
        description = "List an HTML page's earlier versions, newest first, each with its \
                       version ID, time and the name of who made it. Use a version ID with \
                       `restore_html_page_version` to undo a bad change.",
        annotations(title = "List Docmost HTML Page Versions", read_only_hint = true)
    )]
    async fn list_html_page_versions(
        &self,
        Parameters(input): Parameters<ListHtmlPageVersionsInput>,
    ) -> Result<String, ErrorData> {
        let versions = self
            .client
            .list_html_page_versions(&input.page_id)
            .await
            .map_err(internal_error)?;
        Ok(format_html_page_versions(&input.page_id, &versions))
    }

    #[tool(
        name = "restore_html_page_version",
        description = "Restore an HTML page to one of its earlier versions (IDs from \
                       `list_html_page_versions`). The current document is kept as a version \
                       first, so a restore can be undone. A locked page can only be changed \
                       by its author or a workspace admin.",
        annotations(
            title = "Restore Docmost HTML Page Version",
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn restore_html_page_version(
        &self,
        Parameters(input): Parameters<RestoreHtmlPageVersionInput>,
    ) -> Result<CallToolResult, ErrorData> {
        match self
            .client
            .restore_html_page_version(&input.page_id, &input.version_id)
            .await
        {
            Ok(_) => Ok(CallToolResult::success(vec![Content::text(format!(
                "Restored HTML page `{}` to version `{}`.",
                input.page_id, input.version_id
            ))])),
            Err(error) if error.is::<PageLockedError>() => {
                Ok(CallToolResult::error(vec![Content::text(locked_message(
                    &input.page_id,
                ))]))
            }
            Err(error) => Err(internal_error(error)),
        }
    }

    #[tool(
        name = "get_html_page_images",
        description = "See the screenshots of a Docmost HTML page in one call: returns the \
                       page's embedded images as small PNG previews, each after a text line \
                       `img-N · data-src-name · alt`. `indexes` are the 1-based `img-N` numbers \
                       `get_html_page` shows (default: all images, in page order). Images wider \
                       than `max_width` (default 800) are scaled down; narrower ones are never \
                       enlarged. SVG is the only format not previewed.",
        annotations(title = "Get Docmost HTML Page Images", read_only_hint = true)
    )]
    async fn get_html_page_images(
        &self,
        Parameters(input): Parameters<GetHtmlPageImagesInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let stored = self
            .client
            .get_html_page(&input.page_id)
            .await
            .map_err(internal_error)?;
        let images = fold(&stored.html).images;
        let count = images.len();
        if count == 0 {
            return Ok(CallToolResult::success(vec![Content::text(
                "This page has no embedded images.",
            )]));
        }
        let picked: Vec<_> = match &input.indexes {
            None => images,
            Some(indexes) => {
                let mut picked = Vec::new();
                for &i in indexes {
                    let image = i
                        .checked_sub(1)
                        .and_then(|n| images.get(n))
                        .ok_or_else(|| {
                            ErrorData::invalid_params(
                                format!(
                                    "index {i} is out of range: this page has images 1-{count}"
                                ),
                                None,
                            )
                        })?;
                    picked.push(image.clone());
                }
                picked
            }
        };
        let max_width = input.max_width.unwrap_or(800).max(1);
        let mut content = Vec::new();
        for image in picked {
            let label = format!(
                "img-{} · {} · {}",
                image.index,
                image.src_name.as_deref().unwrap_or("-"),
                image.alt.as_deref().unwrap_or("-")
            );
            // shortcut: SVG is not rasterized (no SVG renderer dependency); add one if agents need to see SVGs.
            if image.format == "svg" {
                content.push(Content::text(format!(
                    "{label}\nSVG, not previewed ({} bytes)",
                    image.bytes
                )));
                continue;
            }
            let uri = image.data_uri;
            let png = tokio::task::spawn_blocking(move || preview_png(&uri, max_width))
                .await
                .map_err(|e| internal_error(anyhow::anyhow!("image preview failed: {e}")))?;
            match png {
                Ok(png) => {
                    content.push(Content::text(label));
                    content.push(Content::image(STANDARD.encode(png), "image/png"));
                }
                Err(e) => content.push(Content::text(format!("{label}\nnot previewed: {e:#}"))),
            }
        }
        Ok(CallToolResult::success(content))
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
