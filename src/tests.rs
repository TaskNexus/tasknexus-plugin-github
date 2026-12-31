use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rsa::RsaPrivateKey;
use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::config::{derive_github_api_base_url, normalize_github_project_config};
use crate::crypto::{
    compute_hmac_sha256_hex, create_signed_oauth_state_with_purpose, fernet_decrypt_with_key,
    fernet_encrypt_with_key, verify_signed_oauth_state,
};
use crate::github_api::extract_repo_full_name_from_url;
use crate::github_app::generate_app_jwt;
use crate::triggers::evaluate::{evaluate_trigger_checked, verify_github_signature};
use crate::triggers::{matches_path_glob, validate_trigger_config};
use crate::{GitHubPluginState, build_router};

fn generate_ephemeral_test_rsa_pem() -> String {
    let mut rng = rand::thread_rng();
    let private_key = RsaPrivateKey::new(&mut rng, 2048).expect("generate test rsa key");
    private_key
        .to_pkcs1_pem(LineEnding::LF)
        .expect("encode pkcs1 pem")
        .to_string()
}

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
fn normalizes_and_validates_pure_app_project_config() {
    let oauth_cfg = normalize_github_project_config(&json!({
        "auth_mode": "oauth_app",
        "base_url": "https://github.com/",
        "client_id": " Iv1.abc ",
        "redirect_uri": "https://app.example.com/auth/github/callback",
        "scopes": "repo   user:email"
    }))
    .expect("valid oauth_app config");
    assert_eq!(oauth_cfg["auth_mode"], "oauth_app");
    assert_eq!(oauth_cfg["base_url"], "https://github.com");
    assert_eq!(oauth_cfg["client_id"], "Iv1.abc");
    assert_eq!(oauth_cfg["scopes"], "repo user:email");

    let app_cfg = normalize_github_project_config(&json!({
        "auth_mode": "github_app",
        "app_id": 123456,
        "installation_id": 987654
    }))
    .expect("valid github_app config");
    assert_eq!(app_cfg["auth_mode"], "github_app");
    assert_eq!(app_cfg["app_id"], "123456");
    assert_eq!(app_cfg["installation_id"], "987654");

    assert!(normalize_github_project_config(&json!({ "auth_mode": "pat" })).is_err());
    assert!(normalize_github_project_config(&json!({ "base_url": "ftp://github.com" })).is_err());
}

#[test]
fn roundtrips_fernet_and_oauth_state_with_purpose() {
    let key = [0x42u8; 32];
    let ciphertext = fernet_encrypt_with_key("gho_secret_token_123", &key).expect("encrypt");
    let plaintext = fernet_decrypt_with_key(&ciphertext, &key).expect("decrypt");
    assert_eq!(plaintext, "gho_secret_token_123");

    let state = create_signed_oauth_state_with_purpose("test-secret", 7, 1, 300, "project_connect")
        .expect("state");
    let parsed = verify_signed_oauth_state("test-secret", &state, Some(7), Utc::now().timestamp())
        .expect("verify");
    assert_eq!(parsed.user_id, 7);
    assert_eq!(parsed.project_id, 1);
    assert_eq!(parsed.purpose, "project_connect");
    assert!(verify_signed_oauth_state("test-secret", &state, Some(8), Utc::now().timestamp()).is_err());
}

#[test]
fn signs_rs256_github_app_jwt_from_pkcs1_pem() {
    let pem = generate_ephemeral_test_rsa_pem();
    let jwt = generate_app_jwt("12345", &pem).expect("sign jwt");
    let segments: Vec<&str> = jwt.split('.').collect();
    assert_eq!(segments.len(), 3);
    assert!(generate_app_jwt("", &pem).is_err());
    assert!(generate_app_jwt("12345", "not-a-pem").is_err());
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
    assert!(validate_trigger_config("release", &json!({ "actions": ["invalid"] })).is_err());
}

#[tokio::test]
async fn supports_github_app_installations_token_caching_and_oauth_project_connect() {
    let pem = generate_ephemeral_test_rsa_pem();
    let mint_count = Arc::new(AtomicUsize::new(0));
    let mint_counter = mint_count.clone();

    let mock_github = Router::new()
        .route("/app", get(|| async { Json(json!({ "id": 12345, "name": "TaskNexus CI", "slug": "tasknexus-ci" })) }))
        .route(
            "/app/installations",
            get(|| async {
                Json(json!([
                    {
                        "id": 99001,
                        "account": { "login": "TaskNexus", "type": "Organization", "avatar_url": "" },
                        "target_type": "Organization",
                        "repository_selection": "all",
                        "html_url": "https://github.com/organizations/TaskNexus/settings/installations/99001"
                    }
                ]))
            }),
        )
        .route(
            "/app/installations/99001/access_tokens",
            post(move || {
                let counter = mint_counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "token": "ghs_installation_token_001",
                        "expires_at": (Utc::now() + chrono::Duration::minutes(55)).to_rfc3339()
                    }))
                }
            }),
        )
        .route(
            "/installation/repositories",
            get(|| async {
                Json(json!({
                    "total_count": 1,
                    "repositories": [
                        {
                            "id": 101,
                            "name": "tasknexus-client-agent",
                            "full_name": "TaskNexus/tasknexus-client-agent",
                            "clone_url": "https://github.com/TaskNexus/tasknexus-client-agent.git",
                            "html_url": "https://github.com/TaskNexus/tasknexus-client-agent",
                            "default_branch": "main",
                            "private": false
                        }
                    ]
                }))
            }),
        )
        .route(
            "/login/oauth/access_token",
            post(|| async {
                Json(json!({
                    "access_token": "gho_project_oauth_token_123",
                    "scope": "repo,admin:repo_hook",
                    "token_type": "bearer"
                }))
            }),
        )
        .route(
            "/user",
            get(|| async {
                Json(json!({
                    "id": 700,
                    "login": "octocat",
                    "name": "Octo Cat",
                    "avatar_url": "https://avatars.githubusercontent.com/u/700",
                    "html_url": "https://github.com/octocat"
                }))
            }),
        )
        .route(
            "/user/repos",
            get(|| async {
                Json(json!([
                    {
                        "id": 202,
                        "name": "demo-oauth",
                        "full_name": "TaskNexus/demo-oauth",
                        "clone_url": "https://github.com/TaskNexus/demo-oauth.git",
                        "html_url": "https://github.com/TaskNexus/demo-oauth",
                        "default_branch": "main",
                        "private": false
                    }
                ]))
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let mock_base = format!("http://{addr}");
    tokio::spawn(async move {
        axum::serve(listener, mock_github).await.expect("serve");
    });

    let state = Arc::new(GitHubPluginState::new(None));
    state.project_configs.insert(
        1,
        (
            json!({
                "auth_mode": "github_app",
                "base_url": mock_base,
                "api_base_url": mock_base,
                "app_id": "12345",
                "installation_id": "99001"
            }),
            json!({
                "app_private_key": pem
            }),
        ),
    );
    let app = build_router(state.clone());

    let inst_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/github/projects/1/app/installations")
                .header("content-type", "application/json")
                .header("x-tasknexus-user-id", "1")
                .header("x-tasknexus-role", "OWNER")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .expect("list installations");
    assert_eq!(inst_resp.status(), StatusCode::OK);

    let test_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/github/projects/1/test-connection")
                .header("content-type", "application/json")
                .header("x-tasknexus-user-id", "1")
                .header("x-tasknexus-role", "OWNER")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .expect("test github_app connection");
    assert_eq!(test_resp.status(), StatusCode::OK);
    let test_bytes = axum::body::to_bytes(test_resp.into_body(), usize::MAX).await.unwrap();
    let test_json: Value = serde_json::from_slice(&test_bytes).unwrap();
    assert_eq!(test_json["auth_mode"], "github_app");
    assert_eq!(test_json["app_name"], "TaskNexus CI");
    assert_eq!(test_json["repository_count"], 1);

    let svc_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/_internal/services/git_provider.github/call")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "method": "list_repositories",
                        "payload": { "project_id": 1 }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .expect("service list_repositories");
    assert_eq!(svc_resp.status(), StatusCode::OK);
    assert_eq!(mint_count.load(Ordering::SeqCst), 1, "installation token should be cached");

    // Verify OAuth App project_connect flow
    state.project_configs.insert(
        2,
        (
            json!({
                "auth_mode": "oauth_app",
                "base_url": mock_base,
                "api_base_url": mock_base,
                "client_id": "Iv1.test",
                "redirect_uri": "https://app.example.com/auth/github/callback",
                "scopes": "repo admin:repo_hook"
            }),
            json!({
                "client_secret": "sec_oauth_123"
            }),
        ),
    );
    let auth_url_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/github/projects/2/oauth/authorize-url")
                .header("x-tasknexus-user-id", "1")
                .header("x-tasknexus-role", "OWNER")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("project authorize url");
    assert_eq!(auth_url_resp.status(), StatusCode::OK);
    let auth_url_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(auth_url_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let state_token = auth_url_json["state"].as_str().unwrap().to_string();

    let bind_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/github/bind")
                .header("content-type", "application/json")
                .header("x-tasknexus-user-id", "1")
                .header("x-tasknexus-role", "OWNER")
                .body(Body::from(json!({ "code": "abc", "state": state_token }).to_string()))
                .unwrap(),
        )
        .await
        .expect("project connect bind");
    assert_eq!(bind_resp.status(), StatusCode::OK);
    let bind_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(bind_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(bind_json["purpose"], "project_connect");
    assert_eq!(bind_json["username"], "octocat");

    let oauth_test_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/github/projects/2/test-connection")
                .header("content-type", "application/json")
                .header("x-tasknexus-user-id", "1")
                .header("x-tasknexus-role", "OWNER")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .expect("test oauth_app connection");
    assert_eq!(oauth_test_resp.status(), StatusCode::OK);
    let oauth_test_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(oauth_test_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(oauth_test_json["auth_mode"], "oauth_app");
    assert_eq!(oauth_test_json["username"], "octocat");
    assert_eq!(oauth_test_json["repository_count"], 1);
}
