//! DeepSeek official authentication, balance/wallet query, and browser OAuth PKCE S256 flow.
//!
//! Mirrors `@deepseek-ai/dsh-deepseek-account-platform` & CC Switch's `dsh_account.rs` / `balance.rs`:
//! 1. Official DeepSeek Browser OAuth (PKCE S256 via `platform.deepseek.com/auth-api/v0/dsh/*`)
//!    returning `x-dsh-auth-token`, user profile (`/auth-api/v0/users/current`), and normal/bonus
//!    wallets (`/api/v0/users/get_user_summary`).
//! 2. Official DeepSeek Platform API Key (`sk-...`) balance query (`GET /user/balance`) and model
//!    discovery (`GET /models`).

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use crate::models::deepseek::{
    DeepSeekAccountPayload, DeepSeekOAuthStartResponse, DeepSeekWallet, DEEPSEEK_AUTH_MODE_API_KEY,
    DEEPSEEK_AUTH_MODE_OAUTH, DEEPSEEK_DEFAULT_API_BASE, DEEPSEEK_PLATFORM_ORIGIN,
};
use crate::modules::{deepseek_dsh_config, logger};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CALLBACK_PATH: &str = "/oauth/callback";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const UNAUTHORIZED_CODE: i64 = 40003;

const PAGE_DONE: &str = "<!doctype html><meta charset=utf-8><title>AI IDE Tools</title><body style=\"font-family:system-ui,-apple-system,sans-serif;padding:48px;background:#0f172a;color:#e2e8f0\"><h2>DeepSeek 登录成功 · Signed in</h2><p>账号已同步到 AI IDE Tools，可以关闭此页面并返回应用。<br>You can close this tab and return to AI IDE Tools.</p></body>";
const PAGE_FAILED: &str = "<!doctype html><meta charset=utf-8><title>AI IDE Tools</title><body style=\"font-family:system-ui,-apple-system,sans-serif;padding:48px;background:#0f172a;color:#fecaca\"><h2>DeepSeek 登录未完成 · Sign-in failed</h2><p>请返回 AI IDE Tools 查看错误提示并重试。<br>Please return to AI IDE Tools and try again.</p></body>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepSeekOAuthProfile {
    pub id: Option<String>,
    pub name: Option<String>,
    pub contact: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeepSeekOAuthSnapshot {
    pub expired: bool,
    pub profile: Option<DeepSeekOAuthProfile>,
    pub wallets: Vec<DeepSeekWallet>,
    pub bonus_wallets: Vec<DeepSeekWallet>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DeepSeekApiKeyBalanceSnapshot {
    pub is_valid: bool,
    pub is_available: Option<bool>,
    pub wallets: Vec<DeepSeekWallet>,
    pub bonus_wallets: Vec<DeepSeekWallet>,
    pub topped_up_wallets: Vec<DeepSeekWallet>,
    pub models: Vec<String>,
    pub error: Option<String>,
}

enum PlatformError {
    Unauthorized,
    Failed(String),
}

struct PendingOAuthFlow {
    login_id: String,
    auth_url: String,
    expires_in: u64,
    authorize_id: String,
    verifier: String,
    redirect_uri: String,
    manual_code_tx: Option<oneshot::Sender<String>>,
    outcome_rx: Option<oneshot::Receiver<Result<DeepSeekAccountPayload, String>>>,
    task: tokio::task::AbortHandle,
}

lazy_static::lazy_static! {
    static ref PENDING_OAUTH: Mutex<Option<PendingOAuthFlow>> = Mutex::new(None);
}

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

fn wire_locale() -> &'static str {
    let lang = crate::modules::config::get_user_config().language;
    if lang.to_ascii_lowercase().starts_with("zh") {
        "zh_CN"
    } else {
        "en_US"
    }
}

fn build_no_redirect_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| format!("创建 DeepSeek HTTP 客户端失败: {e}"))
}

fn build_api_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| format!("创建 DeepSeek API 客户端失败: {e}"))
}

fn identity_headers(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let offset = chrono::Local::now().offset().local_minus_utc();
    request
        .header("x-client-platform", "web")
        .header("x-client-bundle-id", "")
        .header("x-client-locale", wire_locale())
        .header("x-client-timezone-offset", offset.to_string())
        .timeout(REQUEST_TIMEOUT)
}

fn validated_origin(issuer: &str) -> Result<&'static str, String> {
    if issuer.trim_end_matches('/') == DEEPSEEK_PLATFORM_ORIGIN {
        Ok(DEEPSEEK_PLATFORM_ORIGIN)
    } else {
        Err("DeepSeek 登录凭据的 issuer 与官方平台不一致，请重新登录".to_string())
    }
}

fn platform_page(value: &str, expected_path: &str) -> Option<url::Url> {
    let parsed = url::Url::parse(value).ok()?;
    (parsed.origin().ascii_serialization() == DEEPSEEK_PLATFORM_ORIGIN
        && parsed.path() == expected_path
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none())
    .then_some(parsed)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn read_platform(request: reqwest::RequestBuilder) -> Result<Value, PlatformError> {
    let response = request
        .send()
        .await
        .map_err(|error| PlatformError::Failed(error.without_url().to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(PlatformError::Unauthorized);
    }
    if status.is_redirection() || !status.is_success() {
        return Err(PlatformError::Failed(format!("HTTP {}", status.as_u16())));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|error| PlatformError::Failed(error.without_url().to_string()))?;
    match body["code"].as_i64() {
        Some(0) => Ok(body["data"]["biz_data"].clone()),
        Some(UNAUTHORIZED_CODE) => Err(PlatformError::Unauthorized),
        code => Err(PlatformError::Failed(format!(
            "unexpected response code {}",
            code.map_or_else(|| "none".to_string(), |c| c.to_string())
        ))),
    }
}

async fn platform_request(
    request: reqwest::RequestBuilder,
    token: &str,
) -> Result<Value, PlatformError> {
    read_platform(identity_headers(request).header("x-dsh-auth-token", token)).await
}

async fn platform_call(method: &str, body: Value) -> Result<Value, PlatformError> {
    let client = build_no_redirect_client().map_err(PlatformError::Failed)?;
    read_platform(identity_headers(
        client
            .post(format!("{DEEPSEEK_PLATFORM_ORIGIN}/auth-api/v0/dsh/{method}"))
            .json(&body),
    ))
    .await
}

fn platform_error_message(error: PlatformError) -> String {
    match error {
        PlatformError::Unauthorized => "DeepSeek 登录失败：平台拒绝了该账号令牌（已过期或无效）".to_string(),
        PlatformError::Failed(detail) => format!("DeepSeek 平台请求失败：{detail}"),
    }
}

fn non_empty_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn parse_oauth_profile(value: &Value) -> DeepSeekOAuthProfile {
    DeepSeekOAuthProfile {
        id: non_empty_text(&value["id"]),
        name: non_empty_text(&value["id_profile"]["name"]),
        contact: non_empty_text(&value["mobile"])
            .or_else(|| non_empty_text(&value["mobile_number"]))
            .or_else(|| non_empty_text(&value["email"])),
        avatar_url: non_empty_text(&value["id_profile"]["picture"]),
    }
}

pub fn parse_oauth_wallets(value: &Value, positive_only: bool) -> Vec<DeepSeekWallet> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|wallet| {
            let currency = non_empty_text(&wallet["currency"])?;
            let balance = non_empty_text(&wallet["balance"])?;
            if positive_only && balance.parse::<f64>().map_or(true, |amount| amount <= 0.0) {
                return None;
            }
            Some(DeepSeekWallet { currency, balance })
        })
        .collect()
}

pub fn has_positive_wallet(wallets: &[DeepSeekWallet]) -> bool {
    wallets
        .iter()
        .any(|w| w.balance.parse::<f64>().is_ok_and(|amount| amount > 0.0))
}

pub async fn fetch_oauth_snapshot(
    token: &str,
    issuer: &str,
) -> Result<DeepSeekOAuthSnapshot, String> {
    let origin = validated_origin(issuer)?;
    let client = build_no_redirect_client()?;
    let (profile_res, balance_res) = tokio::join!(
        platform_request(client.get(format!("{origin}/auth-api/v0/users/current")), token),
        platform_request(
            client.get(format!("{origin}/api/v0/users/get_user_summary")),
            token
        ),
    );

    let mut expired = false;
    let mut errors = Vec::new();
    for res in [&profile_res, &balance_res] {
        match res {
            Err(PlatformError::Unauthorized) => expired = true,
            Err(PlatformError::Failed(msg)) => errors.push(msg.clone()),
            Ok(_) => {}
        }
    }

    let profile = profile_res.ok().map(|v| parse_oauth_profile(&v));
    let (wallets, bonus_wallets) = match balance_res {
        Ok(val) => (
            parse_oauth_wallets(&val["normal_wallets"], false),
            parse_oauth_wallets(&val["bonus_wallets"], true),
        ),
        Err(_) => (Vec::new(), Vec::new()),
    };

    errors.dedup();
    let error = if !expired && !errors.is_empty() {
        Some(errors.join("; "))
    } else {
        None
    };

    Ok(DeepSeekOAuthSnapshot {
        expired,
        profile,
        wallets,
        bonus_wallets,
        error,
    })
}

pub fn build_oauth_payload(
    token: String,
    issuer: String,
    snapshot: DeepSeekOAuthSnapshot,
    fallback_label: Option<&str>,
    note: Option<String>,
) -> Result<DeepSeekAccountPayload, String> {
    if snapshot.expired {
        return Err("DeepSeek 账号令牌已失效或被拒绝，请重新登录".to_string());
    }
    let profile = snapshot.profile.as_ref();
    let uid = profile.and_then(|p| p.id.clone());
    let nickname = profile.and_then(|p| p.name.clone());
    let contact = profile.and_then(|p| p.contact.clone());
    let avatar_url = profile.and_then(|p| p.avatar_url.clone());

    let display_email = fallback_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| contact.clone())
        .or_else(|| nickname.clone())
        .or_else(|| uid.as_ref().map(|u| format!("deepseek-{u}")))
        .unwrap_or_else(|| format!("DeepSeek OAuth ({})", preview_token(&token)));

    let available = if snapshot.wallets.is_empty() && snapshot.bonus_wallets.is_empty() {
        None
    } else {
        Some(has_positive_wallet(&snapshot.wallets) || has_positive_wallet(&snapshot.bonus_wallets))
    };

    let status = match (snapshot.error.as_ref(), available) {
        (Some(_), _) => Some("error".to_string()),
        (None, Some(false)) => Some("insufficient".to_string()),
        _ => Some("normal".to_string()),
    };

    let ts = now_ts();
    let origin = issuer.trim_end_matches('/');
    Ok(DeepSeekAccountPayload {
        id: None,
        email: display_email,
        uid,
        nickname,
        contact,
        avatar_url,
        auth_mode: DEEPSEEK_AUTH_MODE_OAUTH.to_string(),
        access_token: token,
        issuer: Some(origin.to_string()),
        api_base_url: None,
        wallets: snapshot.wallets,
        bonus_wallets: snapshot.bonus_wallets,
        topped_up_wallets: Vec::new(),
        is_available: available,
        models: vec!["deepseek-flash".to_string(), "deepseek-chat".to_string(), "deepseek-reasoner".to_string()],
        note,
        status,
        status_reason: snapshot.error.clone(),
        usage_url: Some(format!("{origin}/usage")),
        top_up_url: Some(format!("{origin}/top_up")),
        quota_query_last_error: snapshot.error,
        quota_query_last_error_at: None,
        usage_updated_at: Some(ts),
    })
}

pub fn normalize_api_base_url(raw: Option<&str>) -> String {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return DEEPSEEK_DEFAULT_API_BASE.to_string();
    }
    trimmed
        .trim_end_matches('/')
        .trim_end_matches("/v1")
        .trim_end_matches("/anthropic")
        .trim_end_matches('/')
        .to_string()
}

pub fn parse_api_key_balance_json(body: &Value) -> (Option<bool>, Vec<DeepSeekWallet>, Vec<DeepSeekWallet>, Vec<DeepSeekWallet>) {
    let is_available = body.get("is_available").and_then(Value::as_bool);
    let mut wallets = Vec::new();
    let mut bonus_wallets = Vec::new();
    let mut topped_up_wallets = Vec::new();

    if let Some(infos) = body.get("balance_infos").and_then(Value::as_array) {
        for info in infos {
            let currency = non_empty_text(&info["currency"]).unwrap_or_else(|| "CNY".to_string());
            let total = value_as_balance_string(&info["total_balance"]);
            let granted = value_as_balance_string(&info["granted_balance"]);
            let topped_up = value_as_balance_string(&info["topped_up_balance"]);

            if let Some(balance) = total {
                wallets.push(DeepSeekWallet {
                    currency: currency.clone(),
                    balance,
                });
            }
            if let Some(balance) = granted {
                if balance.parse::<f64>().is_ok_and(|v| v > 0.0) {
                    bonus_wallets.push(DeepSeekWallet {
                        currency: currency.clone(),
                        balance,
                    });
                }
            }
            if let Some(balance) = topped_up {
                if balance.parse::<f64>().is_ok_and(|v| v > 0.0) {
                    topped_up_wallets.push(DeepSeekWallet {
                        currency,
                        balance,
                    });
                }
            }
        }
    }

    // Mirror CC Switch #8170: if any wallet has positive balance, omit zero-balance wallets.
    if has_positive_wallet(&wallets) {
        wallets.retain(|w| w.balance.parse::<f64>().map_or(true, |v| v > 0.0));
    }

    (is_available, wallets, bonus_wallets, topped_up_wallets)
}

fn value_as_balance_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub async fn fetch_api_key_balance_and_models(
    api_key: &str,
    base_url: &str,
) -> Result<DeepSeekApiKeyBalanceSnapshot, String> {
    let base = normalize_api_base_url(Some(base_url));
    let client = build_api_client()?;

    let balance_fut = client
        .get(format!("{base}/user/balance"))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .send();

    let models_fut = client
        .get(format!("{base}/models"))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .send();

    let (balance_res, models_res) = tokio::join!(balance_fut, models_fut);

    let mut models = Vec::new();
    if let Ok(resp) = models_res {
        if resp.status().is_success() {
            if let Ok(json) = resp.json::<Value>().await {
                if let Some(arr) = json.get("data").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(id) = item.get("id").and_then(Value::as_str) {
                            let id = id.trim();
                            if !id.is_empty() && !models.iter().any(|m| m == id) {
                                models.push(id.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let balance_resp = balance_res
        .map_err(|e| format!("查询 DeepSeek API 余额失败: {}", e.without_url()))?;
    let status = balance_resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Ok(DeepSeekApiKeyBalanceSnapshot {
            is_valid: false,
            is_available: Some(false),
            wallets: Vec::new(),
            bonus_wallets: Vec::new(),
            topped_up_wallets: Vec::new(),
            models,
            error: Some(format!("API Key 鉴权失败 (HTTP {})", status.as_u16())),
        });
    }
    if !status.is_success() {
        let body_text = balance_resp.text().await.unwrap_or_default();
        let snippet: String = body_text.chars().take(180).collect();
        return Ok(DeepSeekApiKeyBalanceSnapshot {
            is_valid: true,
            is_available: None,
            wallets: Vec::new(),
            bonus_wallets: Vec::new(),
            topped_up_wallets: Vec::new(),
            models,
            error: Some(format!(
                "查询余额返回 HTTP {}{}",
                status.as_u16(),
                if snippet.is_empty() {
                    String::new()
                } else {
                    format!(": {snippet}")
                }
            )),
        });
    }

    let body: Value = balance_resp
        .json()
        .await
        .map_err(|e| format!("解析 DeepSeek 余额响应失败: {e}"))?;
    let (is_available, wallets, bonus_wallets, topped_up_wallets) =
        parse_api_key_balance_json(&body);

    Ok(DeepSeekApiKeyBalanceSnapshot {
        is_valid: true,
        is_available,
        wallets,
        bonus_wallets,
        topped_up_wallets,
        models,
        error: None,
    })
}

pub fn preview_token(token: &str) -> String {
    let trimmed = token.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 12 {
        return trimmed.to_string();
    }
    let head: String = chars.iter().take(7).collect();
    let tail: String = chars.iter().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{head}…{tail}")
}

/// Smartly verify a user-supplied DeepSeek credential (API Key `sk-...` or OAuth `x-dsh-auth-token`)
/// and construct a ready-to-persist account payload.
pub async fn build_payload_from_token(
    raw_token: &str,
    explicit_auth_mode: Option<&str>,
    label: Option<&str>,
    api_base_url: Option<&str>,
    note: Option<String>,
) -> Result<DeepSeekAccountPayload, String> {
    let token = raw_token.trim().to_string();
    if token.is_empty() {
        return Err("令牌或 API Key 不能为空".to_string());
    }

    let mode = match explicit_auth_mode.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("api_key") | Some("apikey") => DEEPSEEK_AUTH_MODE_API_KEY,
        Some("oauth") | Some("dsh") => DEEPSEEK_AUTH_MODE_OAUTH,
        _ => {
            if token.starts_with("sk-") || api_base_url.is_some_and(|u| !u.trim().is_empty()) {
                DEEPSEEK_AUTH_MODE_API_KEY
            } else {
                DEEPSEEK_AUTH_MODE_OAUTH
            }
        }
    };

    if mode == DEEPSEEK_AUTH_MODE_API_KEY {
        let base_url = normalize_api_base_url(api_base_url);
        let snapshot = fetch_api_key_balance_and_models(&token, &base_url).await?;
        if !snapshot.is_valid {
            return Err(snapshot
                .error
                .unwrap_or_else(|| "DeepSeek API Key 无效或已失效".to_string()));
        }
        let display_email = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("DeepSeek API ({})", preview_token(&token)));
        let status = if snapshot.error.is_some() {
            Some("error".to_string())
        } else if snapshot.is_available == Some(false) {
            Some("insufficient".to_string())
        } else {
            Some("normal".to_string())
        };
        let ts = now_ts();
        return Ok(DeepSeekAccountPayload {
            id: None,
            email: display_email,
            uid: None,
            nickname: label
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            contact: None,
            avatar_url: None,
            auth_mode: DEEPSEEK_AUTH_MODE_API_KEY.to_string(),
            access_token: token,
            issuer: None,
            api_base_url: Some(base_url),
            wallets: snapshot.wallets,
            bonus_wallets: snapshot.bonus_wallets,
            topped_up_wallets: snapshot.topped_up_wallets,
            is_available: snapshot.is_available,
            models: if snapshot.models.is_empty() {
                vec!["deepseek-chat".to_string(), "deepseek-reasoner".to_string()]
            } else {
                snapshot.models
            },
            note,
            status,
            status_reason: snapshot.error.clone(),
            usage_url: Some(format!("{DEEPSEEK_PLATFORM_ORIGIN}/usage")),
            top_up_url: Some(format!("{DEEPSEEK_PLATFORM_ORIGIN}/top_up")),
            quota_query_last_error: snapshot.error,
            quota_query_last_error_at: None,
            usage_updated_at: Some(ts),
        });
    }

    let snapshot = fetch_oauth_snapshot(&token, DEEPSEEK_PLATFORM_ORIGIN).await?;
    build_oauth_payload(
        token,
        DEEPSEEK_PLATFORM_ORIGIN.to_string(),
        snapshot,
        label,
        note,
    )
}

// ==================== Browser OAuth (PKCE S256) ====================

struct Pkce {
    state: String,
    verifier: String,
    challenge: String,
}

impl Pkce {
    fn generate() -> Self {
        let random = || {
            let mut bytes = Vec::with_capacity(32);
            bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
            bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
            URL_SAFE_NO_PAD.encode(&bytes)
        };
        let verifier = random();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self {
            state: random(),
            verifier,
            challenge,
        }
    }
}

fn device_model() -> (String, String) {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    };
    (format!("{os}-{arch}"), format!("{os} {}", os_release()).trim().to_string())
}

fn os_release() -> String {
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "ver"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    };
    #[cfg(not(windows))]
    let output = std::process::Command::new("uname").arg("-r").output();

    let text = output
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if cfg!(windows) {
        text.split("Version ")
            .nth(1)
            .and_then(|v| v.split(']').next())
            .map(|v| v.split('.').take(3).collect::<Vec<_>>().join("."))
            .unwrap_or_default()
    } else {
        text.trim().to_string()
    }
}

pub fn callback_query(head: &str) -> Option<&str> {
    let mut parts = head.lines().next()?.split(' ');
    if parts.next()? != "GET" {
        return None;
    }
    let (path, query) = parts.next()?.split_once('?')?;
    (path == CALLBACK_PATH).then_some(query)
}

pub fn callback_code(query: &str, expected_state: &str) -> Option<String> {
    let params: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let values = |name: &str| -> Vec<&str> {
        params
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    };
    let states = values("state");
    let codes = values("code");
    let state_ok = states.len() == 1
        && constant_time_eq(states[0].as_bytes(), expected_state.as_bytes());
    (state_ok && codes.len() == 1 && !codes[0].is_empty()).then(|| codes[0].to_string())
}

pub fn extract_manual_callback_code(raw_input: &str, expected_state: &str) -> Result<String, String> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err("请输入回调 URL 或授权码".to_string());
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if let Some(query) = parsed.query() {
            if let Some(code) = callback_code(query, expected_state) {
                return Ok(code);
            }
            return Err("回调链接中的 state 不匹配或缺少 code 参数".to_string());
        }
    }
    if trimmed.contains("code=") {
        let query = trimmed.trim_start_matches('?');
        if let Some(code) = callback_code(query, expected_state) {
            return Ok(code);
        }
        return Err("回调参数中的 state 不匹配或缺少 code".to_string());
    }
    if !trimmed.chars().any(char::is_whitespace) && trimmed.len() >= 8 {
        return Ok(trimmed.to_string());
    }
    Err("无法识别回调地址或授权码，请检查粘贴内容".to_string())
}

async fn read_request_head(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|w| w == b"\r\n\r\n") || buffer.len() > MAX_REQUEST_BYTES {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> std::io::Result<()> {
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n",
        body.len()
    );
    for (k, v) in headers {
        response.push_str(&format!("{k}: {v}\r\n"));
    }
    response.push_str("\r\n");
    response.push_str(body);
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

async fn wait_for_callback(
    listener: &TcpListener,
    state: &str,
) -> Result<(String, TcpStream), String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let Ok(head) = read_request_head(&mut stream).await else {
            continue;
        };
        let Some(query) = callback_query(&head) else {
            let _ = respond(&mut stream, "404 Not Found", &[], "").await;
            continue;
        };
        match callback_code(query, state) {
            Some(code) => return Ok((code, stream)),
            None => {
                let _ = respond(&mut stream, "400 Bad Request", &[], "").await;
            }
        }
    }
}

async fn exchange_code_for_payload(
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<(DeepSeekAccountPayload, Option<String>), String> {
    let device_id = deepseek_dsh_config::ensure_dsh_device_id()?;
    let (device_model, os_version) = device_model();
    let exchange = platform_call(
        "auth_exchange",
        json!({
            "code": code,
            "code_verifier": verifier,
            "redirect_uri": redirect_uri,
            "device_id": device_id,
            "device_model": device_model,
            "os_version": os_version,
        }),
    )
    .await
    .map_err(platform_error_message)?;

    let token = exchange["token"]
        .as_str()
        .filter(|t| !t.is_empty() && t.bytes().all(|b| (0x21..=0x7e).contains(&b)))
        .ok_or_else(|| "DeepSeek 登录失败：平台未返回有效令牌".to_string())?
        .to_string();

    let completion_url = exchange["authorized_url"]
        .as_str()
        .and_then(|url| platform_page(url, "/dsh/authorized"))
        .map(|mut url| {
            url.query_pairs_mut().append_pair("login_source", "web");
            url.to_string()
        });

    let snapshot = fetch_oauth_snapshot(&token, DEEPSEEK_PLATFORM_ORIGIN).await?;
    let payload = build_oauth_payload(
        token,
        DEEPSEEK_PLATFORM_ORIGIN.to_string(),
        snapshot,
        None,
        None,
    )?;

    Ok((payload, completion_url))
}

async fn run_oauth_listener(
    listener: TcpListener,
    state: String,
    verifier: String,
    redirect_uri: String,
    manual_code_rx: oneshot::Receiver<String>,
) -> Result<DeepSeekAccountPayload, String> {
    tokio::select! {
        cb = wait_for_callback(&listener, &state) => {
            let (code, mut browser) = cb?;
            let exchanged = exchange_code_for_payload(&code, &verifier, &redirect_uri).await;
            let _ = match &exchanged {
                Ok((_, Some(completion))) => {
                    respond(&mut browser, "302 Found", &[("Location", completion)], "").await
                }
                Ok((_, None)) => respond(&mut browser, "200 OK", &[], PAGE_DONE).await,
                Err(_) => respond(&mut browser, "200 OK", &[], PAGE_FAILED).await,
            };
            exchanged.map(|(payload, _)| payload)
        }
        manual = manual_code_rx => {
            let code = manual.map_err(|_| "DeepSeek 登录已取消".to_string())?;
            exchange_code_for_payload(&code, &verifier, &redirect_uri)
                .await
                .map(|(payload, _)| payload)
        }
    }
}

fn abandon_flow(flow: PendingOAuthFlow) {
    flow.task.abort();
    tauri::async_runtime::spawn(async move {
        let _ = platform_call(
            "auth_cancel",
            json!({
                "authorize_id": flow.authorize_id,
                "code_verifier": flow.verifier,
            }),
        )
        .await;
    });
}

pub async fn start_oauth_login() -> Result<DeepSeekOAuthStartResponse, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("启动 DeepSeek 本地回调监听失败: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("获取本地回调端口失败: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
    let pkce = Pkce::generate();

    logger::log_info(&format!(
        "[DeepSeek OAuth] 初始化浏览器授权流 redirect_uri={}",
        redirect_uri
    ));

    let init = platform_call(
        "auth_init",
        json!({
            "code_challenge": pkce.challenge,
            "code_challenge_method": "S256",
            "state": pkce.state,
            "redirect_uri": redirect_uri,
            "locale": wire_locale(),
            "login_source": "web",
        }),
    )
    .await
    .map_err(platform_error_message)?;

    let auth_url = init["authorize_url"]
        .as_str()
        .and_then(|url| platform_page(url, "/dsh/authorize"))
        .ok_or_else(|| "DeepSeek 登录失败：平台返回了非预期的授权地址".to_string())?
        .to_string();

    let authorize_id = init["authorize_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "DeepSeek 登录失败：平台未返回授权 ID".to_string())?
        .to_string();

    let timeout = init["expires_in"]
        .as_f64()
        .filter(|s| *s > 0.0)
        .map(Duration::from_secs_f64)
        .map_or(LOGIN_TIMEOUT, |d| d.min(LOGIN_TIMEOUT));

    let (outcome_tx, outcome_rx) = oneshot::channel();
    let (manual_code_tx, manual_code_rx) = oneshot::channel();

    let state = pkce.state.clone();
    let verifier = pkce.verifier.clone();
    let redirect_clone = redirect_uri.clone();

    let task = tokio::spawn(async move {
        let outcome = tokio::time::timeout(
            timeout,
            run_oauth_listener(listener, state, verifier, redirect_clone, manual_code_rx),
        )
        .await
        .unwrap_or_else(|_| Err("DeepSeek 登录超时，请重新发起授权".to_string()));
        let _ = outcome_tx.send(outcome);
    });

    let response = DeepSeekOAuthStartResponse {
        login_id: pkce.state.clone(),
        auth_url: auth_url.clone(),
        expires_in: timeout.as_secs(),
    };

    let previous = {
        let mut guard = PENDING_OAUTH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.replace(PendingOAuthFlow {
            login_id: pkce.state,
            auth_url,
            expires_in: timeout.as_secs(),
            authorize_id,
            verifier: pkce.verifier,
            redirect_uri,
            manual_code_tx: Some(manual_code_tx),
            outcome_rx: Some(outcome_rx),
            task: task.abort_handle(),
        })
    };
    if let Some(prev) = previous {
        abandon_flow(prev);
    }

    Ok(response)
}

pub fn peek_oauth_login() -> Option<DeepSeekOAuthStartResponse> {
    let guard = PENDING_OAUTH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.as_ref().map(|flow| DeepSeekOAuthStartResponse {
        login_id: flow.login_id.clone(),
        auth_url: flow.auth_url.clone(),
        expires_in: flow.expires_in,
    })
}

pub fn submit_oauth_callback(login_id: &str, callback_url_or_code: &str) -> Result<(), String> {
    let mut guard = PENDING_OAUTH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(flow) = guard.as_mut().filter(|f| f.login_id == login_id) else {
        return Err("当前 DeepSeek 登录会话已失效，请重新发起授权".to_string());
    };
    let code = extract_manual_callback_code(callback_url_or_code, &flow.login_id)?;
    let Some(tx) = flow.manual_code_tx.take() else {
        return Err("已提交过授权回调，请稍候".to_string());
    };
    tx.send(code)
        .map_err(|_| "DeepSeek 登录回调通道已关闭，请重新发起授权".to_string())
}

pub async fn complete_oauth_login(login_id: &str) -> Result<DeepSeekAccountPayload, String> {
    let rx = {
        let mut guard = PENDING_OAUTH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(flow) = guard.as_mut().filter(|f| f.login_id == login_id) else {
            return Err("DeepSeek 登录会话已结束或被替换，请重新开始".to_string());
        };
        flow.outcome_rx
            .take()
            .ok_or_else(|| "该 DeepSeek 登录会话正在等待完成中".to_string())?
    };

    let outcome = rx
        .await
        .map_err(|_| "DeepSeek 登录已取消或中断".to_string())?;

    {
        let mut guard = PENDING_OAUTH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.as_ref().is_some_and(|f| f.login_id == login_id) {
            guard.take();
        }
    }

    outcome
}

pub fn cancel_oauth_login(login_id: Option<&str>) {
    let removed = {
        let mut guard = PENDING_OAUTH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let should_take = match login_id {
            Some(id) => guard.as_ref().is_some_and(|f| f.login_id == id),
            None => guard.is_some(),
        };
        if should_take {
            guard.take()
        } else {
            None
        }
    };
    if let Some(flow) = removed {
        let _ = &flow.redirect_uri;
        abandon_flow(flow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_origin_and_pkce_validation_match_platform_contract() {
        assert_eq!(
            validated_origin("https://platform.deepseek.com").unwrap(),
            DEEPSEEK_PLATFORM_ORIGIN
        );
        assert_eq!(
            validated_origin("https://platform.deepseek.com/").unwrap(),
            DEEPSEEK_PLATFORM_ORIGIN
        );
        assert!(validated_origin("http://platform.deepseek.com").is_err());
        assert!(validated_origin("https://platform.deepseek.com.evil.test").is_err());

        let pkce = Pkce::generate();
        assert_eq!(pkce.verifier.len(), 43);
        assert_eq!(
            pkce.challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(pkce.verifier.as_bytes()))
        );
        assert!(platform_page(
            "https://platform.deepseek.com/dsh/authorize?a=1",
            "/dsh/authorize"
        )
        .is_some());
        assert!(platform_page("https://evil.example/dsh/authorize", "/dsh/authorize").is_none());
    }

    #[test]
    fn callback_and_manual_input_parse_strictly() {
        assert_eq!(
            callback_query("GET /oauth/callback?code=abc&state=st1 HTTP/1.1\r\n"),
            Some("code=abc&state=st1")
        );
        assert_eq!(
            callback_code("code=abc&state=st1", "st1").as_deref(),
            Some("abc")
        );
        assert_eq!(callback_code("code=abc&state=wrong", "st1"), None);
        assert_eq!(
            extract_manual_callback_code(
                "http://127.0.0.1:43210/oauth/callback?code=xyz999&state=st1",
                "st1"
            )
            .unwrap(),
            "xyz999"
        );
        assert!(extract_manual_callback_code(
            "http://127.0.0.1:43210/oauth/callback?code=xyz999&state=bad",
            "st1"
        )
        .is_err());
        assert_eq!(
            extract_manual_callback_code("raw_auth_code_12345", "st1").unwrap(),
            "raw_auth_code_12345"
        );
    }

    #[test]
    fn api_key_balance_parser_handles_cny_usd_and_zero_wallets() {
        let payload = json!({
            "is_available": true,
            "balance_infos": [
                {
                    "currency": "CNY",
                    "total_balance": "42.80",
                    "granted_balance": "10.00",
                    "topped_up_balance": "32.80"
                },
                {
                    "currency": "USD",
                    "total_balance": "0.00",
                    "granted_balance": "0.00",
                    "topped_up_balance": "0.00"
                }
            ]
        });
        let (avail, wallets, bonus, topped) = parse_api_key_balance_json(&payload);
        assert_eq!(avail, Some(true));
        assert_eq!(
            wallets,
            vec![DeepSeekWallet {
                currency: "CNY".to_string(),
                balance: "42.80".to_string(),
            }]
        );
        assert_eq!(
            bonus,
            vec![DeepSeekWallet {
                currency: "CNY".to_string(),
                balance: "10.00".to_string(),
            }]
        );
        assert_eq!(
            topped,
            vec![DeepSeekWallet {
                currency: "CNY".to_string(),
                balance: "32.80".to_string(),
            }]
        );
    }

    #[test]
    fn oauth_profile_and_wallet_parsers_match_dsh_contract() {
        let profile = parse_oauth_profile(&json!({
            "id": "u-100",
            "email": "dev@example.com",
            "mobile_number": "138****8888",
            "id_profile": { "name": "DeepSeek Dev", "picture": "https://cdn.example/a.png" }
        }));
        assert_eq!(profile.id.as_deref(), Some("u-100"));
        assert_eq!(profile.name.as_deref(), Some("DeepSeek Dev"));
        assert_eq!(profile.contact.as_deref(), Some("138****8888"));

        let bonus = parse_oauth_wallets(
            &json!([
                { "currency": "CNY", "balance": "15.00" },
                { "currency": "USD", "balance": "0.00" }
            ]),
            true,
        );
        assert_eq!(
            bonus,
            vec![DeepSeekWallet {
                currency: "CNY".to_string(),
                balance: "15.00".to_string(),
            }]
        );
    }
}
