use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use url::Url;

use crate::config::{
    GitHubAuthMode, GitHubProjectCredentials, derive_github_api_base_url, load_global_credentials,
    load_project_credentials, normalize_github_base_url,
};
use crate::github_app::get_installation_access_token;
use crate::{CallerContext, GitHubPluginState, ProjectRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAuthKind {
    OAuthUserToken,
    AppInstallationToken,
}

pub const GITHUB_API_VERSION: &str = "2022-11-28";
pub const GITHUB_USER_AGENT: &str = "TaskNexus-Plugin-GitHub";

pub fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    let text = message.into();
    (status, Json(json!({ "error": text, "detail": text }))).into_response()
}

pub fn percent_decode_header_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex_slice = &raw[index + 1..index + 3];
            if let Ok(decoded) = u8::from_str_radix(hex_slice, 16) {
                output.push(decoded);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(output).unwrap_or_else(|_| raw.to_string())
}

pub fn caller_user_id_optional(headers: &HeaderMap) -> Option<i64> {
    headers
        .get("x-tasknexus-user-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<i64>().ok())
}

pub fn require_authenticated_caller(headers: &HeaderMap) -> Result<CallerContext, (StatusCode, String)> {
    let Some(user_id) = caller_user_id_optional(headers) else {
        return Err((StatusCode::UNAUTHORIZED, "未登录或缺少用户身份上下文。".to_string()));
    };
    let raw_username = headers
        .get("x-tasknexus-username")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim();
    let raw_role = headers
        .get("x-tasknexus-role")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim();
    Ok(CallerContext {
        user_id,
        username: percent_decode_header_value(raw_username),
        role: percent_decode_header_value(raw_role).to_ascii_uppercase(),
    })
}

pub fn parse_i64_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn extract_project_id_with_context(primary: &Value, context: Option<&Value>) -> Option<i64> {
    primary
        .get("project_id")
        .or_else(|| primary.get("project"))
        .and_then(parse_i64_value)
        .or_else(|| {
            context.and_then(|ctx| {
                ctx.get("project_id")
                    .or_else(|| ctx.get("project"))
                    .or_else(|| ctx.pointer("/project/id"))
                    .and_then(parse_i64_value)
            })
        })
}

pub async fn is_platform_owner(pool: &PgPool, caller: &CallerContext) -> bool {
    if caller.is_platform_owner() {
        return true;
    }
    sqlx::query_scalar::<_, bool>(
        "SELECT (platform_role = 'OWNER' OR is_superuser) FROM public.users_user WHERE id = $1 LIMIT 1",
    )
    .bind(caller.user_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

pub async fn require_project_access(
    state: &GitHubPluginState,
    caller: &CallerContext,
    project_id: i64,
    minimum_role: ProjectRole,
) -> Result<(i64, String), (StatusCode, String)> {
    let Some(pool) = &state.pool else {
        return Ok((project_id, format!("Project #{project_id}")));
    };
    let project_name: Option<String> =
        sqlx::query_scalar("SELECT name FROM public.projects_project WHERE id = $1 LIMIT 1")
            .bind(project_id)
            .fetch_optional(pool)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询项目失败：{error}")))?;
    let Some(project_name) = project_name else {
        return Err((StatusCode::NOT_FOUND, "项目不存在。".to_string()));
    };
    if is_platform_owner(pool, caller).await {
        return Ok((project_id, project_name));
    }
    let member_role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM public.projects_projectmember WHERE project_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(project_id)
    .bind(caller.user_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询项目成员权限失败：{error}")))?;
    let Some(role_text) = member_role else {
        return Err((StatusCode::FORBIDDEN, "无权限访问该项目。".to_string()));
    };
    let resolved_role = ProjectRole::parse(&role_text);
    if resolved_role < minimum_role {
        return Err((
            StatusCode::FORBIDDEN,
            format!("操作需要 {} 及以上项目权限。", minimum_role.as_str()),
        ));
    }
    Ok((project_id, project_name))
}

pub async fn list_accessible_projects(
    pool: &PgPool,
    caller: &CallerContext,
) -> Result<Vec<(i64, String)>, String> {
    let rows = if is_platform_owner(pool, caller).await {
        sqlx::query("SELECT id::bigint AS id, name FROM public.projects_project ORDER BY name ASC, id ASC")
            .fetch_all(pool)
            .await
    } else {
        sqlx::query(
            "SELECT p.id::bigint AS id, p.name
             FROM public.projects_project p
             INNER JOIN public.projects_projectmember m ON m.project_id = p.id
             WHERE m.user_id = $1
             ORDER BY p.name ASC, p.id ASC",
        )
        .bind(caller.user_id)
        .fetch_all(pool)
        .await
    }
    .map_err(|error| format!("查询可访问项目列表失败：{error}"))?;
    let mut projects = Vec::with_capacity(rows.len());
    for row in rows {
        let id: i64 = row.try_get("id").unwrap_or_default();
        let name: String = row.try_get("name").unwrap_or_default();
        projects.push((id, name));
    }
    Ok(projects)
}

pub fn github_request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    token: &str,
) -> reqwest::RequestBuilder {
    let mut builder = client
        .request(method, url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header("User-Agent", GITHUB_USER_AGENT);
    let trimmed = token.trim();
    if !trimmed.is_empty() {
        builder = builder.header("Authorization", format!("Bearer {trimmed}"));
    }
    builder
}

pub fn extract_github_error_detail(raw_text: &str) -> String {
    serde_json::from_str::<Value>(raw_text)
        .ok()
        .and_then(|parsed| {
            let message = parsed
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let first_err = parsed
                .get("errors")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(|item| item.get("message").and_then(Value::as_str))
                .unwrap_or("")
                .trim();
            match (message.is_empty(), first_err.is_empty()) {
                (false, false) => Some(format!("{message}: {first_err}")),
                (false, true) => Some(message),
                (true, false) => Some(first_err.to_string()),
                (true, true) => None,
            }
        })
        .unwrap_or_else(|| raw_text.chars().take(240).collect())
}

pub fn extract_repo_full_name_from_url(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if let Some(ssh_rest) = trimmed.strip_prefix("git@") {
        let (_, path_part) = ssh_rest.split_once(':')?;
        let cleaned = path_part.trim_matches('/').strip_suffix(".git").unwrap_or(path_part.trim_matches('/'));
        let parts: Vec<&str> = cleaned.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() >= 2 {
            return Some(format!("{}/{}", parts[0], parts[1]));
        }
        return None;
    }
    if let Ok(parsed) = Url::parse(trimmed) {
        let path = parsed.path().trim_matches('/');
        let cleaned = path.strip_suffix(".git").unwrap_or(path);
        let parts: Vec<&str> = cleaned.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() >= 2 {
            return Some(format!("{}/{}", parts[0], parts[1]));
        }
    }
    None
}

pub fn parse_repo_full_name_from_payload(payload: &Value) -> Option<String> {
    for key in ["repo_full_name", "repository_path", "project_path", "full_name"] {
        if let Some(raw) = payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if raw.contains("://") || raw.starts_with("git@") {
                if let Some(parsed) = extract_repo_full_name_from_url(raw) {
                    return Some(parsed);
                }
            } else {
                let cleaned = raw.trim_matches('/').strip_suffix(".git").unwrap_or(raw.trim_matches('/'));
                let parts: Vec<&str> = cleaned.split('/').filter(|s| !s.is_empty()).collect();
                if parts.len() >= 2 {
                    return Some(format!("{}/{}", parts[0], parts[1]));
                }
            }
        }
    }
    for key in ["repo_url", "repository_url"] {
        if let Some(raw) = payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            && let Some(parsed) = extract_repo_full_name_from_url(raw)
        {
            return Some(parsed);
        }
    }
    None
}

pub async fn resolve_repo_full_name(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    payload: &Value,
    context: Option<&Value>,
) -> Result<String, (StatusCode, String)> {
    if let Some(full_name) = parse_repo_full_name_from_payload(payload) {
        return Ok(full_name);
    }
    if let Some(ctx) = context
        && let Some(full_name) = parse_repo_full_name_from_payload(ctx)
    {
        return Ok(full_name);
    }
    let repo_id = payload
        .get("repository_id")
        .or_else(|| context.and_then(|ctx| ctx.get("repository_id")))
        .and_then(parse_i64_value)
        .filter(|id| *id > 0);
    if let Some(id) = repo_id {
        return fetch_repo_full_name_by_id(state, api_base_url, token, id).await;
    }
    Err((
        StatusCode::BAD_REQUEST,
        "缺少目标 GitHub 仓库标识（repo_full_name、repository_id 或 repo_url）。".to_string(),
    ))
}

pub async fn fetch_repo_full_name_by_id(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    repository_id: i64,
) -> Result<String, (StatusCode, String)> {
    let url = format!("{}/repositories/{repository_id}", api_base_url.trim_end_matches('/'));
    let response = github_request(&state.http_client, reqwest::Method::GET, &url, token)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 失败：{error}")))?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err((StatusCode::FORBIDDEN, "GitHub 令牌无效或无权限访问目标仓库。".to_string()));
    }
    if status == StatusCode::NOT_FOUND {
        return Err((StatusCode::NOT_FOUND, format!("未找到 GitHub 仓库 #{repository_id}。")));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&response.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("查询 GitHub 仓库失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub 仓库响应失败：{error}")))?;
    let full_name = body
        .get("full_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if full_name.is_empty() {
        return Err((StatusCode::BAD_GATEWAY, "GitHub 仓库响应缺少 full_name。".to_string()));
    }
    Ok(full_name)
}

pub async fn resolve_project_runtime_token(
    state: &GitHubPluginState,
    credentials: &GitHubProjectCredentials,
) -> Result<(String, GitHubAuthKind), (StatusCode, String)> {
    match credentials.auth_mode {
        GitHubAuthMode::GitHubApp => {
            if !credentials.github_app_configured {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "当前项目 GitHub App 配置不完整，请先填写 App ID、Installation ID 与 Private Key。"
                        .to_string(),
                ));
            }
            let token = get_installation_access_token(
                state,
                &credentials.api_base_url,
                &credentials.app_id,
                &credentials.installation_id,
                &credentials.app_private_key,
            )
            .await?;
            Ok((token, GitHubAuthKind::AppInstallationToken))
        }
        GitHubAuthMode::OAuthApp => {
            if credentials.project_oauth_token.is_empty() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "当前项目尚未通过 GitHub OAuth App 授权连接，请先在项目 GitHub 设置中点击「授权连接 GitHub」。"
                        .to_string(),
                ));
            }
            Ok((
                credentials.project_oauth_token.clone(),
                GitHubAuthKind::OAuthUserToken,
            ))
        }
    }
}

pub async fn resolve_github_credentials_with_context(
    state: &GitHubPluginState,
    inputs: &Value,
    context: Option<&Value>,
) -> Result<(String, String, String, GitHubAuthKind), (StatusCode, String)> {
    let explicit_base = inputs
        .get("base_url")
        .or_else(|| inputs.get("github_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let explicit_api_base = inputs
        .get("api_base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let explicit_token = inputs
        .get("token")
        .or_else(|| inputs.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let mut base_url = explicit_base.map(|v| normalize_github_base_url(Some(v)));
    let mut api_base_url = explicit_api_base.map(|v| v.trim_end_matches('/').to_string());
    if let Some(raw_token) = explicit_token {
        let final_base = normalize_github_base_url(base_url.as_deref());
        let final_api = derive_github_api_base_url(&final_base, api_base_url.as_deref());
        return Ok((
            final_base,
            final_api,
            raw_token.to_string(),
            GitHubAuthKind::OAuthUserToken,
        ));
    }

    if let Some(project_id) = extract_project_id_with_context(inputs, context) {
        let creds = load_project_credentials(state, project_id)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
        if base_url.is_none() {
            base_url = Some(creds.base_url.clone());
        }
        if api_base_url.is_none() {
            api_base_url = Some(creds.api_base_url.clone());
        }
        if creds.is_project_auth_ready() {
            let (token, auth_kind) = resolve_project_runtime_token(state, &creds).await?;
            let final_base = normalize_github_base_url(base_url.as_deref());
            let final_api = derive_github_api_base_url(&final_base, api_base_url.as_deref());
            return Ok((final_base, final_api, token, auth_kind));
        }
    }

    let global_creds = load_global_credentials(state)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    if base_url.is_none() {
        base_url = Some(global_creds.base_url.clone());
    }
    if api_base_url.is_none() {
        api_base_url = Some(global_creds.api_base_url.clone());
    }
    if global_creds.is_project_auth_ready() {
        let (token, auth_kind) = resolve_project_runtime_token(state, &global_creds).await?;
        let final_base = normalize_github_base_url(base_url.as_deref());
        let final_api = derive_github_api_base_url(&final_base, api_base_url.as_deref());
        return Ok((final_base, final_api, token, auth_kind));
    }

    let final_base = normalize_github_base_url(base_url.as_deref());
    let final_api = derive_github_api_base_url(&final_base, api_base_url.as_deref());
    Ok((final_base, final_api, String::new(), GitHubAuthKind::OAuthUserToken))
}

pub async fn resolve_repository_default_branch(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
) -> Result<String, (StatusCode, String)> {
    let url = format!("{}/repos/{full_name}", api_base_url.trim_end_matches('/'));
    let response = github_request(&state.http_client, reqwest::Method::GET, &url, token)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 失败：{error}")))?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err((StatusCode::FORBIDDEN, "GitHub 令牌无效或无权限读取目标仓库。".to_string()));
    }
    if status == StatusCode::NOT_FOUND {
        return Err((StatusCode::NOT_FOUND, format!("目标 GitHub 仓库不存在：{full_name}")));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&response.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("读取 GitHub 仓库详情失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub 仓库响应失败：{error}")))?;
    let branch = body
        .get("default_branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("main");
    Ok(branch.to_string())
}

pub fn form_encode_component(input: &str) -> String {
    url::form_urlencoded::byte_serialize(input.as_bytes()).collect()
}
