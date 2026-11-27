//! Multi-platform Pelican ("账号测智") inference adapters and model discovery.
//!
//! Keeps platform-specific credential resolution, token refresh, and streaming
//! SSE parsers isolated from the core batch scheduler in `codex_pelican.rs`.
//! Credentials and API keys are never persisted into batch snapshots or SQLite.

use futures_util::StreamExt;
use reqwest::header::{ACCEPT_ENCODING, HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::timeout;

use crate::models::claude::ClaudeAuthMode;
use crate::models::zcode::ZcodeAuthMode;
use crate::modules::codex_local_access::{PelicanChatOutput, PELICAN_DELIVERY_INSTRUCTIONS};
use crate::modules::workbuddy_model_probe::{
    self, ProbeAccount, CODEBUDDY_CN_WEB_ENDPOINT, CODEBUDDY_WEB_ENDPOINT,
    WORKBUDDY_AI_WEB_ENDPOINT, WORKBUDDY_WEB_ENDPOINT,
};

const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const ACP_TIMEOUT_SECS: u64 = 300;
const ANTIGRAVITY_STREAM_PATH: &str = "/v1internal:streamGenerateContent?alt=sse";
const ANTIGRAVITY_SYSTEM_PROMPT: &str = "You are Antigravity, a powerful agentic AI coding assistant designed by the Google Deepmind team working on Advanced Agentic Coding.";
const DEFAULT_COPILOT_API_BASE: &str = "https://api.individual.githubcopilot.com";
const DEFAULT_ANTHROPIC_API_BASE: &str = "https://api.anthropic.com";
const DEFAULT_XAI_API_BASE: &str = "https://api.x.ai/v1";
const GROK_CLI_CHAT_PROXY_BASE: &str = "https://cli-chat-proxy.grok.com/v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEndpointConfig {
    #[serde(default)]
    pub label: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub wire_api: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_scheme: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEndpointSnapshot {
    pub label: String,
    pub base_url: String,
    pub wire_api: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_scheme: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PelicanModelOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<bool>,
}

pub fn normalize_platform(raw: Option<&str>) -> Result<String, String> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Ok("codex".to_string());
    }
    let normalized = trimmed.to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "codex"
        | "antigravity"
        | "claude"
        | "grok"
        | "zcode"
        | "workbuddy"
        | "codebuddy_cn"
        | "codebuddy"
        | "workbuddy_ai"
        | "github_copilot"
        | "t3code"
        | "cursor"
        | "windsurf"
        | "kiro"
        | "qoder"
        | "trae"
        | "trae_solo"
        | "trae_cn"
        | "trae_solo_cn"
        | "zed"
        | "minimaxcode"
        | "gemini"
        | "opencode"
        | "openclaw"
        | "hermes"
        | "kimi"
        | "pi"
        | "omp"
        | "deepseek" => Ok(normalized),
        _ => Err("pelican.error.invalidPlatform".into()),
    }
}

pub fn supports_direct_accounts(platform: &str) -> bool {
    matches!(
        platform,
        "codex"
            | "antigravity"
            | "claude"
            | "grok"
            | "zcode"
            | "workbuddy"
            | "codebuddy_cn"
            | "codebuddy"
            | "workbuddy_ai"
            | "github_copilot"
            | "t3code"
            | "deepseek"
            | "kiro"
            | "zed"
            | "minimaxcode"
            | "gemini"
            | "opencode"
            | "openclaw"
            | "hermes"
            | "kimi"
            | "pi"
            | "omp"
    )
}

pub fn validate_custom_endpoint(
    config: &CustomEndpointConfig,
) -> Result<CustomEndpointSnapshot, String> {
    let raw_url = config.base_url.trim();
    if raw_url.is_empty() || raw_url.len() > 2048 {
        return Err("pelican.error.invalidEndpoint".into());
    }
    let url = reqwest::Url::parse(raw_url).map_err(|_| "pelican.error.invalidEndpoint")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("pelican.error.invalidEndpoint".into());
    }
    let wire_api = match config.wire_api.trim().to_ascii_lowercase().as_str() {
        "chat_completions" | "chat" | "openai" => "chat_completions",
        "responses" => "responses",
        "anthropic" | "claude" => "anthropic",
        _ => return Err("pelican.error.invalidEndpoint".into()),
    };
    let auth_scheme = config
        .auth_scheme
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .map(|value| match value.as_str() {
            "x-api-key" | "x_api_key" => Ok("x-api-key".to_string()),
            "bearer" => Ok("bearer".to_string()),
            _ => Err("pelican.error.invalidEndpoint".to_string()),
        })
        .transpose()?;
    let base_url = raw_url.trim_end_matches('/').to_string();
    let label = if config.label.trim().is_empty() {
        url.host_str().unwrap_or("Custom").to_string()
    } else {
        config.label.trim().chars().take(80).collect()
    };
    Ok(CustomEndpointSnapshot {
        label,
        base_url,
        wire_api: wire_api.to_string(),
        auth_scheme,
    })
}

pub fn parse_t3code_composite_id(account_id: &str) -> Option<(&str, &str)> {
    let rest = account_id.strip_prefix("t3code__")?;
    let (driver, real_id) = rest.split_once("__")?;
    if real_id.trim().is_empty() {
        return None;
    }
    match driver {
        "codex" => Some(("codex", real_id)),
        "antigravity" => Some(("antigravity", real_id)),
        "claude" | "claudeAgent" => Some(("claude", real_id)),
        "grok" => Some(("grok", real_id)),
        "workbuddy" => Some(("workbuddy", real_id)),
        "workbuddy_ai" => Some(("workbuddy_ai", real_id)),
        "codebuddy" => Some(("codebuddy", real_id)),
        "codebuddy_cn" => Some(("codebuddy_cn", real_id)),
        _ => None,
    }
}

/// Resolve display identity for any platform's account without exposing credentials.
pub fn resolve_account_label(platform: &str, account_id: &str) -> Result<String, String> {
    match platform {
        "antigravity" => {
            let account = crate::modules::load_account(account_id)
                .map_err(|_| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(&account.email, account_id))
        }
        "claude" => {
            let account = crate::modules::claude_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            if account.auth_mode == ClaudeAuthMode::DesktopOAuth {
                return Err("PELICAN_CLAUDE_DESKTOP_OAUTH_UNSUPPORTED".into());
            }
            Ok(non_empty_or(&account.email, account_id))
        }
        "grok" => {
            let account = crate::modules::grok_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(&account.email, account_id))
        }
        "zcode" => {
            let account = crate::modules::zcode_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            let label = account
                .display_name
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(&account.email);
            Ok(non_empty_or(label, account_id))
        }
        "workbuddy" => {
            let account = crate::modules::workbuddy_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(
                account.nickname.as_deref().unwrap_or(&account.email),
                account_id,
            ))
        }
        "codebuddy_cn" => {
            let account = crate::modules::codebuddy_cn_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(
                account.nickname.as_deref().unwrap_or(&account.email),
                account_id,
            ))
        }
        "codebuddy" => {
            let account = crate::modules::codebuddy_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(
                account.nickname.as_deref().unwrap_or(&account.email),
                account_id,
            ))
        }
        "workbuddy_ai" => {
            let account = crate::modules::workbuddy_ai_account::load(account_id)
                .map_err(|_| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(
                account.nickname.as_deref().unwrap_or(&account.email),
                account_id,
            ))
        }
        "github_copilot" => {
            let account = crate::modules::github_copilot_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            let label = account
                .github_email
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(&account.github_login);
            Ok(non_empty_or(label, account_id))
        }
        "gemini" | "opencode" | "openclaw" | "hermes" | "kimi" | "pi" | "omp" => {
            let (record, _) = crate::modules::cli_accounts::prepare_launch(platform, account_id)
                .map_err(|_| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(&record.name, account_id))
        }
        "zed" => {
            let stored = crate::modules::zed_account::load_stored_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            let account = &stored.public_account;
            let label = account
                .display_name
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(&account.github_login);
            Ok(non_empty_or(label, account_id))
        }
        "minimaxcode" => {
            let account = crate::modules::minimax_code_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            let label = account
                .nickname
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(&account.email);
            Ok(non_empty_or(label, account_id))
        }
        "kiro" => {
            let account = crate::modules::kiro_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(non_empty_or(&account.email, account_id))
        }
        "deepseek" => {
            let account = crate::modules::deepseek_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            let label = account
                .nickname
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(&account.email);
            Ok(non_empty_or(label, account_id))
        }
        "t3code" => {
            let (driver, real_id) = parse_t3code_composite_id(account_id)
                .ok_or_else(|| "pelican.error.invalidAccount".to_string())?;
            let inner_label = if driver == "codex" {
                crate::modules::codex_account::load_account(real_id)
                    .map(|a| non_empty_or(&a.email, real_id))
                    .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?
            } else {
                resolve_account_label(driver, real_id)?
            };
            let prefix = match driver {
                "codex" => "Codex",
                "antigravity" => "Antigravity",
                "claude" => "Claude",
                "grok" => "Grok",
                "workbuddy" => "WorkBuddy",
                "workbuddy_ai" => "WorkBuddy AI",
                "codebuddy" => "CodeBuddy",
                "codebuddy_cn" => "CodeBuddy CN",
                _ => driver,
            };
            Ok(format!("[{prefix}] {inner_label}"))
        }
        _ => Err("PELICAN_PLATFORM_DIRECT_UNSUPPORTED".into()),
    }
}

fn non_empty_or(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

async fn with_cancel<T>(
    mut cancel: watch::Receiver<bool>,
    total_timeout: Duration,
    operation: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if *cancel.borrow() {
        return Err("PELICAN_CANCELLED".into());
    }
    tokio::select! {
        biased;
        _ = cancel.changed() => Err("PELICAN_CANCELLED".into()),
        result = timeout(total_timeout, operation) => {
            result.map_err(|_| "PELICAN_TIMEOUT: stage=total operation deadline".to_string())?
        }
    }
}

fn redact_secrets(mut text: String, secrets: &[&str]) -> String {
    for secret in secrets {
        let trimmed = secret.trim();
        if trimmed.len() >= 4 {
            text = text.replace(trimmed, "[redacted]");
        }
    }
    text
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn build_http_client() -> Result<reqwest::Client, String> {
    // Pelican replies are long streaming generations (reasoning + HTML/SVG), so a
    // 180s whole-request timeout aborted them. Bound by connect timeout here and let
    // IDLE_TIMEOUT / TOTAL_TIMEOUT (with_cancel) govern the stream instead.
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(TOTAL_TIMEOUT)
        .build()
        .map_err(|e| format!("创建测智 HTTP 客户端失败: {e}"))
}

trait PipeExt: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> PipeExt for T {}

fn extract_error_message(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        for ptr in [
            "/error/message",
            "/message",
            "/msg",
            "/detail",
            "/error_description",
        ] {
            if let Some(msg) = value.pointer(ptr).and_then(Value::as_str) {
                let trimmed = msg.trim();
                if !trimmed.is_empty() {
                    return truncate_text(trimmed, 1000);
                }
            }
        }
        if let Some(err) = value.get("error").and_then(Value::as_str) {
            if !err.trim().is_empty() {
                return truncate_text(err.trim(), 1000);
            }
        }
    }
    truncate_text(body.trim(), 1000)
}

fn join_endpoint(base: &str, suffix: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with(suffix) {
        return base.to_string();
    }
    if suffix.starts_with("/v1/") && base.ends_with("/v1") {
        return format!("{}{}", base, &suffix[3..]);
    }
    format!("{base}{suffix}")
}

/// Dispatch a non-Codex platform account benchmark run.
pub async fn run_platform_pelican_chat(
    platform: &str,
    account_id: &str,
    model: &str,
    effort: &str,
    prompt: &str,
    cancel: watch::Receiver<bool>,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    match platform {
        "antigravity" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_antigravity_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "claude" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_claude_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "grok" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_grok_chat(account_id, model, effort, prompt, on_delta),
            )
            .await
        }
        "gemini" | "opencode" | "openclaw" | "hermes" | "kimi" | "pi" | "omp" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_cli_chat(platform, account_id, model, prompt, on_delta),
            )
            .await
        }
        "zed" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_zed_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "minimaxcode" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_minimax_code_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "kiro" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_kiro_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "zcode" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_zcode_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "workbuddy" => {
            run_acp_platform_chat("workbuddy", account_id, model, prompt, cancel, on_delta).await
        }
        "codebuddy_cn" => {
            run_acp_platform_chat("codebuddy_cn", account_id, model, prompt, cancel, on_delta).await
        }
        "codebuddy" => {
            run_acp_platform_chat("codebuddy", account_id, model, prompt, cancel, on_delta).await
        }
        "workbuddy_ai" => {
            run_acp_platform_chat("workbuddy_ai", account_id, model, prompt, cancel, on_delta).await
        }
        "github_copilot" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_github_copilot_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "deepseek" => {
            with_cancel(
                cancel,
                TOTAL_TIMEOUT,
                run_deepseek_chat(account_id, model, prompt, on_delta),
            )
            .await
        }
        "t3code" => {
            let (driver, real_id) = parse_t3code_composite_id(account_id)
                .ok_or_else(|| "pelican.error.invalidAccount".to_string())?;
            if driver == "codex" {
                crate::modules::codex_local_access::run_pelican_chat(
                    real_id, model, effort, prompt, cancel, on_delta,
                )
                .await
            } else {
                Box::pin(run_platform_pelican_chat(
                    driver, real_id, model, effort, prompt, cancel, on_delta,
                ))
                .await
            }
        }
        _ => Err("PELICAN_PLATFORM_DIRECT_UNSUPPORTED".into()),
    }
}

/// Dispatch a user-supplied custom OpenAI / Anthropic compatible endpoint run.
pub async fn run_custom_endpoint_pelican_chat(
    endpoint: &CustomEndpointSnapshot,
    api_key: &str,
    model: &str,
    effort: &str,
    prompt: &str,
    cancel: watch::Receiver<bool>,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let secret = api_key.trim().to_string();
    let result = with_cancel(cancel, TOTAL_TIMEOUT, async {
        let client = build_http_client()?;
        let mut headers = HeaderMap::new();
        if !secret.is_empty() {
            let use_x_api_key = endpoint.auth_scheme.as_deref() == Some("x-api-key")
                || (endpoint.auth_scheme.is_none() && endpoint.wire_api == "anthropic");
            if use_x_api_key {
                let mut value =
                    HeaderValue::from_str(&secret).map_err(|_| "pelican.error.invalidEndpoint")?;
                value.set_sensitive(true);
                headers.insert("x-api-key", value);
            } else {
                let mut value = HeaderValue::from_str(&format!("Bearer {secret}"))
                    .map_err(|_| "pelican.error.invalidEndpoint")?;
                value.set_sensitive(true);
                headers.insert(AUTHORIZATION, value);
            }
        }
        match endpoint.wire_api.as_str() {
            "anthropic" => {
                stream_anthropic_messages(
                    &client,
                    &endpoint.base_url,
                    headers,
                    model,
                    prompt,
                    &[secret.as_str()],
                    &on_delta,
                )
                .await
            }
            "responses" => {
                stream_openai_responses(
                    &client,
                    &endpoint.base_url,
                    headers,
                    model,
                    effort,
                    prompt,
                    &[secret.as_str()],
                    &on_delta,
                )
                .await
            }
            _ => {
                stream_openai_chat_completions(
                    &client,
                    &endpoint.base_url,
                    headers,
                    model,
                    prompt,
                    true,
                    &[secret.as_str()],
                    &on_delta,
                )
                .await
            }
        }
    })
    .await;
    result.map_err(|err| redact_secrets(err, &[secret.as_str()]))
}

// ---------------------------------------------------------------------------
// 1. Antigravity Cloud Code SSE streaming adapter
// ---------------------------------------------------------------------------

async fn run_deepseek_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let account = crate::modules::deepseek_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    if !account.is_api_key() {
        return Err(
            "DeepSeek OAuth 账号仅用于 DeepSeek Harness 路由，测智请选用 DeepSeek API Key (sk-...) 账号或使用自定义端点"
                .to_string(),
        );
    }
    let api_key = account.access_token.trim().to_string();
    if api_key.is_empty() {
        return Err("pelican.error.accountUnavailable".to_string());
    }
    let base = crate::modules::deepseek_oauth::normalize_api_base_url(
        account.api_base_url.as_deref(),
    );
    let url = format!("{base}/v1");
    let client = reqwest::Client::builder()
        .timeout(TOTAL_TIMEOUT)
        .build()
        .map_err(|e| format!("创建 DeepSeek 测智客户端失败: {e}"))?;
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {api_key}"))
            .map_err(|_| "DeepSeek API Key 包含非法字符".to_string())?,
    );
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    headers.insert(USER_AGENT, HeaderValue::from_static("ai-ide-tools/pelican"));

    stream_openai_chat_completions(
        &client,
        &url,
        headers,
        model,
        prompt,
        true,
        &[api_key.as_str()],
        &on_delta,
    )
    .await
    .map_err(|err| redact_secrets(err, &[api_key.as_str()]))
}

async fn run_antigravity_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let mut account = crate::modules::load_account(account_id)
        .map_err(|_| "pelican.error.accountUnavailable".to_string())?;
    let mut token = crate::modules::oauth::ensure_fresh_token(&account.token).await?;
    let (project_id, _, _) =
        crate::modules::quota::fetch_project_id_for_token(&token, &account.email).await;
    if token.project_id.is_none() && project_id.is_some() {
        token.project_id = project_id.clone();
    }
    if token.access_token != account.token.access_token
        || token.expiry_timestamp != account.token.expiry_timestamp
        || token.project_id != account.token.project_id
    {
        account.token = token.clone();
        let _ = crate::modules::save_account(&account);
    }

    let context = crate::modules::quota::QuotaCloudCodeContext::from_token(&token);
    let base_url = crate::modules::quota::resolve_cloud_code_base_url(&context);
    let url = format!("{}{}", base_url.trim_end_matches('/'), ANTIGRAVITY_STREAM_PATH);

    let now_ms = chrono::Utc::now().timestamp_millis();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let mut body = json!({
        "requestId": format!("req_{}_{}", now_ms, &suffix[..8]),
        "model": model,
        "userAgent": "antigravity",
        "requestType": "agent",
        "request": {
            "contents": [
                { "role": "user", "parts": [{ "text": prompt }] }
            ],
            "session_id": format!("sess_{}_{}", now_ms, &suffix[8..16]),
            "systemInstruction": {
                "parts": [
                    { "text": format!("{ANTIGRAVITY_SYSTEM_PROMPT}\n\n{PELICAN_DELIVERY_INSTRUCTIONS}") }
                ]
            },
            "generationConfig": { "temperature": 0 }
        }
    });
    if let Some(pid) = project_id.as_deref().or(context.preferred_project_id.as_deref()) {
        body["project"] = json!(pid);
    }

    let client = build_http_client()?;
    let secret = token.access_token.clone();
    let response = timeout(
        Duration::from_secs(300),
        client
            .post(url)
            .bearer_auth(&secret)
            .header(
                USER_AGENT,
                crate::modules::quota::build_cloud_code_user_agent(),
            )
            .header(ACCEPT_ENCODING, "gzip")
            .json(&body)
            .send(),
    )
    .await
    .map_err(|_| "PELICAN_TIMEOUT: stage=waiting for Antigravity headers".to_string())?
    .map_err(|e| redact_secrets(e.without_url().to_string(), &[&secret]))?;

    let status = response.status();
    if !status.is_success() {
        let raw = read_bounded_body(response).await.unwrap_or_default();
        let safe = redact_secrets(raw, &[&secret]);
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            extract_error_message(&safe)
        ));
    }

    consume_antigravity_stream(response, model, &[&secret], &on_delta).await
}

async fn consume_antigravity_stream(
    mut response: reqwest::Response,
    model: &str,
    secrets: &[&str],
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let mut decoder = AntigravitySseDecoder::default();
    while let Some(chunk) = timeout(IDLE_TIMEOUT, response.chunk())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading Antigravity stream".to_string())?
        .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?
    {
        decoder.push(&chunk, on_delta)?;
    }
    decoder.finish(model, on_delta)
}

#[derive(Default)]
struct AntigravitySseDecoder {
    pending: Vec<u8>,
    received: usize,
    reply: String,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    total_tokens: Option<u64>,
    response_id: Option<String>,
    got_event: bool,
}

impl AntigravitySseDecoder {
    fn push(&mut self, bytes: &[u8], on_delta: &impl Fn(String)) -> Result<(), String> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_RESPONSE_BYTES {
            return Err("PELICAN_RESPONSE_TOO_LARGE".into());
        }
        self.pending.extend_from_slice(bytes);
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&self.pending[..=pos])
                .trim()
                .to_string();
            self.pending.drain(..=pos);
            self.process_line(&line, on_delta);
        }
        Ok(())
    }

    fn process_line(&mut self, line: &str, on_delta: &impl Fn(String)) {
        if line.is_empty() {
            return;
        }
        let payload = if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.trim();
            if rest.is_empty() || rest == "[DONE]" {
                return;
            }
            rest
        } else if line.starts_with('{') {
            line
        } else {
            return;
        };
        let Ok(obj) = serde_json::from_str::<Value>(payload) else {
            return;
        };
        self.got_event = true;
        let candidate = obj
            .pointer("/response/candidates/0")
            .or_else(|| obj.pointer("/candidates/0"));
        if let Some(parts) = candidate
            .and_then(|c| c.pointer("/content/parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                if part.get("thought").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        self.reply.push_str(text);
                        on_delta(text.to_string());
                    }
                }
            }
        }
        let usage = obj
            .pointer("/response/usageMetadata")
            .or_else(|| obj.get("usageMetadata"));
        if let Some(usage) = usage {
            if let Some(v) = usage.get("promptTokenCount").and_then(Value::as_u64) {
                self.input_tokens = Some(v);
            }
            if let Some(v) = usage.get("candidatesTokenCount").and_then(Value::as_u64) {
                self.output_tokens = Some(v);
            }
            if let Some(v) = usage.get("totalTokenCount").and_then(Value::as_u64) {
                self.total_tokens = Some(v);
            }
        }
        if self.response_id.is_none() {
            self.response_id = obj
                .pointer("/response/responseId")
                .or_else(|| obj.get("responseId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }

    fn finish(mut self, model: &str, on_delta: &impl Fn(String)) -> Result<PelicanChatOutput, String> {
        if !self.pending.is_empty() {
            let tail = String::from_utf8_lossy(&self.pending).trim().to_string();
            self.pending.clear();
            self.process_line(&tail, on_delta);
        }
        if !self.got_event || self.reply.trim().is_empty() {
            return Err("PELICAN_STREAM_INCOMPLETE: Antigravity returned empty response".into());
        }
        let usage = (self.input_tokens.is_some()
            || self.output_tokens.is_some()
            || self.total_tokens.is_some())
        .then(|| {
            json!({
                "input_tokens": self.input_tokens.unwrap_or(0),
                "output_tokens": self.output_tokens.unwrap_or(0),
                "total_tokens": self.total_tokens.unwrap_or_else(|| self.input_tokens.unwrap_or(0) + self.output_tokens.unwrap_or(0)),
            })
        });
        Ok(PelicanChatOutput {
            uses_official_authorization: false,
            reply: self.reply,
            usage,
            response_id: self.response_id,
            response_model: Some(model.to_string()),
            quota: None,
        })
    }
}

// ---------------------------------------------------------------------------
// 2. Claude (ApiKey / DesktopGateway / OAuth / SetupToken) adapter
// ---------------------------------------------------------------------------

async fn run_claude_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let mut account = crate::modules::claude_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    let client = build_http_client()?;

    match account.auth_mode {
        ClaudeAuthMode::DesktopOAuth => Err("PELICAN_CLAUDE_DESKTOP_OAUTH_UNSUPPORTED".into()),
        ClaudeAuthMode::ApiKey | ClaudeAuthMode::DesktopGateway => {
            let api_key = account
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?
                .to_string();
            let base_url = account
                .api_base_url
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(DEFAULT_ANTHROPIC_API_BASE)
                .to_string();
            let use_bearer = if account.auth_mode == ClaudeAuthMode::DesktopGateway {
                account
                    .desktop_gateway_auth_scheme
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
            } else {
                account
                    .api_key_field
                    .as_deref()
                    .is_some_and(|f| f.eq_ignore_ascii_case("ANTHROPIC_AUTH_TOKEN"))
            };
            let mut headers = HeaderMap::new();
            if use_bearer {
                let mut val = HeaderValue::from_str(&format!("Bearer {api_key}"))
                    .map_err(|_| "Invalid Claude auth token")?;
                val.set_sensitive(true);
                headers.insert(AUTHORIZATION, val);
            } else {
                let mut val =
                    HeaderValue::from_str(&api_key).map_err(|_| "Invalid Claude API key")?;
                val.set_sensitive(true);
                headers.insert("x-api-key", val);
            }
            stream_anthropic_messages(
                &client,
                &base_url,
                headers,
                model,
                prompt,
                &[&api_key],
                &on_delta,
            )
            .await
        }
        ClaudeAuthMode::OAuth | ClaudeAuthMode::SetupToken => {
            let mut access_token = extract_claude_oauth_token(&account);
            let expired = claude_oauth_is_expired(&account);
            if access_token.is_none() || expired {
                if let Ok(refreshed) =
                    crate::modules::claude_account::refresh_account_quota(account_id).await
                {
                    account = refreshed;
                    access_token = extract_claude_oauth_token(&account);
                }
            }
            let token = access_token
                .ok_or_else(|| "Claude OAuth access token missing; please re-authorize".to_string())?;
            let mut headers = HeaderMap::new();
            let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| "Invalid Claude OAuth token")?;
            bearer.set_sensitive(true);
            headers.insert(AUTHORIZATION, bearer);
            headers.insert(
                HeaderName::from_static("anthropic-beta"),
                HeaderValue::from_static("oauth-2025-04-20,claude-code-20250219"),
            );
            headers.insert(
                USER_AGENT,
                HeaderValue::from_static("claude-cli/2.1.2 (external, cli)"),
            );
            stream_anthropic_messages(
                &client,
                DEFAULT_ANTHROPIC_API_BASE,
                headers,
                model,
                prompt,
                &[&token],
                &on_delta,
            )
            .await
        }
    }
}

fn extract_claude_oauth_token(account: &crate::models::claude::ClaudeAccount) -> Option<String> {
    account
        .claude_credentials_raw
        .as_ref()?
        .pointer("/claudeAiOauth/accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn claude_oauth_is_expired(account: &crate::models::claude::ClaudeAccount) -> bool {
    let Some(expires_at) = account
        .claude_credentials_raw
        .as_ref()
        .and_then(|v| v.pointer("/claudeAiOauth/expiresAt"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    else {
        return false;
    };
    chrono::Utc::now().timestamp_millis() + 5 * 60 * 1000 >= expires_at
}

// ---------------------------------------------------------------------------
// 3. Grok CLI (OAuth Responses / API Key Chat Completions) adapter
// ---------------------------------------------------------------------------

async fn run_grok_chat(
    account_id: &str,
    model: &str,
    effort: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let mut account = crate::modules::grok_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    let client = build_http_client()?;

    if account.is_api_key_auth() {
        let api_key = account
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?
            .to_string();
        let base_url = account
            .api_base_url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(DEFAULT_XAI_API_BASE)
            .to_string();
        let chosen_model = if model.trim().is_empty() {
            account.api_model.as_deref().unwrap_or("grok-4.7")
        } else {
            model
        };
        let mut headers = HeaderMap::new();
        let mut bearer = HeaderValue::from_str(&format!("Bearer {api_key}"))
            .map_err(|_| "Invalid Grok API key")?;
        bearer.set_sensitive(true);
        headers.insert(AUTHORIZATION, bearer);
        return stream_openai_chat_completions(
            &client,
            &base_url,
            headers,
            chosen_model,
            prompt,
            true,
            &[&api_key],
            &on_delta,
        )
        .await;
    }

    let now_ts = chrono::Utc::now().timestamp();
    let needs_refresh = account.access_token.trim().is_empty()
        || account.expires_at.is_some_and(|exp| exp <= now_ts + 120);
    if needs_refresh {
        let _ = crate::modules::grok_account::refresh_account(account_id).await;
        if let Some(reloaded) = crate::modules::grok_account::load_account(account_id) {
            account = reloaded;
        }
    }
    let token = account.access_token.trim().to_string();
    if token.is_empty() {
        return Err("Grok OAuth access token is empty; please sign in again".into());
    }
    let version = crate::modules::grok_client_version::cached();
    let mut headers = HeaderMap::new();
    let mut bearer =
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| "Invalid Grok token")?;
    bearer.set_sensitive(true);
    headers.insert(AUTHORIZATION, bearer);
    for (k, v) in [
        ("x-xai-token-auth", "xai-grok-cli".to_string()),
        ("x-grok-cli-version", version.clone()),
        ("x-grok-client-version", version.clone()),
        ("x-grok-client-surface", "grok-cli".to_string()),
        ("x-grok-client-identifier", "cockpit-tools".to_string()),
        ("x-authenticateresponse", "authenticate-response".to_string()),
        ("user-agent", format!("grok-cli/{version}")),
    ] {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            headers.insert(name, val);
        }
    }
    stream_openai_responses(
        &client,
        GROK_CLI_CHAT_PROXY_BASE,
        headers,
        model,
        effort,
        prompt,
        &[&token],
        &on_delta,
    )
    .await
}

// ---------------------------------------------------------------------------
// 4. ZCode (API Key & Z.ai OAuth Start Plan Anthropic Messages) adapter
// ---------------------------------------------------------------------------

async fn run_zcode_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let account = crate::modules::zcode_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    let client = build_http_client()?;

    if account.auth_mode == ZcodeAuthMode::Oauth {
        let session_jwt = crate::modules::zcode_account::oauth_inference_session(&account)
            .map_err(|code| code.to_string())?
            .to_string();
        let mut headers = crate::modules::zcode_account::zcode_client_headers();
        let mut auth = HeaderValue::from_str(&format!("Bearer {session_jwt}"))
            .map_err(|_| "Invalid ZCode OAuth token")?;
        auth.set_sensitive(true);
        headers.insert(AUTHORIZATION, auth);
        return stream_anthropic_messages(
            &client,
            crate::modules::zcode_account::ZCODE_PLAN_API_BASE_URL,
            headers,
            model,
            prompt,
            &[&session_jwt],
            &on_delta,
        )
        .await;
    }

    let api_key = account
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "ZCode API Key is empty".to_string())?
        .to_string();
    let base_url = if account.provider.eq_ignore_ascii_case("bigmodel") {
        crate::modules::zcode_account::BIGMODEL_API_BASE_URL
    } else {
        crate::modules::zcode_account::ZAI_API_BASE_URL
    };
    let mut headers = HeaderMap::new();
    let mut key_val = HeaderValue::from_str(&api_key).map_err(|_| "Invalid ZCode API key")?;
    key_val.set_sensitive(true);
    headers.insert("x-api-key", key_val);
    stream_anthropic_messages(
        &client,
        base_url,
        headers,
        model,
        prompt,
        &[&api_key],
        &on_delta,
    )
    .await
}

// ---------------------------------------------------------------------------
// 5. WorkBuddy / CodeBuddy CN / CodeBuddy / WorkBuddy AI ACP adapter
// ---------------------------------------------------------------------------

struct OwnedAcpAccount {
    id: String,
    access_token: String,
    uid: Option<String>,
    enterprise_id: Option<String>,
    domain: Option<String>,
    base_url: &'static str,
}

impl OwnedAcpAccount {
    fn as_probe(&self) -> ProbeAccount<'_> {
        ProbeAccount {
            id: &self.id,
            access_token: &self.access_token,
            uid: self.uid.as_deref(),
            enterprise_id: self.enterprise_id.as_deref(),
            domain: self.domain.as_deref(),
        }
    }
}

fn load_acp_account(platform: &str, account_id: &str) -> Result<OwnedAcpAccount, String> {
    match platform {
        "workbuddy" => {
            let a = crate::modules::workbuddy_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(OwnedAcpAccount {
                id: a.id,
                access_token: a.access_token,
                uid: a.uid,
                enterprise_id: a.enterprise_id,
                domain: a.domain,
                base_url: WORKBUDDY_WEB_ENDPOINT,
            })
        }
        "codebuddy_cn" => {
            let a = crate::modules::codebuddy_cn_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(OwnedAcpAccount {
                id: a.id,
                access_token: a.access_token,
                uid: a.uid,
                enterprise_id: a.enterprise_id,
                domain: a.domain,
                base_url: CODEBUDDY_CN_WEB_ENDPOINT,
            })
        }
        "codebuddy" => {
            let a = crate::modules::codebuddy_account::load_account(account_id)
                .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
            Ok(OwnedAcpAccount {
                id: a.id,
                access_token: a.access_token,
                uid: a.uid,
                enterprise_id: a.enterprise_id,
                domain: a.domain,
                base_url: CODEBUDDY_WEB_ENDPOINT,
            })
        }
        "workbuddy_ai" => {
            let a = crate::modules::workbuddy_ai_account::load(account_id)
                .map_err(|_| "pelican.error.accountUnavailable".to_string())?;
            Ok(OwnedAcpAccount {
                id: a.id,
                access_token: a.access_token,
                uid: a.uid,
                enterprise_id: a.enterprise_id,
                domain: a.domain,
                base_url: WORKBUDDY_AI_WEB_ENDPOINT,
            })
        }
        _ => Err("pelican.error.invalidPlatform".into()),
    }
}

async fn run_acp_platform_chat(
    platform: &str,
    account_id: &str,
    model: &str,
    prompt: &str,
    cancel: watch::Receiver<bool>,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let account = load_acp_account(platform, account_id)?;
    if account.access_token.trim().is_empty() {
        return Err("pelican.error.accountUnavailable".into());
    }
    let client = workbuddy_model_probe::build_client_with_timeout(ACP_TIMEOUT_SECS)?;
    let full_prompt = format!("{PELICAN_DELIVERY_INSTRUCTIONS}\n\n{prompt}");
    let probe = account.as_probe();
    let conversation_id = with_cancel(
        cancel.clone(),
        Duration::from_secs(30),
        workbuddy_model_probe::create_conversation(
            &client,
            account.base_url,
            &probe,
            model,
            &full_prompt,
        ),
    )
    .await
    .map_err(|err| redact_secrets(err, &[&account.access_token]))?;

    let outcome = with_cancel(cancel, TOTAL_TIMEOUT, async {
        let (api_url, session_token, session_id) =
            workbuddy_model_probe::fetch_conversation_session(
                &client,
                account.base_url,
                &conversation_id,
                &probe,
            )
            .await?;
        let reply = workbuddy_model_probe::read_conversation_reply(
            &client,
            &api_url,
            &session_token,
            &session_id,
            model,
            &full_prompt,
            probe.enterprise_id,
            ACP_TIMEOUT_SECS,
        )
        .await?;
        if !reply.is_empty() {
            on_delta(reply.clone());
        }
        Ok(PelicanChatOutput {
            uses_official_authorization: false,
            reply,
            usage: None,
            response_id: Some(conversation_id.clone()),
            response_model: Some(model.to_string()),
            quota: None,
        })
    })
    .await;

    // Best-effort cleanup of the temporary benchmark conversation even on cancel/error.
    let _ = workbuddy_model_probe::delete_conversation(
        &client,
        account.base_url,
        &probe,
        &conversation_id,
    )
    .await;

    outcome.map_err(|err| redact_secrets(err, &[&account.access_token]))
}

// ---------------------------------------------------------------------------
// 6. GitHub Copilot (Copilot Token + OpenAI Chat Completions) adapter
// ---------------------------------------------------------------------------

async fn run_github_copilot_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let account = crate::modules::github_copilot_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;

    let (copilot_token, api_base) = if !account.github_access_token.trim().is_empty() {
        let bundle =
            crate::modules::github_copilot_oauth::refresh_copilot_token(&account.github_access_token)
                .await
                .map_err(|e| redact_secrets(e, &[&account.github_access_token]))?;
        let base = bundle
            .api_endpoint
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_COPILOT_API_BASE.to_string());
        (bundle.token, base)
    } else if !account.copilot_token.trim().is_empty() {
        (account.copilot_token.clone(), DEFAULT_COPILOT_API_BASE.to_string())
    } else {
        return Err("pelican.error.accountUnavailable".into());
    };

    let client = build_http_client()?;
    let mut headers = HeaderMap::new();
    let mut auth = HeaderValue::from_str(&format!("Bearer {copilot_token}"))
        .map_err(|_| "Invalid Copilot token")?;
    auth.set_sensitive(true);
    headers.insert(AUTHORIZATION, auth);
    headers.insert(
        HeaderName::from_static("editor-version"),
        HeaderValue::from_static("vscode/1.99.0"),
    );
    headers.insert(
        HeaderName::from_static("editor-plugin-version"),
        HeaderValue::from_static("copilot-chat/0.26.0"),
    );
    headers.insert(
        HeaderName::from_static("copilot-integration-id"),
        HeaderValue::from_static("vscode-chat"),
    );
    headers.insert(
        HeaderName::from_static("openai-intent"),
        HeaderValue::from_static("conversation-panel"),
    );
    headers.insert(USER_AGENT, HeaderValue::from_static("GitHubCopilotChat/0.26.0"));

    stream_openai_chat_completions(
        &client,
        &api_base,
        headers,
        model,
        prompt,
        false,
        &[&copilot_token, &account.github_access_token],
        &on_delta,
    )
    .await
}

// ---------------------------------------------------------------------------
// Shared Streaming Protocol Executors (OpenAI Chat / Responses / Anthropic)
// ---------------------------------------------------------------------------

async fn read_bounded_body(mut response: reqwest::Response) -> Result<String, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = timeout(IDLE_TIMEOUT, response.chunk())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading error body".to_string())?
        .map_err(|e| e.without_url().to_string())?
    {
        let remaining = 64 * 1024 - bytes.len();
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if bytes.len() >= 64 * 1024 {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn stream_openai_chat_completions(
    client: &reqwest::Client,
    base_url: &str,
    mut headers: HeaderMap,
    model: &str,
    prompt: &str,
    include_stream_options: bool,
    secrets: &[&str],
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let url = join_endpoint(base_url, "/chat/completions");
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("text/event-stream, application/json"),
    );
    let mut payload = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": PELICAN_DELIVERY_INSTRUCTIONS },
            { "role": "user", "content": prompt }
        ],
        "stream": true
    });
    if include_stream_options {
        payload["stream_options"] = json!({ "include_usage": true });
    }

    let response = timeout(IDLE_TIMEOUT, client.post(url).headers(headers).json(&payload).send())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=waiting for response headers".to_string())?
        .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;

    let status = response.status();
    if !status.is_success() {
        let raw = read_bounded_body(response).await.unwrap_or_default();
        let safe = redact_secrets(raw, secrets);
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            extract_error_message(&safe)
        ));
    }

    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));
    if is_json {
        let text = response
            .text()
            .await
            .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;
        return parse_openai_chat_json(&text, model, on_delta);
    }

    let mut decoder = OpenAiChatSseDecoder::default();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = timeout(IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading SSE stream".to_string())?
    {
        let chunk = chunk.map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;
        decoder.push(&chunk, on_delta)?;
    }
    decoder.finish(model, on_delta)
}

fn normalize_openai_usage(usage: &Value) -> Option<Value> {
    if usage.is_null() || !usage.is_object() {
        return None;
    }
    let input = usage
        .get("input_tokens")
        .or_else(|| usage.get("prompt_tokens"))
        .and_then(Value::as_u64);
    let output = usage
        .get("output_tokens")
        .or_else(|| usage.get("completion_tokens"))
        .and_then(Value::as_u64);
    let total = usage.get("total_tokens").and_then(Value::as_u64);
    if input.is_none() && output.is_none() && total.is_none() {
        return None;
    }
    Some(json!({
        "input_tokens": input.unwrap_or(0),
        "output_tokens": output.unwrap_or(0),
        "total_tokens": total.unwrap_or_else(|| input.unwrap_or(0) + output.unwrap_or(0)),
    }))
}

fn parse_openai_chat_json(
    raw: &str,
    fallback_model: &str,
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|_| "PELICAN_STREAM_INCOMPLETE: invalid JSON chat response".to_string())?;
    let reply = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if reply.trim().is_empty() {
        return Err("PELICAN_STREAM_INCOMPLETE: empty chat response".into());
    }
    on_delta(reply.clone());
    Ok(PelicanChatOutput {
        uses_official_authorization: false,
        reply,
        usage: value.get("usage").and_then(normalize_openai_usage),
        response_id: value.get("id").and_then(Value::as_str).map(str::to_owned),
        response_model: value
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(fallback_model.to_string())),
        quota: None,
    })
}

#[derive(Default)]
struct OpenAiChatSseDecoder {
    pending: Vec<u8>,
    received: usize,
    reply: String,
    usage: Option<Value>,
    response_id: Option<String>,
    response_model: Option<String>,
}

impl OpenAiChatSseDecoder {
    fn push(&mut self, bytes: &[u8], on_delta: &impl Fn(String)) -> Result<(), String> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_RESPONSE_BYTES {
            return Err("PELICAN_RESPONSE_TOO_LARGE".into());
        }
        self.pending.extend_from_slice(bytes);
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&self.pending[..=pos])
                .trim()
                .to_string();
            self.pending.drain(..=pos);
            self.process_line(&line, on_delta)?;
        }
        Ok(())
    }

    fn process_line(&mut self, line: &str, on_delta: &impl Fn(String)) -> Result<(), String> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        if let Some(err) = event.get("error").filter(|v| !v.is_null()) {
            return Err(format!("Upstream error: {}", extract_error_message(&err.to_string())));
        }
        if self.response_id.is_none() {
            self.response_id = event.get("id").and_then(Value::as_str).map(str::to_owned);
        }
        if self.response_model.is_none() {
            self.response_model = event.get("model").and_then(Value::as_str).map(str::to_owned);
        }
        if let Some(usage) = event.get("usage").and_then(normalize_openai_usage) {
            self.usage = Some(usage);
        }
        if let Some(content) = event
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
        {
            if !content.is_empty() {
                self.reply.push_str(content);
                on_delta(content.to_string());
            }
        }
        Ok(())
    }

    fn finish(
        mut self,
        fallback_model: &str,
        on_delta: &impl Fn(String),
    ) -> Result<PelicanChatOutput, String> {
        if !self.pending.is_empty() {
            let tail = String::from_utf8_lossy(&self.pending).trim().to_string();
            self.pending.clear();
            self.process_line(&tail, on_delta)?;
        }
        if self.reply.trim().is_empty() {
            return Err("PELICAN_STREAM_INCOMPLETE: chat stream contained no text".into());
        }
        Ok(PelicanChatOutput {
            uses_official_authorization: false,
            reply: self.reply,
            usage: self.usage,
            response_id: self.response_id,
            response_model: self
                .response_model
                .or_else(|| Some(fallback_model.to_string())),
            quota: None,
        })
    }
}

async fn stream_openai_responses(
    client: &reqwest::Client,
    base_url: &str,
    mut headers: HeaderMap,
    model: &str,
    effort: &str,
    prompt: &str,
    secrets: &[&str],
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let url = join_endpoint(base_url, "/responses");
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("text/event-stream, application/json"),
    );
    let mut payload = json!({
        "model": model,
        "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": prompt }] }],
        "instructions": PELICAN_DELIVERY_INSTRUCTIONS,
        "store": false,
        "stream": true
    });
    if effort != "none" {
        payload["reasoning"] = json!({ "effort": effort });
    }

    let response = timeout(IDLE_TIMEOUT, client.post(url).headers(headers).json(&payload).send())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=waiting for responses headers".to_string())?
        .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;

    let status = response.status();
    if !status.is_success() {
        let raw = read_bounded_body(response).await.unwrap_or_default();
        let safe = redact_secrets(raw, secrets);
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            extract_error_message(&safe)
        ));
    }

    let mut decoder = OpenAiResponsesSseDecoder::default();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = timeout(IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading responses SSE stream".to_string())?
    {
        let chunk = chunk.map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;
        decoder.push(&chunk, on_delta)?;
    }
    decoder.finish(model, on_delta)
}

#[derive(Default)]
struct OpenAiResponsesSseDecoder {
    pending: Vec<u8>,
    received: usize,
    reply: String,
    completed: Option<Value>,
}

impl OpenAiResponsesSseDecoder {
    fn push(&mut self, bytes: &[u8], on_delta: &impl Fn(String)) -> Result<(), String> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_RESPONSE_BYTES {
            return Err("PELICAN_RESPONSE_TOO_LARGE".into());
        }
        self.pending.extend_from_slice(bytes);
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&self.pending[..=pos])
                .trim()
                .to_string();
            self.pending.drain(..=pos);
            self.process_line(&line, on_delta)?;
        }
        Ok(())
    }

    fn process_line(&mut self, line: &str, on_delta: &impl Fn(String)) -> Result<(), String> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        match event.get("type").and_then(Value::as_str) {
            Some("response.output_text.delta" | "response.refusal.delta") => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        self.reply.push_str(delta);
                        on_delta(delta.to_string());
                    }
                }
            }
            Some("response.completed") => {
                if let Some(resp) = event.get("response").filter(|v| v.is_object()) {
                    self.completed = Some(resp.clone());
                }
            }
            Some("response.failed" | "response.incomplete" | "error") => {
                return Err(format!("Upstream error: {}", extract_error_message(data)));
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(
        mut self,
        fallback_model: &str,
        on_delta: &impl Fn(String),
    ) -> Result<PelicanChatOutput, String> {
        if !self.pending.is_empty() {
            let tail = String::from_utf8_lossy(&self.pending).trim().to_string();
            self.pending.clear();
            self.process_line(&tail, on_delta)?;
        }
        let completed_text = self
            .completed
            .as_ref()
            .and_then(|resp| resp.get("output"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
                    .flat_map(|item| {
                        item.get("content")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                    })
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let reply = if !completed_text.is_empty() {
            if self.reply.is_empty() {
                on_delta(completed_text.clone());
            }
            completed_text
        } else {
            self.reply
        };
        if reply.trim().is_empty() {
            return Err("PELICAN_STREAM_INCOMPLETE: responses stream contained no text".into());
        }
        let usage = self
            .completed
            .as_ref()
            .and_then(|r| r.get("usage"))
            .and_then(normalize_openai_usage);
        let response_id = self
            .completed
            .as_ref()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let response_model = self
            .completed
            .as_ref()
            .and_then(|r| r.get("model"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(fallback_model.to_string()));
        Ok(PelicanChatOutput {
            uses_official_authorization: false,
            reply,
            usage,
            response_id,
            response_model,
            quota: None,
        })
    }
}

async fn stream_anthropic_messages(
    client: &reqwest::Client,
    base_url: &str,
    mut headers: HeaderMap,
    model: &str,
    prompt: &str,
    secrets: &[&str],
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let url = join_endpoint(base_url, "/v1/messages");
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("text/event-stream, application/json"),
    );
    headers
        .entry(HeaderName::from_static("anthropic-version"))
        .or_insert_with(|| HeaderValue::from_static("2023-06-01"));

    let payload = json!({
        "model": model,
        "max_tokens": 16384,
        "system": PELICAN_DELIVERY_INSTRUCTIONS,
        "messages": [
            { "role": "user", "content": prompt }
        ],
        "stream": true
    });

    let response = timeout(IDLE_TIMEOUT, client.post(url).headers(headers).json(&payload).send())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=waiting for Anthropic headers".to_string())?
        .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;

    let status = response.status();
    if !status.is_success() {
        let raw = read_bounded_body(response).await.unwrap_or_default();
        let safe = redact_secrets(raw, secrets);
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            extract_error_message(&safe)
        ));
    }

    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));
    if is_json {
        let text = response
            .text()
            .await
            .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;
        return parse_anthropic_json(&text, model, on_delta);
    }

    let mut decoder = AnthropicSseDecoder::default();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = timeout(IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading Anthropic SSE stream".to_string())?
    {
        let chunk = chunk.map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?;
        decoder.push(&chunk, on_delta)?;
    }
    decoder.finish(model, on_delta)
}

fn parse_anthropic_json(
    raw: &str,
    fallback_model: &str,
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|_| "PELICAN_STREAM_INCOMPLETE: invalid Anthropic JSON".to_string())?;
    let reply = value
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    if reply.trim().is_empty() {
        return Err("PELICAN_STREAM_INCOMPLETE: empty Anthropic response".into());
    }
    on_delta(reply.clone());
    let usage = value.get("usage").and_then(normalize_openai_usage);
    Ok(PelicanChatOutput {
        uses_official_authorization: false,
        reply,
        usage,
        response_id: value.get("id").and_then(Value::as_str).map(str::to_owned),
        response_model: value
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(fallback_model.to_string())),
        quota: None,
    })
}

#[derive(Default)]
struct AnthropicSseDecoder {
    pending: Vec<u8>,
    received: usize,
    reply: String,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    response_id: Option<String>,
    response_model: Option<String>,
}

impl AnthropicSseDecoder {
    fn push(&mut self, bytes: &[u8], on_delta: &impl Fn(String)) -> Result<(), String> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_RESPONSE_BYTES {
            return Err("PELICAN_RESPONSE_TOO_LARGE".into());
        }
        self.pending.extend_from_slice(bytes);
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&self.pending[..=pos])
                .trim()
                .to_string();
            self.pending.drain(..=pos);
            self.process_line(&line, on_delta)?;
        }
        Ok(())
    }

    fn process_line(&mut self, line: &str, on_delta: &impl Fn(String)) -> Result<(), String> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                if let Some(msg) = event.get("message") {
                    if self.response_id.is_none() {
                        self.response_id = msg.get("id").and_then(Value::as_str).map(str::to_owned);
                    }
                    if self.response_model.is_none() {
                        self.response_model =
                            msg.get("model").and_then(Value::as_str).map(str::to_owned);
                    }
                    if let Some(input) = msg.pointer("/usage/input_tokens").and_then(Value::as_u64)
                    {
                        self.input_tokens = Some(input);
                    }
                    if let Some(output) =
                        msg.pointer("/usage/output_tokens").and_then(Value::as_u64)
                    {
                        self.output_tokens = Some(output);
                    }
                }
            }
            Some("content_block_delta") => {
                if event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta") {
                    if let Some(text) = event.pointer("/delta/text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            self.reply.push_str(text);
                            on_delta(text.to_string());
                        }
                    }
                }
            }
            Some("message_delta") => {
                if let Some(output) = event
                    .pointer("/usage/output_tokens")
                    .and_then(Value::as_u64)
                {
                    self.output_tokens = Some(output);
                }
            }
            Some("error") => {
                return Err(format!(
                    "Anthropic error: {}",
                    extract_error_message(data)
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(
        mut self,
        fallback_model: &str,
        on_delta: &impl Fn(String),
    ) -> Result<PelicanChatOutput, String> {
        if !self.pending.is_empty() {
            let tail = String::from_utf8_lossy(&self.pending).trim().to_string();
            self.pending.clear();
            self.process_line(&tail, on_delta)?;
        }
        if self.reply.trim().is_empty() {
            return Err("PELICAN_STREAM_INCOMPLETE: Anthropic stream contained no text".into());
        }
        let usage = (self.input_tokens.is_some() || self.output_tokens.is_some()).then(|| {
            let input = self.input_tokens.unwrap_or(0);
            let output = self.output_tokens.unwrap_or(0);
            json!({
                "input_tokens": input,
                "output_tokens": output,
                "total_tokens": input + output,
            })
        });
        Ok(PelicanChatOutput {
            uses_official_authorization: false,
            reply: self.reply,
            usage,
            response_id: self.response_id,
            response_model: self
                .response_model
                .or_else(|| Some(fallback_model.to_string())),
            quota: None,
        })
    }
}

// ---------------------------------------------------------------------------
// Live / Default Model Catalog Discovery per Platform
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Kiro (AWS Q runtime `generateAssistantResponse`, binary event-stream)
// ---------------------------------------------------------------------------

fn kiro_profile_arn(account: &crate::models::kiro::KiroAccount) -> Option<String> {
    for source in [account.kiro_profile_raw.as_ref(), account.kiro_auth_token_raw.as_ref()]
        .into_iter()
        .flatten()
    {
        for key in ["arn", "profileArn", "profile_arn"] {
            if let Some(arn) = source.get(key).and_then(Value::as_str) {
                let arn = arn.trim();
                if !arn.is_empty() {
                    return Some(arn.to_string());
                }
            }
        }
    }
    None
}

fn kiro_region(account: &crate::models::kiro::KiroAccount) -> (String, Option<String>) {
    let arn = kiro_profile_arn(account);
    let region = arn
        .as_deref()
        .and_then(|a| a.split(':').nth(3))
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .or_else(|| {
            account
                .idc_region
                .as_deref()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
        })
        .filter(|r| r.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or_else(|| "us-east-1".to_string());
    (region, arn)
}

fn kiro_auth(
    request: reqwest::RequestBuilder,
    account: &crate::models::kiro::KiroAccount,
    version: &str,
) -> reqwest::RequestBuilder {
    use sha2::{Digest, Sha256};
    let machine_id = format!("{:x}", Sha256::digest(format!("KotlinNativeAPI/{}", account.id).as_bytes()));
    let mut request = request
        .bearer_auth(account.access_token.trim())
        .header(
            USER_AGENT,
            format!("aws-sdk-js/1.0.27 ua/2.1 os/win32#10.0.19044 lang/js md/nodejs#22.21.1 api/codewhispererstreaming#1.0.27 m/E KiroIDE-{version}-{machine_id}"),
        )
        .header("x-amz-user-agent", format!("aws-sdk-js/1.0.27 KiroIDE-{version}-{machine_id}"))
        .header("x-amzn-kiro-agent-mode", "vibe")
        .header("x-amzn-codewhisperer-optout", "true")
        .header("amz-sdk-invocation-id", uuid::Uuid::new_v4().to_string())
        .header("amz-sdk-request", "attempt=1; max=3");
    let auth_method = account
        .kiro_auth_token_raw
        .as_ref()
        .and_then(|raw| raw.get("authMethod"))
        .and_then(Value::as_str);
    if auth_method == Some("external_idp") {
        request = request.header("TokenType", "EXTERNAL_IDP");
    }
    request
}

const KIRO_FALLBACK_VERSION: &str = "1.5.49";
static KIRO_VERSION_CACHE: std::sync::Mutex<Option<(String, std::time::Instant)>> =
    std::sync::Mutex::new(None);

/// Kiro rejects clients that report an outdated IDE version, so track the
/// version published on Kiro's own update feed (cached for 6 hours).
async fn kiro_client_version() -> String {
    if let Ok(cache) = KIRO_VERSION_CACHE.lock() {
        if let Some((version, at)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(6 * 3600) {
                return version.clone();
            }
        }
    }
    let fetched = async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .build()
            .ok()?;
        let body: Value = client
            .get("https://prod.download.desktop.kiro.dev/stable/metadata-win32-x64-user-stable.json")
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let version = body.get("currentRelease")?.as_str()?.trim().to_string();
        (!version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .then_some(version)
    }
    .await
    .unwrap_or_else(|| KIRO_FALLBACK_VERSION.to_string());
    if let Ok(mut cache) = KIRO_VERSION_CACHE.lock() {
        *cache = Some((fetched.clone(), std::time::Instant::now()));
    }
    fetched
}

fn kiro_token_expired(account: &crate::models::kiro::KiroAccount) -> bool {
    let Some(mut exp) = account.expires_at else {
        return false;
    };
    if exp > 1_000_000_000_000 {
        exp /= 1000;
    }
    exp <= chrono::Utc::now().timestamp() + 60
}

async fn kiro_load_fresh(account_id: &str) -> Result<crate::models::kiro::KiroAccount, String> {
    let account = crate::modules::kiro_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    if kiro_token_expired(&account) && account.refresh_token.is_some() {
        return crate::modules::kiro_account::refresh_account_token(account_id).await;
    }
    Ok(account)
}

async fn fetch_kiro_models(account_id: &str) -> Result<Vec<PelicanModelOption>, String> {
    let mut account = kiro_load_fresh(account_id).await?;
    let version = kiro_client_version().await;
    let client = build_http_client()?;
    let mut refreshed = false;
    let body: Value = loop {
        let (region, arn) = kiro_region(&account);
        let mut url = reqwest::Url::parse(&format!(
            "https://q.{region}.amazonaws.com/ListAvailableModels"
        ))
        .map_err(|e| e.to_string())?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("origin", "AI_EDITOR");
            if let Some(arn) = arn.as_deref() {
                query.append_pair("profileArn", arn);
            }
        }
        let response = timeout(Duration::from_secs(20), kiro_auth(client.get(url), &account, &version).send())
            .await
            .map_err(|_| "PELICAN_TIMEOUT: stage=Kiro model list".to_string())?
            .map_err(|e| e.without_url().to_string())?;
        let status = response.status();
        if matches!(status.as_u16(), 401 | 403) && !refreshed && account.refresh_token.is_some() {
            refreshed = true;
            account = crate::modules::kiro_account::refresh_account_token(account_id).await?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("HTTP {}", status.as_u16()));
        }
        break response.json().await.map_err(|e| e.to_string())?;
    };
    let mut out: Vec<PelicanModelOption> = Vec::new();
    let default_id = body
        .pointer("/defaultModel/modelId")
        .and_then(Value::as_str)
        .map(str::to_string);
    for item in body.get("models").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = item.get("modelId").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() || out.iter().any(|m| m.id == id) {
            continue;
        }
        let label = item
            .get("modelName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(id)
            .to_string();
        out.push(PelicanModelOption {
            id: id.to_string(),
            label,
            recommended: default_id.as_deref().map(|d| d == id),
        });
    }
    Ok(out)
}

async fn run_kiro_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let mut account = kiro_load_fresh(account_id).await?;
    let version = kiro_client_version().await;
    let client = build_http_client()?;
    let content = format!("{PELICAN_DELIVERY_INSTRUCTIONS}\n\n{prompt}");
    let mut refreshed = false;
    let response = loop {
        let (region, arn) = kiro_region(&account);
        let url = format!("https://q.{region}.amazonaws.com/generateAssistantResponse");
        let mut body = json!({
            "conversationState": {
                "conversationId": uuid::Uuid::new_v4().to_string(),
                "chatTriggerType": "MANUAL",
                "currentMessage": {
                    "userInputMessage": {
                        "content": content,
                        "modelId": model,
                        "origin": "AI_EDITOR"
                    }
                }
            }
        });
        if let Some(arn) = arn {
            body["profileArn"] = json!(arn);
        }
        let secret = account.access_token.clone();
        let response = timeout(
            Duration::from_secs(300),
            kiro_auth(client.post(url), &account, &version)
                .header(ACCEPT, "application/vnd.amazon.eventstream")
                .json(&body)
                .send(),
        )
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=waiting for Kiro headers".to_string())?
        .map_err(|e| redact_secrets(e.without_url().to_string(), &[&secret]))?;
        let status = response.status();
        if matches!(status.as_u16(), 401 | 403) && !refreshed && account.refresh_token.is_some() {
            refreshed = true;
            account = crate::modules::kiro_account::refresh_account_token(account_id).await?;
            continue;
        }
        if !status.is_success() {
            let raw = read_bounded_body(response).await.unwrap_or_default();
            let safe = redact_secrets(raw, &[&secret]);
            return Err(format!("HTTP {}: {}", status.as_u16(), extract_error_message(&safe)));
        }
        break response;
    };
    let secret = account.access_token.clone();
    consume_kiro_stream(response, model, &[&secret], &on_delta).await
}

async fn consume_kiro_stream(
    mut response: reqwest::Response,
    model: &str,
    secrets: &[&str],
    on_delta: &impl Fn(String),
) -> Result<PelicanChatOutput, String> {
    let mut decoder = KiroEventDecoder::default();
    while let Some(chunk) = timeout(IDLE_TIMEOUT, response.chunk())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading Kiro stream".to_string())?
        .map_err(|e| redact_secrets(e.without_url().to_string(), secrets))?
    {
        decoder.push(&chunk, on_delta)?;
    }
    if decoder.reply.trim().is_empty() {
        return Err("PELICAN_STREAM_INCOMPLETE: Kiro stream contained no text".into());
    }
    Ok(PelicanChatOutput {
        uses_official_authorization: false,
        reply: decoder.reply,
        usage: None,
        response_id: None,
        response_model: Some(model.to_string()),
        quota: None,
    })
}

#[derive(Default)]
struct KiroEventDecoder {
    buf: Vec<u8>,
    received: usize,
    reply: String,
}

impl KiroEventDecoder {
    fn push(&mut self, bytes: &[u8], on_delta: &impl Fn(String)) -> Result<(), String> {
        self.received = self.received.saturating_add(bytes.len());
        if self.received > MAX_RESPONSE_BYTES {
            return Err("PELICAN_RESPONSE_TOO_LARGE".into());
        }
        self.buf.extend_from_slice(bytes);
        loop {
            if self.buf.len() < 12 {
                return Ok(());
            }
            let total = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
            let hlen = u32::from_be_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) as usize;
            if total < 16 || hlen + 16 > total || total > MAX_RESPONSE_BYTES {
                return Err("PELICAN_STREAM_INCOMPLETE: invalid Kiro event frame".into());
            }
            if self.buf.len() < total {
                return Ok(());
            }
            let frame: Vec<u8> = self.buf.drain(..total).collect();
            self.handle(&frame[12..12 + hlen], &frame[12 + hlen..total - 4], on_delta)?;
        }
    }

    fn handle(&mut self, headers: &[u8], payload: &[u8], on_delta: &impl Fn(String)) -> Result<(), String> {
        let message_type = kiro_event_header(headers, ":message-type").unwrap_or_default();
        if message_type == "exception" || message_type == "error" {
            let text = String::from_utf8_lossy(payload).to_string();
            let kind = kiro_event_header(headers, ":exception-type")
                .or_else(|| kiro_event_header(headers, ":error-code"))
                .unwrap_or_else(|| "KiroError".into());
            return Err(format!("{kind}: {}", extract_error_message(&text)));
        }
        if kiro_event_header(headers, ":event-type").as_deref() != Some("assistantResponseEvent") {
            return Ok(());
        }
        if let Ok(value) = serde_json::from_slice::<Value>(payload) {
            if let Some(text) = value.get("content").and_then(Value::as_str) {
                if !text.is_empty() {
                    self.reply.push_str(text);
                    on_delta(text.to_string());
                }
            }
        }
        Ok(())
    }
}

/// Read a string-typed (type 7) header from an AWS event-stream header block.
fn kiro_event_header(headers: &[u8], wanted: &str) -> Option<String> {
    let len = headers.len();
    let mut i = 0;
    while i < len {
        let name_len = headers[i] as usize;
        i += 1;
        if i + name_len + 1 > len {
            return None;
        }
        let name = &headers[i..i + name_len];
        i += name_len;
        let kind = headers[i];
        i += 1;
        let value_len = match kind {
            0 | 1 => 0,
            2 => 1,
            3 => 2,
            4 => 4,
            5 | 8 => 8,
            9 => 16,
            6 | 7 => {
                if i + 2 > len {
                    return None;
                }
                let l = u16::from_be_bytes([headers[i], headers[i + 1]]) as usize;
                i += 2;
                l
            }
            _ => return None,
        };
        if i + value_len > len {
            return None;
        }
        if kind == 7 && name == wanted.as_bytes() {
            return Some(String::from_utf8_lossy(&headers[i..i + value_len]).to_string());
        }
        i += value_len;
    }
    None
}

// ---------------------------------------------------------------------------
// CLI platforms (Gemini / OpenCode / OpenClaw / Hermes / Kimi / Pi / Oh My Pi):
// run the account's isolated client in its non-interactive print mode.
// ---------------------------------------------------------------------------

const CLI_CHAT_TIMEOUT: Duration = Duration::from_secs(300);

fn cli_chat_args(platform: &str, model: &str, prompt: &str) -> Vec<String> {
    let pick = !(model.trim().is_empty() || model.eq_ignore_ascii_case("auto"));
    let model = model.trim().to_string();
    let prompt = prompt.to_string();
    match platform {
        "gemini" => {
            let mut args = vec!["--skip-trust".to_string(), "-p".to_string(), prompt];
            if pick {
                args.extend(["-m".to_string(), model]);
            }
            args
        }
        "opencode" => {
            let mut args = vec!["run".to_string()];
            if pick {
                args.extend(["-m".to_string(), model]);
            }
            args.push(prompt);
            args
        }
        "openclaw" => {
            let mut args = vec![
                "agent".to_string(),
                "--local".to_string(),
                "--message".to_string(),
                prompt,
            ];
            if pick {
                args.extend(["--model".to_string(), model]);
            }
            args
        }
        "hermes" => {
            let mut args = vec!["chat".to_string(), "-q".to_string(), prompt];
            if pick {
                args.extend(["-m".to_string(), model]);
            }
            args
        }
        "kimi" => {
            let mut args = vec!["--print".to_string(), "-p".to_string(), prompt];
            if pick {
                args.extend(["-m".to_string(), model]);
            }
            args
        }
        // pi / omp
        _ => {
            let mut args = vec!["-p".to_string(), prompt];
            if pick {
                args.extend(["--model".to_string(), model]);
            }
            args
        }
    }
}

fn strip_ansi(text: &str) -> String {
    static ANSI: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new("\u{1b}\\[[0-9;?]*[ -/]*[@-~]").unwrap());
    ANSI.replace_all(text, "").to_string()
}

async fn run_cli_chat(
    platform: &str,
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    use crate::modules::{cli_accounts as accounts, cli_accounts_native as native};
    let (platform_owned, account_owned) = (platform.to_string(), account_id.to_string());
    let (binary, profile, env) = tokio::task::spawn_blocking(move || {
        let (record, binary) = accounts::prepare_launch(&platform_owned, &account_owned)
            .map_err(|_| "pelican.error.accountUnavailable".to_string())?;
        let profile = accounts::profile_dir(&record)?;
        for name in ["config", "data", "cache", "state", "workspace"] {
            accounts::private_dir(&profile.join(name))?;
        }
        let env = native::environment(&platform_owned, &profile);
        Ok::<_, String>((binary, profile, env))
    })
    .await
    .map_err(|e| e.to_string())??;
    let full_prompt = format!("{PELICAN_DELIVERY_INSTRUCTIONS}\n\n{prompt}");
    let args = cli_chat_args(platform, model, &full_prompt);
    let working = profile.join("workspace");

    #[cfg(windows)]
    let mut command = {
        use base64::Engine;
        let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let mut script = String::from(
            "$ErrorActionPreference = 'Stop'\n[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n",
        );
        for name in native::CLEAR_ENV {
            script.push_str(&format!("Remove-Item -LiteralPath 'Env:{name}' -ErrorAction SilentlyContinue\n"));
        }
        for (name, value) in &env {
            script.push_str(&format!("$env:{name} = {}\n", quote(value)));
        }
        script.push_str(&format!(
            "Set-Location -LiteralPath {}\n& {} {}\nexit $LASTEXITCODE\n",
            quote(&working.to_string_lossy()),
            quote(&binary.to_string_lossy()),
            args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
        ));
        let encoded = base64::engine::general_purpose::STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        if encoded.len() > 30_000 {
            return Err("pelican.error.invalidRequest".into());
        }
        let mut command = tokio::process::Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
        command.creation_flags(0x08000000);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = tokio::process::Command::new(&binary);
        command.args(&args).current_dir(&working);
        for name in native::CLEAR_ENV {
            command.env_remove(name);
        }
        for (key, value) in &env {
            command.env(key, value);
        }
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env("NO_COLOR", "1")
        .env("CI", "1")
        .kill_on_drop(true);
    let output = timeout(CLI_CHAT_TIMEOUT, command.output())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=CLI client did not finish in 300s".to_string())?
        .map_err(|e| format!("启动 {platform} 客户端失败: {e}"))?;
    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout)).trim().to_string();
    if !output.status.success() || stdout.is_empty() {
        let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
        let detail = if stderr.trim().is_empty() { stdout.clone() } else { stderr };
        let tail: String = detail.trim().chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(if output.status.success() {
            format!("PELICAN_STREAM_INCOMPLETE: {platform} 客户端没有输出。{tail}")
        } else {
            format!("{platform} 客户端退出码 {}：{tail}", output.status.code().unwrap_or(-1))
        });
    }
    on_delta(stdout.clone());
    Ok(PelicanChatOutput {
        uses_official_authorization: false,
        reply: stdout,
        usage: None,
        response_id: None,
        response_model: Some(model.to_string()),
        quota: None,
    })
}

// ---------------------------------------------------------------------------
// MiniMax Code (OAuth token -> Anthropic-compatible Messages API)
// ---------------------------------------------------------------------------

fn minimax_api_base(region: &str) -> &'static str {
    if region == "en" {
        "https://api.minimax.io/anthropic"
    } else {
        "https://api.minimaxi.com/anthropic"
    }
}

fn unix_expired(expires_at: Option<i64>) -> bool {
    let Some(mut exp) = expires_at else {
        return false;
    };
    if exp > 1_000_000_000_000 {
        exp /= 1000;
    }
    exp <= chrono::Utc::now().timestamp() + 60
}

async fn run_minimax_code_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let mut account = crate::modules::minimax_code_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    if unix_expired(account.expires_at) && account.refresh_token.is_some() {
        account = crate::modules::minimax_code_account::refresh_account_token(account_id).await?;
    }
    let client = build_http_client()?;
    let mut refreshed = false;
    loop {
        let token = account.access_token.trim().to_string();
        if token.is_empty() {
            return Err("pelican.error.accountUnavailable".into());
        }
        let mut headers = HeaderMap::new();
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| "Invalid MiniMax token".to_string())?;
        auth.set_sensitive(true);
        headers.insert(AUTHORIZATION, auth);
        let base = minimax_api_base(account.region.as_deref().unwrap_or(""));
        match stream_anthropic_messages(&client, base, headers, model, prompt, &[&token], &on_delta).await {
            Err(error) if error.starts_with("HTTP 401") && !refreshed && account.refresh_token.is_some() => {
                refreshed = true;
                account = crate::modules::minimax_code_account::refresh_account_token(account_id).await?;
            }
            other => return other,
        }
    }
}

// ---------------------------------------------------------------------------
// Zed (cloud.zed.dev LLM token -> /completions, newline-delimited events)
// ---------------------------------------------------------------------------

async fn run_zed_chat(
    account_id: &str,
    model: &str,
    prompt: &str,
    on_delta: impl Fn(String) + Send + Sync + 'static,
) -> Result<PelicanChatOutput, String> {
    let stored = crate::modules::zed_account::load_stored_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    let access_token = stored.access_token.trim().to_string();
    if access_token.is_empty() {
        return Err("pelican.error.accountUnavailable".into());
    }
    let authorization = format!("{} {}", stored.public_account.user_id.trim(), access_token);
    let client = build_http_client()?;
    let secrets = [access_token.as_str()];

    let token_response = timeout(
        Duration::from_secs(30),
        client
            .post("https://cloud.zed.dev/client/llm_tokens")
            .header("Authorization", &authorization)
            .header(CONTENT_TYPE, "application/json")
            .send(),
    )
    .await
    .map_err(|_| "PELICAN_TIMEOUT: stage=Zed LLM token".to_string())?
    .map_err(|e| redact_secrets(e.without_url().to_string(), &secrets))?;
    if !token_response.status().is_success() {
        let status = token_response.status().as_u16();
        let raw = read_bounded_body(token_response).await.unwrap_or_default();
        return Err(format!(
            "HTTP {status}: {}",
            extract_error_message(&redact_secrets(raw, &secrets))
        ));
    }
    let token_body: Value = token_response.json().await.map_err(|e| e.to_string())?;
    let llm_token = token_body
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "Zed did not return an LLM token".to_string())?;
    let secrets = [access_token.as_str(), llm_token.as_str()];

    let body = json!({
        "thread_id": null,
        "prompt_id": null,
        "provider": "anthropic",
        "model": model,
        "provider_request": {
            "model": model,
            "max_tokens": 16384,
            "system": PELICAN_DELIVERY_INSTRUCTIONS,
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": prompt }] }
            ],
            "stream": true
        }
    });
    let response = timeout(
        Duration::from_secs(300),
        client
            .post("https://cloud.zed.dev/completions")
            .bearer_auth(&llm_token)
            .header("x-zed-version", "0.215.0")
            .json(&body)
            .send(),
    )
    .await
    .map_err(|_| "PELICAN_TIMEOUT: stage=waiting for Zed headers".to_string())?
    .map_err(|e| redact_secrets(e.without_url().to_string(), &secrets))?;
    let status = response.status();
    if !status.is_success() {
        let raw = read_bounded_body(response).await.unwrap_or_default();
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            extract_error_message(&redact_secrets(raw, &secrets))
        ));
    }

    let mut stream = response.bytes_stream();
    let mut pending: Vec<u8> = Vec::new();
    let mut reply = String::new();
    let mut received = 0usize;
    while let Some(chunk) = timeout(IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| "PELICAN_TIMEOUT: stage=reading Zed stream".to_string())?
    {
        let chunk = chunk.map_err(|e| redact_secrets(e.without_url().to_string(), &secrets))?;
        received = received.saturating_add(chunk.len());
        if received > MAX_RESPONSE_BYTES {
            return Err("PELICAN_RESPONSE_TOO_LARGE".into());
        }
        pending.extend_from_slice(&chunk);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&pending[..pos]).trim().to_string();
            pending.drain(..=pos);
            zed_process_line(&line, &mut reply, &on_delta)?;
        }
    }
    let tail = String::from_utf8_lossy(&pending).trim().to_string();
    zed_process_line(&tail, &mut reply, &on_delta)?;
    if reply.trim().is_empty() {
        return Err("PELICAN_STREAM_INCOMPLETE: Zed stream contained no text".into());
    }
    Ok(PelicanChatOutput {
        uses_official_authorization: false,
        reply,
        usage: None,
        response_id: None,
        response_model: Some(model.to_string()),
        quota: None,
    })
}

fn zed_process_line(line: &str, reply: &mut String, on_delta: &impl Fn(String)) -> Result<(), String> {
    if line.is_empty() {
        return Ok(());
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Ok(());
    };
    // Zed wraps provider events; accept both wrapped and bare shapes.
    let event = value.get("event").unwrap_or(&value);
    match event.get("type").and_then(Value::as_str) {
        Some("content_block_delta") => {
            if let Some(text) = event.pointer("/delta/text").and_then(Value::as_str) {
                if !text.is_empty() {
                    reply.push_str(text);
                    on_delta(text.to_string());
                }
            }
        }
        Some("error") => {
            let message = event
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("Zed upstream error");
            return Err(truncate_text(message, 1000));
        }
        _ => {}
    }
    if value.get("status").and_then(Value::as_str) == Some("failed") {
        let message = value
            .pointer("/failed/message")
            .or_else(|| value.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Zed request failed");
        return Err(truncate_text(message, 1000));
    }
    Ok(())
}

pub async fn list_platform_models(
    platform: &str,
    account_id: Option<&str>,
) -> Result<Vec<PelicanModelOption>, String> {
    let platform = normalize_platform(Some(platform))?;
    match platform.as_str() {
        "antigravity" => {
            if let Ok(models) = crate::modules::wakeup::fetch_available_models().await {
                if !models.is_empty() {
                    return Ok(models
                        .into_iter()
                        .map(|m| PelicanModelOption {
                            id: m.id,
                            label: m.display_name,
                            recommended: m.recommended,
                        })
                        .collect());
                }
            }
            Ok(default_models_for("antigravity"))
        }
        "workbuddy" | "codebuddy_cn" | "codebuddy" | "workbuddy_ai" => {
            if let Some(id) = account_id.filter(|v| !v.trim().is_empty()) {
                if let Ok(acc) = load_acp_account(&platform, id) {
                    let probe = acc.as_probe();
                    if let Ok(models) =
                        workbuddy_model_probe::fetch_cloud_models_for(acc.base_url, &probe).await
                    {
                        if !models.is_empty() {
                            return Ok(models
                                .into_iter()
                                .map(|m| PelicanModelOption {
                                    label: m.name.unwrap_or_else(|| m.id.clone()),
                                    id: m.id,
                                    recommended: Some(m.is_default),
                                })
                                .collect());
                        }
                    }
                }
            }
            Ok(default_models_for(&platform))
        }
        "kiro" => {
            if let Some(id) = account_id.filter(|v| !v.trim().is_empty()) {
                if let Ok(models) = fetch_kiro_models(id).await {
                    if !models.is_empty() {
                        return Ok(models);
                    }
                }
            }
            Ok(default_models_for("kiro"))
        }
        "github_copilot" => {
            if let Some(id) = account_id.filter(|v| !v.trim().is_empty()) {
                if let Ok(models) = fetch_github_copilot_models(id).await {
                    if !models.is_empty() {
                        return Ok(models);
                    }
                }
            }
            Ok(default_models_for("github_copilot"))
        }
        "claude" => {
            let mut models = Vec::new();
            if let Some(id) = account_id.filter(|v| !v.trim().is_empty()) {
                if let Some(acc) = crate::modules::claude_account::load_account(id) {
                    for list in [acc.desktop_gateway_models, acc.api_model_catalog]
                        .into_iter()
                        .flatten()
                    {
                        for item in list {
                            let trimmed = item.trim();
                            if !trimmed.is_empty() && !models.iter().any(|m: &PelicanModelOption| m.id == trimmed) {
                                models.push(PelicanModelOption {
                                    id: trimmed.to_string(),
                                    label: trimmed.to_string(),
                                    recommended: None,
                                });
                            }
                        }
                    }
                }
            }
            if models.is_empty() {
                models = default_models_for("claude");
            }
            Ok(models)
        }
        "grok" => {
            let mut models = default_models_for("grok");
            if let Some(id) = account_id.filter(|v| !v.trim().is_empty()) {
                if let Some(acc) = crate::modules::grok_account::load_account(id) {
                    if let Some(api_model) = acc.api_model.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                        if !models.iter().any(|m| m.id == api_model) {
                            models.insert(
                                0,
                                PelicanModelOption {
                                    id: api_model.to_string(),
                                    label: api_model.to_string(),
                                    recommended: Some(true),
                                },
                            );
                        }
                    }
                }
            }
            Ok(models)
        }
        other => Ok(default_models_for(other)),
    }
}

async fn fetch_github_copilot_models(account_id: &str) -> Result<Vec<PelicanModelOption>, String> {
    let account = crate::modules::github_copilot_account::load_account(account_id)
        .ok_or_else(|| "pelican.error.accountUnavailable".to_string())?;
    let (token, base) = if !account.github_access_token.trim().is_empty() {
        let bundle =
            crate::modules::github_copilot_oauth::refresh_copilot_token(&account.github_access_token)
                .await?;
        (
            bundle.token,
            bundle
                .api_endpoint
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_COPILOT_API_BASE.to_string()),
        )
    } else {
        (
            account.copilot_token,
            DEFAULT_COPILOT_API_BASE.to_string(),
        )
    };
    let client = crate::utils::http::create_client(15);
    let resp = client
        .get(join_endpoint(&base, "/models"))
        .bearer_auth(&token)
        .header("Editor-Version", "vscode/1.99.0")
        .header("Editor-Plugin-Version", "copilot-chat/0.26.0")
        .header("Copilot-Integration-Id", "vscode-chat")
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(items) = body.get("data").and_then(Value::as_array) {
        for item in items {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if id.is_empty() || !seen.insert(id.to_string()) {
                continue;
            }
            let model_picker = item
                .get("model_picker_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if !model_picker {
                continue;
            }
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(id);
            out.push(PelicanModelOption {
                id: id.to_string(),
                label: name.to_string(),
                recommended: None,
            });
        }
    }
    Ok(out)
}

fn default_models_for(platform: &str) -> Vec<PelicanModelOption> {
    let list: &[(&str, &str)] = match platform {
        "antigravity" => &[
            ("gemini-3.1-pro-high", "Gemini 3.1 Pro (High)"),
            ("gemini-3.1-pro-low", "Gemini 3.1 Pro (Low)"),
            ("gemini-2.5-flash", "Gemini 2.5 Flash"),
            ("claude-sonnet-4-6", "Claude Sonnet 4.6"),
            ("claude-opus-4-6-thinking", "Claude Opus 4.6 (Thinking)"),
        ],
        "claude" => &[
            ("claude-sonnet-4-5", "Claude Sonnet 4.5"),
            ("claude-opus-4-5", "Claude Opus 4.5"),
            ("claude-sonnet-4-20250514", "Claude Sonnet 4"),
            ("claude-3-7-sonnet-20250219", "Claude 3.7 Sonnet"),
            ("claude-3-5-haiku-20241022", "Claude 3.5 Haiku"),
        ],
        "grok" => &[
            ("grok-4.7", "Grok 4.7"),
            ("grok-4.6", "Grok 4.6"),
            ("grok-4.5", "Grok 4.5"),
            ("grok-4.3", "Grok 4.3"),
        ],
        "gemini" => &[
            ("auto", "客户端默认模型"),
            ("gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("gemini-2.5-flash", "Gemini 2.5 Flash"),
        ],
        "opencode" | "openclaw" | "hermes" | "kimi" | "pi" | "omp" => &[("auto", "客户端默认模型")],
        "zed" => &[
            ("claude-sonnet-4-5", "Claude Sonnet 4.5"),
            ("claude-haiku-4-5", "Claude Haiku 4.5"),
            ("claude-opus-4-5", "Claude Opus 4.5"),
        ],
        "minimaxcode" => &[
            ("MiniMax-M2", "MiniMax M2"),
            ("MiniMax-M2.1", "MiniMax M2.1"),
        ],
        "kiro" => &[
            ("auto", "Auto"),
            ("claude-sonnet-4.5", "Claude Sonnet 4.5"),
            ("claude-sonnet-4", "Claude Sonnet 4"),
            ("claude-haiku-4.5", "Claude Haiku 4.5"),
            ("claude-opus-4.5", "Claude Opus 4.5"),
        ],
        "zcode" => &[
            ("GLM-5.2", "GLM-5.2"),
            ("glm-5-turbo", "GLM-5 Turbo"),
            ("glm-4.7", "GLM-4.7"),
        ],
        "deepseek" => &[
            ("deepseek-chat", "DeepSeek Chat"),
            ("deepseek-reasoner", "DeepSeek Reasoner"),
            ("deepseek-flash", "DeepSeek V4.1 Flash"),
            ("deepseek-v4-pro", "DeepSeek V4 Pro"),
        ],
        "github_copilot" => &[
            ("gpt-4.1", "GPT-4.1"),
            ("gpt-4o", "GPT-4o"),
            ("claude-sonnet-4", "Claude Sonnet 4"),
            ("o3-mini", "o3-mini"),
            ("gemini-2.5-pro", "Gemini 2.5 Pro"),
        ],
        "workbuddy" | "codebuddy_cn" | "codebuddy" | "workbuddy_ai" => &[
            ("claude-sonnet-4-5", "Claude Sonnet 4.5"),
            ("deepseek-v3.2", "DeepSeek V3.2"),
            ("gpt-5", "GPT-5"),
        ],
        "t3code" => &[
            ("gpt-6-astra", "GPT-6 Astra (Codex)"),
            ("gemini-2.5-pro", "Gemini 2.5 Pro (Antigravity)"),
            ("claude-sonnet-4-5", "Claude Sonnet 4.5 (Claude)"),
        ],
        _ => &[
            ("gpt-4.1", "GPT-4.1"),
            ("claude-sonnet-4-5", "Claude Sonnet 4.5"),
            ("deepseek-chat", "DeepSeek Chat"),
        ],
    };
    list.iter()
        .enumerate()
        .map(|(idx, (id, label))| PelicanModelOption {
            id: (*id).to_string(),
            label: (*label).to_string(),
            recommended: (idx == 0).then_some(true),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_supported_platforms_and_rejects_unknown() {
        assert_eq!(normalize_platform(None).unwrap(), "codex");
        assert_eq!(normalize_platform(Some("")).unwrap(), "codex");
        assert_eq!(normalize_platform(Some("github-copilot")).unwrap(), "github_copilot");
        assert_eq!(normalize_platform(Some("codebuddy-cn")).unwrap(), "codebuddy_cn");
        assert_eq!(normalize_platform(Some("trae-solo-cn")).unwrap(), "trae_solo_cn");
        assert!(normalize_platform(Some("unknown_platform")).is_err());

        assert!(supports_direct_accounts("codex"));
        assert!(supports_direct_accounts("antigravity"));
        assert!(supports_direct_accounts("claude"));
        assert!(supports_direct_accounts("grok"));
        assert!(supports_direct_accounts("zcode"));
        assert!(supports_direct_accounts("workbuddy"));
        assert!(supports_direct_accounts("codebuddy_cn"));
        assert!(supports_direct_accounts("codebuddy"));
        assert!(supports_direct_accounts("workbuddy_ai"));
        assert!(supports_direct_accounts("github_copilot"));
        assert!(supports_direct_accounts("t3code"));

        assert!(!supports_direct_accounts("cursor"));
        assert!(!supports_direct_accounts("windsurf"));
        assert!(supports_direct_accounts("kiro"));
        assert!(!supports_direct_accounts("qoder"));
        assert!(!supports_direct_accounts("trae"));
        assert!(supports_direct_accounts("zed"));
        assert!(supports_direct_accounts("minimaxcode"));
    }

    #[test]
    fn validates_custom_endpoint_and_strips_api_key_from_snapshot() {
        let cfg = CustomEndpointConfig {
            label: "My Relay".into(),
            base_url: "https://relay.example.com/v1/".into(),
            api_key: "sk-super-secret-12345".into(),
            wire_api: "chat_completions".into(),
            auth_scheme: Some("bearer".into()),
        };
        let snap = validate_custom_endpoint(&cfg).unwrap();
        assert_eq!(snap.label, "My Relay");
        assert_eq!(snap.base_url, "https://relay.example.com/v1");
        assert_eq!(snap.wire_api, "chat_completions");
        assert_eq!(snap.auth_scheme.as_deref(), Some("bearer"));
        let serialized = serde_json::to_string(&snap).unwrap();
        assert!(!serialized.contains("sk-super-secret-12345"));

        // Reject embedded credentials or invalid scheme
        let mut bad = cfg.clone();
        bad.base_url = "https://user:pass@relay.example.com/v1".into();
        assert!(validate_custom_endpoint(&bad).is_err());
        bad.base_url = "ftp://relay.example.com/v1".into();
        assert!(validate_custom_endpoint(&bad).is_err());
    }

    #[test]
    fn parses_t3code_composite_ids() {
        assert_eq!(
            parse_t3code_composite_id("t3code__codex__acc_123"),
            Some(("codex", "acc_123"))
        );
        assert_eq!(
            parse_t3code_composite_id("t3code__antigravity__user_a"),
            Some(("antigravity", "user_a"))
        );
        assert_eq!(
            parse_t3code_composite_id("t3code__claude__claude_abc"),
            Some(("claude", "claude_abc"))
        );
        assert_eq!(parse_t3code_composite_id("t3code__unknown__x"), None);
        assert_eq!(parse_t3code_composite_id("codex_123"), None);
    }

    #[test]
    fn joins_endpoints_without_duplicating_v1_or_suffix() {
        assert_eq!(
            join_endpoint("https://api.openai.com/v1", "/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            join_endpoint("https://api.anthropic.com", "/v1/messages"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            join_endpoint("https://proxy.example.com/v1", "/v1/messages"),
            "https://proxy.example.com/v1/messages"
        );
        assert_eq!(
            join_endpoint("https://api.x.ai/v1/responses", "/responses"),
            "https://api.x.ai/v1/responses"
        );
    }

    #[test]
    fn decodes_openai_chat_sse_stream_and_usage() {
        let mut decoder = OpenAiChatSseDecoder::default();
        let deltas = std::cell::RefCell::new(Vec::new());
        let sse = concat!(
            "data: {\"id\":\"chatcmpl-1\",\"model\":\"gpt-4.1\",\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"model\":\"gpt-4.1\",\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl-1\",\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":5,\"total_tokens\":17}}\n\n",
            "data: [DONE]\n\n"
        );
        decoder
            .push(sse.as_bytes(), &|d| deltas.borrow_mut().push(d))
            .unwrap();
        let out = decoder.finish("gpt-4.1", &|_| {}).unwrap();
        assert_eq!(out.reply, "Hello world");
        assert_eq!(deltas.into_inner(), vec!["Hello ", "world"]);
        assert_eq!(out.response_id.as_deref(), Some("chatcmpl-1"));
        assert_eq!(out.usage.unwrap()["total_tokens"], 17);
    }

    #[test]
    fn decodes_anthropic_sse_stream_and_usage() {
        let mut decoder = AnthropicSseDecoder::default();
        let deltas = std::cell::RefCell::new(Vec::new());
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":25,\"output_tokens\":0}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"<svg></svg>\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":10}}\n\n"
        );
        decoder
            .push(sse.as_bytes(), &|d| deltas.borrow_mut().push(d))
            .unwrap();
        let out = decoder.finish("claude-sonnet-4-5", &|_| {}).unwrap();
        assert_eq!(out.reply, "<svg></svg>");
        assert_eq!(deltas.into_inner(), vec!["<svg></svg>"]);
        assert_eq!(out.response_id.as_deref(), Some("msg_1"));
        assert_eq!(out.usage.unwrap()["total_tokens"], 35);
    }

    #[test]
    fn decodes_antigravity_cloud_code_sse_skipping_thoughts() {
        let mut decoder = AntigravitySseDecoder::default();
        let deltas = std::cell::RefCell::new(Vec::new());
        let sse = concat!(
            "data: {\"response\":{\"responseId\":\"ag_1\",\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"thinking...\",\"thought\":true},{\"text\":\"21\"}]}}],\"usageMetadata\":{\"promptTokenCount\":10,\"candidatesTokenCount\":3,\"totalTokenCount\":13}}}\n\n"
        );
        decoder
            .push(sse.as_bytes(), &|d| deltas.borrow_mut().push(d))
            .unwrap();
        let out = decoder.finish("gemini-2.5-pro", &|_| {}).unwrap();
        assert_eq!(out.reply, "21");
        assert_eq!(deltas.into_inner(), vec!["21"]);
        assert_eq!(out.response_id.as_deref(), Some("ag_1"));
        assert_eq!(out.usage.unwrap()["total_tokens"], 13);
    }

    #[test]
    fn redacts_secrets_from_error_strings() {
        let msg = redact_secrets("failed with Bearer sk-secret-9999".into(), &["sk-secret-9999"]);
        assert!(!msg.contains("sk-secret-9999"));
        assert!(msg.contains("[redacted]"));
    }
}
