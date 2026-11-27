use serde::{Deserialize, Serialize};
use std::collections::HashSet;

// 个人版 / 标准官方客户端 (Antigravity IDE 默认)
// 构建时通过环境变量注入: GOOGLE_CLIENT_ID / GOOGLE_CLIENT_SECRET
const CLIENT_ID: &str = match option_env!("GOOGLE_CLIENT_ID") {
    Some(v) => v,
    None => "",
};
const CLIENT_SECRET: &str = match option_env!("GOOGLE_CLIENT_SECRET") {
    Some(v) => v,
    None => "",
};

// 企业版 / Google Cloud (Vertex AI) 官方客户端（对齐 Antigravity-Manager）
// 构建时通过环境变量注入: GCP_CLIENT_ID / GCP_CLIENT_SECRET
const GCP_CLIENT_ID: &str = match option_env!("GCP_CLIENT_ID") {
    Some(v) => v,
    None => "",
};
const GCP_CLIENT_SECRET: &str = match option_env!("GCP_CLIENT_SECRET") {
    Some(v) => v,
    None => "",
};

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

pub const DEFAULT_OAUTH_CLIENT_KEY: &str = "antigravity_enterprise";
pub const BUILTIN_GCP_CLIENT_KEY: &str = "antigravity_gcp";
const OAUTH_CLIENTS_ENV: &str = "ANTIGRAVITY_OAUTH_CLIENTS";
const TOKEN_REFRESH_SKEW_SECONDS: i64 = 900;
pub const AICODE_SCOPE: &str = "https://www.googleapis.com/auth/aicode";

// Match Antigravity-Manager's native OAuth UA and known-stable fallback.
// Do not run version probes or remote discovery on the authorization path.
const NATIVE_OAUTH_USER_AGENT: &str = "vscode/1.X.X (Antigravity/4.3.0)";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthClientDescriptor {
    pub key: String,
    pub label: String,
    pub client_id: String,
    pub is_builtin: bool,
    pub is_gcp_tos: bool,
}

#[derive(Debug, Clone)]
struct OAuthClientConfig {
    key: String,
    label: String,
    client_id: String,
    client_secret: String,
    is_builtin: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub expires_in: i64,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(skip)]
    pub oauth_client_key: Option<String>,
}

pub fn scope_lacks_aicode(scope: Option<&str>) -> bool {
    let Some(scope) = scope.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    !scope
        .split_whitespace()
        .any(|item| item.eq_ignore_ascii_case(AICODE_SCOPE))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserInfo {
    #[serde(default)]
    pub id: Option<String>,
    pub email: String,
    pub name: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub picture: Option<String>,
}

impl UserInfo {
    pub fn get_display_name(&self) -> Option<String> {
        if let Some(name) = &self.name {
            if !name.trim().is_empty() {
                return Some(name.clone());
            }
        }

        match (&self.given_name, &self.family_name) {
            (Some(given), Some(family)) => Some(format!("{} {}", given, family)),
            (Some(given), None) => Some(given.clone()),
            (None, Some(family)) => Some(family.clone()),
            (None, None) => None,
        }
    }
}

fn normalize_oauth_client_key(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "personal" | "standard" | "default" | "antigravity_personal" => {
            DEFAULT_OAUTH_CLIENT_KEY.to_string()
        }
        "enterprise" | "gcp" | "vertex" | "vertex_ai" => BUILTIN_GCP_CLIENT_KEY.to_string(),
        _ => normalized,
    }
}

pub fn is_gcp_enterprise_client(client_key: Option<&str>) -> bool {
    let Some(key) = client_key.map(str::trim).filter(|k| !k.is_empty()) else {
        return false;
    };
    let lower = normalize_oauth_client_key(key);
    lower == BUILTIN_GCP_CLIENT_KEY || lower.contains("gcp") || lower.contains("vertex")
}

fn configured_clients() -> Vec<OAuthClientConfig> {
    let mut clients = vec![
        OAuthClientConfig {
            key: DEFAULT_OAUTH_CLIENT_KEY.to_string(),
            label: "Antigravity (Standard / Personal)".to_string(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            is_builtin: true,
        },
        OAuthClientConfig {
            key: BUILTIN_GCP_CLIENT_KEY.to_string(),
            label: "Google Cloud / Vertex AI (Enterprise)".to_string(),
            client_id: GCP_CLIENT_ID.to_string(),
            client_secret: GCP_CLIENT_SECRET.to_string(),
            is_builtin: true,
        },
    ];

    if let Ok(raw_extra) = std::env::var(OAUTH_CLIENTS_ENV) {
        for entry in raw_extra.split(';') {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parts: Vec<&str> = trimmed.split('|').map(str::trim).collect();
            if parts.len() < 3 || parts[0].is_empty() || parts[1].is_empty() || parts[2].is_empty()
            {
                continue;
            }
            let key = normalize_oauth_client_key(parts[0]);
            let label = if parts.len() >= 4 && !parts[3].is_empty() {
                parts[3].to_string()
            } else {
                key.clone()
            };
            let cfg = OAuthClientConfig {
                key: key.clone(),
                label,
                client_id: parts[1].to_string(),
                client_secret: parts[2].to_string(),
                is_builtin: false,
            };
            if let Some(pos) = clients.iter().position(|c| c.key == key) {
                clients[pos] = cfg;
            } else {
                clients.push(cfg);
            }
        }
    }

    clients
}

pub fn list_oauth_clients() -> Vec<OAuthClientDescriptor> {
    configured_clients()
        .into_iter()
        .map(|c| OAuthClientDescriptor {
            is_gcp_tos: is_gcp_enterprise_client(Some(&c.key)),
            key: c.key,
            label: c.label,
            client_id: c.client_id,
            is_builtin: c.is_builtin,
        })
        .collect()
}

fn select_oauth_client(preferred: Option<&str>) -> Result<OAuthClientConfig, String> {
    let clients = configured_clients();
    let Some(raw) = preferred.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(clients.into_iter().next().expect("builtin client exists"));
    };
    let normalized = normalize_oauth_client_key(raw);
    clients
        .into_iter()
        .find(|c| c.key == normalized)
        .ok_or_else(|| {
            format!(
                "未知 OAuth client: {}，支持 {} / {}",
                raw, DEFAULT_OAUTH_CLIENT_KEY, BUILTIN_GCP_CLIENT_KEY
            )
        })
}

fn candidate_clients(preferred: Option<&str>) -> Vec<OAuthClientConfig> {
    let all = configured_clients();
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(raw) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = normalize_oauth_client_key(raw);
        if let Some(found) = all.iter().find(|c| c.key == normalized) {
            if seen.insert(found.key.clone()) {
                out.push(found.clone());
            }
        }
    }
    for client in all {
        if seen.insert(client.key.clone()) {
            out.push(client);
        }
    }
    out
}

fn is_client_mismatch_error(status: reqwest::StatusCode, error_text: &str) -> bool {
    let lower = error_text.to_ascii_lowercase();
    lower.contains("unauthorized_client")
        || lower.contains("invalid_client")
        || (status == reqwest::StatusCode::BAD_REQUEST && lower.contains("invalid_grant"))
        || status == reqwest::StatusCode::UNAUTHORIZED
        || status == reqwest::StatusCode::FORBIDDEN
}

fn is_transient_exchange_error(status: Option<reqwest::StatusCode>) -> bool {
    match status {
        None => true,
        Some(s) if s.is_server_error() => true,
        Some(s) if s == reqwest::StatusCode::TOO_MANY_REQUESTS => true,
        _ => false,
    }
}

/// 生成 OAuth 授权 URL（支持指定官方个人客户端或企业 GCP Vertex AI 客户端）
pub fn get_auth_url_with_client(
    redirect_uri: &str,
    state: Option<&str>,
    client_key: Option<&str>,
) -> Result<(String, String), String> {
    let client = select_oauth_client(client_key)?;
    let scopes = vec![
        "openid",
        "https://www.googleapis.com/auth/cloud-platform",
        "https://www.googleapis.com/auth/userinfo.email",
        "https://www.googleapis.com/auth/userinfo.profile",
        "https://www.googleapis.com/auth/cclog",
        "https://www.googleapis.com/auth/experimentsandconfigs",
        // Required by Antigravity voice transcription & recent AGY CLI releases.
        "https://www.googleapis.com/auth/aicode",
    ]
    .join(" ");

    let mut params = vec![
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", &scopes),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("include_granted_scopes", "true"),
    ];

    if let Some(state) = state.filter(|value| !value.trim().is_empty()) {
        params.push(("state", state));
    }

    let url = url::Url::parse_with_params(AUTH_URL, &params)
        .map_err(|e| format!("无效的 Auth URL: {}", e))?;
    Ok((url.to_string(), client.key))
}

/// 生成 OAuth 授权 URL（使用默认客户端）
pub fn get_auth_url(redirect_uri: &str, state: Option<&str>) -> String {
    get_auth_url_with_client(redirect_uri, state, None)
        .map(|(url, _)| url)
        .expect("默认 OAuth client 配置无效")
}

async fn exchange_code_once(
    client: &reqwest::Client,
    token_url: &str,
    code: &str,
    redirect_uri: &str,
    client_cfg: &OAuthClientConfig,
) -> Result<TokenResponse, (Option<reqwest::StatusCode>, String)> {
    let params = [
        ("client_id", client_cfg.client_id.as_str()),
        ("client_secret", client_cfg.client_secret.as_str()),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
    ];

    let mut last_status = None;
    let mut last_err = String::new();
    for attempt in 1..=3 {
        if attempt > 1 {
            tokio::time::sleep(std::time::Duration::from_millis((attempt - 1) as u64 * 500)).await;
        }
        let response = match client
            .post(token_url)
            .header(reqwest::header::USER_AGENT, NATIVE_OAUTH_USER_AGENT)
            .form(&params)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                last_status = None;
                last_err = format!("Token 交换请求失败: {}", e);
                continue;
            }
        };

        let status = response.status();
        if status.is_success() {
            let mut token_res = response
                .json::<TokenResponse>()
                .await
                .map_err(|e| (None, format!("Token 解析失败: {}", e)))?;
            token_res.oauth_client_key = Some(client_cfg.key.clone());
            return Ok(token_res);
        }

        let error_text = response.text().await.unwrap_or_default();
        last_status = Some(status);
        last_err = format!("Token 交换失败 ({})，body_len={}: {}", status, error_text.len(), error_text);
        if !is_transient_exchange_error(Some(status)) {
            break;
        }
    }

    Err((last_status, last_err))
}

/// 使用 Authorization Code 交换 Token（支持指定 OAuth client 并在客户端不匹配时自动回退）
pub async fn exchange_code_with_client(
    code: &str,
    redirect_uri: &str,
    preferred_client_key: Option<&str>,
) -> Result<TokenResponse, String> {
    crate::modules::logger::log_info(&format!(
        "开始 Token 交换, redirect_uri: {}, client: {}",
        redirect_uri,
        preferred_client_key.unwrap_or(DEFAULT_OAUTH_CLIENT_KEY)
    ));
    let client = crate::utils::http::create_client(20);
    let candidates = candidate_clients(preferred_client_key);
    let mut errors = Vec::new();

    for (idx, cfg) in candidates.iter().enumerate() {
        match exchange_code_once(&client, TOKEN_URL, code, redirect_uri, cfg).await {
            Ok(token_res) => {
                if idx > 0 {
                    crate::modules::logger::log_info(&format!(
                        "OAuth Token 交换通过回退客户端 [{}] 成功",
                        cfg.key
                    ));
                }
                if token_res.refresh_token.is_some() {
                    crate::modules::logger::log_info("Token 交换成功, 获取到 refresh_token");
                } else {
                    crate::modules::logger::log_warn(
                        "警告: Google 未返回 refresh_token, 可能之前已授权过此应用",
                    );
                }
                return Ok(token_res);
            }
            Err((status_opt, err_msg)) => {
                errors.push(format!("{} => {}", cfg.key, err_msg));
                let can_fallback = status_opt
                    .map(|status| is_client_mismatch_error(status, &err_msg))
                    .unwrap_or(false);
                if can_fallback {
                    continue;
                }
                crate::modules::logger::log_error(&err_msg);
                return Err(err_msg);
            }
        }
    }

    let msg = format!("Token 交换失败: {}", errors.join(" | "));
    crate::modules::logger::log_error(&msg);
    Err(msg)
}

/// 使用 Authorization Code 交换 Token（默认客户端）
pub async fn exchange_code(code: &str, redirect_uri: &str) -> Result<TokenResponse, String> {
    exchange_code_with_client(code, redirect_uri, None).await
}

/// 使用 refresh_token 刷新 access_token（自动在个人版 / 企业 GCP 客户端间回退识别）
pub async fn refresh_access_token(refresh_token: &str) -> Result<TokenResponse, String> {
    refresh_access_token_with_client(refresh_token, None).await
}

/// 使用指定 OAuth client 刷新 access_token；若客户端不匹配则自动回退到其余内置客户端。
pub async fn refresh_access_token_with_client(
    refresh_token: &str,
    oauth_client_key: Option<&str>,
) -> Result<TokenResponse, String> {
    let client = crate::utils::http::create_client(20);
    refresh_access_token_with_fallback_at(&client, TOKEN_URL, refresh_token, oauth_client_key).await
}

async fn refresh_access_token_with_fallback_at(
    client: &reqwest::Client,
    token_url: &str,
    refresh_token: &str,
    oauth_client_key: Option<&str>,
) -> Result<TokenResponse, String> {
    // 若调用方显式指定了未知 client_key，立即报错保持严格契约。
    if let Some(raw) = oauth_client_key.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = select_oauth_client(Some(raw))?;
    }

    let candidates = candidate_clients(oauth_client_key);
    let mut attempt_errors = Vec::new();

    for (idx, cfg) in candidates.iter().enumerate() {
        match refresh_access_token_single_at(client, token_url, refresh_token, cfg).await {
            Ok(token_data) => {
                if idx > 0 {
                    crate::modules::logger::log_info(&format!(
                        "[OAuth] Refresh Token 通过回退客户端 [{}] 刷新成功",
                        cfg.key
                    ));
                }
                return Ok(token_data);
            }
            Err((status_opt, err_msg)) => {
                let can_fallback = status_opt
                    .map(|status| is_client_mismatch_error(status, &err_msg))
                    .unwrap_or(false);
                attempt_errors.push(format!("{} => {}", cfg.key, err_msg));
                if can_fallback && idx + 1 < candidates.len() {
                    crate::modules::logger::log_warn(&format!(
                        "[OAuth] 客户端 [{}] 刷新失败，自动尝试下一个 OAuth 客户端: {}",
                        cfg.key, err_msg
                    ));
                    continue;
                }
                return Err(err_msg);
            }
        }
    }

    Err(format!(
        "刷新失败（所有 OAuth 客户端均尝试失败）: {}",
        attempt_errors.join(" | ")
    ))
}

async fn refresh_access_token_at(
    client: &reqwest::Client,
    token_url: &str,
    refresh_token: &str,
    oauth_client_key: Option<&str>,
) -> Result<TokenResponse, String> {
    let cfg = select_oauth_client(oauth_client_key)?;
    refresh_access_token_single_at(client, token_url, refresh_token, &cfg)
        .await
        .map_err(|(_, err)| err)
}

async fn refresh_access_token_single_at(
    client: &reqwest::Client,
    token_url: &str,
    refresh_token: &str,
    cfg: &OAuthClientConfig,
) -> Result<TokenResponse, (Option<reqwest::StatusCode>, String)> {
    let params = [
        ("client_id", cfg.client_id.as_str()),
        ("client_secret", cfg.client_secret.as_str()),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];

    for attempt in 0..2 {
        let response = client
            .post(token_url)
            .header(reqwest::header::USER_AGENT, NATIVE_OAUTH_USER_AGENT)
            .form(&params)
            .send()
            .await
            .map_err(|e| (None, format!("刷新请求失败: {}", e)))?;

        let status = response.status();
        if status.is_success() {
            let mut token_data = response
                .json::<TokenResponse>()
                .await
                .map_err(|e| (None, format!("刷新数据解析失败: {}", e)))?;
            token_data.oauth_client_key = Some(cfg.key.clone());
            if scope_lacks_aicode(token_data.scope.as_deref()) {
                crate::modules::logger::log_warn(
                    "[OAuth] 当前 refresh_token 缺少 https://www.googleapis.com/auth/aicode 权限，Antigravity 2.35+ 桌面端启动后可能会自动退出登录，建议通过 OAuth 重新授权该账号",
                );
            }
            return Ok(token_data);
        }

        let error_text = response.text().await.unwrap_or_default();
        let invalid_grant = serde_json::from_str::<serde_json::Value>(&error_text)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .and_then(|e| e.as_str())
                    .map(str::to_owned)
            })
            .as_deref()
            == Some("invalid_grant");
        if attempt == 0 && invalid_grant {
            crate::modules::logger::log_warn("OAuth invalid_grant，短暂退避后再次确认");
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            continue;
        }
        return Err((Some(status), format!("刷新失败: {}", error_text)));
    }
    unreachable!("OAuth refresh attempts are bounded")
}

/// 获取用户信息
pub async fn get_user_info(access_token: &str) -> Result<UserInfo, String> {
    let client = crate::utils::http::create_client(15);

    let response = client
        .get(USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("用户信息请求失败: {}", e))?;

    if response.status().is_success() {
        response
            .json::<UserInfo>()
            .await
            .map_err(|e| format!("用户信息解析失败: {}", e))
    } else {
        let error_text = response.text().await.unwrap_or_default();
        Err(format!("获取用户信息失败: {}", error_text))
    }
}

/// 检查并在需要时刷新 Token
pub async fn ensure_fresh_token(
    current_token: &crate::models::TokenData,
) -> Result<crate::models::TokenData, String> {
    let now = chrono::Local::now().timestamp();

    if !token_needs_refresh(current_token.expiry_timestamp, now) {
        return Ok(current_token.clone());
    }

    crate::modules::logger::log_info("Token 即将过期，正在刷新...");
    let response = refresh_access_token_with_client(
        &current_token.refresh_token,
        current_token.oauth_client_key.as_deref(),
    )
    .await?;

    Ok(build_refreshed_token(current_token, response))
}

fn build_refreshed_token(
    current_token: &crate::models::TokenData,
    response: TokenResponse,
) -> crate::models::TokenData {
    let is_gcp = is_gcp_enterprise_client(response.oauth_client_key.as_deref());
    let mut token = crate::models::TokenData::new(
        response.access_token,
        response
            .refresh_token
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| current_token.refresh_token.clone()),
        response.expires_in,
        current_token.email.clone(),
        current_token.project_id.clone(),
        current_token.session_id.clone(),
    )
    .with_oauth_metadata(
        response.oauth_client_key,
        response.id_token.or_else(|| current_token.id_token.clone()),
    )
    .with_granted_scopes(
        response
            .scope
            .or_else(|| current_token.granted_scopes.clone()),
    );
    token.is_gcp_tos = if is_gcp {
        Some(true)
    } else {
        current_token.is_gcp_tos
    };
    token
}

fn token_needs_refresh(expiry_timestamp: i64, now: i64) -> bool {
    expiry_timestamp <= now + TOKEN_REFRESH_SKEW_SECONDS
}

#[cfg(test)]
#[path = "../../../../src-tauri/src/modules/oauth_tests.rs"]
mod tests;
