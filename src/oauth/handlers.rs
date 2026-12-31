use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::Row;

use crate::config::{GitHubAuthMode, PLUGIN_ID, load_project_credentials};
use crate::crypto::create_signed_oauth_state;
use crate::github_api::{
    caller_user_id_optional, error_response, form_encode_component, list_accessible_projects,
    parse_i64_value, percent_decode_header_value, require_authenticated_caller,
    require_project_access,
};
use crate::oauth::{
    BindPayload, OAUTH_PURPOSE_PROJECT_CONNECT, OAuthCallbackQuery, ProjectQuery,
    STATE_TTL_SECONDS, UNBOUND_ACCOUNT_MESSAGE, UNCONFIGURED_OAUTH_MESSAGE, UnbindPayload,
    build_auth_environment_map, consume_oauth_state_token, exchange_and_bind_github_account,
    exchange_and_connect_project_oauth, load_user_identity, parse_project_id_from_scope,
    project_identity_scope, resolve_user_github_access_token, serialize_github_binding,
};
use crate::{CallerContext, GitHubPluginState, IdentityRow, ProjectRole};

pub async fn internal_third_party_status(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user_id = body
        .get("user_id")
        .and_then(parse_i64_value)
        .or_else(|| caller_user_id_optional(&headers));
    let project_id = body
        .get("project_id")
        .or_else(|| body.get("project"))
        .and_then(parse_i64_value);
    let configured = match project_id {
        Some(identifier) => match load_project_credentials(&state, identifier).await {
            Ok(credentials) => credentials.configured,
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        },
        None => true,
    };
    let bound = match user_id {
        Some(identifier) => match load_user_identity(&state, identifier, project_id).await {
            Ok(found) => found.is_some(),
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        },
        None => false,
    };
    Json(json!({
        "provider": PLUGIN_ID,
        "configured": configured,
        "bound": bound,
        "unconfigured_message": UNCONFIGURED_OAUTH_MESSAGE,
        "unbound_message": UNBOUND_ACCOUNT_MESSAGE
    }))
    .into_response()
}

pub async fn internal_third_party_resolve_env(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(provider) = body.get("provider").and_then(Value::as_str).map(str::trim)
        && !provider.is_empty()
        && provider != PLUGIN_ID
    {
        return error_response(StatusCode::BAD_REQUEST, format!("不支持的第三方账号提供方：{provider}"));
    }
    let user_id = body
        .get("user_id")
        .and_then(parse_i64_value)
        .or_else(|| caller_user_id_optional(&headers));
    let project_id = body
        .get("project_id")
        .or_else(|| body.get("project"))
        .and_then(parse_i64_value);
    let configured = match project_id {
        Some(identifier) => match load_project_credentials(&state, identifier).await {
            Ok(credentials) => credentials.configured,
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        },
        None => true,
    };
    if !configured {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "provider": PLUGIN_ID,
                "configured": false,
                "bound": false,
                "error": UNCONFIGURED_OAUTH_MESSAGE,
                "detail": UNCONFIGURED_OAUTH_MESSAGE
            })),
        )
            .into_response();
    }
    let Some(user_id) = user_id else {
        let message = "当前工作流需要 GitHub 账号授权，请先登录并绑定 GitHub 账号。";
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "provider": PLUGIN_ID,
                "configured": configured,
                "bound": false,
                "error": message,
                "detail": message
            })),
        )
            .into_response();
    };
    if body.get("check_only").and_then(Value::as_bool).unwrap_or(false) {
        let bound = match load_user_identity(&state, user_id, project_id).await {
            Ok(found) => found.is_some(),
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        };
        if !bound {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "provider": PLUGIN_ID,
                    "configured": true,
                    "bound": false,
                    "error": UNBOUND_ACCOUNT_MESSAGE,
                    "detail": UNBOUND_ACCOUNT_MESSAGE
                })),
            )
                .into_response();
        }
        return Json(json!({ "provider": PLUGIN_ID, "configured": true, "bound": true })).into_response();
    }

    match resolve_user_github_access_token(&state, user_id, project_id).await {
        Ok(token_info) => Json(json!({
            "provider": PLUGIN_ID,
            "configured": true,
            "bound": true,
            "env": build_auth_environment_map(&token_info)
        }))
        .into_response(),
        Err((StatusCode::NOT_FOUND, _)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "provider": PLUGIN_ID,
                "configured": true,
                "bound": false,
                "error": UNBOUND_ACCOUNT_MESSAGE,
                "detail": UNBOUND_ACCOUNT_MESSAGE
            })),
        )
            .into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn list_accounts(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    if let Some(pool) = &state.pool {
        let projects = match list_accessible_projects(pool, &caller).await {
            Ok(list) => list,
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        };
        if projects.is_empty() {
            return Json(json!({ "items": [] })).into_response();
        }
        let rows = match sqlx::query(
            "SELECT id::bigint AS id, scope, display_name, avatar_url, extra, updated_at
             FROM public.users_externaluseridentity
             WHERE user_id = $1 AND provider = $2",
        )
        .bind(caller.user_id)
        .bind(PLUGIN_ID)
        .fetch_all(pool)
        .await
        {
            Ok(rows) => rows,
            Err(error) => {
                return error_response(StatusCode::INTERNAL_SERVER_ERROR, format!("查询 GitHub 账号列表失败：{error}"));
            }
        };
        let mut by_project: HashMap<i64, IdentityRow> = HashMap::new();
        for row in rows {
            let scope: String = row.try_get("scope").unwrap_or_default();
            if let Some(pid) = parse_project_id_from_scope(&scope) {
                by_project.insert(
                    pid,
                    IdentityRow {
                        id: row.try_get("id").ok(),
                        scope,
                        display_name: row.try_get("display_name").unwrap_or_default(),
                        avatar_url: row.try_get("avatar_url").unwrap_or_default(),
                        extra: row.try_get("extra").unwrap_or_else(|_| json!({})),
                        updated_at: row.try_get::<DateTime<Utc>, _>("updated_at").unwrap_or_else(|_| Utc::now()),
                    },
                );
            }
        }
        let mut items = Vec::new();
        for (pid, pname) in projects {
            let credentials = match load_project_credentials(&state, pid).await {
                Ok(loaded) => loaded,
                Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
            };
            let identity = by_project.get(&pid);
            if !credentials.configured && identity.is_none() {
                continue;
            }
            items.push(serialize_github_binding(identity, Some((pid, &pname)), credentials.configured, &credentials.base_url));
        }
        return Json(json!({ "items": items })).into_response();
    }

    let mut items = Vec::new();
    for entry in state.identities.iter() {
        let (uid, pid) = *entry.key();
        if uid != caller.user_id {
            continue;
        }
        let credentials = match load_project_credentials(&state, pid).await {
            Ok(loaded) => loaded,
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        };
        items.push(serialize_github_binding(
            Some(entry.value()),
            Some((pid, &format!("Project #{pid}"))),
            credentials.configured,
            &credentials.base_url,
        ));
    }
    Json(json!({ "items": items })).into_response()
}

pub async fn get_login_url(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Query(query): Query<ProjectQuery>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    let Ok(project_id) = query.project_id.unwrap_or_default().trim().parse::<i64>() else {
        return error_response(StatusCode::BAD_REQUEST, "请指定有效的项目 ID。");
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
            format!("当前项目的 GitHub OAuth 配置不完整，缺少：{}。", missing.join(", ")),
        );
    }
    let state_token = match create_signed_oauth_state(
        &state.oauth_state_secret,
        caller.user_id,
        project_id,
        STATE_TTL_SECONDS,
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
        "project_id": project_id
    }))
    .into_response()
}

pub async fn get_status(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Query(query): Query<ProjectQuery>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    let Ok(project_id) = query.project_id.unwrap_or_default().trim().parse::<i64>() else {
        return error_response(StatusCode::BAD_REQUEST, "请指定有效的项目 ID。");
    };
    let (project_id, project_name) =
        match require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await {
            Ok(pair) => pair,
            Err((status, message)) => return error_response(status, message),
        };
    let credentials = match load_project_credentials(&state, project_id).await {
        Ok(loaded) => loaded,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let identity = match load_user_identity(&state, caller.user_id, Some(project_id)).await {
        Ok(found) => found.map(|(record, _)| record),
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    Json(serialize_github_binding(
        identity.as_ref(),
        Some((project_id, &project_name)),
        credentials.configured,
        &credentials.base_url,
    ))
    .into_response()
}

pub async fn bind_account(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Json(payload): Json<BindPayload>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    let code = payload.code.trim();
    if code.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "缺少授权码 code。");
    }
    let verified_state = match consume_oauth_state_token(&state, &payload.state, Some(caller.user_id)) {
        Ok(parsed) => parsed,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let result = if verified_state.purpose == OAUTH_PURPOSE_PROJECT_CONNECT {
        exchange_and_connect_project_oauth(&state, &caller, verified_state.project_id, code).await
    } else {
        exchange_and_bind_github_account(&state, &caller, verified_state.project_id, code).await
    };
    match result {
        Ok(data) => Json(data).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn oauth_callback(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Query(query): Query<OAuthCallbackQuery>,
) -> Response {
    if let Some(provider_error) = query
        .error_description
        .as_deref()
        .or(query.error.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return error_response(StatusCode::BAD_REQUEST, format!("GitHub OAuth 授权失败：{provider_error}"));
    }
    let code = query.code.as_deref().unwrap_or("").trim();
    if code.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "缺少授权码 code。");
    }
    let raw_state = query.state.as_deref().unwrap_or("").trim();
    let expected_user_id = caller_user_id_optional(&headers);
    let verified_state = match consume_oauth_state_token(&state, raw_state, expected_user_id) {
        Ok(parsed) => parsed,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let raw_username = headers
        .get("x-tasknexus-username")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim();
    let raw_role = headers
        .get("x-tasknexus-role")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim();
    let caller = CallerContext {
        user_id: verified_state.user_id,
        username: percent_decode_header_value(raw_username),
        role: percent_decode_header_value(raw_role).to_ascii_uppercase(),
    };
    let result = if verified_state.purpose == OAUTH_PURPOSE_PROJECT_CONNECT {
        exchange_and_connect_project_oauth(&state, &caller, verified_state.project_id, code).await
    } else {
        exchange_and_bind_github_account(&state, &caller, verified_state.project_id, code).await
    };
    match result {
        Ok(data) => Json(data).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn unbind_account(
    State(state): State<Arc<GitHubPluginState>>,
    headers: HeaderMap,
    Query(query): Query<ProjectQuery>,
    Json(payload): Json<UnbindPayload>,
) -> Response {
    let caller = match require_authenticated_caller(&headers) {
        Ok(context) => context,
        Err((status, message)) => return error_response(status, message),
    };
    let project_id = parse_i64_value(&payload.project_id).or_else(|| {
        query
            .project_id
            .as_deref()
            .and_then(|text| text.trim().parse::<i64>().ok())
    });
    let Some(project_id) = project_id else {
        return error_response(StatusCode::BAD_REQUEST, "请指定有效的项目 ID。");
    };
    if let Err((status, message)) =
        require_project_access(&state, &caller, project_id, ProjectRole::Reporter).await
    {
        return error_response(status, message);
    }
    let exists = match load_user_identity(&state, caller.user_id, Some(project_id)).await {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    if !exists {
        return error_response(StatusCode::BAD_REQUEST, "当前项目未绑定 GitHub 账号。");
    }
    if let Some(pool) = &state.pool {
        let scope = project_identity_scope(project_id);
        if let Err(error) = sqlx::query(
            "DELETE FROM public.users_externaluseridentity
             WHERE user_id = $1 AND provider = $2 AND scope = $3",
        )
        .bind(caller.user_id)
        .bind(PLUGIN_ID)
        .bind(&scope)
        .execute(pool)
        .await
        {
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, format!("解绑 GitHub 账号失败：{error}"));
        }
    } else {
        state.identities.remove(&(caller.user_id, project_id));
    }
    Json(json!({ "message": "已解除 GitHub 账号绑定。", "project_id": project_id })).into_response()
}
