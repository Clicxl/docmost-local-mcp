use serde::{Deserialize, Serialize};
use serde_json::Value;

mod inputs;
pub use inputs::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredConfig {
    pub base_url: String,
    pub email: String,
    pub last_authenticated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSession {
    pub token: String,
    pub expires_at: Option<String>,
    pub saved_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCredentials {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedSession {
    pub base_url: String,
    pub email: String,
    pub token: String,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupConfig {
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoginInput {
    pub base_url: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthWindowSession {
    pub login_url: String,
    pub success_url: String,
    pub fallback_url: String,
    pub window_title: String,
    pub window_width: u32,
    pub window_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostSpace {
    pub id: String,
    pub name: Option<String>,
    pub slug: String,
    pub description: Option<String>,
    pub member_count: Option<i64>,
    pub visibility: Option<String>,
    pub default_role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostSpaceWithMembership {
    pub id: String,
    pub name: Option<String>,
    pub slug: String,
    pub description: Option<String>,
    pub member_count: Option<i64>,
    pub visibility: Option<String>,
    pub default_role: Option<String>,
    pub membership: Option<DocmostSpaceMembership>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostSpaceMembership {
    pub user_id: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostSearchResult {
    pub id: Option<String>,
    pub slug_id: String,
    pub title: Option<String>,
    pub highlight: Option<String>,
    pub icon: Option<String>,
    pub parent_page_id: Option<String>,
    pub creator_id: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub space: Option<DocmostSearchSpace>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostSearchSpace {
    pub id: Option<String>,
    pub name: Option<String>,
    pub slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostPage {
    pub id: Option<String>,
    pub slug_id: Option<String>,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub updated_at: Option<String>,
    pub parent_page_id: Option<String>,
    pub space_id: Option<String>,
    pub space: Option<DocmostPageSpace>,
    pub creator: Option<DocmostPageCreator>,
    pub content: Option<Value>,
    /// Set when the page is in the trash; Docmost still serves trashed pages by ID.
    pub deleted_at: Option<String>,
}

/// Result of `POST /api/html-pages/replace`: the stored document plus its lock state.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HtmlPageContent {
    pub html: String,
    pub locked_by_id: Option<String>,
    #[serde(default)]
    pub can_manage_lock: bool,
}

/// The attachment record `POST /api/files/upload` returns.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostAttachment {
    pub id: String,
    pub file_name: String,
}

/// One row of `POST /api/html-pages/versions`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HtmlPageVersion {
    pub id: String,
    pub created_at: String,
    pub created_by_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostPageSpace {
    pub id: Option<String>,
    pub name: Option<String>,
    pub slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostPageCreator {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostPageListItem {
    pub id: String,
    pub slug_id: String,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub parent_page_id: Option<String>,
    pub has_children: Option<bool>,
    pub space_id: Option<String>,
    pub updated_at: Option<String>,
    pub space: Option<DocmostSearchSpace>,
    pub position: Option<String>, // fractional-index sibling ordering key; see crate::position
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostComment {
    pub id: String,
    pub page_id: Option<String>,
    pub content: Option<Value>,
    pub selection: Option<String>,
    pub parent_comment_id: Option<String>,
    pub creator: Option<DocmostUserSummary>,
    pub resolved_by: Option<DocmostUserSummary>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostUserSummary {
    pub id: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostUser {
    pub id: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub role: Option<String>,
    pub deactivated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DocmostWorkspace {
    pub id: String,
    pub name: Option<String>,
    pub hostname: Option<String>,
    pub default_space_id: Option<String>,
    pub member_count: Option<i64>,
    pub has_license_key: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocmostCurrentUserResponse {
    pub user: DocmostUser,
    pub workspace: DocmostWorkspace,
}
