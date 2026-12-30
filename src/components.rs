use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{Map, Value, json};

use crate::github_api::{
    error_response, extract_github_error_detail, form_encode_component, github_request,
    resolve_github_credentials_with_context, resolve_repo_full_name,
    resolve_repository_default_branch,
};
use crate::GitHubPluginState;

fn collect_string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

async fn resolve_ref_to_commit_sha(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
    ref_name: &str,
) -> Result<String, (StatusCode, String)> {
    let trimmed = ref_name.trim();
    if trimmed.len() == 40 && trimmed.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Ok(trimmed.to_string());
    }
    let url = format!(
        "{}/repos/{full_name}/commits/{}",
        api_base_url.trim_end_matches('/'),
        form_encode_component(trimmed)
    );
    let resp = github_request(&state.http_client, reqwest::Method::GET, &url, token)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("查询 GitHub 引用提交失败：{error}")))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("无法解析目标分支或提交 '{trimmed}'（HTTP {code}）：{detail}"),
        ));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析提交响应失败：{error}")))?;
    let sha = body
        .get("sha")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if sha.is_empty() {
        return Err((StatusCode::BAD_GATEWAY, "GitHub 提交响应缺少 sha。".to_string()));
    }
    Ok(sha)
}

async fn execute_create_tag(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
    inputs: &Value,
) -> Result<Value, (StatusCode, String)> {
    let tag_name = inputs
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if tag_name.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "缺少 tag_name 参数。".to_string()));
    }
    let raw_ref = inputs
        .get("ref_name")
        .or_else(|| inputs.get("ref"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let target_ref = if raw_ref.is_empty() {
        resolve_repository_default_branch(state, api_base_url, token, full_name).await?
    } else {
        raw_ref.to_string()
    };
    let commit_sha = resolve_ref_to_commit_sha(state, api_base_url, token, full_name, &target_ref).await?;
    let message = inputs
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let base = api_base_url.trim_end_matches('/');

    let (target_sha, object_type) = if !message.is_empty() {
        let tag_resp = github_request(
            &state.http_client,
            reqwest::Method::POST,
            &format!("{base}/repos/{full_name}/git/tags"),
            token,
        )
        .json(&json!({
            "tag": tag_name,
            "message": message,
            "object": commit_sha,
            "type": "commit"
        }))
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("创建 GitHub 附注标签对象失败：{error}")))?;
        if !tag_resp.status().is_success() {
            let code = tag_resp.status().as_u16();
            let detail = extract_github_error_detail(&tag_resp.text().await.unwrap_or_default());
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("创建 GitHub 附注标签对象失败（HTTP {code}）：{detail}"),
            ));
        }
        let tag_obj: Value = tag_resp.json().await.unwrap_or_else(|_| json!({}));
        let sha = tag_obj
            .get("sha")
            .and_then(Value::as_str)
            .unwrap_or(&commit_sha)
            .to_string();
        (sha, "tag")
    } else {
        (commit_sha, "commit")
    };

    let git_ref = format!("refs/tags/{tag_name}");
    let ref_resp = github_request(
        &state.http_client,
        reqwest::Method::POST,
        &format!("{base}/repos/{full_name}/git/refs"),
        token,
    )
    .json(&json!({ "ref": git_ref, "sha": target_sha }))
    .send()
    .await
    .map_err(|error| (StatusCode::BAD_GATEWAY, format!("创建 GitHub 标签引用失败：{error}")))?;
    if !ref_resp.status().is_success() {
        let code = ref_resp.status().as_u16();
        let detail = extract_github_error_detail(&ref_resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("创建 GitHub 标签引用失败（HTTP {code}）：{detail}"),
        ));
    }
    let parsed: Value = ref_resp.json().await.unwrap_or_else(|_| json!({}));
    Ok(json!({
        "tag_name": tag_name,
        "ref": parsed.get("ref").and_then(Value::as_str).unwrap_or(&git_ref),
        "sha": parsed.pointer("/object/sha").and_then(Value::as_str).unwrap_or(&target_sha),
        "object_type": parsed.pointer("/object/type").and_then(Value::as_str).unwrap_or(object_type),
        "url": parsed.get("url").and_then(Value::as_str).unwrap_or("")
    }))
}

async fn execute_create_pull_request(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
    inputs: &Value,
) -> Result<Value, (StatusCode, String)> {
    let head = inputs
        .get("head")
        .or_else(|| inputs.get("source_branch"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if head.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "缺少 head（源分支）参数。".to_string()));
    }
    let title = inputs
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if title.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "缺少 title 参数。".to_string()));
    }
    let raw_base = inputs
        .get("base")
        .or_else(|| inputs.get("target_branch"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let base_branch = if raw_base.is_empty() {
        resolve_repository_default_branch(state, api_base_url, token, full_name).await?
    } else {
        raw_base.to_string()
    };

    let mut payload = Map::new();
    payload.insert("head".to_string(), json!(head));
    payload.insert("base".to_string(), json!(base_branch));
    payload.insert("title".to_string(), json!(title));
    if let Some(body_text) = inputs
        .get("body")
        .or_else(|| inputs.get("description"))
        .and_then(Value::as_str)
    {
        payload.insert("body".to_string(), json!(body_text));
    }
    if let Some(draft) = inputs.get("draft").and_then(Value::as_bool) {
        payload.insert("draft".to_string(), json!(draft));
    }
    if let Some(can_modify) = inputs.get("maintainer_can_modify").and_then(Value::as_bool) {
        payload.insert("maintainer_can_modify".to_string(), json!(can_modify));
    }

    let api_base = api_base_url.trim_end_matches('/');
    let resp = github_request(
        &state.http_client,
        reqwest::Method::POST,
        &format!("{api_base}/repos/{full_name}/pulls"),
        token,
    )
    .json(&Value::Object(payload))
    .send()
    .await
    .map_err(|error| (StatusCode::BAD_GATEWAY, format!("创建 GitHub PR 失败：{error}")))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("创建 GitHub PR 失败（HTTP {code}）：{detail}"),
        ));
    }
    let pr: Value = resp
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub PR 响应失败：{error}")))?;

    if let Some(pr_number) = pr.get("number").and_then(Value::as_i64) {
        let assignees = collect_string_list(inputs.get("assignees"));
        let labels = collect_string_list(inputs.get("labels"));
        if !assignees.is_empty() || !labels.is_empty() {
            let mut issue_patch = Map::new();
            if !assignees.is_empty() {
                issue_patch.insert("assignees".to_string(), json!(assignees));
            }
            if !labels.is_empty() {
                issue_patch.insert("labels".to_string(), json!(labels));
            }
            let _ = github_request(
                &state.http_client,
                reqwest::Method::PATCH,
                &format!("{api_base}/repos/{full_name}/issues/{pr_number}"),
                token,
            )
            .json(&Value::Object(issue_patch))
            .send()
            .await;
        }
        let reviewers = collect_string_list(inputs.get("reviewers"));
        if !reviewers.is_empty() {
            let _ = github_request(
                &state.http_client,
                reqwest::Method::POST,
                &format!("{api_base}/repos/{full_name}/pulls/{pr_number}/requested_reviewers"),
                token,
            )
            .json(&json!({ "reviewers": reviewers }))
            .send()
            .await;
        }
    }

    Ok(json!({
        "id": pr.get("id").cloned().unwrap_or(Value::Null),
        "number": pr.get("number").cloned().unwrap_or(Value::Null),
        "title": pr.get("title").and_then(Value::as_str).unwrap_or(""),
        "state": pr.get("state").and_then(Value::as_str).unwrap_or(""),
        "draft": pr.get("draft").and_then(Value::as_bool).unwrap_or(false),
        "html_url": pr.get("html_url").and_then(Value::as_str).unwrap_or("")
    }))
}

async fn execute_trigger_workflow(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
    inputs: &Value,
) -> Result<Value, (StatusCode, String)> {
    let workflow_id = inputs
        .get("workflow_id")
        .map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if workflow_id.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "缺少 workflow_id 参数。".to_string()));
    }
    let raw_ref = inputs
        .get("ref_name")
        .or_else(|| inputs.get("ref"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let target_ref = if raw_ref.is_empty() {
        resolve_repository_default_branch(state, api_base_url, token, full_name).await?
    } else {
        raw_ref.to_string()
    };

    let mut payload = Map::new();
    payload.insert("ref".to_string(), json!(target_ref));
    if let Some(wf_inputs) = inputs
        .get("workflow_inputs")
        .or_else(|| inputs.get("inputs"))
        .filter(|v| v.is_object())
    {
        payload.insert("inputs".to_string(), wf_inputs.clone());
    }
    let url = format!(
        "{}/repos/{full_name}/actions/workflows/{}/dispatches",
        api_base_url.trim_end_matches('/'),
        form_encode_component(&workflow_id)
    );
    let resp = github_request(&state.http_client, reqwest::Method::POST, &url, token)
        .json(&Value::Object(payload))
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("触发 GitHub Actions 失败：{error}")))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("触发 GitHub Actions 失败（HTTP {code}）：{detail}"),
        ));
    }
    Ok(json!({
        "ok": true,
        "repo_full_name": full_name,
        "workflow_id": workflow_id,
        "ref": target_ref
    }))
}

async fn execute_create_release(
    state: &GitHubPluginState,
    api_base_url: &str,
    token: &str,
    full_name: &str,
    inputs: &Value,
) -> Result<Value, (StatusCode, String)> {
    let tag_name = inputs
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if tag_name.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "缺少 tag_name 参数。".to_string()));
    }
    let mut payload = Map::new();
    payload.insert("tag_name".to_string(), json!(tag_name));
    if let Some(commitish) = inputs
        .get("target_commitish")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        payload.insert("target_commitish".to_string(), json!(commitish));
    }
    let name = inputs
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(tag_name);
    payload.insert("name".to_string(), json!(name));
    if let Some(body_text) = inputs.get("body").and_then(Value::as_str) {
        payload.insert("body".to_string(), json!(body_text));
    }
    for flag in ["draft", "prerelease", "generate_release_notes"] {
        if let Some(value) = inputs.get(flag).and_then(Value::as_bool) {
            payload.insert(flag.to_string(), json!(value));
        }
    }
    let url = format!("{}/repos/{full_name}/releases", api_base_url.trim_end_matches('/'));
    let resp = github_request(&state.http_client, reqwest::Method::POST, &url, token)
        .json(&Value::Object(payload))
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("创建 GitHub Release 失败：{error}")))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("创建 GitHub Release 失败（HTTP {code}）：{detail}"),
        ));
    }
    let parsed: Value = resp
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub Release 响应失败：{error}")))?;
    Ok(json!({
        "id": parsed.get("id").cloned().unwrap_or(Value::Null),
        "tag_name": parsed.get("tag_name").and_then(Value::as_str).unwrap_or(tag_name),
        "name": parsed.get("name").and_then(Value::as_str).unwrap_or(name),
        "draft": parsed.get("draft").and_then(Value::as_bool).unwrap_or(false),
        "prerelease": parsed.get("prerelease").and_then(Value::as_bool).unwrap_or(false),
        "html_url": parsed.get("html_url").and_then(Value::as_str).unwrap_or(""),
        "upload_url": parsed.get("upload_url").and_then(Value::as_str).unwrap_or("")
    }))
}

pub async fn internal_execute_component(
    State(state): State<Arc<GitHubPluginState>>,
    Path(component_code): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let inputs = body.get("inputs").cloned().unwrap_or_else(|| json!({}));
    let context = body.get("context");
    let (_, api_base_url, token) =
        match resolve_github_credentials_with_context(&state, &inputs, context).await {
            Ok(triple) => triple,
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        };
    if token.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "缺少 GitHub Access Token，请在组件参数或项目 GitHub 插件配置中设置。",
        );
    }
    let full_name = match resolve_repo_full_name(&state, &api_base_url, &token, &inputs, context).await {
        Ok(name) => name,
        Err((status, message)) => return error_response(status, message),
    };
    let result = match component_code.as_str() {
        "github_create_tag" => execute_create_tag(&state, &api_base_url, &token, &full_name, &inputs).await,
        "github_create_pull_request" => {
            execute_create_pull_request(&state, &api_base_url, &token, &full_name, &inputs).await
        }
        "github_trigger_workflow" => {
            execute_trigger_workflow(&state, &api_base_url, &token, &full_name, &inputs).await
        }
        "github_create_release" => {
            execute_create_release(&state, &api_base_url, &token, &full_name, &inputs).await
        }
        other => Err((StatusCode::NOT_FOUND, format!("未知 GitHub 组件：{other}"))),
    };
    match result {
        Ok(value) => Json(value).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}
