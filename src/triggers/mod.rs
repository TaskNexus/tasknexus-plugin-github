pub mod evaluate;
pub mod webhook_sync;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::crypto::decrypt_host_secret;
use crate::github_api::{error_response, parse_i64_value};
use crate::oauth::ProjectQuery;
use crate::GitHubPluginState;

pub use evaluate::{
    PR_ACTIONS, RELEASE_ACTIONS, TriggerFailure, WORKFLOW_CONCLUSIONS, ZERO_COMMIT_SHA,
    evaluate_trigger_checked, verify_github_signature,
};
pub use webhook_sync::{
    cleanup_github_repo_hook, get_github_trigger_readiness, sync_github_repo_hook,
    trigger_github_events,
};

pub fn normalize_trigger_key(trigger_key: &str) -> Result<&str, String> {
    let trimmed = trigger_key.trim();
    let stripped = trimmed.strip_prefix("github.").unwrap_or(trimmed);
    match stripped {
        "push" | "pull_request" | "tag_push" | "workflow_run" | "release" => Ok(stripped),
        _ => Err(format!("不支持的 GitHub 触发器类型：{trigger_key}")),
    }
}

pub fn matches_glob_pattern(pattern: &str, value: &str) -> bool {
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let value_chars: Vec<char> = value.chars().collect();
    let mut table = vec![vec![false; value_chars.len() + 1]; pattern_chars.len() + 1];
    table[0][0] = true;
    for row in 1..=pattern_chars.len() {
        if pattern_chars[row - 1] == '*' {
            table[row][0] = table[row - 1][0];
        }
    }
    for row in 1..=pattern_chars.len() {
        for col in 1..=value_chars.len() {
            if pattern_chars[row - 1] == '*' {
                table[row][col] = table[row - 1][col] || table[row][col - 1];
            } else if pattern_chars[row - 1] == '?'
                || pattern_chars[row - 1] == value_chars[col - 1]
            {
                table[row][col] = table[row - 1][col - 1];
            }
        }
    }
    table[pattern_chars.len()][value_chars.len()]
}

pub fn matches_path_glob(file_path: &str, pattern: &str) -> bool {
    let normalized_path = file_path.trim().trim_start_matches('/');
    let normalized_pattern = pattern.trim().trim_start_matches('/');
    if normalized_pattern.is_empty() {
        return false;
    }
    if normalized_pattern.contains("**") {
        let escaped = regex::escape(normalized_pattern)
            .replace(r"\*\*/", "(?:.+/)?")
            .replace(r"\*\*", ".*")
            .replace(r"\*", "[^/]*")
            .replace(r"\?", "[^/]");
        let expression = format!("^{escaped}$");
        return Regex::new(&expression)
            .map(|compiled| compiled.is_match(normalized_path))
            .unwrap_or(false);
    }
    matches_glob_pattern(normalized_pattern, normalized_path)
}

pub fn normalize_string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::String(text)) => text
            .split([',', '\n'])
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub fn validate_trigger_config(trigger_key: &str, raw_config: &Value) -> Result<Value, String> {
    let canonical = normalize_trigger_key(trigger_key)?;
    let obj = match raw_config {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err("触发器配置必须是 JSON 对象。".to_string()),
    };
    let mut normalized = Map::new();
    if let Some(repo_id) = obj.get("repository_id").and_then(parse_i64_value) {
        if repo_id <= 0 {
            return Err("repository_id 必须为正整数。".to_string());
        }
        normalized.insert("repository_id".to_string(), json!(repo_id));
    }
    for key in ["repository_path", "repository_url"] {
        if let Some(val) = obj.get(key).and_then(Value::as_str).map(str::trim) {
            normalized.insert(key.to_string(), json!(val));
        }
    }
    normalized.insert(
        "enable_ssl_verification".to_string(),
        json!(obj.get("enable_ssl_verification").and_then(Value::as_bool).unwrap_or(true)),
    );

    match canonical {
        "push" => {
            for key in [
                "branch_patterns",
                "branch_exclude_patterns",
                "path_include_patterns",
                "path_exclude_patterns",
                "author_patterns",
            ] {
                normalized.insert(key.to_string(), json!(normalize_string_list(obj.get(key))));
            }
            let pattern = obj
                .get("commit_message_pattern")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !pattern.is_empty() {
                Regex::new(pattern)
                    .map_err(|error| format!("commit_message_pattern 正则语法无效：{error}"))?;
            }
            normalized.insert("commit_message_pattern".to_string(), json!(pattern));
            normalized.insert(
                "ignore_branch_delete".to_string(),
                json!(obj.get("ignore_branch_delete").and_then(Value::as_bool).unwrap_or(true)),
            );
            normalized.insert(
                "ignore_skip_ci".to_string(),
                json!(obj.get("ignore_skip_ci").and_then(Value::as_bool).unwrap_or(true)),
            );
        }
        "pull_request" => {
            let actions = normalize_string_list(obj.get("actions"));
            let effective_actions = if actions.is_empty() {
                vec!["opened".to_string(), "synchronize".to_string()]
            } else {
                for action in &actions {
                    if !PR_ACTIONS.contains(&action.as_str()) {
                        return Err(format!("不支持的 PR 动作：{action}"));
                    }
                }
                actions
            };
            normalized.insert("actions".to_string(), json!(effective_actions));
            for key in ["source_branch_patterns", "target_branch_patterns", "label_patterns"] {
                normalized.insert(key.to_string(), json!(normalize_string_list(obj.get(key))));
            }
            normalized.insert(
                "skip_draft".to_string(),
                json!(obj.get("skip_draft").and_then(Value::as_bool).unwrap_or(true)),
            );
        }
        "tag_push" => {
            for key in ["tag_patterns", "tag_exclude_patterns"] {
                normalized.insert(key.to_string(), json!(normalize_string_list(obj.get(key))));
            }
            normalized.insert(
                "ignore_tag_delete".to_string(),
                json!(obj.get("ignore_tag_delete").and_then(Value::as_bool).unwrap_or(true)),
            );
        }
        "workflow_run" => {
            let conclusions = normalize_string_list(obj.get("conclusions"));
            let effective_conclusions = if conclusions.is_empty() {
                vec!["success".to_string()]
            } else {
                for item in &conclusions {
                    if !WORKFLOW_CONCLUSIONS.contains(&item.as_str()) {
                        return Err(format!("不支持的工作流结论：{item}"));
                    }
                }
                conclusions
            };
            normalized.insert("conclusions".to_string(), json!(effective_conclusions));
            for key in ["workflow_patterns", "branch_patterns", "events"] {
                normalized.insert(key.to_string(), json!(normalize_string_list(obj.get(key))));
            }
        }
        "release" => {
            let actions = normalize_string_list(obj.get("actions"));
            let effective_actions = if actions.is_empty() {
                vec!["published".to_string()]
            } else {
                for action in &actions {
                    if !RELEASE_ACTIONS.contains(&action.as_str()) {
                        return Err(format!("不支持的 Release 动作：{action}"));
                    }
                }
                actions
            };
            normalized.insert("actions".to_string(), json!(effective_actions));
            normalized.insert(
                "tag_patterns".to_string(),
                json!(normalize_string_list(obj.get("tag_patterns"))),
            );
            normalized.insert(
                "skip_draft".to_string(),
                json!(obj.get("skip_draft").and_then(Value::as_bool).unwrap_or(true)),
            );
            normalized.insert(
                "skip_prerelease".to_string(),
                json!(obj.get("skip_prerelease").and_then(Value::as_bool).unwrap_or(false)),
            );
        }
        _ => {}
    }

    Ok(Value::Object(normalized))
}

pub async fn internal_handle_trigger(
    State(state): State<Arc<GitHubPluginState>>,
    Path(trigger_key): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let headers: BTreeMap<String, String> =
        serde_json::from_value(body.get("headers").cloned().unwrap_or_else(|| json!({})))
            .unwrap_or_default();
    let payload = body.get("body").cloned().unwrap_or_else(|| json!({}));
    let raw_body = body.get("raw_body").and_then(Value::as_str);
    let config = body.get("config").cloned().unwrap_or_else(|| json!({}));
    let override_secret = if let Some(plain) = body
        .get("secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(plain.to_string())
    } else if let Some(encrypted) = body
        .get("secret_encrypted")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        match decrypt_host_secret(&state.http_client, &state.host_url, encrypted).await {
            Ok(plain) => Some(plain),
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        }
    } else {
        None
    };

    match evaluate_trigger_checked(
        &trigger_key,
        &headers,
        &payload,
        raw_body,
        &config,
        override_secret.as_deref(),
    ) {
        Ok(result) => Json(result).into_response(),
        Err(failure) => error_response(failure.status_code(), failure.message()),
    }
}

pub async fn internal_validate_trigger_config(
    Path(trigger_key): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let raw_config = body.get("config").unwrap_or(&body);
    match validate_trigger_config(&trigger_key, raw_config) {
        Ok(normalized) => Json(json!({ "valid": true, "config": normalized })).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "valid": false, "error": error, "detail": error })),
        )
            .into_response(),
    }
}

pub async fn internal_sync_trigger_external(
    State(state): State<Arc<GitHubPluginState>>,
    Path(trigger_key): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match sync_github_repo_hook(&state, &trigger_key, &body).await {
        Ok(result) => Json(result).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn internal_cleanup_trigger_external(
    State(state): State<Arc<GitHubPluginState>>,
    Path(trigger_key): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match cleanup_github_repo_hook(&state, &trigger_key, &body).await {
        Ok(result) => Json(result).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn internal_trigger_readiness_get(
    State(state): State<Arc<GitHubPluginState>>,
    Path(trigger_key): Path<String>,
    Query(query): Query<ProjectQuery>,
) -> Response {
    let project_id = query
        .project_id
        .as_deref()
        .and_then(|text| text.trim().parse::<i64>().ok());
    match get_github_trigger_readiness(&state, &trigger_key, project_id).await {
        Ok(result) => Json(result).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}

pub async fn internal_trigger_readiness_post(
    State(state): State<Arc<GitHubPluginState>>,
    Path(trigger_key): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let project_id = body
        .get("project_id")
        .or_else(|| body.get("project"))
        .and_then(parse_i64_value);
    match get_github_trigger_readiness(&state, &trigger_key, project_id).await {
        Ok(result) => Json(result).into_response(),
        Err((status, message)) => error_response(status, message),
    }
}
