use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::{Value, json};

use crate::GitHubPluginState;
use crate::github_api::{extract_github_error_detail, github_request};

const INSTALLATION_TOKEN_REFRESH_MARGIN_MINUTES: i64 = 5;

#[derive(Debug, Clone)]
pub struct CachedInstallationToken {
    pub token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
struct GitHubAppJwtClaims<'a> {
    iat: i64,
    exp: i64,
    iss: &'a str,
}

pub fn normalize_pem_key(raw_pem: &str) -> String {
    raw_pem
        .trim()
        .replace("\r\n", "\n")
        .replace("\\n", "\n")
}

pub fn generate_app_jwt(app_id: &str, private_key_pem: &str) -> Result<String, String> {
    let clean_app_id = app_id.trim();
    if clean_app_id.is_empty() {
        return Err("缺少 GitHub App ID。".to_string());
    }
    let normalized_pem = normalize_pem_key(private_key_pem);
    if normalized_pem.is_empty() {
        return Err("缺少 GitHub App Private Key（PEM 私钥）。".to_string());
    }
    let encoding_key = EncodingKey::from_rsa_pem(normalized_pem.as_bytes()).map_err(|error| {
        format!("GitHub App Private Key PEM 格式无效（需为 PKCS#1 或 PKCS#8 RSA 私钥）：{error}")
    })?;
    let now = Utc::now().timestamp();
    let claims = GitHubAppJwtClaims {
        iat: now - 60,
        exp: now + 540,
        iss: clean_app_id,
    };
    encode(&Header::new(Algorithm::RS256), &claims, &encoding_key)
        .map_err(|error| format!("签发 GitHub App JWT 失败：{error}"))
}

pub async fn fetch_app_info(
    http_client: &reqwest::Client,
    api_base_url: &str,
    app_id: &str,
    private_key_pem: &str,
) -> Result<Value, (StatusCode, String)> {
    let jwt = generate_app_jwt(app_id, private_key_pem)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let url = format!("{}/app", api_base_url.trim_end_matches('/'));
    let resp = github_request(http_client, reqwest::Method::GET, &url, &jwt)
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub App API 失败：{error}")))?;
    let status = resp.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_REQUEST,
            format!("GitHub App JWT 鉴权失败，请检查 App ID 与私钥是否匹配：{detail}"),
        ));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("读取 GitHub App 信息失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    resp.json::<Value>()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub App 响应失败：{error}")))
}

pub async fn list_app_installations(
    http_client: &reqwest::Client,
    api_base_url: &str,
    app_id: &str,
    private_key_pem: &str,
) -> Result<Vec<Value>, (StatusCode, String)> {
    let jwt = generate_app_jwt(app_id, private_key_pem)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let url = format!("{}/app/installations", api_base_url.trim_end_matches('/'));
    let resp = github_request(http_client, reqwest::Method::GET, &url, &jwt)
        .query(&[("per_page", "100")])
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("连接 GitHub 获取安装列表失败：{error}")))?;
    let status = resp.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_REQUEST,
            format!("GitHub App JWT 鉴权失败，请检查 App ID 与私钥是否匹配：{detail}"),
        ));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("获取 GitHub App 安装列表失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    let parsed: Value = resp
        .json()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("解析 GitHub App 安装列表失败：{error}")))?;
    let items = parsed
        .as_array()
        .map(|list| {
            list.iter()
                .map(|entry| {
                    let id = entry
                        .get("id")
                        .map(|v| match v {
                            Value::Number(n) => n.to_string(),
                            Value::String(s) => s.trim().to_string(),
                            _ => String::new(),
                        })
                        .unwrap_or_default();
                    json!({
                        "id": id,
                        "account_login": entry.pointer("/account/login").and_then(Value::as_str).unwrap_or(""),
                        "account_type": entry.pointer("/account/type").and_then(Value::as_str).unwrap_or(""),
                        "account_avatar_url": entry.pointer("/account/avatar_url").and_then(Value::as_str).unwrap_or(""),
                        "target_type": entry.get("target_type").and_then(Value::as_str).unwrap_or(""),
                        "repository_selection": entry.get("repository_selection").and_then(Value::as_str).unwrap_or(""),
                        "html_url": entry.get("html_url").and_then(Value::as_str).unwrap_or("")
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(items)
}

pub async fn get_installation_access_token(
    state: &GitHubPluginState,
    api_base_url: &str,
    app_id: &str,
    installation_id: &str,
    private_key_pem: &str,
) -> Result<String, (StatusCode, String)> {
    let clean_base = api_base_url.trim_end_matches('/').to_string();
    let clean_app_id = app_id.trim().to_string();
    let clean_install_id = installation_id.trim().to_string();
    if clean_app_id.is_empty() || clean_install_id.is_empty() || private_key_pem.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "GitHub App 配置不完整，请先填写 App ID、Installation ID 与 Private Key。".to_string(),
        ));
    }

    let cache_key = (clean_base.clone(), clean_app_id.clone(), clean_install_id.clone());
    let refresh_deadline = Utc::now() + Duration::minutes(INSTALLATION_TOKEN_REFRESH_MARGIN_MINUTES);
    if let Some(cached) = state.installation_token_cache.get(&cache_key)
        && cached.expires_at > refresh_deadline
    {
        return Ok(cached.token.clone());
    }

    let jwt = generate_app_jwt(&clean_app_id, private_key_pem)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let url = format!("{clean_base}/app/installations/{clean_install_id}/access_tokens");
    let resp = github_request(&state.http_client, reqwest::Method::POST, &url, &jwt)
        .send()
        .await
        .map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("申请 GitHub App Installation Token 失败：{error}"),
            )
        })?;
    let status = resp.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_REQUEST,
            format!("GitHub App 换取安装令牌鉴权失败：{detail}"),
        ));
    }
    if status == StatusCode::NOT_FOUND {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("未找到 GitHub App Installation #{clean_install_id}，请确认应用已安装到目标组织/仓库。"),
        ));
    }
    if !status.is_success() {
        let detail = extract_github_error_detail(&resp.text().await.unwrap_or_default());
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("申请 GitHub App 安装令牌失败（HTTP {}）：{detail}", status.as_u16()),
        ));
    }
    let body: Value = resp.json().await.map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("解析 GitHub App 安装令牌响应失败：{error}"),
        )
    })?;
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if token.is_empty() {
        return Err((
            StatusCode::BAD_GATEWAY,
            "GitHub App 安装令牌响应缺少 token 字段。".to_string(),
        ));
    }
    let expires_at = body
        .get("expires_at")
        .and_then(Value::as_str)
        .and_then(|text| DateTime::parse_from_rfc3339(text.trim()).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| Utc::now() + Duration::minutes(55));
    state.installation_token_cache.insert(
        cache_key,
        CachedInstallationToken {
            token: token.clone(),
            expires_at,
        },
    );
    Ok(token)
}
