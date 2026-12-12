use anyhow::{Context, Result, anyhow};
use serde_json::Value;

use super::{CursorListResult, LockNotAllowedError, PageLockedError, normalize_cursor_list_result};
use crate::{
    auth::manager::safe_read_response_text,
    debug::debug_log,
    position::generate_jittered_key_between,
    types::{
        DocmostAttachment, DocmostComment, DocmostPage, DocmostPageListItem, DocmostSpace,
        HtmlPageContent, HtmlPageVersion,
    },
};

/// Parse an HTML page write's response, turning a lock-caused 403 into a [`PageLockedError`].
async fn parse_html_write_response(
    response: reqwest::Response,
    page_id: &str,
) -> Result<HtmlPageContent> {
    if response.status() == reqwest::StatusCode::FORBIDDEN {
        let details = safe_read_response_text(response).await;
        if details.to_lowercase().contains("locked") {
            return Err(PageLockedError {
                page_id: page_id.to_string(),
            }
            .into());
        }
        return Err(anyhow!(
            "Docmost API request failed (403 Forbidden). {details}"
        ));
    }
    super::parse_response(response).await
}

/// A multipart form of text `fields` followed by the HTML document as the `file` part.
/// Docmost reads `file.fields` via @fastify/multipart, which only holds fields parsed before
/// the file, so the file MUST come last. It validates the type by extension, so the name MUST
/// end in `.html`.
fn html_form(fields: &[(&str, String)], html: &str) -> Result<reqwest::multipart::Form> {
    let form = fields
        .iter()
        .fold(reqwest::multipart::Form::new(), |form, (name, value)| {
            form.text(name.to_string(), value.clone())
        });
    Ok(form.part(
        "file",
        reqwest::multipart::Part::bytes(html.as_bytes().to_vec())
            .file_name("page.html")
            .mime_str("text/html")?,
    ))
}

/// Extensions Docmost's import endpoint accepts (checked on the file name, case-insensitively).
/// `.docx` and `.pdf` are left out: Docmost converts them only with its enterprise module,
/// and without it the server answers a bare "Error processing file content".
const IMPORT_EXTENSIONS: [&str; 2] = ["md", "html"];

/// Write operations (page create/update + structural moves). Split from the read
/// methods to keep each file within the size limit; all share `DocmostClient`'s
/// private request plumbing (accessible from this child module).
impl super::DocmostClient {
    /// Create a Docmost page.
    ///
    /// When `markdown` body content is supplied it is routed through the **import**
    /// endpoint (`POST /api/pages/import`), which is the only mechanism that actually
    /// persists page body content — including the Yjs `ydoc` the editor reads from —
    /// across Docmost versions (the JSON `create`/`update` `content` field is silently
    /// dropped on older servers such as v0.25.x). Title-only pages use the plain create
    /// endpoint.
    ///
    /// The import endpoint has no parent field, so a page with a body is moved under
    /// `parent_page_id` after it is created.
    pub async fn create_page(
        &self,
        space_id: &str,
        title: &str,
        markdown: Option<&str>,
        parent_page_id: Option<&str>,
    ) -> Result<DocmostPage> {
        if let Some(markdown) = markdown.filter(|markdown| !markdown.trim().is_empty()) {
            // Docmost's importer takes the first level-1 heading as the page title and
            // strips it from the body, so prepend `# {title}` to set the title exactly.
            let document = format!("# {title}\n\n{markdown}");
            let page = self.import_markdown_page(space_id, &document).await?;
            return self.nest_imported(page, parent_page_id).await;
        }

        let mut payload = serde_json::json!({
            "spaceId": space_id,
            "title": title,
        });
        if let Some(parent_page_id) = parent_page_id {
            payload["parentPageId"] = Value::String(parent_page_id.to_string());
        }

        self.request::<DocmostPage>("/api/pages/create", payload, true)
            .await
    }

    /// Create a page from an HTML body via the import endpoint (`page.html`). The importer
    /// takes the first heading as the title, so `<h1>{title}</h1>` is prepended. CSS is
    /// dropped: the body becomes editor blocks. Moved under `parent_page_id` when given.
    pub async fn create_page_from_html(
        &self,
        space_id: &str,
        title: &str,
        html: &str,
        parent_page_id: Option<&str>,
    ) -> Result<DocmostPage> {
        let escaped = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let document = format!("<h1>{escaped}</h1>\n{html}");
        let page = self
            .import_file(space_id, "page.html", document.into_bytes())
            .await?;
        self.nest_imported(page, parent_page_id).await
    }

    /// Move a just-imported page under `parent_page_id` (the import endpoint lands every
    /// page at the space root). Without a parent the page is returned as it is.
    async fn nest_imported(
        &self,
        page: DocmostPage,
        parent_page_id: Option<&str>,
    ) -> Result<DocmostPage> {
        let Some(parent) = parent_page_id else {
            return Ok(page);
        };
        let id = page
            .id
            .clone()
            .ok_or_else(|| anyhow!("Docmost imported the page but returned no page ID"))?;
        self.move_page(&id, Some(parent)).await.map_err(|e| {
            anyhow!("Created page `{id}` at the space root, but moving it under `{parent}` failed: {e:#}")
        })
    }

    /// Upload a Markdown document to Docmost's import endpoint, creating a new page with
    /// fully-persisted body content (`content` + `textContent` + `ydoc`). Sends a
    /// multipart form with a `spaceId` text field and a `file` part (the `.md` bytes).
    pub async fn import_markdown_page(
        &self,
        space_id: &str,
        markdown: &str,
    ) -> Result<DocmostPage> {
        // Docmost validates the import type by file extension, not MIME, so the name
        // MUST end in `.md`.
        self.import_file(space_id, "page.md", markdown.as_bytes().to_vec())
            .await
    }

    /// POST one file to `/api/pages/import`; the page lands at the space root.
    async fn import_file(
        &self,
        space_id: &str,
        file_name: &str,
        bytes: Vec<u8>,
    ) -> Result<DocmostPage> {
        let response = self
            .send_multipart("/api/pages/import", || {
                Ok(reqwest::multipart::Form::new()
                    .text("spaceId", space_id.to_string())
                    .part(
                        "file",
                        reqwest::multipart::Part::bytes(bytes.clone())
                            .file_name(file_name.to_string())
                            .mime_str(if file_name.ends_with(".md") {
                                "text/markdown"
                            } else {
                                "application/octet-stream"
                            })?,
                    ))
            })
            .await?;
        super::parse_response(response).await
    }

    /// Import a local `.md` or `.html` file as a new page, then move it
    /// under `parent_page_id` when given (the import endpoint has no parent field). The
    /// extension and the file are checked before any request, so a bad call touches nothing.
    pub async fn import_page(
        &self,
        space_id: &str,
        local_path: &str,
        parent_page_id: Option<&str>,
    ) -> Result<DocmostPage> {
        let path = std::path::Path::new(local_path);
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if extension == "docx" || extension == "pdf" {
            return Err(anyhow!(
                "Cannot import `{local_path}`: Docmost imports .{extension} files only with its enterprise module. Convert the file to .md or .html and import that."
            ));
        }
        if !IMPORT_EXTENSIONS.contains(&extension.as_str()) {
            return Err(anyhow!(
                "Cannot import `{local_path}`: unsupported file type. Allowed extensions: .md, .html"
            ));
        }
        let bytes = tokio::fs::read(path)
            .await
            .with_context(|| format!("Cannot read file `{local_path}`"))?;
        let name = path
            .file_name()
            .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
        let page = self.import_file(space_id, &name, bytes).await?;
        self.nest_imported(page, parent_page_id).await
    }

    /// Create an HTML page from a complete document (`POST /api/html-pages/create`). The
    /// server takes the page title from the document's `<title>`.
    pub async fn create_html_page(
        &self,
        space_id: &str,
        parent_page_id: Option<&str>,
        html: &str,
    ) -> Result<DocmostPage> {
        let response = self
            .send_multipart("/api/html-pages/create", || {
                let mut fields = vec![("spaceId", space_id.to_string())];
                if let Some(parent_page_id) = parent_page_id {
                    fields.push(("parentPageId", parent_page_id.to_string()));
                }
                html_form(&fields, html)
            })
            .await?;
        super::parse_response(response).await
    }

    /// Read an HTML page (`POST /api/html-pages/info`): the stored document plus its lock state.
    pub async fn get_html_page(&self, page_id: &str) -> Result<HtmlPageContent> {
        self.request(
            "/api/html-pages/info",
            serde_json::json!({ "pageId": page_id }),
            true,
        )
        .await
    }

    /// Replace an HTML page's whole document (`POST /api/html-pages/replace`). A 403 caused
    /// by the page lock surfaces as a [`PageLockedError`] the caller can downcast to.
    pub async fn replace_html_page(&self, page_id: &str, html: &str) -> Result<HtmlPageContent> {
        let response = self
            .send_multipart("/api/html-pages/replace", || {
                html_form(&[("pageId", page_id.to_string())], html)
            })
            .await?;
        parse_html_write_response(response, page_id).await
    }

    /// List an HTML page's earlier versions, newest first (`POST /api/html-pages/versions`).
    pub async fn list_html_page_versions(&self, page_id: &str) -> Result<Vec<HtmlPageVersion>> {
        self.request(
            "/api/html-pages/versions",
            serde_json::json!({ "pageId": page_id }),
            true,
        )
        .await
    }

    /// Restore an earlier version (`POST /api/html-pages/restore`). A lock refusal surfaces as
    /// a [`PageLockedError`], like [`Self::replace_html_page`].
    pub async fn restore_html_page_version(
        &self,
        page_id: &str,
        version_id: &str,
    ) -> Result<HtmlPageContent> {
        let response = self
            .send_json(
                "/api/html-pages/restore",
                serde_json::json!({ "pageId": page_id, "versionId": version_id }),
                true,
            )
            .await?;
        parse_html_write_response(response, page_id).await
    }

    /// Lock or unlock an HTML page (`POST /api/html-pages/lock` or `/unlock`). A 403 surfaces
    /// as a [`LockNotAllowedError`].
    pub async fn set_html_page_lock(&self, page_id: &str, locked: bool) -> Result<HtmlPageContent> {
        let endpoint = if locked {
            "/api/html-pages/lock"
        } else {
            "/api/html-pages/unlock"
        };
        let response = self
            .send_json(endpoint, serde_json::json!({ "pageId": page_id }), true)
            .await?;
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(LockNotAllowedError {
                page_id: page_id.to_string(),
            }
            .into());
        }
        super::parse_response(response).await
    }

    /// Attach a local file to a regular page (`POST /api/files/upload`). The file is read
    /// before any request, so a missing path fails without touching the server.
    pub async fn upload_file(&self, page_id: &str, local_path: &str) -> Result<DocmostAttachment> {
        let path = std::path::Path::new(local_path);
        let bytes = tokio::fs::read(path)
            .await
            .with_context(|| format!("Cannot read file `{local_path}`"))?;
        let name = path
            .file_name()
            .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
        // `pageId` MUST precede the file: @fastify/multipart only keeps fields parsed before it.
        let response = self
            .send_multipart("/api/files/upload", || {
                Ok(reqwest::multipart::Form::new()
                    .text("pageId", page_id.to_string())
                    .part(
                        "file",
                        reqwest::multipart::Part::bytes(bytes.clone()).file_name(name.clone()),
                    ))
            })
            .await?;
        // The controller replies with the bare record (no `{ data }` envelope).
        if !response.status().is_success() {
            let status = response.status();
            let details = safe_read_response_text(response).await;
            return Err(anyhow!("Docmost API request failed ({status}). {details}"));
        }
        let record: Value = response
            .json()
            .await
            .context("Failed to parse Docmost upload response")?;
        let record = record.get("data").cloned().unwrap_or(record);
        serde_json::from_value(record).context("Unexpected Docmost upload response")
    }

    /// POST a multipart form with bearer auth and a single 401-retry. A multipart `Form`
    /// cannot be cloned, so `build_form` is called again for each attempt.
    async fn send_multipart(
        &self,
        endpoint: &str,
        build_form: impl Fn() -> Result<reqwest::multipart::Form>,
    ) -> Result<reqwest::Response> {
        let mut session = self.auth_manager.get_authenticated_session().await?;
        let mut retry_on_unauthorized = true;

        loop {
            debug_log(
                "api",
                "Uploading to Docmost API",
                Some(&serde_json::json!({
                    "endpoint": endpoint,
                    "baseUrl": session.base_url,
                    "retryOnUnauthorized": retry_on_unauthorized
                })),
            );

            let response = self
                .http
                .post(format!("{}{}", session.base_url, endpoint))
                .bearer_auth(&session.token)
                .multipart(build_form()?)
                .send()
                .await
                .with_context(|| format!("Failed to call {endpoint}"))?;

            if response.status() == reqwest::StatusCode::UNAUTHORIZED && retry_on_unauthorized {
                session = self.auth_manager.reauthenticate().await?;
                retry_on_unauthorized = false;
                continue;
            }

            return Ok(response);
        }
    }

    pub async fn update_page(
        &self,
        page_id: &str,
        title: Option<&str>,
        content: Option<&Value>,
    ) -> Result<DocmostPage> {
        self.update_page_as(page_id, title, content, "json").await
    }

    /// Like `update_page`, with an HTML string body that Docmost converts to editor blocks.
    pub async fn update_page_html(
        &self,
        page_id: &str,
        title: Option<&str>,
        html: &str,
    ) -> Result<DocmostPage> {
        let content = Value::String(html.to_string());
        self.update_page_as(page_id, title, Some(&content), "html")
            .await
    }

    async fn update_page_as(
        &self,
        page_id: &str,
        title: Option<&str>,
        content: Option<&Value>,
        format: &str,
    ) -> Result<DocmostPage> {
        let mut payload = serde_json::json!({ "pageId": page_id });
        if let Some(title) = title {
            payload["title"] = Value::String(title.to_string());
        }
        if let Some(content) = content {
            // Docmost only applies a content change when `content`, `operation`, and
            // `format` are all present; `operation` has no server-side default.
            payload["content"] = content.clone();
            payload["operation"] = Value::String("replace".to_string());
            payload["format"] = Value::String(format.to_string());
        }

        self.request::<DocmostPage>("/api/pages/update", payload, true)
            .await
    }

    /// Duplicate a page. With `space_id`, Docmost's `duplicate` endpoint copies the page
    /// into that space instead — this is how "copy to another space" is expressed. The
    /// server duplicates the stored content (including the Yjs `ydoc`), so the new page's
    /// body persists without going through the import path.
    pub async fn duplicate_page(
        &self,
        page_id: &str,
        space_id: Option<&str>,
    ) -> Result<DocmostPage> {
        let mut payload = serde_json::json!({ "pageId": page_id });
        if let Some(space_id) = space_id {
            payload["spaceId"] = Value::String(space_id.to_string());
        }
        self.request::<DocmostPage>("/api/pages/duplicate", payload, true)
            .await
    }

    /// Move a page to Docmost's trash. Soft delete only: the payload never carries
    /// `permanentlyDelete`, so the page stays recoverable from the trash.
    pub async fn trash_page(&self, page_id: &str) -> Result<()> {
        self.request_discard(
            "/api/pages/delete",
            serde_json::json!({ "pageId": page_id }),
        )
        .await
    }

    /// Move a page (and its subtree) to a different space. Docmost's `move-to-space`
    /// endpoint returns no body, so this resolves to `()` on success.
    pub async fn move_page_to_space(&self, page_id: &str, space_id: &str) -> Result<()> {
        self.request_discard(
            "/api/pages/move-to-space",
            serde_json::json!({ "pageId": page_id, "spaceId": space_id }),
        )
        .await
    }

    /// Move a page under `parent_page_id` (or to the space root when `None`), appended at
    /// the end of that parent's children. This mirrors how the Docmost server positions a
    /// new page — `generateJitteredKeyBetween(lastSiblingPosition, null)` — so the moved
    /// page lands after the current last sibling. Returns the page's state after the move.
    pub async fn move_page(
        &self,
        page_id: &str,
        parent_page_id: Option<&str>,
    ) -> Result<DocmostPage> {
        let page = self
            .get_page(page_id)
            .await?
            .ok_or_else(|| anyhow!("Page to move not found: {page_id}"))?;
        let space_id = page
            .space_id
            .as_deref()
            .ok_or_else(|| anyhow!("Page {page_id} is not in a space"))?;

        // Resolve the target parent to its canonical UUID: the sidebar filter matches the
        // `parentPageId` column (a UUID), so a slug would find no children and place the
        // page at the space root of that branch. Resolving also validates the parent exists.
        let parent_uuid = match parent_page_id {
            Some(parent) => Some(
                self.get_page(parent)
                    .await?
                    .and_then(|page| page.id)
                    .ok_or_else(|| anyhow!("Target parent page not found: {parent}"))?,
            ),
            None => None,
        };

        let last = self
            .last_sibling_position(space_id, parent_uuid.as_deref(), page.id.as_deref())
            .await?;
        let position = generate_jittered_key_between(last.as_deref(), None)?;

        let mut payload = serde_json::json!({ "pageId": page_id, "position": position });
        if let Some(parent_uuid) = &parent_uuid {
            payload["parentPageId"] = Value::String(parent_uuid.clone());
        }
        self.request_discard("/api/pages/move", payload).await?;

        self.get_page(page_id)
            .await?
            .ok_or_else(|| anyhow!("Page {page_id} not found after move"))
    }

    /// The greatest existing `position` among the target parent's children (or the space's
    /// root pages when `parent_page_id` is `None`), ignoring `exclude_id` (the page being
    /// moved). `None` when there are no other siblings.
    async fn last_sibling_position(
        &self,
        space_id: &str,
        parent_page_id: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<Option<String>> {
        // sidebar-pages is cursor-paginated ascending by position (default 20, max 100).
        // Request the max page size so `.max()` sees the true last sibling; parents with
        // more than 100 direct children would still under-read (rare, and only affects the
        // ordering of the appended page, never correctness of the move itself).
        let mut payload = serde_json::json!({ "spaceId": space_id, "limit": 100 });
        if let Some(parent_page_id) = parent_page_id {
            payload["pageId"] = Value::String(parent_page_id.to_string());
        }
        let result: CursorListResult<DocmostPageListItem> = self
            .request("/api/pages/sidebar-pages", payload, true)
            .await?;
        Ok(normalize_cursor_list_result(result)
            .into_iter()
            .filter(|p| Some(p.id.as_str()) != exclude_id)
            .filter_map(|p| p.position)
            .max())
    }

    /// Create a new space (`name` + URL `slug`, optional `description`). Returns the
    /// created space. Requires workspace "manage spaces" permission.
    pub async fn create_space(
        &self,
        name: &str,
        slug: &str,
        description: Option<&str>,
    ) -> Result<DocmostSpace> {
        let mut payload = serde_json::json!({ "name": name, "slug": slug });
        if let Some(description) = description {
            payload["description"] = Value::String(description.to_string());
        }
        self.request::<DocmostSpace>("/api/spaces/create", payload, true)
            .await
    }

    /// Update a space's `name`, `slug`, and/or `description` (each optional; omitted
    /// fields are left unchanged). Requires space "manage settings" permission.
    pub async fn update_space(
        &self,
        space_id: &str,
        name: Option<&str>,
        slug: Option<&str>,
        description: Option<&str>,
    ) -> Result<DocmostSpace> {
        let mut payload = serde_json::json!({ "spaceId": space_id });
        if let Some(name) = name {
            payload["name"] = Value::String(name.to_string());
        }
        if let Some(slug) = slug {
            payload["slug"] = Value::String(slug.to_string());
        }
        if let Some(description) = description {
            payload["description"] = Value::String(description.to_string());
        }
        self.request::<DocmostSpace>("/api/spaces/update", payload, true)
            .await
    }

    /// Add a page-level comment. Docmost stores the comment body as ProseMirror JSON but
    /// the `content` field is validated as a JSON *string*, so the document is serialized
    /// before sending (the server `JSON.parse`s it back). `type` defaults to `page`.
    pub async fn create_comment(&self, page_id: &str, content: &Value) -> Result<DocmostComment> {
        let payload = serde_json::json!({
            "pageId": page_id,
            "content": serde_json::to_string(content).context("Failed to serialize comment content")?,
        });
        self.request::<DocmostComment>("/api/comments/create", payload, true)
            .await
    }

    /// Replace an existing comment's body. Same stringified-`content` contract as create.
    pub async fn update_comment(
        &self,
        comment_id: &str,
        content: &Value,
    ) -> Result<DocmostComment> {
        let payload = serde_json::json!({
            "commentId": comment_id,
            "content": serde_json::to_string(content).context("Failed to serialize comment content")?,
        });
        self.request::<DocmostComment>("/api/comments/update", payload, true)
            .await
    }
}
