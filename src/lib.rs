pub mod components;
pub mod config;
pub mod crypto;
pub mod github_api;
pub mod github_app;
pub mod mcp;
pub mod oauth;
pub mod repositories;
pub mod triggers;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::Layer;
use tower_http::cors::CorsLayer;
use tower_http::normalize_path::{NormalizePath, NormalizePathLayer};

pub use crate::config::{
    AUTH_MODE_GITHUB_APP, AUTH_MODE_OAUTH_APP, DEFAULT_API_BASE_URL, DEFAULT_BASE_URL,
    DEFAULT_GITHUB_SCOPES, GitHubAuthMode, GitHubProjectCredentials, PLUGIN_ID,
    build_credentials_from_maps, default_github_project_config, derive_github_api_base_url,
    is_github_app_complete, is_github_credentials_complete, is_same_github_host,
    load_global_credentials, load_project_credentials, normalize_github_base_url,
    normalize_github_project_config, serialize_config_with_secrets, validate_and_split_config,
};
pub use crate::crypto::{
    SignedOAuthState, compute_hmac_sha256_hex, constant_time_equal, create_signed_oauth_state,
    create_signed_oauth_state_with_purpose, decrypt_host_secret, decrypt_oauth_token,
    encrypt_host_secret, encrypt_oauth_token, fernet_decrypt_with_key, fernet_encrypt_with_key,
    mask_secret, parse_fernet_key, verify_signed_oauth_state,
};

use crate::github_api::error_response;
use crate::github_app::CachedInstallationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProjectRole {
    Reporter = 1,
    Developer = 2,
    Maintainer = 3,
    Owner = 4,
}

impl ProjectRole {
    pub fn parse(raw_role: &str) -> Self {
        match raw_role.trim().to_ascii_uppercase().as_str() {
            "OWNER" | "SUPER_ADMIN" | "SUPERADMIN" => Self::Owner,
            "MAINTAINER" | "ADMIN" => Self::Maintainer,
            "DEVELOPER" => Self::Developer,
            _ => Self::Reporter,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reporter => "REPORTER",
            Self::Developer => "DEVELOPER",
            Self::Maintainer => "MAINTAINER",
            Self::Owner => "OWNER",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerContext {
    pub user_id: i64,
    pub username: String,
    pub role: String,
}

impl CallerContext {
    pub fn is_platform_owner(&self) -> bool {
        matches!(self.role.as_str(), "OWNER" | "SUPER_ADMIN" | "SUPERADMIN")
    }
}

#[derive(Debug, Clone)]
pub struct IdentityRow {
    pub id: Option<i64>,
    pub scope: String,
    pub display_name: String,
    pub avatar_url: String,
    pub extra: Value,
    pub updated_at: DateTime<Utc>,
}

pub struct GitHubPluginState {
    pub pool: Option<PgPool>,
    pub host_url: String,
    pub data_dir: Option<PathBuf>,
    pub identities: DashMap<(i64, i64), IdentityRow>,
    pub project_configs: DashMap<i64, (Value, Value)>,
    pub installation_token_cache: DashMap<(String, String, String), CachedInstallationToken>,
    pub consumed_oauth_nonces: DashMap<String, i64>,
    pub oauth_encryption_key: Option<String>,
    pub oauth_state_secret: String,
    pub http_client: reqwest::Client,
}

impl Default for GitHubPluginState {
    fn default() -> Self {
        Self::new(None)
    }
}

fn resolve_default_state_secret(configured_key: Option<&str>) -> String {
    if let Some(key) = configured_key.map(str::trim).filter(|value| !value.is_empty()) {
        return key.to_string();
    }
    if let Ok(secret) = std::env::var("JWT_SECRET") {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(token) = std::env::var("PLUGIN_INTERNAL_TOKEN") {
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "tasknexus-github-oauth-state-default".to_string()
}

impl GitHubPluginState {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let host_url = std::env::var("TASKNEXUS_HOST_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8080".to_string());
        Self::with_pg(None, host_url, data_dir)
    }

    pub fn with_pg(pool: Option<PgPool>, host_url: String, data_dir: Option<PathBuf>) -> Self {
        let oauth_encryption_key = std::env::var("GITHUB_OAUTH_TOKEN_ENCRYPTION_KEY")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let oauth_state_secret = resolve_default_state_secret(oauth_encryption_key.as_deref());
        Self {
            pool,
            host_url: host_url.trim_end_matches('/').to_string(),
            data_dir,
            identities: DashMap::new(),
            project_configs: DashMap::new(),
            installation_token_cache: DashMap::new(),
            consumed_oauth_nonces: DashMap::new(),
            oauth_encryption_key,
            oauth_state_secret,
            http_client: reqwest::Client::builder()
                .timeout(StdDuration::from_secs(15))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn with_oauth_encryption_key(mut self, configured_key: Option<String>) -> Self {
        let normalized = configured_key
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        self.oauth_state_secret = resolve_default_state_secret(normalized.as_deref());
        self.oauth_encryption_key = normalized;
        self
    }
}

pub fn build_router(state: Arc<GitHubPluginState>) -> Router {
    Router::new()
        .route("/_internal/health", get(internal_health))
        .route(
            "/_internal/config/project/serialize",
            post(internal_config_serialize),
        )
        .route(
            "/_internal/config/project/validate_and_split",
            post(internal_config_validate_and_split),
        )
        .route(
            "/_internal/config/project/after_save",
            post(internal_config_after_save),
        )
        .route(
            "/_internal/config/global/serialize",
            post(internal_config_serialize),
        )
        .route(
            "/_internal/config/global/validate_and_split",
            post(internal_config_validate_and_split),
        )
        .route(
            "/_internal/config/global/after_save",
            post(internal_config_after_save),
        )
        .route(
            "/_internal/triggers/{trigger_key}/handle",
            post(triggers::internal_handle_trigger),
        )
        .route(
            "/_internal/triggers/{trigger_key}/validate_config",
            post(triggers::internal_validate_trigger_config),
        )
        .route(
            "/_internal/triggers/{trigger_key}/sync_external",
            post(triggers::internal_sync_trigger_external),
        )
        .route(
            "/_internal/triggers/{trigger_key}/cleanup_external",
            post(triggers::internal_cleanup_trigger_external),
        )
        .route(
            "/_internal/triggers/{trigger_key}/readiness",
            get(triggers::internal_trigger_readiness_get)
                .post(triggers::internal_trigger_readiness_post),
        )
        .route(
            "/_internal/third_party_accounts/resolve_env",
            post(oauth::internal_third_party_resolve_env),
        )
        .route(
            "/_internal/third_party_accounts/status",
            post(oauth::internal_third_party_status),
        )
        .route(
            "/_internal/third_party_accounts/check_binding",
            post(oauth::internal_third_party_status),
        )
        .route(
            "/_internal/components/{component_code}/execute",
            post(components::internal_execute_component),
        )
        .route("/_internal/mcp/{tool_name}/call", post(mcp::internal_call_mcp))
        .route(
            "/_internal/services/{service_name}/call",
            post(repositories::internal_call_service),
        )
        .route("/api/auth/github/accounts", get(oauth::list_accounts))
        .route("/api/auth/github/login_url", get(oauth::get_login_url))
        .route("/api/auth/github/status", get(oauth::get_status))
        .route("/api/auth/github/bind", post(oauth::bind_account))
        .route("/api/auth/github/unbind", post(oauth::unbind_account))
        .route("/api/github/oauth/callback", get(oauth::oauth_callback))
        .route(
            "/api/github/projects/{project_id}/test-connection",
            post(repositories::test_connection),
        )
        .route(
            "/api/github/projects/{project_id}/test-token",
            post(repositories::test_connection),
        )
        .route(
            "/api/github/projects/{project_id}/app/installations",
            post(repositories::list_app_installations_handler),
        )
        .route(
            "/api/github/projects/{project_id}/oauth/authorize-url",
            get(oauth::get_project_authorize_url),
        )
        .route(
            "/api/github/projects/{project_id}/oauth/disconnect",
            post(oauth::disconnect_project_oauth),
        )
        .route(
            "/api/github/projects/{project_id}/status",
            get(repositories::project_status),
        )
        .route(
            "/api/github/projects/{project_id}/repositories",
            get(repositories::list_project_repositories),
        )
        .route(
            "/api/github/projects/{project_id}/repositories/{repository_id}/branches",
            get(repositories::list_repository_branches),
        )
        .route(
            "/api/github/projects/{project_id}/repositories/{repository_id}/commits",
            get(repositories::list_repository_commits),
        )
        .layer(CorsLayer::permissive())
        .with_state(state)
}

pub fn build_service(state: Arc<GitHubPluginState>) -> NormalizePath<Router> {
    NormalizePathLayer::trim_trailing_slash().layer(build_router(state))
}

async fn internal_health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "plugin_id": PLUGIN_ID,
        "version": env!("CARGO_PKG_VERSION")
    }))
}

async fn internal_config_serialize(
    State(state): State<Arc<GitHubPluginState>>,
    Json(body): Json<Value>,
) -> Response {
    let raw_config = body.get("config").cloned().unwrap_or_else(|| json!({}));
    let raw_secrets = body.get("secrets").cloned().unwrap_or_else(|| json!({}));
    match serialize_config_with_secrets(&state.http_client, &state.host_url, &raw_config, &raw_secrets).await {
        Ok(serialized) => Json(json!({ "config": serialized })).into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn internal_config_validate_and_split(
    State(state): State<Arc<GitHubPluginState>>,
    Json(body): Json<Value>,
) -> Response {
    let raw_config = body.get("config").cloned().unwrap_or_else(|| json!({}));
    let existing_config = body.get("existing_config").cloned().unwrap_or_else(|| json!({}));
    let existing_secrets = body.get("existing_secrets").cloned().unwrap_or_else(|| json!({}));
    match validate_and_split_config(
        &state.http_client,
        &state.host_url,
        &raw_config,
        &existing_config,
        &existing_secrets,
    )
    .await
    {
        Ok((config, secrets)) => Json(json!({ "config": config, "secrets": secrets })).into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn internal_config_after_save(
    State(state): State<Arc<GitHubPluginState>>,
    Json(_body): Json<Value>,
) -> Response {
    state.installation_token_cache.clear();
    Json(json!({ "ok": true })).into_response()
}
