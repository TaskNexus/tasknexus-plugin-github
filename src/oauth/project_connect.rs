use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::config::{GitHubAuthMode, PLUGIN_ID, load_project_credentials};
use crate::crypto::{create_signed_oauth_state_with_purpose, encrypt_host_secret};
use crate::github_api::{
    error_response, extract_github_error_detail, form_encode_component, github_request,
    require_authenticated_caller, require_project_access,
};
use crate::oauth::{STATE_TTL_SECONDS, UNCONFIGURED_OAUTH_MESSAGE, compute_expires_at};
use crate::{CallerContext, GitHubPluginState, ProjectRole};

pub const OAUTH_PURPOSE_PROJECT_CONNECT: &str = "project_connect";

pub async fn get_project_authorize_url(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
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
    let credentials = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let mut missing = Vec::new();
    if credentials.client_id.is_empty() {
        missing.push("Client ID");
    }
    if credentials.client_secret.is_empty() {
        missing.push("Client Secret");
    }
    if credentials.redirect_uri.is_empty() {
        missing.push("Redirect URI");
    }
    if !missing.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            format!(
                "请先保存完整的 GitHub OAuth App 配置（缺少：{}），再发起项目授权。",
                missing.join(", ")
            ),
        );
    }
    let state_token = match create_signed_oauth_state_with_purpose(
        &state.oauth_state_secret,
        caller.user_id,
        project_id,
        STATE_TTL_SECONDS,
        OAUTH_PURPOSE_PROJECT_CONNECT,
    ) {
        Ok(token) => token,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let mut authorize_url = format!(
        "{}/login/oauth/authorize?client_id={}&redirect_uri={}&state={}",
        credentials.base_url,
        form_encode_component(&credentials.client_id),
        form_encode_component(&credentials.redirect_uri),
        form_encode_component(&state_token)
    );
    if credentials.auth_mode == GitHubAuthMode::OAuthApp && !credentials.scopes.is_empty() {
        authorize_url.push_str(&format!("&scope={}", form_encode_component(&credentials.scopes)));
    }
    Json(json!({
        "authorize_url": authorize_url,
        "state": state_token,
        "project_id": project_id,
        "purpose": OAUTH_PURPOSE_PROJECT_CONNECT
    }))
    .into_response()
}

pub async fn exchange_and_connect_project_oauth(
    state: &GitHubPluginState,
    caller: &CallerContext,
    project_id: i64,
    code: &str,
) -> Result<Value, (StatusCode, String)> {
    let (project_id, project_name) =
        require_project_access(state, caller, project_id, ProjectRole::Maintainer).await?;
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
            format!("GitHub OAuth 换取令牌失败（HTTP {status}）：{detail}"),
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
    let user_info: Value = user_resp.json().await.unwrap_or_else(|_| json!({}));
    let username = user_info.get("login").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let avatar_url = user_info.get("avatar_url").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let web_url = user_info.get("html_url").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let connected_at = Utc::now().to_rfc3339();
    let expires_at = compute_expires_at(&token_data);
    let refresh_token = token_data
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    if let Some(pool) = &state.pool {
        let encrypted_access = encrypt_host_secret(&state.http_client, &state.host_url, access_token)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
        let encrypted_refresh = if !refresh_token.is_empty() {
            encrypt_host_secret(&state.http_client, &state.host_url, refresh_token)
                .await
                .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?
        } else {
            String::new()
        };
        let row = sqlx::query(
            "SELECT config, secrets FROM public.projects_projectpluginconfig
             WHERE project_id = $1 AND plugin_id = $2 LIMIT 1",
        )
        .bind(project_id)
        .bind(PLUGIN_ID)
        .fetch_optional(pool)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("查询项目 GitHub 配置失败：{error}")))?;
        let (mut cfg_map, mut sec_map) = match row {
            Some(record) => {
                let c: Value = record.try_get("config").unwrap_or_else(|_| json!({}));
                let s: Value = record.try_get("secrets").unwrap_or_else(|_| json!({}));
                (
                    c.as_object().cloned().unwrap_or_default(),
                    s.as_object().cloned().unwrap_or_default(),
                )
            }
            None => (Map::new(), Map::new()),
        };
        cfg_map.insert("auth_mode".to_string(), json!("oauth_app"));
        cfg_map.insert("project_oauth_username".to_string(), json!(username));
        cfg_map.insert("project_oauth_avatar_url".to_string(), json!(avatar_url));
        cfg_map.insert("project_oauth_web_url".to_string(), json!(web_url));
        cfg_map.insert("project_oauth_connected_at".to_string(), json!(connected_at));
        cfg_map.insert("project_oauth_expires_at".to_string(), json!(expires_at));
        sec_map.insert("project_oauth_token_encrypted".to_string(), json!(encrypted_access));
        if !encrypted_refresh.is_empty() {
            sec_map.insert(
                "project_oauth_refresh_token_encrypted".to_string(),
                json!(encrypted_refresh),
            );
        }
        let next_cfg = Value::Object(cfg_map);
        let next_sec = Value::Object(sec_map);
        let updated = sqlx::query(
            "UPDATE public.projects_projectpluginconfig
             SET config = $1, secrets = $2, updated_at = NOW()
             WHERE project_id = $3 AND plugin_id = $4",
        )
        .bind(&next_cfg)
        .bind(&next_sec)
        .bind(project_id)
        .bind(PLUGIN_ID)
        .execute(pool)
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("保存项目 GitHub 授权失败：{error}")))?;
        if updated.rows_affected() == 0 {
            sqlx::query(
                "INSERT INTO public.projects_projectpluginconfig
                 (project_id, plugin_id, config, secrets, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, NOW(), NOW())",
            )
            .bind(project_id)
            .bind(PLUGIN_ID)
            .bind(&next_cfg)
            .bind(&next_sec)
            .execute(pool)
            .await
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("写入项目 GitHub 授权失败：{error}")))?;
        }
    } else {
        let mut entry = state
            .project_configs
            .entry(project_id)
            .or_insert_with(|| (json!({}), json!({})));
        if let Some(cfg_map) = entry.0.as_object_mut() {
            cfg_map.insert("auth_mode".to_string(), json!("oauth_app"));
            cfg_map.insert("project_oauth_username".to_string(), json!(username));
            cfg_map.insert("project_oauth_avatar_url".to_string(), json!(avatar_url));
            cfg_map.insert("project_oauth_web_url".to_string(), json!(web_url));
            cfg_map.insert("project_oauth_connected_at".to_string(), json!(connected_at));
            cfg_map.insert("project_oauth_expires_at".to_string(), json!(expires_at));
        }
        if let Some(sec_map) = entry.1.as_object_mut() {
            sec_map.insert("project_oauth_token".to_string(), json!(access_token));
            if !refresh_token.is_empty() {
                sec_map.insert("project_oauth_refresh_token".to_string(), json!(refresh_token));
            }
        }
    }

    Ok(json!({
        "purpose": OAUTH_PURPOSE_PROJECT_CONNECT,
        "project_id": project_id,
        "project_name": project_name,
        "connected": true,
        "username": username,
        "avatar_url": avatar_url,
        "web_url": web_url,
        "connected_at": connected_at
    }))
}

pub async fn disconnect_project_oauth(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Path(project_id): Path<i64>,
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

    if let Some(pool) = &state.pool {
        let row = match sqlx::query(
            "SELECT config, secrets FROM public.projects_projectpluginconfig
             WHERE project_id = $1 AND plugin_id = $2 LIMIT 1",
        )
        .bind(project_id)
        .bind(PLUGIN_ID)
        .fetch_optional(pool)
        .await
        {
            Ok(found) => found,
            Err(error) => {
                return error_response(StatusCode::INTERNAL_SERVER_ERROR, format!("查询项目配置失败：{error}"));
            }
        };
        if let Some(record) = row {
            let mut cfg_map = record
                .try_get::<Value, _>("config")
                .unwrap_or_else(|_| json!({}))
                .as_object()
                .cloned()
                .unwrap_or_default();
            let mut sec_map = record
                .try_get::<Value, _>("secrets")
                .unwrap_or_else(|_| json!({}))
                .as_object()
                .cloned()
                .unwrap_or_default();
            for key in [
                "project_oauth_username",
                "project_oauth_avatar_url",
                "project_oauth_web_url",
                "project_oauth_connected_at",
                "project_oauth_expires_at",
            ] {
                cfg_map.insert(key.to_string(), json!(""));
            }
            sec_map.remove("project_oauth_token_encrypted");
            sec_map.remove("project_oauth_refresh_token_encrypted");
            if let Err(error) = sqlx::query(
                "UPDATE public.projects_projectpluginconfig
                 SET config = $1, secrets = $2, updated_at = NOW()
                 WHERE project_id = $3 AND plugin_id = $4",
            )
            .bind(Value::Object(cfg_map))
            .bind(Value::Object(sec_map))
            .bind(project_id)
            .bind(PLUGIN_ID)
            .execute(pool)
            .await
            {
                return error_response(StatusCode::INTERNAL_SERVER_ERROR, format!("断开项目授权失败：{error}"));
            }
        }
    } else if let Some(mut entry) = state.project_configs.get_mut(&project_id) {
        if let Some(cfg_map) = entry.0.as_object_mut() {
            for key in [
                "project_oauth_username",
                "project_oauth_avatar_url",
                "project_oauth_web_url",
                "project_oauth_connected_at",
                "project_oauth_expires_at",
            ] {
                cfg_map.insert(key.to_string(), json!(""));
            }
        }
        if let Some(sec_map) = entry.1.as_object_mut() {
            sec_map.remove("project_oauth_token");
            sec_map.remove("project_oauth_token_encrypted");
            sec_map.remove("project_oauth_refresh_token");
            sec_map.remove("project_oauth_refresh_token_encrypted");
        }
    }

    Json(json!({ "ok": true, "project_id": project_id, "message": "已断开项目 GitHub OAuth 授权。" }))
        .into_response()
}
