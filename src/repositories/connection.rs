use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{
    GitHubAuthMode, derive_github_api_base_url, load_project_credentials, normalize_github_base_url,
};
use crate::github_api::{
    GitHubAuthKind, error_response, extract_github_error_detail, github_request,
    require_authenticated_caller, require_project_access,
};
use crate::github_app::{
    fetch_app_info, get_installation_access_token, list_app_installations, normalize_pem_key,
};
use crate::repositories::fetch_github_repositories;
use crate::{GitHubPluginState, ProjectRole};

#[derive(Deserialize)]
pub struct TestConnectionPayload {
    #[serde(default)]
    pub auth_mode: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_base_url: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub installation_id: Option<String>,
    #[serde(default)]
    pub app_private_key: Option<String>,
}

#[derive(Deserialize)]
pub struct ListInstallationsPayload {
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_base_url: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub app_private_key: Option<String>,
}

pub async fn list_app_installations_handler(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
    Json(payload): Json<ListInstallationsPayload>,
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
    let app_id = payload
        .app_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or(stored.app_id);
    let private_key = payload
        .app_private_key
        .as_deref()
        .map(normalize_pem_key)
        .filter(|v| !v.is_empty() && !v.ends_with("***"))
        .unwrap_or(stored.app_private_key);

    match list_app_installations(&state.http_client, &api_base_url, &app_id, &private_key).await {
        Ok(items) => Json(json!({ "items": items })).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn test_connection(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
    Json(payload): Json<TestConnectionPayload>,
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
    let auth_mode = match payload.auth_mode.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(raw) => match GitHubAuthMode::parse(Some(raw)) {
            Ok(parsed) => parsed,
            Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
        },
        None => stored.auth_mode,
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

    match auth_mode {
        GitHubAuthMode::GitHubApp => {
            let app_id = payload
                .app_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .unwrap_or(stored.app_id);
            let installation_id = payload
                .installation_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .unwrap_or(stored.installation_id);
            let private_key = payload
                .app_private_key
                .as_deref()
                .map(normalize_pem_key)
                .filter(|v| !v.is_empty() && !v.ends_with("***"))
                .unwrap_or(stored.app_private_key);

            let app_info =
                match fetch_app_info(&state.http_client, &api_base_url, &app_id, &private_key).await {
                    Ok(info) => info,
                    Err((status, message)) => return error_response(status, message),
                };
            let app_name = app_info
                .get("name")
                .or_else(|| app_info.get("slug"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let inst_token = match get_installation_access_token(
                &state,
                &api_base_url,
                &app_id,
                &installation_id,
                &private_key,
            )
            .await
            {
                Ok(token) => token,
                Err((status, message)) => return error_response(status, message),
            };
            let repos = match fetch_github_repositories(
                &state,
                &api_base_url,
                &inst_token,
                GitHubAuthKind::AppInstallationToken,
                "",
                1,
                100,
            )
            .await
            {
                Ok(list) => list,
                Err((status, message)) => return error_response(status, message),
            };
            Json(json!({
                "ok": true,
                "auth_mode": auth_mode.as_str(),
                "base_url": base_url,
                "api_base_url": api_base_url,
                "app_name": app_name,
                "installation_id": installation_id,
                "repository_count": repos.len()
            }))
            .into_response()
        }
        GitHubAuthMode::OAuthApp => {
            if stored.project_oauth_token.is_empty() {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "当前项目尚未通过 GitHub OAuth App 授权连接，请先点击「授权连接 GitHub」。",
                );
            }
            let user_resp = match github_request(
                &state.http_client,
                reqwest::Method::GET,
                &format!("{}/user", api_base_url.trim_end_matches('/')),
                &stored.project_oauth_token,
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
                    format!("项目 OAuth 授权令牌已失效，请重新授权（HTTP {code}）：{detail}"),
                );
            }
            let user_data: Value = user_resp.json().await.unwrap_or_else(|_| json!({}));
            let username = user_data.get("login").and_then(Value::as_str).unwrap_or("").to_string();
            let repos = match fetch_github_repositories(
                &state,
                &api_base_url,
                &stored.project_oauth_token,
                GitHubAuthKind::OAuthUserToken,
                "",
                1,
                100,
            )
            .await
            {
                Ok(list) => list,
                Err((status, message)) => return error_response(status, message),
            };
            Json(json!({
                "ok": true,
                "auth_mode": auth_mode.as_str(),
                "base_url": base_url,
                "api_base_url": api_base_url,
                "username": username,
                "repository_count": repos.len()
            }))
            .into_response()
        }
    }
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
        "auth_mode": credentials.auth_mode.as_str(),
        "base_url": credentials.base_url,
        "api_base_url": credentials.api_base_url,
        "configured": credentials.configured,
        "github_app_configured": credentials.github_app_configured,
        "has_project_oauth_token": credentials.has_project_oauth_token,
        "project_auth_ready": credentials.is_project_auth_ready(),
        "project_oauth_username": credentials.project_oauth_username,
        "has_webhook_secret": credentials.has_webhook_secret
    }))
    .into_response()
}
