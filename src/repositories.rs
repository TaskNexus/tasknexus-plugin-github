use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{
    PLUGIN_ID, derive_github_api_base_url, load_project_credentials, normalize_github_base_url,
};
use crate::github_api::{
    caller_user_id_optional, error_response, extract_github_error_detail, github_request,
    parse_i64_value, require_authenticated_caller, require_project_access,
    resolve_github_credentials_with_context, resolve_repo_full_name,
    resolve_repository_default_branch,
};
use crate::oauth::{build_auth_environment_map, resolve_user_github_access_token};
use crate::{GitHubPluginState, ProjectRole};

#[derive(Deserialize)]
pub struct TestTokenPayload {
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_base_url: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
}

#[derive(Deserialize)]
pub struct RepoListQuery {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub per_page: Option<u32>,
}

#[derive(Deserialize)]
pub struct BranchListQuery {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub per_page: Option<u32>,
}

#[derive(Deserialize)]
pub struct CommitListQuery {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub per_page: Option<u32>,
}

fn normalize_repository_item(item: &Value) -> Value {
    let full_name = item.get("full_name").and_then(Value::as_str).unwrap_or("");
    let clone_url = item
        .get("clone_url")
        .or_else(|| item.get("html_url"))
        .and_then(Value::as_str)
        .unwrap_or("");
    json!({
        "id": item.get("id").cloned().unwrap_or(Value::Null),
        "name": item.get("name").and_then(Value::as_str).unwrap_or(""),
        "full_path": full_name,
        "repo_full_name": full_name,
        "repo_url": clone_url,
        "ssh_url": item.get("ssh_url").and_then(Value::as_str).unwrap_or(""),
        "web_url": item.get("html_url").and_then(Value::as_str).unwrap_or(""),
        "default_branch": item.get("default_branch").and_then(Value::as_str).unwrap_or("main"),
        "private": item.get("private").and_then(Value::as_bool).unwrap_or(false),
        "provider": PLUGIN_ID,
    })
}

pub async fn fetch_github_repositories(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    search: &str,
    page: u32,
    per_page: u32,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let trimmed_token = token.trim();
    if trimmed_token.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "当前项目尚未配置 GitHub Access Token，请先在项目 GitHub 设置中完成配置。".to_string(),
        ));
    }
    let clean_page = page.max(1);
    let clean_per_page = per_page.clamp(1, 100);
    let trimmed_search = search.trim();
    let base = api_base_url.trim_end_matches('/');

    let response = if !trimmed_search.is_empty() {
        github_request(
            &state.http_client,
            reqwest::Method::GET,
            &format!("{base}/user/repos"),
            trimmed_token,
        )
        .query(&[
            ("affiliation", "owner,collaborator,organization_member"),
            ("sort", "updated"),
            ("direction", "desc"),
            ("page", "1"),
            ("per_page", "100"),
        ])
        .send()
        .await
    } else {
        github_request(
            &state.http_client,
            reqwest::Method::GET,
            &format!("{base}/user/repos"),
            trimmed_token,
        )
        .query(&[
            ("affiliation", "owner,collaborator,organization_member"),
            ("sort", "updated"),
            ("direction", "desc"),
            ("page", &clean_page.to_string()),
            ("per_page", &clean_per_page.to_string()),
        ])
        .send()
        .await
    }
    .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 获取仓库列表失败：{error}")))?;

    let status = response.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err((StatusCode::BAD_REQUEST, "GitHub Access Token 无效或缺少仓库读取权限。".to_string()));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&response.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("获取 GitHub 仓库列表失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    let parsed: Value = response
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub 仓库列表失败：{error}")))?;
    let mut items: Vec<Value> = parsed
        .as_array()
        .map(|list| list.iter().map(normalize_repository_item).collect())
        .unwrap_or_default();

    if !trimmed_search.is_empty() {
        let needle = trimmed_search.to_ascii_lowercase();
        items.retain(|item| {
            let full_path = item
                .get("full_path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            full_path.contains(&needle) || name.contains(&needle)
        });
        let start = ((clean_page - 1) as usize).saturating_mul(clean_per_page as usize);
        if start >= items.len() {
            items.clear();
        } else {
            let end = (start + clean_per_page as usize).min(items.len());
            items = items[start..end].to_vec();
        }
    }
    Ok(items)
}

pub async fn fetch_github_branches(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
    search: Option<&str>,
    page: u32,
    per_page: u32,
) -> Result<(Vec<Value>, Vec<Value>), (StatusCode, String)> {
    let default_branch = resolve_repository_default_branch(state, api_base_url, token, full_name)
        .await
        .unwrap_or_else(|_| "main".to_string());
    let url = format!("{}/repos/{full_name}/branches", api_base_url.trim_end_matches('/'));
    let response = github_request(&state.http_client, reqwest::Method::GET, &url, token)
        .query(&[
            ("page", &page.max(1).to_string()),
            ("per_page", &per_page.clamp(1, 100).to_string()),
        ])
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 获取分支列表失败：{error}")))?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err((StatusCode::FORBIDDEN, "GitHub 令牌无效或无权限读取目标仓库分支。".to_string()));
    }
    if status == StatusCode::NOT_FOUND {
        return Err((StatusCode::NOT_FOUND, format!("目标 GitHub 仓库不存在：{full_name}")));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&response.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("获取 GitHub 分支列表失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    let parsed: Value = response
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub 分支列表失败：{error}")))?;
    let needle = search.unwrap_or("").trim().to_ascii_lowercase();
    let mut items = Vec::new();
    let mut branches = Vec::new();
    for entry in parsed.as_array().cloned().unwrap_or_default() {
        let name = entry.get("name").and_then(Value::as_str).unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        if !needle.is_empty() && !name.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        let is_default = name == default_branch;
        let sha = entry
            .pointer("/commit/sha")
            .and_then(Value::as_str)
            .unwrap_or("");
        items.push(json!({
            "name": name,
            "is_default": is_default,
            "protected": entry.get("protected").and_then(Value::as_bool).unwrap_or(false),
            "commit_sha": sha,
        }));
        branches.push(json!({ "name": name, "is_default": is_default }));
    }
    items.sort_by_key(|item| {
        (
            !item.get("is_default").and_then(Value::as_bool).unwrap_or(false),
            item.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        )
    });
    branches.sort_by_key(|item| {
        (
            !item.get("is_default").and_then(Value::as_bool).unwrap_or(false),
            item.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        )
    });
    Ok((items, branches))
}

pub async fn test_token(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
    Json(payload): Json<TestTokenPayload>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_project_access(&state, &caller, project_id, ProjectRole::Maintainer).await
    {
        return error_response(status, message);
    }
    let stored = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let base_url = normalize_github_base_url(
        payload
            .base_url
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .or(Some(stored.base_url.as_str())),
    );
    let api_base_url = derive_github_api_base_url(
        &base_url,
        payload
            .api_base_url
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .or(Some(stored.api_base_url.as_str())),
    );
    let candidate_token = payload
        .access_token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.ends_with("***"))
        .map(str::to_string)
        .unwrap_or(stored.access_token);
    if candidate_token.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "请先填写 GitHub Access Token 再执行测试。");
    }

    let user_resp = match github_request(
        &state.http_client,
        reqwest::Method::GET,
        &format!("{}/user", api_base_url.trim_end_matches('/')),
        &candidate_token,
    )
    .send()
    .await
    {
        Ok(resp) => resp,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, format!("连接 GitHub 失败：{error}")),
    };
    if !user_resp.status().is_success() {
        let code = user_resp.status().as_u16();
        let detail = extract_github_error_detail(&user_resp.text().await.unwrap_or_default());
        return error_response(
            StatusCode::BAD_REQUEST,
            format!("GitHub 令牌验证失败（HTTP {code}）：{detail}"),
        );
    }
    let user_data: Value = user_resp.json().await.unwrap_or_else(|_| json!({}));
    let username = user_data
        .get("login")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let repos = match fetch_github_repositories(&state, &api_base_url, &candidate_token, "", 1, 100).await {
        Ok(list) => list,
        Err((status, message)) => return error_response(status, message),
    };
    Json(json!({
        "ok": true,
        "base_url": base_url,
        "api_base_url": api_base_url,
        "repository_count": repos.len(),
        "username": username
    }))
    .into_response()
}

pub async fn project_status(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await
    {
        return error_response(status, message);
    }
    let credentials = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    Json(json!({
        "project_id": project_id,
        "base_url": credentials.base_url,
        "api_base_url": credentials.api_base_url,
        "configured": credentials.configured,
        "has_access_token": credentials.has_access_token,
        "has_webhook_secret": credentials.has_webhook_secret
    }))
    .into_response()
}

pub async fn list_project_repositories(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
    Query(query): Query<RepoListQuery>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await
    {
        return error_response(status, message);
    }
    let credentials = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    if !credentials.has_access_token {
        return Json(json!({
            "project_id": project_id,
            "configured": false,
            "base_url": credentials.base_url,
            "items": [],
            "repositories": []
        }))
        .into_response();
    }
    match fetch_github_repositories(
        &state,
        &credentials.api_base_url,
        &credentials.access_token,
        query.search.as_deref().unwrap_or(""),
        query.page.unwrap_or(1),
        query.per_page.unwrap_or(50),
    )
    .await
    {
        Ok(items) => Json(json!({
            "project_id": project_id,
            "configured": true,
            "base_url": credentials.base_url,
            "items": items,
            "repositories": items
        }))
        .into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn list_repository_branches(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path((project_id, repository_id)): Path<(i64, i64)>,
    Query(query): Query<BranchListQuery>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await
    {
        return error_response(status, message);
    }
    let credentials = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let full_name = match resolve_repo_full_name(
        &state,
        &credentials.api_base_url,
        &credentials.access_token,
        &json!({ "repository_id": repository_id }),
        None,
    )
    .await
    {
        Ok(name) => name,
        Err((status, message)) => return error_response(status, message),
    };
    match fetch_github_branches(
        &state,
        &credentials.api_base_url,
        &credentials.access_token,
        &full_name,
        query.search.as_deref(),
        query.page.unwrap_or(1),
        query.per_page.unwrap_or(100),
    )
    .await
    {
        Ok((items, branches)) => Json(json!({ "items": items, "branches": branches })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn list_repository_commits(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path((project_id, repository_id)): Path<(i64, i64)>,
    Query(query): Query<CommitListQuery>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    if let Err((status, message)) =
        require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await
    {
        return error_response(status, message);
    }
    let credentials = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let full_name = match resolve_repo_full_name(
        &state,
        &credentials.api_base_url,
        &credentials.access_token,
        &json!({ "repository_id": repository_id }),
        None,
    )
    .await
    {
        Ok(name) => name,
        Err((status, message)) => return error_response(status, message),
    };
    let mut params = vec![
        ("page".to_string(), query.page.unwrap_or(1).max(1).to_string()),
        ("per_page".to_string(), query.per_page.unwrap_or(20).clamp(1, 100).to_string()),
    ];
    if let Some(sha) = query
        .sha
        .as_deref()
        .or(query.branch.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        params.push(("sha".to_string(), sha.to_string()));
    }
    let url = format!("{}/repos/{full_name}/commits", credentials.api_base_url.trim_end_matches('/'));
    let resp = match github_request(&state.http_client, reqwest::Method::GET, &url, &credentials.access_token)
        .query(&params)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, format!("连接 GitHub 获取提交记录失败：{error}")),
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return error_response(StatusCode::BAD_GATEWAY, format!("获取 GitHub 提交记录失败（HTTP {code}）：{detail}"));
    }
    let parsed: Value = resp.json().await.unwrap_or_else(|_| json!([]));
    let items: Vec<Value> = parsed
        .as_array()
        .map(|list| {
            list.iter()
                .map(|c| {
                    let sha = c.get("sha").and_then(Value::as_str).unwrap_or("");
                    let message = c.pointer("/commit/message").and_then(Value::as_str).unwrap_or("");
                    json!({
                        "id": sha,
                        "short_id": sha.chars().take(8).collect::<String>(),
                        "title": message.lines().next().unwrap_or("").trim(),
                        "message": message,
                        "author_name": c.pointer("/commit/author/name").and_then(Value::as_str).unwrap_or(""),
                        "author_email": c.pointer("/commit/author/email").and_then(Value::as_str).unwrap_or(""),
                        "committed_date": c.pointer("/commit/author/date").and_then(Value::as_str).unwrap_or(""),
                        "web_url": c.get("html_url").and_then(Value::as_str).unwrap_or("")
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Json(json!({ "items": items })).into_response()
}

pub async fn internal_call_service(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(service_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let method = body.get("method").and_then(Value::as_str).unwrap_or_default();
    let payload = body.get("payload").cloned().unwrap_or_else(|| json!({}));
    match (service_name.as_str(), method) {
        ("git_provider.github" | "github.repositories", "list_repositories" | "list_projects") => {
            let (base_url, api_base_url, token) =
                match resolve_github_credentials_with_context(&state, &payload, None).await {
                    Ok(triple) => triple,
                    Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
                };
            if token.is_empty() {
                return Json(json!({
                    "configured": false,
                    "label_zh": "GitHub",
                    "label_en": "GitHub",
                    "base_url": base_url,
                    "items": [],
                    "repositories": []
                }))
                .into_response();
            }
            let search = payload.get("search").and_then(Value::as_str).unwrap_or("");
            let page = payload.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let per_page = payload.get("per_page").and_then(Value::as_u64).unwrap_or(50) as u32;
            match fetch_github_repositories(&state, &api_base_url, &token, search, page, per_page).await {
                Ok(items) => Json(json!({
                    "configured": true,
                    "label_zh": "GitHub",
                    "label_en": "GitHub",
                    "base_url": base_url,
                    "items": items,
                    "repositories": items
                }))
                .into_response(),
                Err((status, detail)) => error_response(status, detail),
            }
        }
        ("git_provider.github" | "github.repositories", "list_branches") => {
            let (_, api_base_url, token) =
                match resolve_github_credentials_with_context(&state, &payload, None).await {
                    Ok(triple) => triple,
                    Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
                };
            if token.is_empty() {
                return error_response(StatusCode::BAD_REQUEST, "当前项目尚未配置 GitHub Access Token。");
            }
            let full_name = match resolve_repo_full_name(&state, &api_base_url, &token, &payload, None).await {
                Ok(name) => name,
                Err((status, detail)) => return error_response(status, detail),
            };
            let search = payload.get("search").and_then(Value::as_str);
            let page = payload.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let per_page = payload.get("per_page").and_then(Value::as_u64).unwrap_or(100) as u32;
            match fetch_github_branches(&state, &api_base_url, &token, &full_name, search, page, per_page).await {
                Ok((items, branches)) => Json(json!({
                    "provider": PLUGIN_ID,
                    "items": items,
                    "branches": branches
                }))
                .into_response(),
                Err((status, detail)) => error_response(status, detail),
            }
        }
        ("github.oauth", "resolve_env") => {
            let user_id = payload
                .get("user_id")
                .and_then(parse_i64_value)
                .or_else(|| caller_user_id_optional(&headers));
            let project_id = payload
                .get("project_id")
                .or_else(|| payload.get("project"))
                .and_then(parse_i64_value);
            let Some(user_id) = user_id else {
                return error_response(StatusCode::UNAUTHORIZED, "缺少用户上下文。");
            };
            match resolve_user_github_access_token(&state, user_id, project_id).await {
                Ok(token) => Json(json!({ "env": build_auth_environment_map(&token) })).into_response(),
                Err((status, detail)) => error_response(status, detail),
            }
        }
        _ => error_response(
            StatusCode::NOT_FOUND,
            format!("不支持的服务调用：{service_name}.{method}"),
        ),
    }
}
