use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use regex::Regex;
use serde_json::{Value, json};

use crate::crypto::{compute_hmac_sha256_hex, constant_time_equal};
use crate::github_api::parse_i64_value;
use crate::triggers::{
    matches_glob_pattern, matches_path_glob, normalize_string_list, normalize_trigger_key,
    validate_trigger_config,
};

pub const ZERO_COMMIT_SHA: &str = "0000000000000000000000000000000000000000";
pub const PR_ACTIONS: &[&str] = &[
    "opened",
    "synchronize",
    "reopened",
    "closed",
    "merged",
    "ready_for_review",
    "edited",
    "labeled",
];
pub const WORKFLOW_CONCLUSIONS: &[&str] = &[
    "success",
    "failure",
    "cancelled",
    "skipped",
    "timed_out",
    "action_required",
    "neutral",
];
pub const RELEASE_ACTIONS: &[&str] = &[
    "published",
    "created",
    "edited",
    "deleted",
    "prereleased",
    "released",
];

#[derive(Debug, Clone)]
pub enum TriggerFailure {
    Unauthorized(String),
    Validation(String),
    NotFound(String),
}

impl TriggerFailure {
    pub fn message(&self) -> &str {
        match self {
            Self::Unauthorized(m) | Self::Validation(m) | Self::NotFound(m) => m,
        }
    }

    pub fn status_code(&self) -> StatusCode {
        match self {
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Validation(_) => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
        }
    }
}

fn header_ci<'a>(headers: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    for (name, value) in headers {
        if name.eq_ignore_ascii_case(key) {
            return value.trim();
        }
    }
    ""
}

pub fn verify_github_signature(
    secret: &str,
    provided_signature: &str,
    raw_body: &[u8],
) -> Result<(), String> {
    let trimmed_secret = secret.trim();
    if trimmed_secret.is_empty() {
        return Err("未配置 GitHub Webhook 密钥。".to_string());
    }
    let provided = provided_signature.trim().to_ascii_lowercase();
    if provided.is_empty() {
        return Err("缺少 X-Hub-Signature-256 签名请求头。".to_string());
    }
    let digest = compute_hmac_sha256_hex(trimmed_secret, raw_body)?;
    let expected = format!("sha256={digest}");
    if !constant_time_equal(provided.as_bytes(), expected.as_bytes()) {
        return Err("X-Hub-Signature-256 签名校验失败。".to_string());
    }
    Ok(())
}

fn matches_any_glob(value: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return true;
    }
    patterns.iter().any(|p| matches_glob_pattern(p, value))
}

fn matches_excluded_glob(value: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| matches_glob_pattern(p, value))
}

struct RepoContext {
    id: i64,
    name: String,
    full_name: String,
    clone_url: String,
}

fn extract_repo_context(body: &Value) -> RepoContext {
    let repo = body.get("repository").unwrap_or(&Value::Null);
    RepoContext {
        id: repo.get("id").and_then(parse_i64_value).unwrap_or(0),
        name: repo.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        full_name: repo.get("full_name").and_then(Value::as_str).unwrap_or("").to_string(),
        clone_url: repo
            .get("clone_url")
            .or_else(|| repo.get("html_url"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    }
}

fn check_repo_filter(repo: &RepoContext, config: &Value) -> Option<String> {
    if let Some(expected_id) = config.get("repository_id").and_then(parse_i64_value)
        && expected_id > 0
        && repo.id > 0
        && repo.id != expected_id
    {
        return Some(format!("仓库 ID（{}）与配置的仓库（{}）不匹配", repo.id, expected_id));
    }
    if let Some(expected_path) = config
        .get("repository_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        && !repo.full_name.is_empty()
        && !matches_glob_pattern(&expected_path.to_ascii_lowercase(), &repo.full_name.to_ascii_lowercase())
    {
        return Some(format!("仓库路径 '{}' 未命中过滤规则 '{}'", repo.full_name, expected_path));
    }
    None
}

fn skipped(event_type: &str, reason: impl Into<String>) -> Value {
    let text = reason.into();
    json!({
        "matched": false,
        "event_type": event_type,
        "event_summary": text,
        "reason": text,
        "outputs": {}
    })
}

fn collect_changed_files(body: &Value) -> Vec<String> {
    let mut files = BTreeSet::new();
    if let Some(commits) = body.get("commits").and_then(Value::as_array) {
        for commit in commits {
            for field in ["added", "modified", "removed"] {
                if let Some(list) = commit.get(field).and_then(Value::as_array) {
                    for item in list {
                        if let Some(path) = item.as_str().map(str::trim).filter(|v| !v.is_empty()) {
                            files.insert(path.to_string());
                        }
                    }
                }
            }
        }
    }
    files.into_iter().collect()
}

fn evaluate_push_payload(body: &Value, config: &Value) -> Value {
    let repo = extract_repo_context(body);
    if let Some(reason) = check_repo_filter(&repo, config) {
        return skipped("push", reason);
    }
    let git_ref = body.get("ref").and_then(Value::as_str).unwrap_or("").trim();
    let Some(branch) = git_ref.strip_prefix("refs/heads/") else {
        return skipped("push", format!("推送引用 '{git_ref}' 不是分支引用，已忽略"));
    };
    let after_sha = body.get("after").and_then(Value::as_str).unwrap_or("").trim();
    let deleted = body.get("deleted").and_then(Value::as_bool).unwrap_or(false)
        || after_sha == ZERO_COMMIT_SHA;
    if deleted && config.get("ignore_branch_delete").and_then(Value::as_bool).unwrap_or(true) {
        return skipped("push", format!("分支 '{branch}' 删除事件已配置为忽略"));
    }

    let branch_patterns = normalize_string_list(config.get("branch_patterns"));
    if !matches_any_glob(branch, &branch_patterns) {
        return skipped("push", format!("分支 '{branch}' 未匹配分支过滤规则"));
    }
    let branch_excludes = normalize_string_list(config.get("branch_exclude_patterns"));
    if matches_excluded_glob(branch, &branch_excludes) {
        return skipped("push", format!("分支 '{branch}' 命中排除规则"));
    }

    let head_commit = body.get("head_commit").unwrap_or(&Value::Null);
    let commit_message = head_commit
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let commit_title = commit_message.lines().next().unwrap_or("").trim().to_string();
    if config.get("ignore_skip_ci").and_then(Value::as_bool).unwrap_or(true) {
        let lower = commit_message.to_ascii_lowercase();
        if lower.contains("[skip ci]") || lower.contains("[ci skip]") {
            return skipped("push", "提交信息包含 [skip ci]，已忽略");
        }
    }

    let msg_pattern = config
        .get("commit_message_pattern")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !msg_pattern.is_empty()
        && let Ok(re) = Regex::new(msg_pattern)
        && !re.is_match(&commit_message)
    {
        return skipped("push", "提交信息未匹配正则过滤规则");
    }

    let pusher_name = body.pointer("/pusher/name").and_then(Value::as_str).unwrap_or("");
    let pusher_username = body
        .pointer("/sender/login")
        .and_then(Value::as_str)
        .unwrap_or(pusher_name);
    let pusher_email = body.pointer("/pusher/email").and_then(Value::as_str).unwrap_or("");
    let author_patterns = normalize_string_list(config.get("author_patterns"));
    if !author_patterns.is_empty() {
        let matched_author = author_patterns.iter().any(|p| {
            matches_glob_pattern(p, pusher_username)
                || matches_glob_pattern(p, pusher_name)
                || matches_glob_pattern(p, pusher_email)
        });
        if !matched_author {
            return skipped("push", format!("推送者 '{pusher_username}' 未匹配提交者规则"));
        }
    }

    let changed_files = collect_changed_files(body);
    let include_paths = normalize_string_list(config.get("path_include_patterns"));
    let exclude_paths = normalize_string_list(config.get("path_exclude_patterns"));
    if !include_paths.is_empty() {
        let hit = changed_files
            .iter()
            .any(|file| include_paths.iter().any(|pat| matches_path_glob(file, pat)));
        if !hit {
            return skipped("push", "变更文件未命中包含路径规则");
        }
    }
    if !exclude_paths.is_empty() && !changed_files.is_empty() {
        let all_excluded = changed_files
            .iter()
            .all(|file| exclude_paths.iter().any(|pat| matches_path_glob(file, pat)));
        if all_excluded {
            return skipped("push", "所有变更文件均命中排除路径规则");
        }
    }

    let commit_sha = head_commit
        .get("id")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(after_sha);
    let commit_short_sha: String = commit_sha.chars().take(8).collect();
    let commits_count = body
        .get("commits")
        .and_then(Value::as_array)
        .map(|list| list.len())
        .unwrap_or(0);

    json!({
        "matched": true,
        "event_type": "push",
        "event_summary": format!("Push {}@{} ({})", repo.full_name, branch, commit_short_sha),
        "outputs": {
            "event_type": "push",
            "repo_id": repo.id,
            "repo_name": repo.name,
            "repo_path": repo.full_name,
            "repo_url": repo.clone_url,
            "branch": branch,
            "ref": git_ref,
            "before_sha": body.get("before").and_then(Value::as_str).unwrap_or(""),
            "commit_sha": commit_sha,
            "commit_short_sha": commit_short_sha,
            "commit_message": commit_message,
            "commit_title": commit_title,
            "commit_url": head_commit.get("url").and_then(Value::as_str).unwrap_or(""),
            "pusher_name": pusher_name,
            "pusher_username": pusher_username,
            "pusher_email": pusher_email,
            "changed_files": changed_files,
            "commits_count": commits_count,
            "raw_payload": body
        }
    })
}

fn evaluate_pull_request_payload(body: &Value, config: &Value) -> Value {
    let repo = extract_repo_context(body);
    if let Some(reason) = check_repo_filter(&repo, config) {
        return skipped("pull_request", reason);
    }
    let pr = body.get("pull_request").unwrap_or(&Value::Null);
    let raw_action = body.get("action").and_then(Value::as_str).unwrap_or("").trim();
    let is_merged = pr.get("merged").and_then(Value::as_bool).unwrap_or(false);
    let effective_action = if raw_action == "closed" && is_merged {
        "merged"
    } else {
        raw_action
    };
    let actions = normalize_string_list(config.get("actions"));
    if !actions.is_empty()
        && !actions.iter().any(|a| a == effective_action || (a == "closed" && raw_action == "closed"))
    {
        return skipped("pull_request", format!("PR 动作 '{effective_action}' 未在配置列表中"));
    }

    let is_draft = pr.get("draft").and_then(Value::as_bool).unwrap_or(false);
    if is_draft && config.get("skip_draft").and_then(Value::as_bool).unwrap_or(true) {
        return skipped("pull_request", "草稿 PR 已配置为跳过");
    }

    let source_branch = pr.pointer("/head/ref").and_then(Value::as_str).unwrap_or("");
    let target_branch = pr.pointer("/base/ref").and_then(Value::as_str).unwrap_or("");
    if !matches_any_glob(source_branch, &normalize_string_list(config.get("source_branch_patterns"))) {
        return skipped("pull_request", format!("源分支 '{source_branch}' 未命中过滤规则"));
    }
    if !matches_any_glob(target_branch, &normalize_string_list(config.get("target_branch_patterns"))) {
        return skipped("pull_request", format!("目标分支 '{target_branch}' 未命中过滤规则"));
    }

    let labels: Vec<String> = pr
        .get("labels")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let label_patterns = normalize_string_list(config.get("label_patterns"));
    if !label_patterns.is_empty()
        && !labels.iter().any(|lbl| label_patterns.iter().any(|p| matches_glob_pattern(p, lbl)))
    {
        return skipped("pull_request", "PR 标签未命中过滤规则");
    }

    let pr_number = pr.get("number").and_then(parse_i64_value).unwrap_or(0);
    let pr_title = pr.get("title").and_then(Value::as_str).unwrap_or("");
    json!({
        "matched": true,
        "event_type": "pull_request",
        "event_summary": format!("PR #{} [{}] {}", pr_number, effective_action, pr_title),
        "outputs": {
            "event_type": "pull_request",
            "repo_id": repo.id,
            "repo_name": repo.name,
            "repo_path": repo.full_name,
            "repo_url": repo.clone_url,
            "pr_number": pr_number,
            "pr_id": pr.get("id").and_then(parse_i64_value).unwrap_or(0),
            "pr_action": effective_action,
            "pr_state": pr.get("state").and_then(Value::as_str).unwrap_or(""),
            "pr_merged": is_merged,
            "pr_title": pr_title,
            "pr_body": pr.get("body").and_then(Value::as_str).unwrap_or(""),
            "pr_url": pr.get("html_url").and_then(Value::as_str).unwrap_or(""),
            "source_branch": source_branch,
            "target_branch": target_branch,
            "head_sha": pr.pointer("/head/sha").and_then(Value::as_str).unwrap_or(""),
            "author_username": pr.pointer("/user/login").and_then(Value::as_str).unwrap_or(""),
            "labels": labels,
            "is_draft": is_draft,
            "raw_payload": body
        }
    })
}

fn evaluate_tag_push_payload(body: &Value, config: &Value) -> Value {
    let repo = extract_repo_context(body);
    if let Some(reason) = check_repo_filter(&repo, config) {
        return skipped("tag_push", reason);
    }
    let git_ref = body.get("ref").and_then(Value::as_str).unwrap_or("").trim();
    let tag_name = if let Some(stripped) = git_ref.strip_prefix("refs/tags/") {
        stripped
    } else if body.get("ref_type").and_then(Value::as_str) == Some("tag") && !git_ref.is_empty() {
        git_ref
    } else {
        return skipped("tag_push", format!("引用 '{git_ref}' 不是标签引用，已忽略"));
    };
    let after_sha = body.get("after").and_then(Value::as_str).unwrap_or("").trim();
    let deleted = body.get("deleted").and_then(Value::as_bool).unwrap_or(false)
        || after_sha == ZERO_COMMIT_SHA;
    if deleted && config.get("ignore_tag_delete").and_then(Value::as_bool).unwrap_or(true) {
        return skipped("tag_push", format!("标签 '{tag_name}' 删除事件已配置为忽略"));
    }
    if !matches_any_glob(tag_name, &normalize_string_list(config.get("tag_patterns"))) {
        return skipped("tag_push", format!("标签 '{tag_name}' 未匹配过滤规则"));
    }
    if matches_excluded_glob(tag_name, &normalize_string_list(config.get("tag_exclude_patterns"))) {
        return skipped("tag_push", format!("标签 '{tag_name}' 命中排除规则"));
    }
    let commit_sha = body
        .pointer("/head_commit/id")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(after_sha);
    let commit_short_sha: String = commit_sha.chars().take(8).collect();
    let pusher_name = body.pointer("/pusher/name").and_then(Value::as_str).unwrap_or("");
    let pusher_username = body
        .pointer("/sender/login")
        .and_then(Value::as_str)
        .unwrap_or(pusher_name);

    json!({
        "matched": true,
        "event_type": "tag_push",
        "event_summary": format!("Tag {}@{}", repo.full_name, tag_name),
        "outputs": {
            "event_type": "tag_push",
            "repo_id": repo.id,
            "repo_name": repo.name,
            "repo_path": repo.full_name,
            "repo_url": repo.clone_url,
            "tag_name": tag_name,
            "ref": if git_ref.starts_with("refs/tags/") { git_ref.to_string() } else { format!("refs/tags/{tag_name}") },
            "commit_sha": commit_sha,
            "commit_short_sha": commit_short_sha,
            "pusher_name": pusher_name,
            "pusher_username": pusher_username,
            "raw_payload": body
        }
    })
}

fn evaluate_workflow_run_payload(body: &Value, config: &Value) -> Value {
    let repo = extract_repo_context(body);
    if let Some(reason) = check_repo_filter(&repo, config) {
        return skipped("workflow_run", reason);
    }
    let run = body.get("workflow_run").unwrap_or(&Value::Null);
    let conclusion = run.get("conclusion").and_then(Value::as_str).unwrap_or("").trim();
    let conclusions = normalize_string_list(config.get("conclusions"));
    if !conclusions.is_empty() && !conclusions.iter().any(|c| c == conclusion) {
        return skipped(
            "workflow_run",
            format!("Workflow Run 结论 '{conclusion}' 未命中过滤规则"),
        );
    }
    let wf_name = run.get("name").and_then(Value::as_str).unwrap_or("");
    if !matches_any_glob(wf_name, &normalize_string_list(config.get("workflow_patterns"))) {
        return skipped("workflow_run", format!("工作流名 '{wf_name}' 未命中过滤规则"));
    }
    let head_branch = run.get("head_branch").and_then(Value::as_str).unwrap_or("");
    if !matches_any_glob(head_branch, &normalize_string_list(config.get("branch_patterns"))) {
        return skipped("workflow_run", format!("分支 '{head_branch}' 未命中过滤规则"));
    }
    let trigger_event = run.get("event").and_then(Value::as_str).unwrap_or("");
    let events = normalize_string_list(config.get("events"));
    if !events.is_empty() && !events.iter().any(|e| e == trigger_event) {
        return skipped("workflow_run", format!("触发来源 '{trigger_event}' 未命中过滤规则"));
    }
    let run_id = run.get("id").and_then(parse_i64_value).unwrap_or(0);
    json!({
        "matched": true,
        "event_type": "workflow_run",
        "event_summary": format!("Actions {} #{} ({})", wf_name, run_id, conclusion),
        "outputs": {
            "event_type": "workflow_run",
            "repo_id": repo.id,
            "repo_name": repo.name,
            "repo_path": repo.full_name,
            "repo_url": repo.clone_url,
            "run_id": run_id,
            "run_number": run.get("run_number").and_then(parse_i64_value).unwrap_or(0),
            "workflow_name": wf_name,
            "run_status": run.get("status").and_then(Value::as_str).unwrap_or(""),
            "run_conclusion": conclusion,
            "head_branch": head_branch,
            "head_sha": run.get("head_sha").and_then(Value::as_str).unwrap_or(""),
            "trigger_event": trigger_event,
            "run_url": run.get("html_url").and_then(Value::as_str).unwrap_or(""),
            "actor": run.pointer("/actor/login").and_then(Value::as_str).unwrap_or(""),
            "raw_payload": body
        }
    })
}

fn evaluate_release_payload(body: &Value, config: &Value) -> Value {
    let repo = extract_repo_context(body);
    if let Some(reason) = check_repo_filter(&repo, config) {
        return skipped("release", reason);
    }
    let release = body.get("release").unwrap_or(&Value::Null);
    let action = body.get("action").and_then(Value::as_str).unwrap_or("").trim();
    let actions = normalize_string_list(config.get("actions"));
    if !actions.is_empty() && !actions.iter().any(|a| a == action) {
        return skipped("release", format!("Release 动作 '{action}' 未命中过滤规则"));
    }
    let is_draft = release.get("draft").and_then(Value::as_bool).unwrap_or(false);
    if is_draft && config.get("skip_draft").and_then(Value::as_bool).unwrap_or(true) {
        return skipped("release", "草稿 Release 已配置为跳过");
    }
    let is_prerelease = release.get("prerelease").and_then(Value::as_bool).unwrap_or(false);
    if is_prerelease && config.get("skip_prerelease").and_then(Value::as_bool).unwrap_or(false) {
        return skipped("release", "预发布 Release 已配置为跳过");
    }
    let tag_name = release.get("tag_name").and_then(Value::as_str).unwrap_or("");
    if !matches_any_glob(tag_name, &normalize_string_list(config.get("tag_patterns"))) {
        return skipped("release", format!("发布标签 '{tag_name}' 未命中过滤规则"));
    }
    let release_name = release.get("name").and_then(Value::as_str).unwrap_or(tag_name);
    json!({
        "matched": true,
        "event_type": "release",
        "event_summary": format!("Release {} {} ({})", repo.full_name, tag_name, action),
        "outputs": {
            "event_type": "release",
            "repo_id": repo.id,
            "repo_name": repo.name,
            "repo_path": repo.full_name,
            "repo_url": repo.clone_url,
            "release_id": release.get("id").and_then(parse_i64_value).unwrap_or(0),
            "release_action": action,
            "release_name": release_name,
            "tag_name": tag_name,
            "release_body": release.get("body").and_then(Value::as_str).unwrap_or(""),
            "release_url": release.get("html_url").and_then(Value::as_str).unwrap_or(""),
            "target_commitish": release.get("target_commitish").and_then(Value::as_str).unwrap_or(""),
            "is_draft": is_draft,
            "is_prerelease": is_prerelease,
            "published_at": release.get("published_at").and_then(Value::as_str).unwrap_or(""),
            "raw_payload": body
        }
    })
}

pub fn evaluate_trigger_checked(
    trigger_key: &str,
    headers: &BTreeMap<String, String>,
    body: &Value,
    raw_body: Option<&str>,
    config: &Value,
    override_secret: Option<&str>,
) -> Result<Value, TriggerFailure> {
    let canonical = normalize_trigger_key(trigger_key).map_err(TriggerFailure::NotFound)?;
    let normalized_config = validate_trigger_config(canonical, config).map_err(TriggerFailure::Validation)?;

    if let Some(secret) = override_secret.map(str::trim).filter(|v| !v.is_empty()) {
        let provided_sig = header_ci(headers, "x-hub-signature-256");
        let bytes_owned;
        let payload_bytes = match raw_body {
            Some(text) => text.as_bytes(),
            None => {
                bytes_owned = serde_json::to_vec(body).unwrap_or_default();
                bytes_owned.as_slice()
            }
        };
        verify_github_signature(secret, provided_sig, payload_bytes)
            .map_err(TriggerFailure::Unauthorized)?;
    }

    let github_event = header_ci(headers, "x-github-event").to_ascii_lowercase();
    if github_event == "ping" {
        return Ok(skipped("ping", "已收到 GitHub Webhook Ping 探活事件"));
    }

    let expected_event = match canonical {
        "push" => Some("push"),
        "pull_request" => Some("pull_request"),
        "workflow_run" => Some("workflow_run"),
        "release" => Some("release"),
        "tag_push" => None,
        _ => None,
    };
    if let Some(expected) = expected_event
        && !github_event.is_empty()
        && github_event != expected
    {
        return Ok(skipped(
            &github_event,
            format!("事件类型 '{github_event}' 与当前触发器 '{canonical}' 不匹配，已忽略"),
        ));
    }
    if canonical == "tag_push"
        && !github_event.is_empty()
        && github_event != "push"
        && github_event != "create"
    {
        return Ok(skipped(
            &github_event,
            format!("事件类型 '{github_event}' 不属于标签推送事件，已忽略"),
        ));
    }

    match canonical {
        "push" => Ok(evaluate_push_payload(body, &normalized_config)),
        "pull_request" => Ok(evaluate_pull_request_payload(body, &normalized_config)),
        "tag_push" => Ok(evaluate_tag_push_payload(body, &normalized_config)),
        "workflow_run" => Ok(evaluate_workflow_run_payload(body, &normalized_config)),
        "release" => Ok(evaluate_release_payload(body, &normalized_config)),
        other => Err(TriggerFailure::NotFound(format!("不支持的 GitHub 触发器类型：{other}"))),
    }
}
