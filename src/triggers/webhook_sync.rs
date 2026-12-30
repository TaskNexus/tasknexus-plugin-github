use axum::http::StatusCode;
use chrono::Utc;
use serde_json::{Value, json};

use crate::config::load_project_credentials;
use crate::crypto::decrypt_host_secret;
use crate::github_api::{
    extract_github_error_detail, github_request, parse_i64_value, resolve_repo_full_name,
};
use crate::triggers::normalize_trigger_key;
use crate::GitHubPluginState;

pub fn trigger_github_events(trigger_key: &str) -> Result<Vec<&'static str>, String> {
    let canonical = normalize_trigger_key(trigger_key)?;
    let events = match canonical {
        "push" => vec!["push"],
        "pull_request" => vec!["pull_request"],
        "tag_push" => vec!["push"],
        "workflow_run" => vec!["workflow_run"],
        "release" => vec!["release"],
        other => return Err(format!("不支持的 GitHub 触发器类型：{other}")),
    };
    Ok(events)
}

fn extract_project_id_from_trigger_body(body: &Value) -> Option<i64> {
    body.get("project_id")
        .or_else(|| body.get("project"))
        .or_else(|| body.pointer("/workflow/project_id"))
        .or_else(|| body.pointer("/trigger/project_id"))
        .and_then(parse_i64_value)
}

async fn resolve_trigger_webhook_secret(
    state: &GitHubPluginState,
    body: &Value,
) -> Result<String, (StatusCode, String)> {
    if let Some(plain) = body
        .get("secret")
        .or_else(|| body.pointer("/trigger/secret"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Ok(plain.to_string());
    }
    if let Some(encrypted) = body
        .get("secret_encrypted")
        .or_else(|| body.pointer("/trigger/secret_encrypted"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return decrypt_host_secret(&state.http_client, &state.host_url, encrypted)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error));
    }
    Ok(String::new())
}

async fn delete_repo_hook(
    http_client: &reqwest::Client,
    api_base_url: &str,
    access_token: &str,
    repo_full_name: &str,
    hook_id: i64,
) -> Result<(), (StatusCode, String)> {
    let url = format!(
        "{}/repos/{repo_full_name}/hooks/{hook_id}",
        api_base_url.trim_end_matches('/')
    );
    let response = github_request(http_client, reqwest::Method::DELETE, &url, access_token)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 删除 Webhook 失败：{error}")))?;
    let status = response.status();
    if status == StatusCode::OK || status == StatusCode::NO_CONTENT || status == StatusCode::NOT_FOUND {
        return Ok(());
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err((
            StatusCode::FORBIDDEN,
            "当前项目配置的 GitHub Access Token 缺少 admin:repo_hook 权限，无法删除远端 Webhook。"
                .to_string(),
        ));
    }
    let detail = extract_github_error_detail(&response.text().await.unwrap_or_default());
    Err((
        StatusCode::BAD_GATEWAY,
        format!("删除 GitHub Webhook 失败（HTTP {}）：{detail}", status.as_u16()),
    ))
}

pub async fn sync_github_repo_hook(
    state: &GitHubPluginState,
    trigger_key: &str,
    body: &Value,
) -> Result<Value, (StatusCode, String)> {
    let canonical = normalize_trigger_key(trigger_key).map_err(|e| (StatusCode::NOT_FOUND, e))?;
    let callback_url = body
        .get("callback_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if callback_url.is_empty()
        || (!callback_url.starts_with("http://") && !callback_url.starts_with("https://"))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "回调地址不是有效的 HTTP/HTTPS URL，请先在平台设置中配置站点地址或启用公网中继。"
                .to_string(),
        ));
    }
    let project_id = extract_project_id_from_trigger_body(body).ok_or_else(|| {
        (StatusCode::BAD_REQUEST, "自动同步 GitHub Webhook 需要工作流归属项目。".to_string())
    })?;
    let credentials = load_project_credentials(state, project_id)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    if credentials.access_token.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            "当前项目尚未配置 GitHub Access Token，请先在项目 GitHub 设置中配置带 admin:repo_hook 权限的 Token。"
                .to_string(),
        ));
    }

    let config = body
        .get("config")
        .or_else(|| body.pointer("/trigger/config"))
        .unwrap_or(&Value::Null);
    let repo_full_name = resolve_repo_full_name(
        state,
        &credentials.api_base_url,
        &credentials.access_token,
        config,
        None,
    )
    .await?;
    let repository_id = config.get("repository_id").and_then(parse_i64_value);
    let webhook_secret = resolve_trigger_webhook_secret(state, body).await?;
    let enable_ssl_verification = config
        .get("enable_ssl_verification")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let events = trigger_github_events(canonical).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let hook_payload = json!({
        "name": "web",
        "active": true,
        "events": events,
        "config": {
            "url": callback_url,
            "content_type": "json",
            "secret": webhook_secret,
            "insecure_ssl": if enable_ssl_verification { "0" } else { "1" }
        }
    });

    let previous_state = body
        .get("external_state")
        .or_else(|| body.pointer("/trigger/external_state"));
    let mut previous_hook_id = previous_state
        .and_then(|v| v.get("hook_id"))
        .and_then(parse_i64_value);
    let previous_repo_full_name = previous_state
        .and_then(|v| v.get("repository_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty());

    if let (Some(old_hook_id), Some(old_repo)) = (previous_hook_id, previous_repo_full_name)
        && old_repo != repo_full_name
    {
        let _ = delete_repo_hook(
            &state.http_client,
            &credentials.api_base_url,
            &credentials.access_token,
            old_repo,
            old_hook_id,
        )
        .await;
        previous_hook_id = None;
    }

    let api_base = credentials.api_base_url.trim_end_matches('/');
    let mut response = None;
    if let Some(hook_id) = previous_hook_id {
        let patch_resp = github_request(
            &state.http_client,
            reqwest::Method::PATCH,
            &format!("{api_base}/repos/{repo_full_name}/hooks/{hook_id}"),
            &credentials.access_token,
        )
        .json(&json!({
            "active": true,
            "events": events,
            "config": hook_payload["config"]
        }))
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 更新 Webhook 失败：{error}")))?;
        if patch_resp.status() != StatusCode::NOT_FOUND {
            response = Some(patch_resp);
        }
    }

    let upstream = match response {
        Some(existing) => existing,
        None => github_request(
            &state.http_client,
            reqwest::Method::POST,
            &format!("{api_base}/repos/{repo_full_name}/hooks"),
            &credentials.access_token,
        )
        .json(&hook_payload)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 注册 Webhook 失败：{error}")))?,
    };

    let status = upstream.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err((
            StatusCode::FORBIDDEN,
            "当前项目配置的 GitHub Access Token 缺少 admin:repo_hook 写权限，无法自动注册 Webhook。请在项目 GitHub 设置中更新令牌，或切换为「手动配置 Webhook」模式。"
                .to_string(),
        ));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&upstream.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("同步 GitHub Webhook 失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }

    let hook_data: Value = upstream
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub Webhook 响应失败：{error}")))?;
    Ok(json!({
        "hook_id": hook_data.get("id").cloned().unwrap_or(Value::Null),
        "repository_id": repository_id,
        "repository_path": repo_full_name,
        "callback_url": callback_url,
        "sync_status": "synced",
        "sync_error": "",
        "synced_at": Utc::now().to_rfc3339()
    }))
}

pub async fn cleanup_github_repo_hook(
    state: &GitHubPluginState,
    trigger_key: &str,
    body: &Value,
) -> Result<Value, (StatusCode, String)> {
    normalize_trigger_key(trigger_key).map_err(|e| (StatusCode::NOT_FOUND, e))?;
    let external_state = body
        .get("external_state")
        .or_else(|| body.pointer("/trigger/external_state"));
    let hook_id = external_state
        .and_then(|v| v.get("hook_id"))
        .and_then(parse_i64_value);
    let Some(hook_id) = hook_id else {
        return Ok(json!({ "ok": true, "deleted": false }));
    };

    let project_id = extract_project_id_from_trigger_body(body).ok_or_else(|| {
        (StatusCode::BAD_REQUEST, "清理 GitHub Webhook 需要工作流归属项目。".to_string())
    })?;
    let credentials = load_project_credentials(state, project_id)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    if credentials.access_token.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            "当前项目尚未配置 GitHub Access Token，无法删除远端 Webhook。".to_string(),
        ));
    }

    let repo_full_name = if let Some(path) = external_state
        .and_then(|v| v.get("repository_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        path.to_string()
    } else if let Some(state_val) = external_state {
        resolve_repo_full_name(
            state,
            &credentials.api_base_url,
            &credentials.access_token,
            state_val,
            None,
        )
        .await?
    } else {
        return Ok(json!({ "ok": true, "deleted": false }));
    };

    delete_repo_hook(
        &state.http_client,
        &credentials.api_base_url,
        &credentials.access_token,
        &repo_full_name,
        hook_id,
    )
    .await?;
    Ok(json!({ "ok": true, "deleted": true }))
}

pub async fn get_github_trigger_readiness(
    state: &GitHubPluginState,
    trigger_key: &str,
    project_id: Option<i64>,
) -> Result<Value, (StatusCode, String)> {
    normalize_trigger_key(trigger_key).map_err(|e| (StatusCode::NOT_FOUND, e))?;
    let credentials = match project_id {
        Some(identifier) => load_project_credentials(state, identifier)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?,
        None => crate::config::build_credentials_from_maps(&json!({}), &json!({})),
    };
    let has_token = credentials.has_access_token;
    Ok(json!({
        "ready": has_token,
        "has_access_token": has_token,
        "base_url": credentials.base_url,
        "message": if has_token {
            ""
        } else {
            "当前项目尚未配置 GitHub Access Token，请先前往项目 GitHub 插件设置完成配置。"
        }
    }))
}
