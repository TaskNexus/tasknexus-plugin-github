mod handlers;
mod project_connect;

pub use handlers::{
    bind_account, get_login_url, get_status, internal_third_party_resolve_env,
    internal_third_party_status, list_accounts, oauth_callback, unbind_account,
};
pub use project_connect::{
    OAUTH_PURPOSE_PROJECT_CONNECT, disconnect_project_oauth, exchange_and_connect_project_oauth,
    get_project_authorize_url,
};

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Row};

use crate::config::{PLUGIN_ID, derive_github_api_base_url, load_project_credentials};
use crate::crypto::{
    SignedOAuthState, decrypt_oauth_token, encrypt_oauth_token, verify_signed_oauth_state,
};
use crate::github_api::{
    extract_github_error_detail, github_request, require_project_access,
};
use crate::{CallerContext, GitHubPluginState, IdentityRow, ProjectRole};

const PROJECT_SCOPE_PREFIX: &str = "project:";
pub(super) const STATE_TTL_SECONDS: i64 = 600;
const REFRESH_THRESHOLD_MINUTES: i64 = 5;
pub(super) const UNCONFIGURED_OAUTH_MESSAGE: &str =
    "当前项目尚未配置 GitHub OAuth，请联系项目管理员在插件配置中完成设置。";
pub(super) const UNBOUND_ACCOUNT_MESSAGE: &str =
    "当前工作流需要当前项目的 GitHub 授权，请先在个人设置绑定该项目对应的 GitHub 账号。";

#[derive(Debug, Clone)]
pub struct ResolvedGitHubToken {
    pub base_url: String,
    pub api_base_url: String,
    pub access_token: String,
    pub scope: String,
    pub token_type: String,
    pub expires_at: String,
    pub github_user_id: String,
    pub github_username: String,
    pub github_email: String,
}

#[derive(Deserialize)]
pub struct ProjectQuery {
    pub project_id: Option<String>,
}

#[derive(Deserialize)]
pub struct BindPayload {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Deserialize)]
pub struct OAuthCallbackQuery {
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_description: Option<String>,
}

#[derive(Deserialize)]
pub struct UnbindPayload {
    #[serde(default)]
    pub project_id: Value,
}

pub fn project_identity_scope(project_id: i64) -> String {
    format!("{PROJECT_SCOPE_PREFIX}{project_id}")
}

pub fn parse_project_id_from_scope(scope: &str) -> Option<i64> {
    scope
        .trim()
        .strip_prefix(PROJECT_SCOPE_PREFIX)
        .and_then(|rest| rest.parse::<i64>().ok())
}

pub fn serialize_github_binding(
    identity: Option<&IdentityRow>,
    project: Option<(i64, &str)>,
    configured: bool,
    fallback_base_url: &str,
) -> Value {
    let mut map = Map::new();
    if let Some((project_id, project_name)) = project {
        map.insert("project_id".to_string(), json!(project_id));
        map.insert("project_name".to_string(), json!(project_name));
    }
    map.insert("configured".to_string(), json!(configured));
    let Some(record) = identity else {
        map.insert("bound".to_string(), json!(false));
        map.insert("base_url".to_string(), json!(fallback_base_url));
        return Value::Object(map);
    };
    let extra = &record.extra;
    let base_url = extra
        .get("base_url")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback_base_url);
    map.insert("bound".to_string(), json!(true));
    map.insert("base_url".to_string(), json!(base_url));
    map.insert(
        "github_user_id".to_string(),
        json!(extra.get("github_user_id").and_then(Value::as_str).unwrap_or("")),
    );
    map.insert(
        "github_username".to_string(),
        json!(extra.get("github_username").and_then(Value::as_str).unwrap_or("")),
    );
    map.insert(
        "github_name".to_string(),
        json!(extra.get("github_name").and_then(Value::as_str).unwrap_or(&record.display_name)),
    );
    map.insert("github_avatar_url".to_string(), json!(record.avatar_url));
    map.insert(
        "github_web_url".to_string(),
        json!(extra.get("github_web_url").and_then(Value::as_str).unwrap_or("")),
    );
    map.insert(
        "scope".to_string(),
        json!(extra.get("scope").and_then(Value::as_str).unwrap_or("")),
    );
    map.insert(
        "token_type".to_string(),
        json!(extra.get("token_type").and_then(Value::as_str).unwrap_or("bearer")),
    );
    let expires_at = extra
        .get("expires_at")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(|v| json!(v))
        .unwrap_or(Value::Null);
    let last_refreshed_at = extra
        .get("last_refreshed_at")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(|v| json!(v))
        .unwrap_or(Value::Null);
    map.insert("expires_at".to_string(), expires_at);
    map.insert("last_refreshed_at".to_string(), last_refreshed_at);
    map.insert("updated_at".to_string(), json!(record.updated_at.to_rfc3339()));
    Value::Object(map)
}

pub async fn load_user_identity(
    state: &GitHubPluginState,
    user_id: i64,
    project_id: Option<i64>,
) -> Result<Option<(IdentityRow, Option<i64>)>, String> {
    if let Some(pool) = &state.pool {
        let row = match project_id {
            Some(identifier) => {
                let scope = project_identity_scope(identifier);
                sqlx::query(
                    "SELECT id::bigint AS id, scope, display_name, avatar_url, extra, updated_at
                     FROM public.users_externaluseridentity
                     WHERE user_id = $1 AND provider = $2 AND scope = $3
                     LIMIT 1",
                )
                .bind(user_id)
                .bind(PLUGIN_ID)
                .bind(&scope)
                .fetch_optional(pool)
                .await
            }
            None => {
                sqlx::query(
                    "SELECT id::bigint AS id, scope, display_name, avatar_url, extra, updated_at
                     FROM public.users_externaluseridentity
                     WHERE user_id = $1 AND provider = $2
                     ORDER BY updated_at DESC
                     LIMIT 1",
                )
                .bind(user_id)
                .bind(PLUGIN_ID)
                .fetch_optional(pool)
                .await
            }
        }
        .map_err(|error| format!("查询 GitHub 账号绑定记录失败：{error}"))?;
        let Some(record) = row else {
            return Ok(None);
        };
        let scope: String = record.try_get("scope").unwrap_or_default();
        let resolved_project_id = project_id.or_else(|| parse_project_id_from_scope(&scope));
        let identity = IdentityRow {
            id: record.try_get("id").ok(),
            scope,
            display_name: record.try_get("display_name").unwrap_or_default(),
            avatar_url: record.try_get("avatar_url").unwrap_or_default(),
            extra: record.try_get("extra").unwrap_or_else(|_| json!({})),
            updated_at: record
                .try_get::<DateTime<Utc>, _>("updated_at")
                .unwrap_or_else(|_| Utc::now()),
        };
        return Ok(Some((identity, resolved_project_id)));
    }

    match project_id {
        Some(identifier) => Ok(state
            .identities
            .get(&(user_id, identifier))
            .map(|entry| (entry.clone(), Some(identifier)))),
        None => {
            let latest = state
                .identities
                .iter()
                .filter(|entry| entry.key().0 == user_id)
                .max_by_key(|entry| entry.value().updated_at)
                .map(|entry| (entry.value().clone(), Some(entry.key().1)));
            Ok(latest)
        }
    }
}

pub(super) fn consume_oauth_state_token(
    state: &GitHubPluginState,
    state_token: &str,
    expected_user_id: Option<i64>,
) -> Result<SignedOAuthState, String> {
    let now_timestamp = Utc::now().timestamp();
    let verified = verify_signed_oauth_state(
        &state.oauth_state_secret,
        state_token,
        expected_user_id,
        now_timestamp,
    )?;
    state
        .consumed_oauth_nonces
        .retain(|_, expires_at| *expires_at >= now_timestamp);
    if state
        .consumed_oauth_nonces
        .insert(verified.nonce.clone(), verified.expires_at)
        .is_some()
    {
        return Err("OAuth state 已被使用，请重新发起绑定。".to_string());
    }
    Ok(verified)
}

pub(super) fn compute_expires_at(token_data: &Value) -> String {
    let Some(expires_in) = token_data
        .get("expires_in")
        .and_then(|value| value.as_i64().or_else(|| value.as_str().and_then(|t| t.parse().ok())))
    else {
        return String::new();
    };
    (Utc::now() + Duration::seconds(expires_in)).to_rfc3339()
}

fn parse_iso_datetime(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let text = value.and_then(Value::as_str)?.trim();
    if text.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|parsed| parsed.with_timezone(&Utc))
}

async fn resolve_user_email(pool: &PgPool, user_id: i64) -> String {
    sqlx::query_scalar::<_, String>("SELECT COALESCE(email, '') FROM public.users_user WHERE id = $1 LIMIT 1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string()
}

async fn fetch_primary_github_email(
    state: &GitHubPluginState,
    api_base_url: &str,
    access_token: &str,
) -> String {
    let url = format!("{}/user/emails", api_base_url.trim_end_matches('/'));
    let Ok(resp) = github_request(&state.http_client, reqwest::Method::GET, &url, access_token)
        .send()
        .await
    else {
        return String::new();
    };
    if !resp.status().is_success() {
        return String::new();
    }
    let Ok(items) = resp.json::<Value>().await else {
        return String::new();
    };
    let Some(list) = items.as_array() else {
        return String::new();
    };
    for item in list {
        let is_primary = item.get("primary").and_then(Value::as_bool).unwrap_or(false);
        let is_verified = item.get("verified").and_then(Value::as_bool).unwrap_or(false);
        if is_primary && is_verified {
            if let Some(email) = item.get("email").and_then(Value::as_str).map(str::trim)
                && !email.is_empty()
            {
                return email.to_string();
            }
        }
    }
    list.iter()
        .find_map(|item| item.get("email").and_then(Value::as_str).map(str::trim).filter(|e| !e.is_empty()))
        .unwrap_or("")
        .to_string()
}

pub fn build_auth_environment_map(token: &ResolvedGitHubToken) -> Value {
    json!({
        "AUTH_GITHUB_BASE_URL": token.base_url,
        "AUTH_GITHUB_API_BASE_URL": token.api_base_url,
        "AUTH_GITHUB_TOKEN": token.access_token,
        "AUTH_GITHUB_ACCESS_TOKEN": token.access_token,
        "AUTH_GITHUB_TOKEN_TYPE": token.token_type,
        "AUTH_GITHUB_SCOPE": token.scope,
        "AUTH_GITHUB_EXPIRES_AT": token.expires_at,
        "AUTH_GITHUB_USER_ID": token.github_user_id,
        "AUTH_GITHUB_USERNAME": token.github_username,
        "AUTH_GITHUB_EMAIL": token.github_email,
    })
}

pub async fn resolve_user_github_access_token(
    state: &GitHubPluginState,
    user_id: i64,
    project_id: Option<i64>,
) -> Result<ResolvedGitHubToken, (StatusCode, String)> {
    let loaded = load_user_identity(state, user_id, project_id)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let Some((mut identity, resolved_project_id)) = loaded else {
        return Err((StatusCode::NOT_FOUND, UNBOUND_ACCOUNT_MESSAGE.to_string()));
    };

    let expires_at = parse_iso_datetime(identity.extra.get("expires_at"));
    let needs_refresh = expires_at
        .is_some_and(|expiry| expiry <= Utc::now() + Duration::minutes(REFRESH_THRESHOLD_MINUTES));

    let mut access_token = String::new();
    let mut refreshed = false;

    if needs_refresh
        && let Some(encrypted_refresh) = identity
            .extra
            .get("refresh_token_encrypted")
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
        && let Some(pid) = resolved_project_id
    {
        let credentials = load_project_credentials(state, pid)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
        if credentials.configured {
            let refresh_token = decrypt_oauth_token(
                &state.http_client,
                &state.host_url,
                state.oauth_encryption_key.as_deref(),
                encrypted_refresh,
            )
            .await
            .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
            let resp = state
                .http_client
                .post(format!("{}/login/oauth/access_token", credentials.base_url))
                .header("Accept", "application/json")
                .form(&[
                    ("client_id", credentials.client_id.as_str()),
                    ("client_secret", credentials.client_secret.as_str()),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token.as_str()),
                ])
                .send()
                .await
                .map_err(|error| (StatusCode::BAD_GATEWAY, format!("刷新 GitHub 令牌失败：{error}")))?;
            if resp.status().is_success()
                && let Ok(token_data) = resp.json::<Value>().await
                && let Some(new_token) = token_data
                    .get("access_token")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            {
                let encrypted_access = encrypt_oauth_token(
                    &state.http_client,
                    &state.host_url,
                    state.oauth_encryption_key.as_deref(),
                    new_token,
                )
                .await
                .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
                if let Some(obj) = identity.extra.as_object_mut() {
                    obj.insert("access_token_encrypted".to_string(), json!(encrypted_access));
                    obj.insert("expires_at".to_string(), json!(compute_expires_at(&token_data)));
                    obj.insert("last_refreshed_at".to_string(), json!(Utc::now().to_rfc3339()));
                    if let Some(new_refresh) = token_data
                        .get("refresh_token")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                    {
                        let enc_ref = encrypt_oauth_token(
                            &state.http_client,
                            &state.host_url,
                            state.oauth_encryption_key.as_deref(),
                            new_refresh,
                        )
                        .await
                        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
                        obj.insert("refresh_token_encrypted".to_string(), json!(enc_ref));
                    }
                }
                access_token = new_token.to_string();
                refreshed = true;
            }
        }
    }

    if access_token.is_empty() {
        let encrypted_access = identity
            .extra
            .get("access_token_encrypted")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if encrypted_access.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "GitHub 绑定记录缺少访问令牌，请重新绑定。".to_string()));
        }
        access_token = decrypt_oauth_token(
            &state.http_client,
            &state.host_url,
            state.oauth_encryption_key.as_deref(),
            encrypted_access,
        )
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    }

    if refreshed {
        if let (Some(pool), Some(identity_id)) = (&state.pool, identity.id) {
            let _ = sqlx::query(
                "UPDATE public.users_externaluseridentity SET extra = $1, updated_at = NOW() WHERE id = $2",
            )
            .bind(&identity.extra)
            .bind(identity_id)
            .execute(pool)
            .await;
        } else if let Some(pid) = resolved_project_id {
            identity.updated_at = Utc::now();
            state.identities.insert((user_id, pid), identity.clone());
        }
    }

    let base_url = identity
        .extra
        .get("base_url")
        .and_then(Value::as_str)
        .unwrap_or(crate::config::DEFAULT_BASE_URL)
        .to_string();
    let api_base_url = identity
        .extra
        .get("api_base_url")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| derive_github_api_base_url(&base_url, None));
    let mut github_email = identity
        .extra
        .get("github_email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if github_email.is_empty()
        && let Some(pool) = &state.pool
    {
        github_email = resolve_user_email(pool, user_id).await;
    }

    Ok(ResolvedGitHubToken {
        base_url,
        api_base_url,
        access_token,
        scope: identity.extra.get("scope").and_then(Value::as_str).unwrap_or("").to_string(),
        token_type: identity
            .extra
            .get("token_type")
            .and_then(Value::as_str)
            .unwrap_or("bearer")
            .to_string(),
        expires_at: identity.extra.get("expires_at").and_then(Value::as_str).unwrap_or("").to_string(),
        github_user_id: identity
            .extra
            .get("github_user_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        github_username: identity
            .extra
            .get("github_username")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        github_email,
    })
}

pub(super) async fn exchange_and_bind_github_account(
    state: &GitHubPluginState,
    caller: &CallerContext,
    project_id: i64,
    code: &str,
) -> Result<Value, (StatusCode, String)> {
    let (project_id, project_name) =
        require_project_access(state, caller, project_id, ProjectRole::Reporter).await?;
    let credentials = load_project_credentials(state, project_id)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    if !credentials.configured {
        return Err((StatusCode::BAD_REQUEST, UNCONFIGURED_OAUTH_MESSAGE.to_string()));
    }

    let token_response = state
        .http_client
        .post(format!("{}/login/oauth/access_token", credentials.base_url))
        .header("Accept", "application/json")
        .header("User-Agent", crate::github_api::GITHUB_USER_AGENT)
        .form(&[
            ("client_id", credentials.client_id.as_str()),
            ("client_secret", credentials.client_secret.as_str()),
            ("code", code),
            ("redirect_uri", credentials.redirect_uri.as_str()),
        ])
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 换取令牌失败：{error}")))?;
    if !token_response.status().is_success() {
        let status = token_response.status().as_u16();
        let detail = extract_github_error_detail(&token_response.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("GitHub 令牌换取失败（HTTP {status}）：{detail}"),
        ));
    }
    let token_data: Value = token_response
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub 令牌响应失败：{error}")))?;
    if let Some(err) = token_data
        .get("error_description")
        .or_else(|| token_data.get("error"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Err((StatusCode::BAD_REQUEST, format!("GitHub OAuth 授权失败：{err}")));
    }
    let access_token = token_data
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if access_token.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "GitHub OAuth 响应缺少 access_token。".to_string()));
    }

    let user_url = format!("{}/user", credentials.api_base_url.trim_end_matches('/'));
    let user_resp = github_request(&state.http_client, reqwest::Method::GET, &user_url, access_token)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("读取 GitHub 用户信息失败：{error}")))?;
    if !user_resp.status().is_success() {
        let status = user_resp.status().as_u16();
        let detail = extract_github_error_detail(&user_resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("读取 GitHub 用户信息失败（HTTP {status}）：{detail}"),
        ));
    }
    let user_info: Value = user_resp
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub 用户信息失败：{error}")))?;
    let github_user_id = user_info
        .get("id")
        .map(|v| match v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if github_user_id.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "GitHub 用户信息响应缺少 id。".to_string()));
    }

    let scope = project_identity_scope(project_id);
    let external_id = format!("{}#{github_user_id}", credentials.base_url);
    if let Some(pool) = &state.pool {
        let duplicate: Option<i64> = sqlx::query_scalar(
            "SELECT id::bigint FROM public.users_externaluseridentity
             WHERE provider = $1 AND scope = $2 AND external_id = $3 AND user_id <> $4
             LIMIT 1",
        )
        .bind(PLUGIN_ID)
        .bind(&scope)
        .bind(&external_id)
        .bind(caller.user_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("校验 GitHub 账号唯一性失败：{error}")))?;
        if duplicate.is_some() {
            return Err((StatusCode::BAD_REQUEST, "该 GitHub 账号已绑定当前项目的其他用户。".to_string()));
        }
    }

    let github_username = user_info
        .get("login")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let github_name = user_info
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let mut github_email = user_info
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if github_email.is_empty() {
        github_email = fetch_primary_github_email(state, &credentials.api_base_url, access_token).await;
    }
    let github_avatar_url: String = user_info
        .get("avatar_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .take(1024)
        .collect();
    let github_web_url = user_info
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let display_name: String = if !github_name.is_empty() {
        github_name.chars().take(128).collect()
    } else {
        github_username.chars().take(128).collect()
    };

    let encrypted_access = encrypt_oauth_token(
        &state.http_client,
        &state.host_url,
        state.oauth_encryption_key.as_deref(),
        access_token,
    )
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let refresh_token = token_data
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let encrypted_refresh = if !refresh_token.is_empty() {
        encrypt_oauth_token(
            &state.http_client,
            &state.host_url,
            state.oauth_encryption_key.as_deref(),
            refresh_token,
        )
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?
    } else {
        String::new()
    };

    let extra = json!({
        "base_url": credentials.base_url,
        "api_base_url": credentials.api_base_url,
        "github_user_id": github_user_id,
        "github_username": github_username,
        "github_name": github_name,
        "github_email": github_email,
        "github_web_url": github_web_url,
        "scope": token_data.get("scope").and_then(Value::as_str).unwrap_or(&credentials.scopes),
        "token_type": token_data.get("token_type").and_then(Value::as_str).unwrap_or("bearer"),
        "access_token_encrypted": encrypted_access,
        "refresh_token_encrypted": encrypted_refresh,
        "expires_at": compute_expires_at(&token_data),
        "last_refreshed_at": ""
    });

    let saved_identity = if let Some(pool) = &state.pool {
        let row = sqlx::query(
            "INSERT INTO public.users_externaluseridentity
             (user_id, provider, scope, external_id, union_id, display_name, avatar_url, extra, created_at, updated_at)
             VALUES ($1, $2, $3, $4, '', $5, $6, $7, NOW(), NOW())
             ON CONFLICT (user_id, provider, scope) DO UPDATE
             SET external_id = EXCLUDED.external_id,
                 display_name = EXCLUDED.display_name,
                 avatar_url = EXCLUDED.avatar_url,
                 extra = EXCLUDED.extra,
                 updated_at = NOW()
             RETURNING id::bigint AS id, updated_at",
        )
        .bind(caller.user_id)
        .bind(PLUGIN_ID)
        .bind(&scope)
        .bind(&external_id)
        .bind(&display_name)
        .bind(&github_avatar_url)
        .bind(&extra)
        .fetch_one(pool)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("保存 GitHub 账号绑定失败：{error}")))?;
        IdentityRow {
            id: row.try_get("id").ok(),
            scope,
            display_name,
            avatar_url: github_avatar_url,
            extra,
            updated_at: row.try_get::<DateTime<Utc>, _>("updated_at").unwrap_or_else(|_| Utc::now()),
        }
    } else {
        let row = IdentityRow {
            id: None,
            scope,
            display_name,
            avatar_url: github_avatar_url,
            extra,
            updated_at: Utc::now(),
        };
        state.identities.insert((caller.user_id, project_id), row.clone());
        row
    };

    Ok(serialize_github_binding(
        Some(&saved_identity),
        Some((project_id, &project_name)),
        credentials.configured,
        &credentials.base_url,
    ))
}
