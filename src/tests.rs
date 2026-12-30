use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::config::{derive_github_api_base_url, normalize_github_project_config};
use crate::crypto::{
    compute_hmac_sha256_hex, create_signed_oauth_state, fernet_decrypt_with_key,
    fernet_encrypt_with_key, verify_signed_oauth_state,
};
use crate::github_api::extract_repo_full_name_from_url;
use crate::triggers::evaluate::{evaluate_trigger_checked, verify_github_signature};
use crate::triggers::{matches_path_glob, validate_trigger_config};
use crate::{GitHubPluginState, build_router};

#[test]
fn derives_github_cloud_and_enterprise_api_urls() {
    assert_eq!(
        derive_github_api_base_url("https://github.com", None),
        "https://api.github.com"
    );
    assert_eq!(
        derive_github_api_base_url("https://www.github.com/", None),
        "https://api.github.com"
    );
    assert_eq!(
        derive_github_api_base_url("https://github.corp.example.com/", None),
        "https://github.corp.example.com/api/v3"
    );
    assert_eq!(
        derive_github_api_base_url("https://github.com", Some("https://custom.api.local/")),
        "https://custom.api.local"
    );
}

#[test]
fn parses_repo_full_name_from_https_and_ssh_urls() {
    assert_eq!(
        extract_repo_full_name_from_url("https://github.com/TaskNexus/tasknexus-client-agent.git"),
        Some("TaskNexus/tasknexus-client-agent".to_string())
    );
    assert_eq!(
        extract_repo_full_name_from_url("git@github.com:TaskNexus/tasknexus-plugin-github.git"),
        Some("TaskNexus/tasknexus-plugin-github".to_string())
    );
}

#[test]
fn normalizes_and_validates_project_config() {
    let normalized = normalize_github_project_config(&json!({
        "base_url": "https://github.com/",
        "client_id": " Iv1.abc ",
        "redirect_uri": "https://app.example.com/auth/github/callback",
        "scopes": "repo   user:email"
    }))
    .expect("valid config");
    assert_eq!(normalized["base_url"], "https://github.com");
    assert_eq!(normalized["client_id"], "Iv1.abc");
    assert_eq!(normalized["scopes"], "repo user:email");
    assert!(normalize_github_project_config(&json!({ "base_url": "ftp://github.com" })).is_err());
}

#[test]
fn roundtrips_fernet_and_oauth_state() {
    let key = [0x42u8; 32];
    let ciphertext = fernet_encrypt_with_key("gho_secret_token_123", &key).expect("encrypt");
    let plaintext = fernet_decrypt_with_key(&ciphertext, &key).expect("decrypt");
    assert_eq!(plaintext, "gho_secret_token_123");

    let state = create_signed_oauth_state("test-secret", 7, 1, 300).expect("state");
    let parsed = verify_signed_oauth_state("test-secret", &state, Some(7), Utc::now().timestamp())
        .expect("verify");
    assert_eq!(parsed.user_id, 7);
    assert_eq!(parsed.project_id, 1);
    assert!(verify_signed_oauth_state("test-secret", &state, Some(8), Utc::now().timestamp()).is_err());
}

#[test]
fn verifies_github_hmac_signature_and_path_globs() {
    let raw_body = br#"{"ref":"refs/heads/main"}"#;
    let hex_digest = compute_hmac_sha256_hex("my-secret", raw_body).expect("hmac");
    let valid_sig = format!("sha256={hex_digest}");
    assert!(verify_github_signature("my-secret", &valid_sig, raw_body).is_ok());
    assert!(verify_github_signature("my-secret", "sha256=deadbeef", raw_body).is_err());

    assert!(matches_path_glob("agent/src/main.rs", "agent/**/*.rs"));
    assert!(!matches_path_glob("docs/readme.md", "agent/**/*.rs"));
}

#[test]
fn evaluates_push_tag_pr_workflow_run_and_release_triggers() {
    let secret = "whsec_github_test";
    let push_body = json!({
        "ref": "refs/heads/main",
        "before": "1111111111111111111111111111111111111111",
        "after": "2222222222222222222222222222222222222222",
        "repository": {
            "id": 99,
            "name": "tasknexus-client-agent",
            "full_name": "TaskNexus/tasknexus-client-agent",
            "clone_url": "https://github.com/TaskNexus/tasknexus-client-agent.git"
        },
        "pusher": { "name": "alice", "email": "alice@example.com" },
        "sender": { "login": "alice" },
        "head_commit": {
            "id": "2222222222222222222222222222222222222222",
            "message": "feat: add build pipeline",
            "url": "https://github.com/TaskNexus/tasknexus-client-agent/commit/2222"
        },
        "commits": [
            { "added": ["agent/src/new.rs"], "modified": [], "removed": [] }
        ]
    });
    let raw_push = serde_json::to_string(&push_body).expect("serialize");
    let sig = format!(
        "sha256={}",
        compute_hmac_sha256_hex(secret, raw_push.as_bytes()).expect("hmac")
    );
    let mut headers = BTreeMap::new();
    headers.insert("X-GitHub-Event".to_string(), "push".to_string());
    headers.insert("X-Hub-Signature-256".to_string(), sig);

    let push_res = evaluate_trigger_checked(
        "github.push",
        &headers,
        &push_body,
        Some(&raw_push),
        &json!({ "branch_patterns": ["main"], "path_include_patterns": ["agent/**"] }),
        Some(secret),
    )
    .expect("push eval");
    assert_eq!(push_res["matched"], true);
    assert_eq!(push_res["outputs"]["branch"], "main");
    assert_eq!(push_res["outputs"]["commit_short_sha"], "22222222");

    let tag_body = json!({
        "ref": "refs/tags/v0.3.6",
        "after": "3333333333333333333333333333333333333333",
        "repository": {
            "id": 99,
            "name": "tasknexus-client-agent",
            "full_name": "TaskNexus/tasknexus-client-agent",
            "clone_url": "https://github.com/TaskNexus/tasknexus-client-agent.git"
        },
        "sender": { "login": "alice" }
    });
    let mut tag_headers = BTreeMap::new();
    tag_headers.insert("x-github-event".to_string(), "push".to_string());
    let tag_res = evaluate_trigger_checked(
        "tag_push",
        &tag_headers,
        &tag_body,
        None,
        &json!({ "tag_patterns": ["v*"] }),
        None,
    )
    .expect("tag eval");
    assert_eq!(tag_res["matched"], true);
    assert_eq!(tag_res["outputs"]["tag_name"], "v0.3.6");

    let pr_body = json!({
        "action": "closed",
        "repository": { "id": 99, "name": "demo", "full_name": "TaskNexus/demo", "clone_url": "https://github.com/TaskNexus/demo.git" },
        "pull_request": {
            "id": 500,
            "number": 12,
            "state": "closed",
            "merged": true,
            "draft": false,
            "title": "Merge feature",
            "body": "ok",
            "html_url": "https://github.com/TaskNexus/demo/pull/12",
            "head": { "ref": "feat/a", "sha": "aaaa" },
            "base": { "ref": "main" },
            "user": { "login": "alice" },
            "labels": [{ "name": "release" }]
        }
    });
    let mut pr_headers = BTreeMap::new();
    pr_headers.insert("x-github-event".to_string(), "pull_request".to_string());
    let pr_res = evaluate_trigger_checked(
        "pull_request",
        &pr_headers,
        &pr_body,
        None,
        &json!({ "actions": ["merged"], "target_branch_patterns": ["main"] }),
        None,
    )
    .expect("pr eval");
    assert_eq!(pr_res["matched"], true);
    assert_eq!(pr_res["outputs"]["pr_action"], "merged");

    let run_body = json!({
        "action": "completed",
        "repository": { "id": 99, "name": "demo", "full_name": "TaskNexus/demo", "clone_url": "https://github.com/TaskNexus/demo.git" },
        "workflow_run": {
            "id": 888,
            "run_number": 5,
            "name": "CI",
            "status": "completed",
            "conclusion": "success",
            "head_branch": "main",
            "head_sha": "bbbb",
            "event": "push",
            "html_url": "https://github.com/TaskNexus/demo/actions/runs/888",
            "actor": { "login": "alice" }
        }
    });
    let mut run_headers = BTreeMap::new();
    run_headers.insert("x-github-event".to_string(), "workflow_run".to_string());
    let run_res = evaluate_trigger_checked(
        "workflow_run",
        &run_headers,
        &run_body,
        None,
        &json!({ "conclusions": ["success"], "branch_patterns": ["main"] }),
        None,
    )
    .expect("workflow_run eval");
    assert_eq!(run_res["matched"], true);
    assert_eq!(run_res["outputs"]["run_id"], 888);

    let rel_body = json!({
        "action": "published",
        "repository": { "id": 99, "name": "demo", "full_name": "TaskNexus/demo", "clone_url": "https://github.com/TaskNexus/demo.git" },
        "release": {
            "id": 777,
            "tag_name": "v1.0.0",
            "name": "v1.0.0",
            "body": "Initial release",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/TaskNexus/demo/releases/tag/v1.0.0",
            "target_commitish": "main",
            "published_at": "2026-12-30T10:00:00Z"
        }
    });
    let mut rel_headers = BTreeMap::new();
    rel_headers.insert("x-github-event".to_string(), "release".to_string());
    let rel_res = evaluate_trigger_checked(
        "release",
        &rel_headers,
        &rel_body,
        None,
        &json!({ "actions": ["published"], "tag_patterns": ["v*"] }),
        None,
    )
    .expect("release eval");
    assert_eq!(rel_res["matched"], true);
    assert_eq!(rel_res["outputs"]["tag_name"], "v1.0.0");

    assert!(validate_trigger_config("release", &json!({ "actions": ["invalid"] })).is_err());
}

#[tokio::test]
async fn health_and_component_execution_against_mock_github() {
    let mock_github = Router::new()
        .route(
            "/repos/TaskNexus/demo/releases",
            post(|| async {
                Json(json!({
                    "id": 1001,
                    "tag_name": "v1.0.0",
                    "name": "v1.0.0",
                    "draft": false,
                    "prerelease": false,
                    "html_url": "https://github.com/TaskNexus/demo/releases/tag/v1.0.0",
                    "upload_url": "https://uploads.github.com/repos/TaskNexus/demo/releases/1001/assets{?name,label}"
                }))
            }),
        )
        .route(
            "/user/repos",
            get(|| async {
                Json(json!([
                    {
                        "id": 101,
                        "name": "demo",
                        "full_name": "TaskNexus/demo",
                        "clone_url": "https://github.com/TaskNexus/demo.git",
                        "html_url": "https://github.com/TaskNexus/demo",
                        "default_branch": "main",
                        "private": false
                    }
                ]))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, mock_github).await.expect("serve");
    });

    let state = Arc::new(GitHubPluginState::new(None));
    let app = build_router(state);

    let health_resp = app
        .clone()
        .oneshot(Request::builder().uri("/_internal/health").body(Body::empty()).unwrap())
        .await
        .expect("health");
    assert_eq!(health_resp.status(), StatusCode::OK);

    let comp_body = json!({
        "inputs": {
            "api_base_url": format!("http://{addr}"),
            "token": "ghp_test",
            "repo_full_name": "TaskNexus/demo",
            "tag_name": "v1.0.0",
            "body": "Notes"
        }
    });
    let comp_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/_internal/components/github_create_release/execute")
                .header("content-type", "application/json")
                .body(Body::from(comp_body.to_string()))
                .unwrap(),
        )
        .await
        .expect("component");
    assert_eq!(comp_resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(comp_resp.into_body(), usize::MAX).await.unwrap();
    let parsed: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parsed["id"], 1001);
    assert_eq!(parsed["tag_name"], "v1.0.0");

    let svc_body = json!({
        "method": "list_repositories",
        "payload": {
            "api_base_url": format!("http://{addr}"),
            "token": "ghp_test"
        }
    });
    let svc_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/_internal/services/git_provider.github/call")
                .header("content-type", "application/json")
                .body(Body::from(svc_body.to_string()))
                .unwrap(),
        )
        .await
        .expect("service");
    assert_eq!(svc_resp.status(), StatusCode::OK);
    let svc_bytes = axum::body::to_bytes(svc_resp.into_body(), usize::MAX).await.unwrap();
    let svc_parsed: Value = serde_json::from_slice(&svc_bytes).unwrap();
    assert_eq!(svc_parsed["configured"], true);
    assert_eq!(svc_parsed["repositories"][0]["full_path"], "TaskNexus/demo");
}
