use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{Value, json};

use crate::github_api::{
    error_response, extract_github_error_detail, extract_project_id_with_context,
    form_encode_component, github_request, require_authenticated_caller, require_project_access,
    resolve_github_credentials_with_context, resolve_repo_full_name,
};
use crate::repositories::fetch_github_branches;
use crate::{GitHubPluginState, ProjectRole};

pub async fn internal_call_mcp(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(tool_name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let context = body.get("context");
    if let Some(project_id) = extract_project_id_with_context(&arguments, context)
        && let Err((status, message)) =
            require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await
    {
        return error_response(status, message);
    }
    let (_, api_base_url, token, _) =
        match resolve_github_credentials_with_context(&state, &arguments, context).await {
            Ok(quad) => quad,
            Err((status, error)) => return error_response(status, error),
        };
    if token.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "缺少 GitHub 应用授权凭据，请在项目 GitHub 插件设置中完成 OAuth App 授权或 GitHub App 配置。",
        );
    }
    let full_name = match resolve_repo_full_name(&state, &api_base_url, &token, &arguments, context).await {
        Ok(name) => name,
        Err((status, message)) => return error_response(status, message),
    };
    let base = api_base_url.trim_end_matches('/');

    match tool_name.as_str() {
        "github_list_branches" => {
            let search = arguments.get("search").and_then(Value::as_str);
            let page = arguments.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let per_page = arguments.get("per_page").and_then(Value::as_u64).unwrap_or(50) as u32;
            match fetch_github_branches(&state, &api_base_url, &token, &full_name, search, page, per_page).await {
                Ok((items, _)) => Json(json!({ "repo_full_name": full_name, "items": items })).into_response(),
                Err((status, message)) => error_response(status, message),
            }
        }
        "github_get_commit" => {
            let commit_sha = arguments
                .get("commit_sha")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if commit_sha.is_empty() {
                return error_response(StatusCode::BAD_REQUEST, "缺少 commit_sha 参数。");
            }
            let url = format!(
                "{base}/repos/{full_name}/commits/{}",
                form_encode_component(commit_sha)
            );
            let resp = match github_request(&state.http_client, reqwest::Method::GET, &url, &token)
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(error) => return error_response(StatusCode::BAD_GATEWAY, format!("连接 GitHub 失败：{error}")),
            };
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
                return error_response(
                    StatusCode::BAD_GATEWAY,
                    format!("查询 GitHub 提交失败（HTTP {code}）：{detail}"),
                );
            }
            let parsed: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            Json(parsed).into_response()
        }
        "github_list_pull_requests" => {
            let state_filter = arguments
                .get("state")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("open");
            let page = arguments.get("page").and_then(Value::as_u64).unwrap_or(1).max(1);
            let per_page = arguments
                .get("per_page")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .clamp(1, 100);
            let mut params = vec![
                ("state".to_string(), state_filter.to_string()),
                ("page".to_string(), page.to_string()),
                ("per_page".to_string(), per_page.to_string()),
            ];
            for key in ["head", "base"] {
                if let Some(value) = arguments
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    params.push((key.to_string(), value.to_string()));
                }
            }
            let url = format!("{base}/repos/{full_name}/pulls");
            let resp = match github_request(&state.http_client, reqwest::Method::GET, &url, &token)
                .query(&params)
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(error) => return error_response(StatusCode::BAD_GATEWAY, format!("连接 GitHub 失败：{error}")),
            };
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
                return error_response(
                    StatusCode::BAD_GATEWAY,
                    format!("查询 GitHub PR 列表失败（HTTP {code}）：{detail}"),
                );
            }
            let parsed: Value = resp.json().await.unwrap_or_else(|_| json!([]));
            let items: Vec<Value> = parsed
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|pr| {
                            json!({
                                "id": pr.get("id").cloned().unwrap_or(Value::Null),
                                "number": pr.get("number").cloned().unwrap_or(Value::Null),
                                "title": pr.get("title").and_then(Value::as_str).unwrap_or(""),
                                "state": pr.get("state").and_then(Value::as_str).unwrap_or(""),
                                "draft": pr.get("draft").and_then(Value::as_bool).unwrap_or(false),
                                "head": pr.pointer("/head/ref").and_then(Value::as_str).unwrap_or(""),
                                "base": pr.pointer("/base/ref").and_then(Value::as_str).unwrap_or(""),
                                "author": pr.pointer("/user/login").and_then(Value::as_str).unwrap_or(""),
                                "html_url": pr.get("html_url").and_then(Value::as_str).unwrap_or(""),
                                "updated_at": pr.get("updated_at").and_then(Value::as_str).unwrap_or("")
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Json(json!({ "repo_full_name": full_name, "items": items })).into_response()
        }
        "github_list_releases" => {
            let page = arguments.get("page").and_then(Value::as_u64).unwrap_or(1).max(1);
            let per_page = arguments
                .get("per_page")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 100);
            let url = format!("{base}/repos/{full_name}/releases");
            let resp = match github_request(&state.http_client, reqwest::Method::GET, &url, &token)
                .query(&[("page", &page.to_string()), ("per_page", &per_page.to_string())])
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(error) => return error_response(StatusCode::BAD_GATEWAY, format!("连接 GitHub 失败：{error}")),
            };
            if !resp.status().is_success() {
                let code = resp.status().as_u16();
                let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
                return error_response(
                    StatusCode::BAD_GATEWAY,
                    format!("查询 GitHub Release 列表失败（HTTP {code}）：{detail}"),
                );
            }
            let parsed: Value = resp.json().await.unwrap_or_else(|_| json!([]));
            let items: Vec<Value> = parsed
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|rel| {
                            json!({
                                "id": rel.get("id").cloned().unwrap_or(Value::Null),
                                "tag_name": rel.get("tag_name").and_then(Value::as_str).unwrap_or(""),
                                "name": rel.get("name").and_then(Value::as_str).unwrap_or(""),
                                "draft": rel.get("draft").and_then(Value::as_bool).unwrap_or(false),
                                "prerelease": rel.get("prerelease").and_then(Value::as_bool).unwrap_or(false),
                                "html_url": rel.get("html_url").and_then(Value::as_str).unwrap_or(""),
                                "published_at": rel.get("published_at").and_then(Value::as_str).unwrap_or("")
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Json(json!({ "repo_full_name": full_name, "items": items })).into_response()
        }
        other => error_response(StatusCode::NOT_FOUND, format!("未知 GitHub MCP 工具：{other}")),
    }
}
