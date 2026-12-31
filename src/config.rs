use serde_json::{Map, Value, json};
use sqlx::Row;
use url::Url;

use crate::GitHubPluginState;
use crate::crypto::{decrypt_host_secret, encrypt_host_secret, mask_secret};
use crate::github_app::normalize_pem_key;

pub const PLUGIN_ID: &str = "github";
pub const DEFAULT_BASE_URL: &str = "https://github.com";
pub const DEFAULT_API_BASE_URL: &str = "https://api.github.com";
pub const DEFAULT_GITHUB_SCOPES: &str = "repo read:user user:email workflow admin:repo_hook";
pub const AUTH_MODE_OAUTH_APP: &str = "oauth_app";
pub const AUTH_MODE_GITHUB_APP: &str = "github_app";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAuthMode {
    OAuthApp,
    GitHubApp,
}

impl GitHubAuthMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "" | "oauth_app" => Ok(Self::OAuthApp),
            "github_app" => Ok(Self::GitHubApp),
            other => Err(format!(
                "不支持的 GitHub 认证模式：{other}（仅支持 oauth_app 或 github_app）。"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OAuthApp => AUTH_MODE_OAUTH_APP,
            Self::GitHubApp => AUTH_MODE_GITHUB_APP,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitHubProjectCredentials {
    pub auth_mode: GitHubAuthMode,
    pub base_url: String,
    pub api_base_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub scopes: String,
    pub app_id: String,
    pub installation_id: String,
    pub app_private_key: String,
    pub project_oauth_token: String,
    pub project_oauth_refresh_token: String,
    pub project_oauth_username: String,
    pub project_oauth_avatar_url: String,
    pub project_oauth_web_url: String,
    pub project_oauth_connected_at: String,
    pub project_oauth_expires_at: String,
    pub webhook_secret: String,
    pub configured: bool,
    pub github_app_configured: bool,
    pub has_app_private_key: bool,
    pub has_project_oauth_token: bool,
    pub has_webhook_secret: bool,
}

impl GitHubProjectCredentials {
    pub fn is_project_auth_ready(&self) -> bool {
        match self.auth_mode {
            GitHubAuthMode::OAuthApp => self.has_project_oauth_token,
            GitHubAuthMode::GitHubApp => self.github_app_configured,
        }
    }
}

pub fn default_github_project_config() -> Value {
    json!({
        "auth_mode": AUTH_MODE_OAUTH_APP,
        "base_url": DEFAULT_BASE_URL,
        "api_base_url": "",
        "client_id": "",
        "redirect_uri": "",
        "scopes": DEFAULT_GITHUB_SCOPES,
        "app_id": "",
        "installation_id": "",
        "project_oauth_username": "",
        "project_oauth_avatar_url": "",
        "project_oauth_web_url": "",
        "project_oauth_connected_at": "",
        "project_oauth_expires_at": ""
    })
}

pub fn normalize_github_base_url(raw_url: Option<&str>) -> String {
    let trimmed = raw_url.unwrap_or("").trim().trim_end_matches('/');
    if trimmed.is_empty() {
        DEFAULT_BASE_URL.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn derive_github_api_base_url(base_url: &str, explicit_api_base: Option<&str>) -> String {
    let explicit = explicit_api_base.unwrap_or("").trim().trim_end_matches('/');
    if !explicit.is_empty() {
        return explicit.to_string();
    }
    let normalized = normalize_github_base_url(Some(base_url));
    if let Ok(parsed) = Url::parse(&normalized) {
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        if host == "github.com" || host == "www.github.com" {
            return DEFAULT_API_BASE_URL.to_string();
        }
        if host == "api.github.com" {
            return normalized;
        }
    }
    if normalized.ends_with("/api/v3") {
        normalized
    } else {
        format!("{normalized}/api/v3")
    }
}

fn normalize_host_and_port(raw_url: &str) -> Option<(String, Option<u16>)> {
    let parsed = Url::parse(raw_url.trim()).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some((host, parsed.port()))
}

pub fn is_same_github_host(repository_url: &str, base_url: &str) -> bool {
    let Some(repository_host) = normalize_host_and_port(repository_url) else {
        return false;
    };
    let Some(base_host) = normalize_host_and_port(base_url) else {
        return false;
    };
    repository_host == base_host
}

fn string_field(object: &Map<String, Value>, key: &str) -> String {
    match object.get(key) {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(num)) => num.to_string(),
        _ => String::new(),
    }
}

pub fn normalize_github_project_config(raw_config: &Value) -> Result<Value, String> {
    if raw_config.is_null() || raw_config.as_str() == Some("") {
        return Ok(default_github_project_config());
    }
    let Some(object) = raw_config.as_object() else {
        return Err("GitHub 项目配置必须是 JSON 对象。".to_string());
    };
    let auth_mode = GitHubAuthMode::parse(object.get("auth_mode").and_then(Value::as_str))?;
    let raw_base = object
        .get("base_url")
        .or_else(|| object.get("github_url"))
        .and_then(Value::as_str);
    let base_url = normalize_github_base_url(raw_base);
    if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
        return Err("base_url 必须以 http:// 或 https:// 开头。".to_string());
    }
    let api_base_url = string_field(object, "api_base_url")
        .trim_end_matches('/')
        .to_string();
    if !api_base_url.is_empty()
        && !api_base_url.starts_with("http://")
        && !api_base_url.starts_with("https://")
    {
        return Err("api_base_url 必须以 http:// 或 https:// 开头。".to_string());
    }
    let client_id = string_field(object, "client_id");
    let redirect_uri = string_field(object, "redirect_uri");
    if !redirect_uri.is_empty()
        && !redirect_uri.starts_with("http://")
        && !redirect_uri.starts_with("https://")
    {
        return Err("redirect_uri 必须以 http:// 或 https:// 开头。".to_string());
    }
    let scopes = match object.get("scopes") {
        None | Some(Value::Null) => DEFAULT_GITHUB_SCOPES.to_string(),
        Some(Value::String(text)) => text.split_whitespace().collect::<Vec<&str>>().join(" "),
        Some(other) => other
            .to_string()
            .split_whitespace()
            .collect::<Vec<&str>>()
            .join(" "),
    };
    let app_id = string_field(object, "app_id");
    let installation_id = string_field(object, "installation_id");

    Ok(json!({
        "auth_mode": auth_mode.as_str(),
        "base_url": base_url,
        "api_base_url": api_base_url,
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "scopes": scopes,
        "app_id": app_id,
        "installation_id": installation_id,
        "project_oauth_username": string_field(object, "project_oauth_username"),
        "project_oauth_avatar_url": string_field(object, "project_oauth_avatar_url"),
        "project_oauth_web_url": string_field(object, "project_oauth_web_url"),
        "project_oauth_connected_at": string_field(object, "project_oauth_connected_at"),
        "project_oauth_expires_at": string_field(object, "project_oauth_expires_at")
    }))
}

pub fn is_github_credentials_complete(config: &Value, client_secret: &str) -> bool {
    let client_id = config
        .get("client_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let redirect_uri = config
        .get("redirect_uri")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    !client_id.is_empty() && !client_secret.trim().is_empty() && !redirect_uri.is_empty()
}

pub fn is_github_app_complete(config: &Value, private_key: &str) -> bool {
    let app_id = config
        .get("app_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let installation_id = config
        .get("installation_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    !app_id.is_empty() && !installation_id.is_empty() && !private_key.trim().is_empty()
}

pub fn build_credentials_from_maps(config: &Value, secrets: &Value) -> GitHubProjectCredentials {
    let empty_map = Map::new();
    let cfg_map = config.as_object().unwrap_or(&empty_map);
    let auth_mode = GitHubAuthMode::parse(config.get("auth_mode").and_then(Value::as_str))
        .unwrap_or(GitHubAuthMode::OAuthApp);
    let base_url = normalize_github_base_url(
        config
            .get("base_url")
            .or_else(|| config.get("github_url"))
            .and_then(Value::as_str),
    );
    let api_base_url = derive_github_api_base_url(
        &base_url,
        config.get("api_base_url").and_then(Value::as_str),
    );
    let client_id = string_field(cfg_map, "client_id");
    let redirect_uri = string_field(cfg_map, "redirect_uri");
    let scopes = match config.get("scopes").and_then(Value::as_str) {
        Some(value) => value.split_whitespace().collect::<Vec<&str>>().join(" "),
        None => DEFAULT_GITHUB_SCOPES.to_string(),
    };
    let app_id = string_field(cfg_map, "app_id");
    let installation_id = string_field(cfg_map, "installation_id");

    let client_secret = secrets
        .get("client_secret")
        .or_else(|| secrets.get("client_secret_encrypted"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let app_private_key = normalize_pem_key(
        secrets
            .get("app_private_key")
            .or_else(|| secrets.get("app_private_key_encrypted"))
            .and_then(Value::as_str)
            .unwrap_or(""),
    );
    let project_oauth_token = secrets
        .get("project_oauth_token")
        .or_else(|| secrets.get("project_oauth_token_encrypted"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let project_oauth_refresh_token = secrets
        .get("project_oauth_refresh_token")
        .or_else(|| secrets.get("project_oauth_refresh_token_encrypted"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let webhook_secret = secrets
        .get("webhook_secret")
        .or_else(|| secrets.get("webhook_secret_encrypted"))
        .or_else(|| config.get("webhook_secret"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let configured = !client_id.is_empty() && !client_secret.is_empty() && !redirect_uri.is_empty();
    let has_app_private_key = !app_private_key.is_empty();
    let github_app_configured = !app_id.is_empty() && !installation_id.is_empty() && has_app_private_key;
    let has_project_oauth_token = !project_oauth_token.is_empty();
    let has_webhook_secret = !webhook_secret.is_empty();

    GitHubProjectCredentials {
        auth_mode,
        base_url,
        api_base_url,
        client_id,
        client_secret,
        redirect_uri,
        scopes,
        app_id,
        installation_id,
        app_private_key,
        project_oauth_token,
        project_oauth_refresh_token,
        project_oauth_username: string_field(cfg_map, "project_oauth_username"),
        project_oauth_avatar_url: string_field(cfg_map, "project_oauth_avatar_url"),
        project_oauth_web_url: string_field(cfg_map, "project_oauth_web_url"),
        project_oauth_connected_at: string_field(cfg_map, "project_oauth_connected_at"),
        project_oauth_expires_at: string_field(cfg_map, "project_oauth_expires_at"),
        webhook_secret,
        configured,
        github_app_configured,
        has_app_private_key,
        has_project_oauth_token,
        has_webhook_secret,
    }
}

async fn resolve_secret_from_map(
    http_client: &reqwest::Client,
    host_url: &str,
    secrets: &Value,
    encrypted_key: &str,
    plain_key: &str,
) -> Result<String, String> {
    if let Some(encrypted) = secrets
        .get(encrypted_key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return decrypt_host_secret(http_client, host_url, encrypted).await;
    }
    if let Some(plain) = secrets
        .get(plain_key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(plain.to_string());
    }
    Ok(String::new())
}

pub async fn serialize_config_with_secrets(
    http_client: &reqwest::Client,
    host_url: &str,
    raw_config: &Value,
    raw_secrets: &Value,
) -> Result<Value, String> {
    let normalized = normalize_github_project_config(raw_config)?;
    let client_secret = resolve_secret_from_map(
        http_client,
        host_url,
        raw_secrets,
        "client_secret_encrypted",
        "client_secret",
    )
    .await?;
    let app_private_key = resolve_secret_from_map(
        http_client,
        host_url,
        raw_secrets,
        "app_private_key_encrypted",
        "app_private_key",
    )
    .await?;
    let project_oauth_token = resolve_secret_from_map(
        http_client,
        host_url,
        raw_secrets,
        "project_oauth_token_encrypted",
        "project_oauth_token",
    )
    .await?;
    let webhook_secret = resolve_secret_from_map(
        http_client,
        host_url,
        raw_secrets,
        "webhook_secret_encrypted",
        "webhook_secret",
    )
    .await?;

    let mut result = normalized.as_object().cloned().unwrap_or_default();
    let has_client_secret = !client_secret.is_empty();
    let has_app_private_key = !app_private_key.is_empty();
    let has_project_oauth_token = !project_oauth_token.is_empty();
    let has_webhook_secret = !webhook_secret.is_empty();
    let auth_mode = GitHubAuthMode::parse(normalized.get("auth_mode").and_then(Value::as_str))
        .unwrap_or(GitHubAuthMode::OAuthApp);
    let github_app_configured = is_github_app_complete(&normalized, &app_private_key);
    let project_auth_ready = match auth_mode {
        GitHubAuthMode::OAuthApp => has_project_oauth_token,
        GitHubAuthMode::GitHubApp => github_app_configured,
    };

    result.insert("client_secret".to_string(), json!(mask_secret(&client_secret)));
    result.insert("has_client_secret".to_string(), json!(has_client_secret));
    result.insert(
        "app_private_key".to_string(),
        json!(if has_app_private_key { "-----BEGIN RSA PRIVATE KEY-----***" } else { "" }),
    );
    result.insert("has_app_private_key".to_string(), json!(has_app_private_key));
    result.insert("github_app_configured".to_string(), json!(github_app_configured));
    result.insert("has_project_oauth_token".to_string(), json!(has_project_oauth_token));
    result.insert("project_auth_ready".to_string(), json!(project_auth_ready));
    result.insert("webhook_secret".to_string(), json!(mask_secret(&webhook_secret)));
    result.insert("has_webhook_secret".to_string(), json!(has_webhook_secret));
    result.insert(
        "configured".to_string(),
        json!(is_github_credentials_complete(&normalized, &client_secret)),
    );
    Ok(Value::Object(result))
}

struct SecretFieldSpec<'a> {
    encrypted_key: &'a str,
    field_names: &'a [&'a str],
    clear_flags: &'a [&'a str],
    keep_flag: &'a str,
    normalize_pem: bool,
}

async fn apply_secret_update(
    http_client: &reqwest::Client,
    host_url: &str,
    incoming_object: &Map<String, Value>,
    next_secrets: &mut Map<String, Value>,
    spec: &SecretFieldSpec<'_>,
) -> Result<(), String> {
    let should_clear = spec.clear_flags.iter().any(|flag| {
        incoming_object
            .get(*flag)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    if should_clear {
        next_secrets.remove(spec.encrypted_key);
        return Ok(());
    }
    let incoming_field = spec
        .field_names
        .iter()
        .find_map(|field| incoming_object.get(*field));
    let Some(incoming_value) = incoming_field else {
        return Ok(());
    };
    let trimmed = incoming_value.as_str().unwrap_or("").trim();
    if !trimmed.is_empty() && !trimmed.ends_with("***") {
        let secret_to_store = if spec.normalize_pem {
            let normalized = normalize_pem_key(trimmed);
            jsonwebtoken::EncodingKey::from_rsa_pem(normalized.as_bytes()).map_err(|error| {
                format!("GitHub App Private Key 格式无效（需为 PKCS#1 或 PKCS#8 RSA PEM）：{error}")
            })?;
            normalized
        } else {
            trimmed.to_string()
        };
        let encrypted = encrypt_host_secret(http_client, host_url, &secret_to_store).await?;
        next_secrets.insert(spec.encrypted_key.to_string(), Value::String(encrypted));
    } else if trimmed.is_empty()
        && !incoming_object
            .get(spec.keep_flag)
            .and_then(Value::as_bool)
            .unwrap_or(true)
    {
        next_secrets.remove(spec.encrypted_key);
    }
    Ok(())
}

pub async fn validate_and_split_config(
    http_client: &reqwest::Client,
    host_url: &str,
    raw_config: &Value,
    existing_config: &Value,
    existing_secrets: &Value,
) -> Result<(Value, Value), String> {
    let Some(incoming_object) = raw_config.as_object() else {
        return Err("GitHub 项目配置必须是 JSON 对象。".to_string());
    };
    let base_existing = normalize_github_project_config(existing_config)?;
    let mut merged = base_existing.as_object().cloned().unwrap_or_default();
    for (key, value) in incoming_object {
        if matches!(
            key.as_str(),
            "project_oauth_username"
                | "project_oauth_avatar_url"
                | "project_oauth_web_url"
                | "project_oauth_connected_at"
                | "project_oauth_expires_at"
        ) {
            continue;
        }
        merged.insert(key.clone(), value.clone());
    }
    let mut normalized_config = normalize_github_project_config(&Value::Object(merged))?;
    let mut next_secrets = existing_secrets.as_object().cloned().unwrap_or_default();

    // Pure App mode: never store legacy manual PAT keys
    next_secrets.remove("access_token_encrypted");
    next_secrets.remove("access_token");

    if incoming_object
        .get("clear_project_oauth_token")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        next_secrets.remove("project_oauth_token_encrypted");
        next_secrets.remove("project_oauth_refresh_token_encrypted");
        if let Some(obj) = normalized_config.as_object_mut() {
            for key in [
                "project_oauth_username",
                "project_oauth_avatar_url",
                "project_oauth_web_url",
                "project_oauth_connected_at",
                "project_oauth_expires_at",
            ] {
                obj.insert(key.to_string(), json!(""));
            }
        }
    }

    let specs = [
        SecretFieldSpec {
            encrypted_key: "client_secret_encrypted",
            field_names: &["client_secret"],
            clear_flags: &["clear_client_secret"],
            keep_flag: "keep_existing_secret",
            normalize_pem: false,
        },
        SecretFieldSpec {
            encrypted_key: "app_private_key_encrypted",
            field_names: &["app_private_key", "private_key"],
            clear_flags: &["clear_app_private_key", "clear_private_key"],
            keep_flag: "keep_existing_app_private_key",
            normalize_pem: true,
        },
        SecretFieldSpec {
            encrypted_key: "webhook_secret_encrypted",
            field_names: &["webhook_secret"],
            clear_flags: &["clear_webhook_secret"],
            keep_flag: "keep_existing_webhook_secret",
            normalize_pem: false,
        },
    ];
    for spec in &specs {
        apply_secret_update(
            http_client,
            host_url,
            incoming_object,
            &mut next_secrets,
            spec,
        )
        .await?;
    }

    Ok((normalized_config, Value::Object(next_secrets)))
}

async fn decrypt_db_secrets(
    state: &GitHubPluginState,
    raw_secrets: &Value,
) -> Result<Value, String> {
    let mut secrets = raw_secrets.clone();
    for (encrypted_key, plain_key) in [
        ("client_secret_encrypted", "client_secret"),
        ("app_private_key_encrypted", "app_private_key"),
        ("project_oauth_token_encrypted", "project_oauth_token"),
        ("project_oauth_refresh_token_encrypted", "project_oauth_refresh_token"),
        ("webhook_secret_encrypted", "webhook_secret"),
    ] {
        if let Some(encrypted) = secrets
            .get(encrypted_key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
        {
            let plain = decrypt_host_secret(&state.http_client, &state.host_url, &encrypted).await?;
            if let Some(object) = secrets.as_object_mut() {
                object.insert(plain_key.to_string(), Value::String(plain));
            }
        }
    }
    Ok(secrets)
}

pub async fn load_project_credentials(
    state: &GitHubPluginState,
    project_id: i64,
) -> Result<GitHubProjectCredentials, String> {
    let host_config_url = format!(
        "{}/_internal/host/projects/{project_id}/plugins/{PLUGIN_ID}/config",
        state.host_url
    );
    if let Ok(response) = state.http_client.get(&host_config_url).send().await
        && response.status().is_success()
        && let Ok(parsed) = response.json::<Value>().await
    {
        let config = parsed.get("config").cloned().unwrap_or_else(|| json!({}));
        let secrets = parsed.get("secrets").cloned().unwrap_or_else(|| json!({}));
        let has_data = config.as_object().is_some_and(|map| !map.is_empty())
            || secrets.as_object().is_some_and(|map| !map.is_empty());
        if has_data {
            return Ok(build_credentials_from_maps(&config, &secrets));
        }
    }

    if let Some(pool) = &state.pool {
        let record = sqlx::query(
            "SELECT config, secrets FROM public.projects_projectpluginconfig
             WHERE project_id = $1 AND plugin_id = $2 LIMIT 1",
        )
        .bind(project_id)
        .bind(PLUGIN_ID)
        .fetch_optional(pool)
        .await
        .map_err(|error| format!("查询项目 GitHub 配置失败：{error}"))?;
        if let Some(row) = record {
            let config: Value = row.try_get("config").unwrap_or_else(|_| json!({}));
            let raw_secrets: Value = row.try_get("secrets").unwrap_or_else(|_| json!({}));
            let secrets = decrypt_db_secrets(state, &raw_secrets).await?;
            return Ok(build_credentials_from_maps(&config, &secrets));
        }
    }

    if let Some(mem) = state.project_configs.get(&project_id) {
        return Ok(build_credentials_from_maps(&mem.0, &mem.1));
    }

    Ok(build_credentials_from_maps(&json!({}), &json!({})))
}

pub async fn load_global_credentials(
    state: &GitHubPluginState,
) -> Result<GitHubProjectCredentials, String> {
    let host_config_url = format!("{}/_internal/host/plugins/{PLUGIN_ID}/config", state.host_url);
    if let Ok(response) = state.http_client.get(&host_config_url).send().await
        && response.status().is_success()
        && let Ok(parsed) = response.json::<Value>().await
    {
        let config = parsed.get("config").cloned().unwrap_or_else(|| json!({}));
        let secrets = parsed.get("secrets").cloned().unwrap_or_else(|| json!({}));
        let has_data = config.as_object().is_some_and(|map| !map.is_empty())
            || secrets.as_object().is_some_and(|map| !map.is_empty());
        if has_data {
            return Ok(build_credentials_from_maps(&config, &secrets));
        }
    }

    if let Some(pool) = &state.pool {
        let record = sqlx::query(
            "SELECT config, secrets FROM public.plugin_system_pluginglobalconfig
             WHERE plugin_id = $1 LIMIT 1",
        )
        .bind(PLUGIN_ID)
        .fetch_optional(pool)
        .await
        .map_err(|error| format!("查询全局 GitHub 配置失败：{error}"))?;
        if let Some(row) = record {
            let config: Value = row.try_get("config").unwrap_or_else(|_| json!({}));
            let raw_secrets: Value = row.try_get("secrets").unwrap_or_else(|_| json!({}));
            let secrets = decrypt_db_secrets(state, &raw_secrets).await?;
            return Ok(build_credentials_from_maps(&config, &secrets));
        }
    }

    Ok(build_credentials_from_maps(&json!({}), &json!({})))
}
