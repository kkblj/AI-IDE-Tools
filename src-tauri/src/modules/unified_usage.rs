//! Unified multi-platform & multi-account usage statistics and cache hit rate engine.
//!
//! Aggregates exact token, prompt-cache, cost, latency, and request telemetry from:
//! 1. Codex API Service (`codex_local_access_logs.sqlite`, exact per-account)
//! 2. Codex Local Sessions (`codex_session_usage.sqlite`, attributed via instance-to-account bindings)
//! 3. Antigravity Local Usage (`antigravity_token_usage`, attributed via `antigravity_switch_history`)
//! 4. Claude Code Sessions (`~/.claude/projects` + managed `claude_instance` dirs)
//! 5. GitHub Copilot CLI (`~/.copilot/session-state` + managed `github_copilot_instance` dirs)
//! 6. WorkBuddy & WorkBuddy AI (`~/.workbuddy/projects` + managed `workbuddy_instance` dirs)
//! 7. CodeBuddy & CodeBuddy CN (`~/.codebuddy/projects` + managed `codebuddy*_instance` dirs)
//! 8. Grok CLI (`~/.grok/{sessions,archived_sessions}` + managed `grok_instance` dirs)
//! 9. Pelican Benchmark History (`codex_pelican/history.sqlite3`, exact per-platform & per-account)
//!
//! Unlike single-account global trackers, every event carries `(platform, account_id, account_label)`,
//! and query responses merge live registered accounts across all 18+ platforms so users can inspect
//! global, per-platform, and per-account usage & prompt cache hit rates side-by-side.

use chrono::{DateTime, Datelike, Duration, FixedOffset, TimeZone, Timelike, Utc};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;
use tauri::Emitter;

use crate::modules::unified_usage_parsers::{
    collect_claude_jsonl_files, collect_codebuddy_style_files, collect_files_named,
    compute_cache_hit_rate, estimate_cost_and_savings, parse_claude_jsonl_file,
    parse_codebuddy_style_reader, parse_copilot_events_reader, parse_grok_updates_reader,
    parse_timestamp_secs, NormalizedUsageEvent,
};

const DB_FILE_NAME: &str = "unified_usage.sqlite";
const SCHEMA_VERSION: &str = "1";
const MAX_LOGS_PAGE_SIZE: usize = 200;
const DEFAULT_LOGS_PAGE_SIZE: usize = 50;
const BACKGROUND_SYNC_INTERVAL_SECS: u64 = 10 * 60;
pub const UNIFIED_USAGE_SYNCED_EVENT: &str = "unified-usage-synced";

static SYNC_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static INITIALIZED_DB_PATHS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
static BACKGROUND_SYNC_STARTED: AtomicBool = AtomicBool::new(false);

fn sync_lock() -> &'static Mutex<()> {
    SYNC_LOCK.get_or_init(|| Mutex::new(()))
}

fn initialized_db_paths() -> &'static Mutex<HashSet<PathBuf>> {
    INITIALIZED_DB_PATHS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Ordered canonical platform list matching Cockpit Tools' supported platforms.
pub const KNOWN_PLATFORMS: &[&str] = &[
    "codex",
    "antigravity",
    "claude",
    "github_copilot",
    "grok",
    "workbuddy",
    "workbuddy_ai",
    "codebuddy",
    "codebuddy_cn",
    "cursor",
    "windsurf",
    "kiro",
    "qoder",
    "trae",
    "zed",
    "zcode",
    "t3code",
    "minimaxcode",
    "deepseek",
];

/// Platforms that natively emit local token/cache session logs or gateway telemetry.
pub fn platform_supports_local_telemetry(platform: &str) -> bool {
    matches!(
        platform,
        "codex"
            | "antigravity"
            | "claude"
            | "github_copilot"
            | "grok"
            | "workbuddy"
            | "workbuddy_ai"
            | "codebuddy"
            | "codebuddy_cn"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredAccountInfo {
    pub platform: String,
    pub account_id: String,
    pub account_label: String,
    pub plan: Option<String>,
    pub is_current: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedUsageQuery {
    /// "today" | "24h" | "7d" | "14d" | "30d" | "all" | "custom"
    pub preset: Option<String>,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub platform: Option<String>,
    pub account_id: Option<String>,
    pub model: Option<String>,
    /// "all" | "local_session" | "api_gateway" | "pelican"
    pub source_kind: Option<String>,
    pub status_code: Option<i32>,
    pub search: Option<String>,
    pub logs_page: Option<usize>,
    pub logs_page_size: Option<usize>,
    /// JS `new Date().getTimezoneOffset()` or east-positive minutes; we accept east-positive `tzOffsetMinutes`
    /// (e.g., UTC+8 => +480, matching `antigravity_token_usage`).
    pub tz_offset_minutes: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedUsageSyncResult {
    pub imported: u64,
    pub files_scanned: u64,
    pub sources_synced: Vec<String>,
    pub errors: Vec<String>,
    pub last_synced_at: i64,
    pub rebuilt: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedUsageSummary {
    pub total_requests: u64,
    pub success_requests: u64,
    pub success_rate: f64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub real_total_tokens: u64,
    pub cacheable_input_tokens: u64,
    /// Fraction in `[0.0, 1.0]`: `cache_read / (fresh_input + cache_creation + cache_read)`.
    pub cache_hit_rate: f64,
    pub total_cost_usd: f64,
    pub cache_savings_usd: f64,
    pub avg_latency_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformUsageRow {
    pub platform: String,
    pub account_count: usize,
    pub active_account_count: usize,
    pub supports_telemetry: bool,
    pub has_telemetry: bool,
    pub requests: u64,
    pub success_rate: f64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub real_total_tokens: u64,
    pub cacheable_input_tokens: u64,
    pub cache_hit_rate: f64,
    pub total_cost_usd: f64,
    pub cache_savings_usd: f64,
    pub last_active_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsageRow {
    pub platform: String,
    pub account_id: String,
    pub account_label: String,
    pub plan: Option<String>,
    pub is_current: bool,
    pub supports_telemetry: bool,
    pub has_telemetry: bool,
    pub requests: u64,
    pub success_rate: f64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub real_total_tokens: u64,
    pub cacheable_input_tokens: u64,
    pub cache_hit_rate: f64,
    pub total_cost_usd: f64,
    pub cache_savings_usd: f64,
    pub last_active_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsageRow {
    pub model: String,
    pub platforms: Vec<String>,
    pub requests: u64,
    pub success_rate: f64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub real_total_tokens: u64,
    pub cacheable_input_tokens: u64,
    pub cache_hit_rate: f64,
    pub total_cost_usd: f64,
    pub cache_savings_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTrendPoint {
    pub bucket_key: String,
    pub label: String,
    pub timestamp_sec: i64,
    pub requests: u64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub real_total_tokens: u64,
    pub cacheable_input_tokens: u64,
    pub cache_hit_rate: Option<f64>,
    pub cost_usd: f64,
    pub cache_savings_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageHeatmapDay {
    pub date: String,
    pub requests: u64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub real_total_tokens: u64,
    pub cacheable_input_tokens: u64,
    pub cache_hit_rate: Option<f64>,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLogItem {
    pub event_id: String,
    pub platform: String,
    pub account_id: String,
    pub account_label: String,
    pub source_kind: String,
    pub model: String,
    pub timestamp_sec: i64,
    pub fresh_input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub real_total_tokens: u64,
    pub cache_hit_rate: Option<f64>,
    pub cost_usd: f64,
    pub cache_savings_usd: f64,
    pub latency_ms: u64,
    pub first_token_ms: Option<u64>,
    pub status_code: i32,
    pub success: bool,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLogsPage {
    pub items: Vec<UsageLogItem>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformFilterOption {
    pub platform: String,
    pub account_count: usize,
    pub has_telemetry: bool,
    pub supports_telemetry: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountFilterOption {
    pub platform: String,
    pub account_id: String,
    pub account_label: String,
    pub plan: Option<String>,
    pub is_current: bool,
    pub has_telemetry: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedUsageReport {
    pub summary: UnifiedUsageSummary,
    pub by_platform: Vec<PlatformUsageRow>,
    pub by_account: Vec<AccountUsageRow>,
    pub by_model: Vec<ModelUsageRow>,
    pub trends: Vec<UsageTrendPoint>,
    pub heatmap: Vec<UsageHeatmapDay>,
    pub recent_logs: UsageLogsPage,
    pub available_platforms: Vec<PlatformFilterOption>,
    pub available_accounts: Vec<AccountFilterOption>,
    pub available_models: Vec<String>,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub is_hourly: bool,
    pub last_synced_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedUsageSyncAndQueryResponse {
    pub sync: UnifiedUsageSyncResult,
    pub report: UnifiedUsageReport,
}

fn normalize_platform_filter(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return None;
    }
    let normalized = trimmed.to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "claude_manager" => Some("claude".to_string()),
        "trae_solo" | "trae_cn" | "trae_solo_cn" => Some("trae".to_string()),
        "ghcp" => Some("github_copilot".to_string()),
        other => Some(other.to_string()),
    }
}

fn db_path() -> Result<PathBuf, String> {
    Ok(crate::modules::account::get_data_dir()?.join(DB_FILE_NAME))
}

fn home_dir() -> Option<PathBuf> {
    dirs::home_dir()
}

fn file_mtime_nanos(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Fingerprint a SQLite database together with its companion `-wal` file so
/// uncheckpointed WAL writes invalidate the incremental sync cursor.
fn sqlite_fingerprint(db: &std::path::Path) -> Result<(i64, i64), String> {
    let meta = fs::metadata(db).map_err(|e| format!("读取数据库元数据失败: {e}"))?;
    let mut mtime = file_mtime_nanos(&meta);
    let mut size = meta.len() as i64;
    let mut wal_os = db.as_os_str().to_os_string();
    wal_os.push("-wal");
    if let Ok(wal_meta) = fs::metadata(PathBuf::from(wal_os)) {
        mtime = mtime.max(file_mtime_nanos(&wal_meta));
        size = size.saturating_add(wal_meta.len() as i64);
    }
    Ok((mtime, size))
}

fn file_mtime_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or_else(|| Utc::now().timestamp())
}

fn pick_label(primary: &str, fallback: Option<&str>, id: &str) -> String {
    let p = primary.trim();
    if !p.is_empty() {
        return p.to_string();
    }
    if let Some(f) = fallback.map(str::trim).filter(|s| !s.is_empty()) {
        return f.to_string();
    }
    id.to_string()
}

/// Collect every registered account across all supported Cockpit Tools platforms.
pub fn collect_registered_accounts() -> Vec<RegisteredAccountInfo> {
    let mut out = Vec::new();

    // 1. Codex
    let codex_current = crate::modules::codex_account::get_current_account().map(|a| a.id);
    for acc in crate::modules::codex_account::list_accounts() {
        let is_current = codex_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "codex".to_string(),
            account_label: pick_label(&acc.email, None, &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 2. Antigravity
    let ag_current = crate::modules::account::get_current_account_id()
        .ok()
        .flatten();
    if let Ok(accounts) = crate::modules::account::list_accounts() {
        for acc in accounts {
            let is_current = ag_current.as_deref() == Some(acc.id.as_str());
            let plan = acc.quota.as_ref().and_then(|q| q.subscription_tier.clone());
            out.push(RegisteredAccountInfo {
                platform: "antigravity".to_string(),
                account_label: pick_label(&acc.email, acc.name.as_deref(), &acc.id),
                account_id: acc.id,
                plan,
                is_current,
            });
        }
    }

    // 3. Claude
    let claude_current = crate::modules::provider_current_state::get_current_account_id(
        "claude_code_account",
    )
    .ok()
    .flatten()
    .or_else(|| {
        crate::modules::provider_current_state::get_current_account_id("claude_desktop_account")
            .ok()
            .flatten()
    });
    for acc in crate::modules::claude_account::list_accounts() {
        let is_current = claude_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "claude".to_string(),
            account_label: pick_label(&acc.email, None, &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 4. GitHub Copilot
    let copilot_current =
        crate::modules::provider_current_state::get_current_account_id("github_copilot")
            .ok()
            .flatten();
    for acc in crate::modules::github_copilot_account::list_accounts() {
        let is_current = copilot_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "github_copilot".to_string(),
            account_label: pick_label(
                &acc.github_login,
                acc.github_email.as_deref().or(acc.github_name.as_deref()),
                &acc.id,
            ),
            account_id: acc.id,
            plan: acc.copilot_plan,
            is_current,
        });
    }

    // 5. Grok CLI
    let grok_current = crate::modules::grok_account::current_account_id()
        .ok()
        .flatten();
    if let Ok(accounts) = crate::modules::grok_account::list_accounts_checked() {
        for acc in accounts {
            let is_current = grok_current.as_deref() == Some(acc.id.as_str());
            out.push(RegisteredAccountInfo {
                platform: "grok".to_string(),
                account_label: pick_label(&acc.email, None, &acc.id),
                account_id: acc.id,
                plan: acc.plan_type,
                is_current,
            });
        }
    }

    // 6. WorkBuddy
    let wb_current =
        crate::modules::provider_current_state::get_current_account_id("workbuddy")
            .ok()
            .flatten();
    for acc in crate::modules::workbuddy_account::list_accounts() {
        let is_current = wb_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "workbuddy".to_string(),
            account_label: pick_label(&acc.email, acc.nickname.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 7. WorkBuddy AI
    if let Ok(accounts) = crate::modules::workbuddy_ai_account::list() {
        for (idx, acc) in accounts.into_iter().enumerate() {
            out.push(RegisteredAccountInfo {
                platform: "workbuddy_ai".to_string(),
                account_label: pick_label(&acc.email, acc.nickname.as_deref(), &acc.id),
                account_id: acc.id,
                plan: acc.plan_type,
                is_current: idx == 0,
            });
        }
    }

    // 8. CodeBuddy
    let cb_current =
        crate::modules::provider_current_state::get_current_account_id("codebuddy")
            .ok()
            .flatten();
    for acc in crate::modules::codebuddy_account::list_accounts() {
        let is_current = cb_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "codebuddy".to_string(),
            account_label: pick_label(&acc.email, acc.nickname.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 9. CodeBuddy CN
    let cb_cn_current =
        crate::modules::provider_current_state::get_current_account_id("codebuddy_cn")
            .ok()
            .flatten();
    for acc in crate::modules::codebuddy_cn_account::list_accounts() {
        let is_current = cb_cn_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "codebuddy_cn".to_string(),
            account_label: pick_label(&acc.email, acc.nickname.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 10. Cursor
    let cursor_current =
        crate::modules::provider_current_state::get_current_account_id("cursor")
            .ok()
            .flatten();
    for acc in crate::modules::cursor_account::list_accounts() {
        let is_current = cursor_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "cursor".to_string(),
            account_label: pick_label(&acc.email, acc.name.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.membership_type,
            is_current,
        });
    }

    // 11. Windsurf
    let ws_current =
        crate::modules::provider_current_state::get_current_account_id("windsurf")
            .ok()
            .flatten();
    for acc in crate::modules::windsurf_account::list_accounts() {
        let is_current = ws_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "windsurf".to_string(),
            account_label: pick_label(
                &acc.github_login,
                acc.github_email.as_deref().or(acc.github_name.as_deref()),
                &acc.id,
            ),
            account_id: acc.id,
            plan: acc.copilot_plan,
            is_current,
        });
    }

    // 12. Kiro
    let kiro_current =
        crate::modules::provider_current_state::get_current_account_id("kiro")
            .ok()
            .flatten();
    for acc in crate::modules::kiro_account::list_accounts() {
        let is_current = kiro_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "kiro".to_string(),
            account_label: pick_label(&acc.email, None, &acc.id),
            account_id: acc.id,
            plan: acc.plan_name,
            is_current,
        });
    }

    // 13. Qoder
    let qoder_current =
        crate::modules::provider_current_state::get_current_account_id("qoder")
            .ok()
            .flatten();
    for acc in crate::modules::qoder_account::list_accounts() {
        let is_current = qoder_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "qoder".to_string(),
            account_label: pick_label(&acc.email, acc.display_name.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 14. Trae
    let trae_current =
        crate::modules::provider_current_state::get_current_account_id("trae")
            .ok()
            .flatten();
    for acc in crate::modules::trae_account::list_accounts() {
        let is_current = trae_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "trae".to_string(),
            account_label: pick_label(&acc.email, acc.nickname.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 15. Zed
    for acc in crate::modules::zed_account::list_accounts() {
        out.push(RegisteredAccountInfo {
            platform: "zed".to_string(),
            account_label: pick_label(&acc.github_login, acc.display_name.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_raw,
            is_current: false,
        });
    }

    // 16. ZCode
    let zcode_current =
        crate::modules::provider_current_state::get_current_account_id("zcode")
            .ok()
            .flatten();
    if let Ok(accounts) = crate::modules::zcode_account::list_accounts_checked() {
        for acc in accounts {
            let is_current = zcode_current.as_deref() == Some(acc.id.as_str());
            out.push(RegisteredAccountInfo {
                platform: "zcode".to_string(),
                account_label: pick_label(&acc.email, acc.display_name.as_deref(), &acc.id),
                account_id: acc.id,
                plan: Some(acc.provider),
                is_current,
            });
        }
    }

    // 17. T3 Code
    let t3_current =
        crate::modules::provider_current_state::get_current_account_id("t3code")
            .ok()
            .flatten();
    if let Ok(accounts) = crate::modules::t3code_account::list_accounts_checked() {
        for acc in accounts {
            let is_current = t3_current.as_deref() == Some(acc.id.as_str());
            out.push(RegisteredAccountInfo {
                platform: "t3code".to_string(),
                account_label: pick_label(&acc.email, acc.display_name.as_deref(), &acc.id),
                account_id: acc.id,
                plan: acc.plan_type,
                is_current,
            });
        }
    }

    // 18. MiniMax Code
    let mm_current =
        crate::modules::provider_current_state::get_current_account_id("minimaxcode")
            .ok()
            .flatten();
    for acc in crate::modules::minimax_code_account::list_accounts() {
        let is_current = mm_current.as_deref() == Some(acc.id.as_str());
        out.push(RegisteredAccountInfo {
            platform: "minimaxcode".to_string(),
            account_label: pick_label(&acc.email, acc.nickname.as_deref(), &acc.id),
            account_id: acc.id,
            plan: acc.plan_type,
            is_current,
        });
    }

    // 19. DeepSeek
    let ds_current =
        crate::modules::provider_current_state::get_current_account_id("deepseek")
            .ok()
            .flatten();
    for acc in crate::modules::deepseek_account::list_accounts() {
        let is_current = ds_current.as_deref() == Some(acc.id.as_str());
        let plan = if acc.is_api_key() {
            "API Key".to_string()
        } else {
            "OAuth".to_string()
        };
        let label = pick_label(&acc.email, acc.nickname.as_deref(), &acc.id);
        out.push(RegisteredAccountInfo {
            platform: "deepseek".to_string(),
            account_label: label,
            account_id: acc.id,
            plan: Some(plan),
            is_current,
        });
    }

    out
}

/// Fast index for resolving `(platform, account_id)` -> `(account_id, account_label)`.
struct AccountLookup {
    by_key: HashMap<(String, String), RegisteredAccountInfo>,
}

impl AccountLookup {
    fn from_accounts(accounts: &[RegisteredAccountInfo]) -> Self {
        let mut by_key = HashMap::new();
        for acc in accounts {
            by_key.insert((acc.platform.clone(), acc.account_id.clone()), acc.clone());
        }
        Self { by_key }
    }

    fn resolve(&self, platform: &str, preferred_id: Option<&str>) -> (String, String) {
        if let Some(id) = preferred_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(acc) = self.by_key.get(&(platform.to_string(), id.to_string())) {
                return (acc.account_id.clone(), acc.account_label.clone());
            }
            return (id.to_string(), id.to_string());
        }
        // Today's active account cannot identify the owner of historical logs.
        // Keep unbound usage separate until an explicit ID or switch event exists.
        (format!("{platform}:default"), "未归属本地用量".to_string())
    }
}

/// Given chronologically sorted switch events `(ts_sec, account_id, label)`, attribute a turn timestamp
/// to the account active at that moment. Falls back to `default_account` if before the first switch.
pub fn attribute_by_switch_timeline(
    switch_events: &[(i64, String, String)],
    turn_ts_sec: i64,
    default_account: &(String, String),
) -> (String, String) {
    if switch_events.is_empty() {
        return default_account.clone();
    }
    let idx = switch_events.partition_point(|(ts, _, _)| *ts <= turn_ts_sec);
    if idx == 0 {
        default_account.clone()
    } else {
        let (_, acc_id, label) = &switch_events[idx - 1];
        (acc_id.clone(), label.clone())
    }
}

/// SQLite-backed unified usage store.
pub struct UnifiedUsageStore {
    db_path: PathBuf,
}

impl UnifiedUsageStore {
    pub fn open_default() -> Result<Self, String> {
        Ok(Self {
            db_path: db_path()?,
        })
    }

    #[cfg(test)]
    pub fn open_at(db_path: PathBuf) -> Self {
        Self { db_path }
    }

    fn is_db_marked_initialized(&self) -> bool {
        if !self.db_path.exists() {
            return false;
        }
        initialized_db_paths()
            .lock()
            .map(|guard| guard.contains(&self.db_path))
            .unwrap_or(false)
    }

    fn mark_db_initialized(&self) {
        if let Ok(mut guard) = initialized_db_paths().lock() {
            guard.insert(self.db_path.clone());
        }
    }

    fn schema_is_ready(conn: &Connection) -> bool {
        let version = conn
            .query_row(
                "SELECT value FROM usage_meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten();
        if version.as_deref() != Some(SCHEMA_VERSION) {
            return false;
        }
        let mut stmt = match conn.prepare("PRAGMA table_info(usage_events)") {
            Ok(stmt) => stmt,
            Err(_) => return false,
        };
        let cols: HashSet<String> = match stmt.query_map([], |row| row.get::<_, String>(1)) {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => return false,
        };
        cols.contains("first_token_ms") && cols.contains("status_code")
    }

    fn initialize_schema(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            CREATE TABLE IF NOT EXISTS sync_cursors (
                source_key TEXT PRIMARY KEY,
                last_modified INTEGER NOT NULL DEFAULT 0,
                last_size INTEGER NOT NULL DEFAULT 0,
                last_offset INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS usage_events (
                event_id TEXT PRIMARY KEY,
                platform TEXT NOT NULL,
                account_id TEXT NOT NULL,
                account_label TEXT NOT NULL,
                source_kind TEXT NOT NULL,
                model TEXT NOT NULL,
                timestamp_sec INTEGER NOT NULL,
                fresh_input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                thinking_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                cost_usd REAL NOT NULL DEFAULT 0,
                cache_savings_usd REAL NOT NULL DEFAULT 0,
                latency_ms INTEGER NOT NULL DEFAULT 0,
                first_token_ms INTEGER,
                status_code INTEGER,
                success INTEGER NOT NULL DEFAULT 1,
                session_id TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS usage_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_unified_ts
                ON usage_events(timestamp_sec DESC);
            CREATE INDEX IF NOT EXISTS idx_unified_platform_ts
                ON usage_events(platform, timestamp_sec DESC);
            CREATE INDEX IF NOT EXISTS idx_unified_platform_account_ts
                ON usage_events(platform, account_id, timestamp_sec DESC);
            CREATE INDEX IF NOT EXISTS idx_unified_model_ts
                ON usage_events(model, timestamp_sec DESC);
            CREATE INDEX IF NOT EXISTS idx_unified_source_ts
                ON usage_events(source_kind, timestamp_sec DESC);
            ",
        )
        .map_err(|e| format!("初始化统一用量表失败: {e}"))?;
        // Idempotent migration for pre-existing unified_usage.sqlite databases.
        let _ = conn.execute("ALTER TABLE usage_events ADD COLUMN first_token_ms INTEGER", []);
        let _ = conn.execute("ALTER TABLE usage_events ADD COLUMN status_code INTEGER", []);
        conn.execute(
            "INSERT OR REPLACE INTO usage_meta(key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION],
        )
        .map_err(|e| format!("写入统一用量版本信息失败: {e}"))?;
        Ok(())
    }

    fn open_conn(&self) -> Result<Connection, String> {
        if let Some(parent) = self.db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建统一用量目录失败: {e}"))?;
        }
        let conn = Connection::open(&self.db_path)
            .map_err(|e| format!("打开统一用量数据库失败: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("设置数据库超时失败: {e}"))?;
        if !self.is_db_marked_initialized() {
            if !Self::schema_is_ready(&conn) {
                Self::initialize_schema(&conn)?;
            }
            self.mark_db_initialized();
        }
        let _ = conn.execute_batch("PRAGMA synchronous = NORMAL;");
        Ok(conn)
    }

    /// Opens a read-focused connection that avoids issuing schema writes when the DB
    /// is already initialized, allowing concurrent WAL snapshot queries while background
    /// sync writes are in flight.
    fn open_read_conn(&self) -> Result<Connection, String> {
        if let Some(parent) = self.db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建统一用量目录失败: {e}"))?;
        }
        let conn = Connection::open(&self.db_path)
            .map_err(|e| format!("打开统一用量数据库失败: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("设置数据库超时失败: {e}"))?;
        if !self.is_db_marked_initialized() {
            if !Self::schema_is_ready(&conn) {
                Self::initialize_schema(&conn)?;
            }
            self.mark_db_initialized();
        }
        Ok(conn)
    }

    pub fn upsert_events(&self, events: &[NormalizedUsageEvent]) -> Result<u64, String> {
        if events.is_empty() {
            return Ok(0);
        }
        let mut conn = self.open_conn()?;
        upsert_events_on_conn(&mut conn, events)
    }

    pub fn sync_all(&self, rebuild: bool) -> Result<UnifiedUsageSyncResult, String> {
        let _guard = sync_lock()
            .lock()
            .map_err(|_| "统一用量同步锁异常".to_string())?;
        let mut conn = self.open_conn()?;
        if rebuild {
            conn.execute_batch(
                "DELETE FROM usage_events; DELETE FROM sync_cursors; DELETE FROM usage_meta;",
            )
            .map_err(|e| format!("清空统一用量缓存失败: {e}"))?;
        }

        let accounts = collect_registered_accounts();
        let lookup = AccountLookup::from_accounts(&accounts);
        let mut result = UnifiedUsageSyncResult {
            rebuilt: rebuild,
            ..Default::default()
        };

        // 1. Codex API Service logs (`codex_local_access_logs.sqlite`)
        match sync_codex_api_logs(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("codex_api".to_string());
            }
            Err(e) => result.errors.push(format!("Codex API: {e}")),
        }

        // 2. Codex Local Sessions (`codex_session_usage.sqlite`)
        match sync_codex_sessions(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("codex_session".to_string());
            }
            Err(e) => result.errors.push(format!("Codex Session: {e}")),
        }

        // 3. Antigravity Desktop & CLI (`antigravity_token_usage` + `antigravity_switch_history`)
        match sync_antigravity_usage(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("antigravity".to_string());
            }
            Err(e) => result.errors.push(format!("Antigravity: {e}")),
        }

        // 4. Claude Code Sessions (`~/.claude/projects` + managed instances)
        match sync_claude_sessions(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("claude".to_string());
            }
            Err(e) => result.errors.push(format!("Claude: {e}")),
        }

        // 5. GitHub Copilot CLI (`~/.copilot/session-state` + managed instances)
        match sync_copilot_sessions(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("github_copilot".to_string());
            }
            Err(e) => result.errors.push(format!("GitHub Copilot: {e}")),
        }

        // 6. WorkBuddy & WorkBuddy AI
        match sync_workbuddy_sessions(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("workbuddy".to_string());
            }
            Err(e) => result.errors.push(format!("WorkBuddy: {e}")),
        }

        // 7. CodeBuddy & CodeBuddy CN
        match sync_codebuddy_sessions(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("codebuddy".to_string());
            }
            Err(e) => result.errors.push(format!("CodeBuddy: {e}")),
        }

        // 8. Grok CLI
        match sync_grok_sessions(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("grok".to_string());
            }
            Err(e) => result.errors.push(format!("Grok CLI: {e}")),
        }

        // 9. Pelican Benchmark History (`codex_pelican/history.sqlite3`)
        match sync_pelican_history(&mut conn, &lookup) {
            Ok((imp, scanned)) => {
                result.imported += imp;
                result.files_scanned += scanned;
                result.sources_synced.push("pelican".to_string());
            }
            Err(e) => result.errors.push(format!("Pelican: {e}")),
        }

        let now = Utc::now().timestamp();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO usage_meta(key, value) VALUES ('last_synced_at', ?1)",
            params![now.to_string()],
        );
        result.last_synced_at = now;
        Ok(result)
    }

    pub fn query(&self, query: &UnifiedUsageQuery) -> Result<UnifiedUsageReport, String> {
        let accounts = collect_registered_accounts();
        self.query_with_accounts(query, &accounts, Utc::now().timestamp())
    }

    pub fn query_with_accounts(
        &self,
        query: &UnifiedUsageQuery,
        registered_accounts: &[RegisteredAccountInfo],
        now_sec: i64,
    ) -> Result<UnifiedUsageReport, String> {
        let conn = self.open_read_conn()?;
        let tz_minutes = query.tz_offset_minutes.unwrap_or(0).clamp(-720, 840);
        let tz = FixedOffset::east_opt(tz_minutes * 60).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());

        let (start_time, end_time, is_hourly) = resolve_time_window(query, now_sec, tz);
        let platform_filter = normalize_platform_filter(query.platform.as_deref());
        let account_filter = query
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(str::to_string);
        let model_filter = query
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(str::to_string);
        let source_filter = query
            .source_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(str::to_string);

        let last_synced_at: Option<i64> = conn
            .query_row(
                "SELECT value FROM usage_meta WHERE key = 'last_synced_at'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|s| s.parse::<i64>().ok());

        // Build base WHERE clauses for the selected time window & filters.
        let (where_sql, bind_values) = build_filter_where(
            start_time,
            end_time,
            platform_filter.as_deref(),
            account_filter.as_deref(),
            model_filter.as_deref(),
            source_filter.as_deref(),
        );

        // 1. Summary totals
        let summary = {
            let sql = format!(
                "SELECT
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN success != 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(fresh_input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_creation_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(thinking_tokens), 0),
                    COALESCE(SUM(total_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0),
                    COALESCE(SUM(cache_savings_usd), 0.0),
                    COALESCE(AVG(CASE WHEN latency_ms > 0 THEN latency_ms END), 0.0)
                FROM usage_events WHERE {where_sql}"
            );
            conn.query_row(&sql, params_from_iter(bind_values.iter()), |row| {
                let total_requests = row.get::<_, i64>(0)?.max(0) as u64;
                let success_requests = row.get::<_, i64>(1)?.max(0) as u64;
                let fresh = row.get::<_, i64>(2)?.max(0) as u64;
                let output = row.get::<_, i64>(3)?.max(0) as u64;
                let cache_create = row.get::<_, i64>(4)?.max(0) as u64;
                let cache_read = row.get::<_, i64>(5)?.max(0) as u64;
                let thinking = row.get::<_, i64>(6)?.max(0) as u64;
                let _stored_total = row.get::<_, i64>(7)?.max(0) as u64;
                let cost = row.get::<_, f64>(8)?.max(0.0);
                let savings = row.get::<_, f64>(9)?.max(0.0);
                let avg_lat = row.get::<_, f64>(10)?.max(0.0);
                let real_total = fresh
                    .saturating_add(output)
                    .saturating_add(cache_create)
                    .saturating_add(cache_read)
                    .saturating_add(thinking);
                let cacheable = fresh
                    .saturating_add(cache_create)
                    .saturating_add(cache_read);
                let success_rate = if total_requests > 0 {
                    (success_requests as f64 / total_requests as f64).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                Ok(UnifiedUsageSummary {
                    total_requests,
                    success_requests,
                    success_rate,
                    fresh_input_tokens: fresh,
                    output_tokens: output,
                    cache_creation_tokens: cache_create,
                    cache_read_tokens: cache_read,
                    thinking_tokens: thinking,
                    real_total_tokens: real_total,
                    cacheable_input_tokens: cacheable,
                    cache_hit_rate: compute_cache_hit_rate(fresh, cache_create, cache_read),
                    total_cost_usd: cost,
                    cache_savings_usd: savings,
                    avg_latency_ms: avg_lat,
                })
            })
            .map_err(|e| format!("查询用量汇总失败: {e}"))?
        };

        // 2. Per-(platform, account_id) aggregation in selected window (with model & source filter;
        //    and platform/account filter applied so tabs reflect active selection, while still listing
        //    all accounts of the selected platform when no single account is locked).
        let (acct_where_sql, acct_binds) = build_filter_where(
            start_time,
            end_time,
            platform_filter.as_deref(),
            account_filter.as_deref(),
            model_filter.as_deref(),
            source_filter.as_deref(),
        );
        let mut account_aggs: HashMap<(String, String), RawAgg> = HashMap::new();
        {
            let sql = format!(
                "SELECT
                    platform,
                    account_id,
                    MAX(account_label),
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN success != 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(fresh_input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_creation_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(thinking_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0),
                    COALESCE(SUM(cache_savings_usd), 0.0),
                    MAX(timestamp_sec)
                FROM usage_events WHERE {acct_where_sql}
                GROUP BY platform, account_id"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("查询账号分组失败: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(acct_binds.iter()), |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        RawAgg {
                            label: row.get::<_, String>(2)?,
                            requests: row.get::<_, i64>(3)?.max(0) as u64,
                            success_requests: row.get::<_, i64>(4)?.max(0) as u64,
                            fresh: row.get::<_, i64>(5)?.max(0) as u64,
                            output: row.get::<_, i64>(6)?.max(0) as u64,
                            cache_create: row.get::<_, i64>(7)?.max(0) as u64,
                            cache_read: row.get::<_, i64>(8)?.max(0) as u64,
                            thinking: row.get::<_, i64>(9)?.max(0) as u64,
                            cost: row.get::<_, f64>(10)?.max(0.0),
                            savings: row.get::<_, f64>(11)?.max(0.0),
                            last_active_at: row.get::<_, Option<i64>>(12)?,
                        },
                    ))
                })
                .map_err(|e| format!("读取账号分组失败: {e}"))?;
            for row in rows.flatten() {
                account_aggs.insert((row.0, row.1), row.2);
            }
        }

        // Also query all-time telemetry presence per platform/account for filter dropdown badges.
        let mut all_time_accounts: HashSet<(String, String)> = HashSet::new();
        let mut all_time_platforms: HashSet<String> = HashSet::new();
        let mut all_time_account_labels: HashMap<(String, String), String> = HashMap::new();
        {
            let mut stmt = conn
                .prepare("SELECT platform, account_id, MAX(account_label) FROM usage_events GROUP BY platform, account_id")
                .map_err(|e| format!("查询账号目录失败: {e}"))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| format!("读取账号目录失败: {e}"))?;
            for (plat, acc_id, label) in rows.flatten() {
                all_time_platforms.insert(plat.clone());
                all_time_accounts.insert((plat.clone(), acc_id.clone()));
                all_time_account_labels.insert((plat, acc_id), label);
            }
        }

        // Build registered accounts map
        let mut registered_map: HashMap<(String, String), &RegisteredAccountInfo> = HashMap::new();
        let mut reg_count_by_platform: HashMap<String, usize> = HashMap::new();
        for acc in registered_accounts {
            registered_map.insert((acc.platform.clone(), acc.account_id.clone()), acc);
            *reg_count_by_platform.entry(acc.platform.clone()).or_insert(0) += 1;
        }

        // Build `by_account`: union of registered accounts (matching filters) + observed telemetry accounts
        let mut seen_account_keys: HashSet<(String, String)> = HashSet::new();
        let mut by_account: Vec<AccountUsageRow> = Vec::new();
        for acc in registered_accounts {
            if let Some(ref pf) = platform_filter {
                if acc.platform != *pf {
                    continue;
                }
            }
            if let Some(ref af) = account_filter {
                if acc.account_id != *af {
                    continue;
                }
            }
            let key = (acc.platform.clone(), acc.account_id.clone());
            seen_account_keys.insert(key.clone());
            let agg = account_aggs.get(&key).cloned().unwrap_or_default();
            by_account.push(build_account_row(
                &acc.platform,
                &acc.account_id,
                &acc.account_label,
                acc.plan.clone(),
                acc.is_current,
                &agg,
            ));
        }
        for ((plat, acc_id), agg) in &account_aggs {
            let key = (plat.clone(), acc_id.clone());
            if seen_account_keys.contains(&key) {
                continue;
            }
            seen_account_keys.insert(key);
            let label = if agg.label.trim().is_empty() {
                acc_id.clone()
            } else {
                agg.label.clone()
            };
            by_account.push(build_account_row(plat, acc_id, &label, None, false, agg));
        }
        by_account.sort_by(|a, b| {
            b.real_total_tokens
                .cmp(&a.real_total_tokens)
                .then_with(|| b.requests.cmp(&a.requests))
                .then_with(|| b.is_current.cmp(&a.is_current))
                .then_with(|| a.platform.cmp(&b.platform))
                .then_with(|| a.account_label.cmp(&b.account_label))
        });

        // Build `by_platform` (respecting time window, model, source, and platform/account filters)
        let mut plat_aggs: HashMap<String, (RawAgg, usize)> = HashMap::new();
        for ((plat, _), agg) in &account_aggs {
            let entry = plat_aggs
                .entry(plat.clone())
                .or_insert_with(|| (RawAgg::default(), 0));
            entry.0.requests += agg.requests;
            entry.0.success_requests += agg.success_requests;
            entry.0.fresh += agg.fresh;
            entry.0.output += agg.output;
            entry.0.cache_create += agg.cache_create;
            entry.0.cache_read += agg.cache_read;
            entry.0.thinking += agg.thinking;
            entry.0.cost += agg.cost;
            entry.0.savings += agg.savings;
            entry.0.last_active_at = entry.0.last_active_at.max(agg.last_active_at);
            if agg.requests > 0 {
                entry.1 += 1;
            }
        }
        let mut platform_set: HashSet<String> = HashSet::new();
        for &p in KNOWN_PLATFORMS {
            if reg_count_by_platform.get(p).copied().unwrap_or(0) > 0
                || plat_aggs.contains_key(p)
                || all_time_platforms.contains(p)
            {
                platform_set.insert(p.to_string());
            }
        }
        for p in plat_aggs.keys() {
            platform_set.insert(p.clone());
        }
        let mut by_platform: Vec<PlatformUsageRow> = platform_set
            .into_iter()
            .filter(|p| platform_filter.as_deref().map_or(true, |pf| pf == p))
            .map(|platform| {
                let (agg, active_accounts) = plat_aggs
                    .get(&platform)
                    .cloned()
                    .unwrap_or_else(|| (RawAgg::default(), 0));
                let real_total = agg
                    .fresh
                    .saturating_add(agg.output)
                    .saturating_add(agg.cache_create)
                    .saturating_add(agg.cache_read)
                    .saturating_add(agg.thinking);
                let cacheable = agg
                    .fresh
                    .saturating_add(agg.cache_create)
                    .saturating_add(agg.cache_read);
                let success_rate = if agg.requests > 0 {
                    (agg.success_requests as f64 / agg.requests as f64).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                PlatformUsageRow {
                    account_count: reg_count_by_platform
                        .get(&platform)
                        .copied()
                        .unwrap_or(0)
                        .max(active_accounts),
                    active_account_count: active_accounts,
                    supports_telemetry: platform_supports_local_telemetry(&platform),
                    has_telemetry: agg.requests > 0,
                    requests: agg.requests,
                    success_rate,
                    fresh_input_tokens: agg.fresh,
                    output_tokens: agg.output,
                    cache_creation_tokens: agg.cache_create,
                    cache_read_tokens: agg.cache_read,
                    thinking_tokens: agg.thinking,
                    real_total_tokens: real_total,
                    cacheable_input_tokens: cacheable,
                    cache_hit_rate: compute_cache_hit_rate(
                        agg.fresh,
                        agg.cache_create,
                        agg.cache_read,
                    ),
                    total_cost_usd: agg.cost,
                    cache_savings_usd: agg.savings,
                    last_active_at: agg.last_active_at,
                    platform,
                }
            })
            .collect();
        by_platform.sort_by(|a, b| {
            b.real_total_tokens
                .cmp(&a.real_total_tokens)
                .then_with(|| b.requests.cmp(&a.requests))
                .then_with(|| b.account_count.cmp(&a.account_count))
                .then_with(|| a.platform.cmp(&b.platform))
        });

        // 3. By Model
        let by_model = {
            let sql = format!(
                "SELECT
                    model,
                    GROUP_CONCAT(DISTINCT platform),
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN success != 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(fresh_input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_creation_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0),
                    COALESCE(SUM(thinking_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0),
                    COALESCE(SUM(cache_savings_usd), 0.0)
                FROM usage_events WHERE {where_sql}
                GROUP BY model
                ORDER BY (SUM(fresh_input_tokens) + SUM(output_tokens) + SUM(cache_creation_tokens) + SUM(cache_read_tokens) + SUM(thinking_tokens)) DESC"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("查询模型分组失败: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(bind_values.iter()), |row| {
                    let model = row.get::<_, String>(0)?;
                    let platforms_csv = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                    let mut platforms: Vec<String> = platforms_csv
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    platforms.sort();
                    platforms.dedup();
                    let requests = row.get::<_, i64>(2)?.max(0) as u64;
                    let success_requests = row.get::<_, i64>(3)?.max(0) as u64;
                    let fresh = row.get::<_, i64>(4)?.max(0) as u64;
                    let output = row.get::<_, i64>(5)?.max(0) as u64;
                    let cache_create = row.get::<_, i64>(6)?.max(0) as u64;
                    let cache_read = row.get::<_, i64>(7)?.max(0) as u64;
                    let thinking = row.get::<_, i64>(8)?.max(0) as u64;
                    let cost = row.get::<_, f64>(9)?.max(0.0);
                    let savings = row.get::<_, f64>(10)?.max(0.0);
                    let real_total = fresh
                        .saturating_add(output)
                        .saturating_add(cache_create)
                        .saturating_add(cache_read)
                        .saturating_add(thinking);
                    let cacheable = fresh
                        .saturating_add(cache_create)
                        .saturating_add(cache_read);
                    Ok(ModelUsageRow {
                        model,
                        platforms,
                        requests,
                        success_rate: if requests > 0 {
                            (success_requests as f64 / requests as f64).clamp(0.0, 1.0)
                        } else {
                            0.0
                        },
                        fresh_input_tokens: fresh,
                        output_tokens: output,
                        cache_creation_tokens: cache_create,
                        cache_read_tokens: cache_read,
                        thinking_tokens: thinking,
                        real_total_tokens: real_total,
                        cacheable_input_tokens: cacheable,
                        cache_hit_rate: compute_cache_hit_rate(fresh, cache_create, cache_read),
                        total_cost_usd: cost,
                        cache_savings_usd: savings,
                    })
                })
                .map_err(|e| format!("读取模型分组失败: {e}"))?;
            rows.flatten().collect::<Vec<_>>()
        };

        // 4. Trends (bucketed in local timezone)
        let trends = build_trends(&conn, &where_sql, &bind_values, start_time, end_time, is_hourly, tz, now_sec)?;

        // 5. Annual Heatmap (last 365 days respecting platform/account/model/source filters)
        let heatmap = build_heatmap(
            &conn,
            platform_filter.as_deref(),
            account_filter.as_deref(),
            model_filter.as_deref(),
            source_filter.as_deref(),
            tz,
            now_sec,
        )?;

        // 6. Paginated Recent Logs
        let recent_logs = query_recent_logs(
            &conn,
            start_time,
            end_time,
            platform_filter.as_deref(),
            account_filter.as_deref(),
            model_filter.as_deref(),
            source_filter.as_deref(),
            query.status_code,
            query.search.as_deref(),
            query.logs_page.unwrap_or(1).max(1),
            query
                .logs_page_size
                .unwrap_or(DEFAULT_LOGS_PAGE_SIZE)
                .clamp(1, MAX_LOGS_PAGE_SIZE),
        )?;

        // 7. Filter Options (availablePlatforms, availableAccounts, availableModels)
        let mut available_platforms: Vec<PlatformFilterOption> = KNOWN_PLATFORMS
            .iter()
            .map(|&p| PlatformFilterOption {
                platform: p.to_string(),
                account_count: reg_count_by_platform.get(p).copied().unwrap_or(0),
                has_telemetry: all_time_platforms.contains(p),
                supports_telemetry: platform_supports_local_telemetry(p),
            })
            .collect();
        for p in &all_time_platforms {
            if !KNOWN_PLATFORMS.contains(&p.as_str()) {
                available_platforms.push(PlatformFilterOption {
                    platform: p.clone(),
                    account_count: reg_count_by_platform.get(p).copied().unwrap_or(0),
                    has_telemetry: true,
                    supports_telemetry: true,
                });
            }
        }
        available_platforms.sort_by(|a, b| {
            b.has_telemetry
                .cmp(&a.has_telemetry)
                .then_with(|| b.account_count.cmp(&a.account_count))
                .then_with(|| a.platform.cmp(&b.platform))
        });

        let mut available_accounts: Vec<AccountFilterOption> = Vec::new();
        let mut seen_filter_acc: HashSet<(String, String)> = HashSet::new();
        for acc in registered_accounts {
            if let Some(ref pf) = platform_filter {
                if acc.platform != *pf {
                    continue;
                }
            }
            let key = (acc.platform.clone(), acc.account_id.clone());
            seen_filter_acc.insert(key.clone());
            available_accounts.push(AccountFilterOption {
                platform: acc.platform.clone(),
                account_id: acc.account_id.clone(),
                account_label: acc.account_label.clone(),
                plan: acc.plan.clone(),
                is_current: acc.is_current,
                has_telemetry: all_time_accounts.contains(&key),
            });
        }
        for (plat, acc_id) in &all_time_accounts {
            if let Some(ref pf) = platform_filter {
                if plat != pf {
                    continue;
                }
            }
            let key = (plat.clone(), acc_id.clone());
            if seen_filter_acc.contains(&key) {
                continue;
            }
            seen_filter_acc.insert(key.clone());
            let label = all_time_account_labels
                .get(&key)
                .cloned()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| acc_id.clone());
            available_accounts.push(AccountFilterOption {
                platform: plat.clone(),
                account_id: acc_id.clone(),
                account_label: label,
                plan: None,
                is_current: false,
                has_telemetry: true,
            });
        }
        available_accounts.sort_by(|a, b| {
            b.has_telemetry
                .cmp(&a.has_telemetry)
                .then_with(|| b.is_current.cmp(&a.is_current))
                .then_with(|| a.platform.cmp(&b.platform))
                .then_with(|| a.account_label.cmp(&b.account_label))
        });

        let available_models = {
            let (m_where, m_binds) = build_filter_where(
                None,
                None,
                platform_filter.as_deref(),
                account_filter.as_deref(),
                None,
                source_filter.as_deref(),
            );
            let sql = format!(
                "SELECT model FROM usage_events WHERE {m_where} GROUP BY model ORDER BY SUM(total_tokens) DESC LIMIT 120"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("查询模型列表失败: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(m_binds.iter()), |row| row.get::<_, String>(0))
                .map_err(|e| format!("读取模型列表失败: {e}"))?;
            rows.flatten().collect::<Vec<_>>()
        };

        Ok(UnifiedUsageReport {
            summary,
            by_platform,
            by_account,
            by_model,
            trends,
            heatmap,
            recent_logs,
            available_platforms,
            available_accounts,
            available_models,
            start_time,
            end_time,
            is_hourly,
            last_synced_at,
        })
    }
}

fn build_account_row(
    platform: &str,
    account_id: &str,
    account_label: &str,
    plan: Option<String>,
    is_current: bool,
    agg: &RawAgg,
) -> AccountUsageRow {
    let real_total = agg
        .fresh
        .saturating_add(agg.output)
        .saturating_add(agg.cache_create)
        .saturating_add(agg.cache_read)
        .saturating_add(agg.thinking);
    let cacheable = agg
        .fresh
        .saturating_add(agg.cache_create)
        .saturating_add(agg.cache_read);
    let success_rate = if agg.requests > 0 {
        (agg.success_requests as f64 / agg.requests as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    AccountUsageRow {
        platform: platform.to_string(),
        account_id: account_id.to_string(),
        account_label: account_label.to_string(),
        plan,
        is_current,
        supports_telemetry: platform_supports_local_telemetry(platform),
        has_telemetry: agg.requests > 0,
        requests: agg.requests,
        success_rate,
        fresh_input_tokens: agg.fresh,
        output_tokens: agg.output,
        cache_creation_tokens: agg.cache_create,
        cache_read_tokens: agg.cache_read,
        thinking_tokens: agg.thinking,
        real_total_tokens: real_total,
        cacheable_input_tokens: cacheable,
        cache_hit_rate: compute_cache_hit_rate(agg.fresh, agg.cache_create, agg.cache_read),
        total_cost_usd: agg.cost,
        cache_savings_usd: agg.savings,
        last_active_at: agg.last_active_at,
    }
}

#[derive(Default, Clone)]
struct RawAgg {
    label: String,
    requests: u64,
    success_requests: u64,
    fresh: u64,
    output: u64,
    cache_create: u64,
    cache_read: u64,
    thinking: u64,
    cost: f64,
    savings: f64,
    last_active_at: Option<i64>,
}

fn resolve_time_window(
    query: &UnifiedUsageQuery,
    now_sec: i64,
    tz: FixedOffset,
) -> (Option<i64>, Option<i64>, bool) {
    let preset = query
        .preset
        .as_deref()
        .map(str::trim)
        .unwrap_or("7d")
        .to_ascii_lowercase();
    let now_local = tz
        .timestamp_opt(now_sec, 0)
        .single()
        .unwrap_or_else(|| tz.timestamp_opt(0, 0).unwrap());

    match preset.as_str() {
        "today" => {
            let start_of_day = tz
                .with_ymd_and_hms(now_local.year(), now_local.month(), now_local.day(), 0, 0, 0)
                .single()
                .map(|dt| dt.timestamp())
                .unwrap_or(now_sec - 86_400);
            (Some(start_of_day), Some(now_sec), true)
        }
        "24h" | "1d" => (Some(now_sec - 86_400), Some(now_sec), true),
        "7d" => {
            let day = now_local.date_naive() - Duration::days(6);
            let start = tz
                .from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap())
                .single()
                .map(|dt| dt.timestamp())
                .unwrap_or(now_sec - 7 * 86_400);
            (Some(start), Some(now_sec), false)
        }
        "14d" => {
            let day = now_local.date_naive() - Duration::days(13);
            let start = tz
                .from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap())
                .single()
                .map(|dt| dt.timestamp())
                .unwrap_or(now_sec - 14 * 86_400);
            (Some(start), Some(now_sec), false)
        }
        "30d" => {
            let day = now_local.date_naive() - Duration::days(29);
            let start = tz
                .from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap())
                .single()
                .map(|dt| dt.timestamp())
                .unwrap_or(now_sec - 30 * 86_400);
            (Some(start), Some(now_sec), false)
        }
        "all" => (None, None, false),
        "custom" => {
            let (s, e) = match (query.start_time, query.end_time.or(Some(now_sec))) {
                (Some(a), Some(b)) if a > b => (Some(b), Some(a)),
                pair => pair,
            };
            let is_hourly = match (s, e) {
                (Some(a), Some(b)) => b.saturating_sub(a) <= 48 * 3600,
                _ => false,
            };
            (s, e, is_hourly)
        }
        _ => (Some(now_sec - 7 * 86_400), Some(now_sec), false),
    }
}

fn build_filter_where(
    start_time: Option<i64>,
    end_time: Option<i64>,
    platform: Option<&str>,
    account_id: Option<&str>,
    model: Option<&str>,
    source_kind: Option<&str>,
) -> (String, Vec<SqlValue>) {
    let mut clauses = vec!["1=1".to_string()];
    let mut binds = Vec::new();
    if let Some(s) = start_time {
        clauses.push("timestamp_sec >= ?".to_string());
        binds.push(SqlValue::Integer(s));
    }
    if let Some(e) = end_time {
        clauses.push("timestamp_sec <= ?".to_string());
        binds.push(SqlValue::Integer(e));
    }
    if let Some(p) = platform {
        clauses.push("platform = ?".to_string());
        binds.push(SqlValue::Text(p.to_string()));
    }
    if let Some(a) = account_id {
        clauses.push("account_id = ?".to_string());
        binds.push(SqlValue::Text(a.to_string()));
    }
    if let Some(m) = model {
        clauses.push("model = ?".to_string());
        binds.push(SqlValue::Text(m.to_string()));
    }
    if let Some(src) = source_kind {
        clauses.push("source_kind = ?".to_string());
        binds.push(SqlValue::Text(src.to_string()));
    }
    (clauses.join(" AND "), binds)
}

fn build_trends(
    conn: &Connection,
    where_sql: &str,
    bind_values: &[SqlValue],
    start_time: Option<i64>,
    end_time: Option<i64>,
    is_hourly: bool,
    tz: FixedOffset,
    now_sec: i64,
) -> Result<Vec<UsageTrendPoint>, String> {
    #[derive(Default)]
    struct BucketAgg {
        ts: i64,
        label: String,
        requests: u64,
        fresh: u64,
        output: u64,
        cache_create: u64,
        cache_read: u64,
        thinking: u64,
        cost: f64,
        savings: f64,
    }

    let mut buckets: BTreeMap<String, BucketAgg> = BTreeMap::new();

    // Pre-seed contiguous buckets for bounded ranges so charts have clean zero-filled x-axes.
    if let (Some(s), Some(e)) = (start_time, end_time) {
        if is_hourly {
            let start_dt = tz
                .timestamp_opt(s, 0)
                .single()
                .unwrap_or_else(|| tz.timestamp_opt(now_sec, 0).unwrap());
            let mut cur = tz
                .with_ymd_and_hms(
                    start_dt.year(),
                    start_dt.month(),
                    start_dt.day(),
                    start_dt.hour(),
                    0,
                    0,
                )
                .single()
                .unwrap_or(start_dt);
            let end_dt = tz.timestamp_opt(e, 0).single().unwrap_or(cur);
            let mut guard = 0;
            while cur <= end_dt && guard < 72 {
                let key = cur.format("%Y-%m-%d %H:00").to_string();
                let label = cur.format("%H:00").to_string();
                buckets.insert(
                    key,
                    BucketAgg {
                        ts: cur.timestamp(),
                        label,
                        ..Default::default()
                    },
                );
                cur += Duration::hours(1);
                guard += 1;
            }
        } else {
            let start_day = tz
                .timestamp_opt(s, 0)
                .single()
                .map(|dt| dt.date_naive())
                .unwrap_or_else(|| Utc::now().date_naive());
            let end_day = tz
                .timestamp_opt(e, 0)
                .single()
                .map(|dt| dt.date_naive())
                .unwrap_or(start_day);
            let span_days = (end_day - start_day).num_days();
            if (0..=90).contains(&span_days) {
                let mut d = start_day;
                while d <= end_day {
                    let ts = tz
                        .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
                        .single()
                        .map(|dt| dt.timestamp())
                        .unwrap_or(0);
                    let key = d.format("%Y-%m-%d").to_string();
                    let label = d.format("%m-%d").to_string();
                    buckets.insert(
                        key,
                        BucketAgg {
                            ts,
                            label,
                            ..Default::default()
                        },
                    );
                    d += Duration::days(1);
                }
            }
        }
    }

    let sql = format!(
        "SELECT
            timestamp_sec,
            fresh_input_tokens,
            output_tokens,
            cache_creation_tokens,
            cache_read_tokens,
            thinking_tokens,
            cost_usd,
            cache_savings_usd
        FROM usage_events WHERE {where_sql}"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询趋势数据失败: {e}"))?;
    let rows = stmt
        .query_map(params_from_iter(bind_values.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?.max(0) as u64,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?.max(0) as u64,
                row.get::<_, i64>(4)?.max(0) as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, f64>(6)?.max(0.0),
                row.get::<_, f64>(7)?.max(0.0),
            ))
        })
        .map_err(|e| format!("读取趋势数据失败: {e}"))?;

    for (ts, fresh, output, cc, cr, think, cost, savings) in rows.flatten() {
        let Some(dt) = tz.timestamp_opt(ts, 0).single() else {
            continue;
        };
        let (key, label, bucket_ts) = if is_hourly {
            let hour_dt = tz
                .with_ymd_and_hms(dt.year(), dt.month(), dt.day(), dt.hour(), 0, 0)
                .single()
                .unwrap_or(dt);
            (
                hour_dt.format("%Y-%m-%d %H:00").to_string(),
                hour_dt.format("%H:00").to_string(),
                hour_dt.timestamp(),
            )
        } else {
            let day_dt = tz
                .with_ymd_and_hms(dt.year(), dt.month(), dt.day(), 0, 0, 0)
                .single()
                .unwrap_or(dt);
            (
                day_dt.format("%Y-%m-%d").to_string(),
                day_dt.format("%m-%d").to_string(),
                day_dt.timestamp(),
            )
        };
        let entry = buckets.entry(key).or_insert_with(|| BucketAgg {
            ts: bucket_ts,
            label,
            ..Default::default()
        });
        entry.requests += 1;
        entry.fresh += fresh;
        entry.output += output;
        entry.cache_create += cc;
        entry.cache_read += cr;
        entry.thinking += think;
        entry.cost += cost;
        entry.savings += savings;
    }

    Ok(buckets
        .into_iter()
        .map(|(bucket_key, b)| {
            let real_total = b
                .fresh
                .saturating_add(b.output)
                .saturating_add(b.cache_create)
                .saturating_add(b.cache_read)
                .saturating_add(b.thinking);
            let cacheable = b
                .fresh
                .saturating_add(b.cache_create)
                .saturating_add(b.cache_read);
            UsageTrendPoint {
                bucket_key,
                label: b.label,
                timestamp_sec: b.ts,
                requests: b.requests,
                fresh_input_tokens: b.fresh,
                output_tokens: b.output,
                cache_creation_tokens: b.cache_create,
                cache_read_tokens: b.cache_read,
                thinking_tokens: b.thinking,
                real_total_tokens: real_total,
                cacheable_input_tokens: cacheable,
                cache_hit_rate: (cacheable > 0)
                    .then(|| compute_cache_hit_rate(b.fresh, b.cache_create, b.cache_read)),
                cost_usd: b.cost,
                cache_savings_usd: b.savings,
            }
        })
        .collect())
}

fn build_heatmap(
    conn: &Connection,
    platform: Option<&str>,
    account_id: Option<&str>,
    model: Option<&str>,
    source_kind: Option<&str>,
    tz: FixedOffset,
    now_sec: i64,
) -> Result<Vec<UsageHeatmapDay>, String> {
    let tz_offset_secs = tz.local_minus_utc() as i64;
    let (where_sql, binds) = build_filter_where(
        None,
        Some(now_sec),
        platform,
        account_id,
        model,
        source_kind,
    );

    let mut all_binds = Vec::with_capacity(binds.len() + 1);
    all_binds.push(SqlValue::Integer(tz_offset_secs));
    all_binds.extend(binds);

    let sql = format!(
        "SELECT
            strftime('%Y-%m-%d', timestamp_sec + ?, 'unixepoch') AS day,
            COUNT(*),
            COALESCE(SUM(fresh_input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_creation_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(thinking_tokens), 0),
            COALESCE(SUM(cost_usd), 0.0)
        FROM usage_events
        WHERE {where_sql}
        GROUP BY day
        ORDER BY day ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询用量热力图失败: {e}"))?;
    let rows = stmt
        .query_map(params_from_iter(all_binds.iter()), |row| {
            let date = row.get::<_, Option<String>>(0)?.unwrap_or_default();
            let requests = row.get::<_, i64>(1)?.max(0) as u64;
            let fresh = row.get::<_, i64>(2)?.max(0) as u64;
            let output = row.get::<_, i64>(3)?.max(0) as u64;
            let cache_create = row.get::<_, i64>(4)?.max(0) as u64;
            let cache_read = row.get::<_, i64>(5)?.max(0) as u64;
            let thinking = row.get::<_, i64>(6)?.max(0) as u64;
            let cost = row.get::<_, f64>(7)?.max(0.0);
            let real_total = fresh
                .saturating_add(output)
                .saturating_add(cache_create)
                .saturating_add(cache_read)
                .saturating_add(thinking);
            let cacheable = fresh
                .saturating_add(cache_create)
                .saturating_add(cache_read);
            Ok(UsageHeatmapDay {
                date,
                requests,
                fresh_input_tokens: fresh,
                output_tokens: output,
                cache_creation_tokens: cache_create,
                cache_read_tokens: cache_read,
                real_total_tokens: real_total,
                cacheable_input_tokens: cacheable,
                cache_hit_rate: (cacheable > 0)
                    .then(|| compute_cache_hit_rate(fresh, cache_create, cache_read)),
                cost_usd: cost,
            })
        })
        .map_err(|e| format!("读取用量热力图失败: {e}"))?;

    Ok(rows
        .flatten()
        .filter(|day| !day.date.is_empty())
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn query_recent_logs(
    conn: &Connection,
    start_time: Option<i64>,
    end_time: Option<i64>,
    platform: Option<&str>,
    account_id: Option<&str>,
    model: Option<&str>,
    source_kind: Option<&str>,
    status_code: Option<i32>,
    search: Option<&str>,
    page: usize,
    page_size: usize,
) -> Result<UsageLogsPage, String> {
    let (mut where_sql, mut binds) =
        build_filter_where(start_time, end_time, platform, account_id, model, source_kind);
    if let Some(code) = status_code {
        where_sql.push_str(" AND COALESCE(status_code, CASE WHEN success != 0 THEN 200 ELSE 500 END) = ?");
        binds.push(SqlValue::Integer(code as i64));
    }
    if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = format!("%{}%", q.to_ascii_lowercase());
        where_sql.push_str(
            " AND (LOWER(model) LIKE ? OR LOWER(account_label) LIKE ? OR LOWER(platform) LIKE ? OR LOWER(session_id) LIKE ?)",
        );
        for _ in 0..4 {
            binds.push(SqlValue::Text(pattern.clone()));
        }
    }

    let count_sql = format!("SELECT COUNT(*) FROM usage_events WHERE {where_sql}");
    let total = conn
        .query_row(&count_sql, params_from_iter(binds.iter()), |row| {
            row.get::<_, i64>(0)
        })
        .map_err(|e| format!("查询日志总数失败: {e}"))?
        .max(0) as usize;

    let offset = (page.saturating_sub(1)).saturating_mul(page_size) as i64;
    let mut page_binds = binds;
    page_binds.push(SqlValue::Integer(page_size as i64));
    page_binds.push(SqlValue::Integer(offset));

    let list_sql = format!(
        "SELECT
            event_id, platform, account_id, account_label, source_kind, model,
            timestamp_sec, fresh_input_tokens, output_tokens, cache_creation_tokens,
            cache_read_tokens, thinking_tokens, total_tokens, cost_usd, cache_savings_usd,
            latency_ms, first_token_ms, status_code, success, session_id
        FROM usage_events
        WHERE {where_sql}
        ORDER BY timestamp_sec DESC, event_id DESC
        LIMIT ? OFFSET ?"
    );
    let mut stmt = conn
        .prepare(&list_sql)
        .map_err(|e| format!("查询明细日志失败: {e}"))?;
    let rows = stmt
        .query_map(params_from_iter(page_binds.iter()), |row| {
            let fresh = row.get::<_, i64>(7)?.max(0) as u64;
            let output = row.get::<_, i64>(8)?.max(0) as u64;
            let cache_create = row.get::<_, i64>(9)?.max(0) as u64;
            let cache_read = row.get::<_, i64>(10)?.max(0) as u64;
            let thinking = row.get::<_, i64>(11)?.max(0) as u64;
            let real_total = fresh
                .saturating_add(output)
                .saturating_add(cache_create)
                .saturating_add(cache_read)
                .saturating_add(thinking);
            let cacheable = fresh
                .saturating_add(cache_create)
                .saturating_add(cache_read);
            let first_token_ms = row
                .get::<_, Option<i64>>(16)?
                .and_then(|v| (v >= 0).then_some(v as u64));
            let success = row.get::<_, i64>(18)? != 0;
            let status_code = row
                .get::<_, Option<i64>>(17)?
                .and_then(|v| (v > 0).then_some(v as i32))
                .unwrap_or(if success { 200 } else { 500 });
            Ok(UsageLogItem {
                event_id: row.get(0)?,
                platform: row.get(1)?,
                account_id: row.get(2)?,
                account_label: row.get(3)?,
                source_kind: row.get(4)?,
                model: row.get(5)?,
                timestamp_sec: row.get(6)?,
                fresh_input_tokens: fresh,
                output_tokens: output,
                cache_creation_tokens: cache_create,
                cache_read_tokens: cache_read,
                thinking_tokens: thinking,
                real_total_tokens: real_total,
                cache_hit_rate: (cacheable > 0)
                    .then(|| compute_cache_hit_rate(fresh, cache_create, cache_read)),
                cost_usd: row.get::<_, f64>(13)?.max(0.0),
                cache_savings_usd: row.get::<_, f64>(14)?.max(0.0),
                latency_ms: row.get::<_, i64>(15)?.max(0) as u64,
                first_token_ms,
                status_code,
                success,
                session_id: row.get(19)?,
            })
        })
        .map_err(|e| format!("读取明细日志失败: {e}"))?;

    Ok(UsageLogsPage {
        items: rows.flatten().collect(),
        total,
        page,
        page_size,
    })
}

fn upsert_events_on_conn(
    conn: &mut Connection,
    events: &[NormalizedUsageEvent],
) -> Result<u64, String> {
    if events.is_empty() {
        return Ok(0);
    }
    let tx = conn
        .transaction()
        .map_err(|e| format!("开启统一用量事务失败: {e}"))?;
    let mut imported = 0u64;
    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO usage_events (
                    event_id, platform, account_id, account_label, source_kind, model,
                    timestamp_sec, fresh_input_tokens, output_tokens, cache_creation_tokens,
                    cache_read_tokens, thinking_tokens, total_tokens, cost_usd, cache_savings_usd,
                    latency_ms, first_token_ms, status_code, success, session_id
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)
                ON CONFLICT(event_id) DO UPDATE SET
                    account_id = excluded.account_id,
                    account_label = excluded.account_label,
                    timestamp_sec = excluded.timestamp_sec,
                    fresh_input_tokens = excluded.fresh_input_tokens,
                    output_tokens = excluded.output_tokens,
                    cache_creation_tokens = excluded.cache_creation_tokens,
                    cache_read_tokens = excluded.cache_read_tokens,
                    thinking_tokens = excluded.thinking_tokens,
                    total_tokens = excluded.total_tokens,
                    cost_usd = excluded.cost_usd,
                    cache_savings_usd = excluded.cache_savings_usd,
                    latency_ms = excluded.latency_ms,
                    first_token_ms = excluded.first_token_ms,
                    status_code = excluded.status_code,
                    success = excluded.success
                WHERE usage_events.account_id IS NOT excluded.account_id
                   OR usage_events.account_label IS NOT excluded.account_label
                   OR usage_events.timestamp_sec != excluded.timestamp_sec
                   OR usage_events.fresh_input_tokens != excluded.fresh_input_tokens
                   OR usage_events.output_tokens != excluded.output_tokens
                   OR usage_events.cache_creation_tokens != excluded.cache_creation_tokens
                   OR usage_events.cache_read_tokens != excluded.cache_read_tokens
                   OR usage_events.thinking_tokens != excluded.thinking_tokens
                   OR usage_events.total_tokens != excluded.total_tokens
                   OR usage_events.cost_usd != excluded.cost_usd
                   OR usage_events.cache_savings_usd != excluded.cache_savings_usd
                   OR usage_events.latency_ms != excluded.latency_ms
                   OR usage_events.first_token_ms IS NOT excluded.first_token_ms
                   OR usage_events.status_code IS NOT excluded.status_code
                   OR usage_events.success != excluded.success",
            )
            .map_err(|e| format!("准备插入用量事件失败: {e}"))?;
        for e in events {
            let total = e.compute_total_tokens();
            let resolved_status = e.status_code.unwrap_or(if e.success { 200 } else { 500 });
            let changed = stmt
                .execute(params![
                    e.event_id,
                    e.platform,
                    e.account_id,
                    e.account_label,
                    e.source_kind,
                    e.model,
                    e.timestamp_sec,
                    e.fresh_input_tokens as i64,
                    e.output_tokens as i64,
                    e.cache_creation_tokens as i64,
                    e.cache_read_tokens as i64,
                    e.thinking_tokens as i64,
                    total as i64,
                    e.cost_usd,
                    e.cache_savings_usd,
                    e.latency_ms as i64,
                    e.first_token_ms.map(|v| v as i64),
                    resolved_status as i64,
                    if e.success { 1i64 } else { 0i64 },
                    e.session_id,
                ])
                .map_err(|err| format!("写入用量事件失败: {err}"))?;
            if changed > 0 {
                imported += 1;
            }
        }
    }
    tx.commit()
        .map_err(|e| format!("提交统一用量事务失败: {e}"))?;
    Ok(imported)
}

fn get_cursor(conn: &Connection, key: &str) -> Option<(i64, i64, i64)> {
    conn.query_row(
        "SELECT last_modified, last_size, last_offset FROM sync_cursors WHERE source_key = ?1",
        params![key],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
    .ok()
    .flatten()
}

fn set_cursor(
    conn: &Connection,
    key: &str,
    last_modified: i64,
    last_size: i64,
    last_offset: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_cursors(source_key, last_modified, last_size, last_offset) VALUES (?1,?2,?3,?4)",
        params![key, last_modified, last_size, last_offset],
    )
    .map_err(|e| format!("更新同步游标失败: {e}"))?;
    Ok(())
}

/// ---------------------------------------------------------------------------
/// Source 1: Codex API Service (`codex_local_access_logs.sqlite`)
/// ---------------------------------------------------------------------------
fn sync_codex_api_logs(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let db = crate::modules::account::get_data_dir()?.join("codex_local_access_logs.sqlite");
    if !db.exists() {
        return Ok((0, 0));
    }
    let cursor_key = "source:codex_api_logs";
    let last_id = get_cursor(conn, cursor_key).map(|(_, _, off)| off).unwrap_or(0);

    let src = Connection::open(&db).map_err(|e| format!("打开 Codex API 日志库失败: {e}"))?;
    let _ = src.busy_timeout(std::time::Duration::from_secs(3));
    let has_table: bool = src
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='request_logs'",
            [],
            |_| Ok(true),
        )
        .optional()
        .unwrap_or(None)
        .unwrap_or(false);
    if !has_table {
        return Ok((0, 1));
    }

    let mut col_names: HashSet<String> = HashSet::new();
    if let Ok(mut info_stmt) = src.prepare("PRAGMA table_info(request_logs)") {
        if let Ok(cols) = info_stmt.query_map([], |row| row.get::<_, String>(1)) {
            for col in cols.flatten() {
                col_names.insert(col);
            }
        }
    }
    let http_status_expr = if col_names.contains("http_status") {
        "http_status"
    } else {
        "NULL"
    };
    let first_resp_expr = if col_names.contains("first_response_ms") {
        "first_response_ms"
    } else {
        "NULL"
    };
    let output_gen_expr = if col_names.contains("output_generation_ms") {
        "output_generation_ms"
    } else {
        "NULL"
    };

    let sql = format!(
        "SELECT id, event_key, timestamp, account_id, email, model_id, success, latency_ms,
                input_tokens, output_tokens, cached_tokens, reasoning_tokens, estimated_cost_usd,
                {http_status_expr}, {first_resp_expr}, {output_gen_expr}
         FROM request_logs
         WHERE id > ?1
         ORDER BY id ASC"
    );
    let mut stmt = src
        .prepare(&sql)
        .map_err(|e| format!("查询 Codex API 请求日志失败: {e}"))?;

    let mut events = Vec::new();
    let mut max_id = last_id;
    let rows = stmt
        .query_map(params![last_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)? != 0,
                row.get::<_, i64>(7)?.max(0) as u64,
                row.get::<_, i64>(8)?.max(0) as u64,
                row.get::<_, i64>(9)?.max(0) as u64,
                row.get::<_, i64>(10)?.max(0) as u64,
                row.get::<_, i64>(11)?.max(0) as u64,
                row.get::<_, f64>(12)?.max(0.0),
                row.get::<_, Option<i64>>(13)?
                    .and_then(|v| (v > 0).then_some(v as i32)),
                row.get::<_, Option<i64>>(14)?
                    .and_then(|v| (v >= 0).then_some(v as u64)),
                row.get::<_, Option<i64>>(15)?
                    .and_then(|v| (v > 0).then_some(v as u64)),
            ))
        })
        .map_err(|e| format!("读取 Codex API 请求日志失败: {e}"))?;

    for row in rows.flatten() {
        let (
            id,
            event_key,
            ts,
            raw_acc_id,
            raw_email,
            model_id,
            success,
            raw_latency_ms,
            input_tokens,
            output_tokens,
            cached_tokens,
            _reasoning_tokens,
            recorded_cost,
            http_status,
            first_token_ms,
            output_generation_ms,
        ) = row;
        let latency_ms = match (first_token_ms, output_generation_ms) {
            (Some(ft), Some(gen_ms)) => ft.saturating_add(gen_ms),
            _ => raw_latency_ms,
        };
        if id > max_id {
            max_id = id;
        }
        let fresh_input = input_tokens.saturating_sub(cached_tokens);
        let model = if model_id.trim().is_empty() {
            "unknown".to_string()
        } else {
            model_id.trim().to_string()
        };
        let (est_cost, cache_savings) =
            estimate_cost_and_savings(&model, fresh_input, output_tokens, 0, cached_tokens, 0);
        let cost_usd = if recorded_cost > 0.0 {
            recorded_cost
        } else {
            est_cost
        };
        let (account_id, account_label) = if !raw_acc_id.trim().is_empty() {
            let (rid, rlabel) = lookup.resolve("codex", Some(&raw_acc_id));
            let label = if !raw_email.trim().is_empty() {
                raw_email.trim().to_string()
            } else {
                rlabel
            };
            (rid, label)
        } else if !raw_email.trim().is_empty() {
            (raw_email.trim().to_string(), raw_email.trim().to_string())
        } else {
            lookup.resolve("codex", None)
        };
        let eid = if event_key.trim().is_empty() {
            format!("codex_api:id:{id}")
        } else {
            format!("codex_api:{event_key}")
        };
        let ts_sec = if ts > 100_000_000_000 { ts / 1000 } else { ts };
        events.push(NormalizedUsageEvent {
            event_id: eid,
            platform: "codex".to_string(),
            account_id,
            account_label,
            source_kind: "api_gateway".to_string(),
            model,
            timestamp_sec: ts_sec,
            fresh_input_tokens: fresh_input,
            output_tokens,
            cache_creation_tokens: 0,
            cache_read_tokens: cached_tokens,
            thinking_tokens: 0,
            total_tokens: fresh_input
                .saturating_add(output_tokens)
                .saturating_add(cached_tokens),
            cost_usd,
            cache_savings_usd: cache_savings,
            latency_ms,
            first_token_ms,
            status_code: http_status.or(Some(if success { 200 } else { 500 })),
            success,
            session_id: String::new(),
        });
    }

    let imported = upsert_events_on_conn(conn, &events)?;
    if max_id > last_id {
        set_cursor(conn, cursor_key, 0, 0, max_id)?;
    }
    Ok((imported, 1))
}

/// ---------------------------------------------------------------------------
/// Source 2: Codex Local Sessions (`codex_session_usage.sqlite`)
/// ---------------------------------------------------------------------------
fn sync_codex_sessions(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    // Gently refresh Cockpit Tools' own Codex session DB first (ignoring busy lock).
    let _ = crate::modules::codex_session_usage::sync_session_usage(
        false,
        crate::modules::codex_session_usage::CodexSessionUsageQuery::default(),
    );

    let db = crate::modules::account::get_data_dir()?.join("codex_session_usage.sqlite");
    if !db.exists() {
        return Ok((0, 0));
    }
    let (mtime, fsize) =
        sqlite_fingerprint(&db).map_err(|e| format!("读取 Codex 会话库元数据失败: {e}"))?;
    let cursor_key = "source:codex_session_sqlite:v2";
    if let Some((prev_m, prev_s, _)) = get_cursor(conn, cursor_key) {
        if prev_m == mtime && prev_s == fsize {
            return Ok((0, 1));
        }
    }

    // Build instance_id -> bound account_id mapping from codex_instance store.
    let mut instance_to_account: HashMap<String, Option<String>> = HashMap::new();
    if let Ok(store) = crate::modules::codex_instance::load_instance_store() {
        instance_to_account.insert(
            "__default__".to_string(),
            store.default_settings.bind_account_id.clone(),
        );
        for inst in store.instances {
            instance_to_account.insert(inst.id, inst.bind_account_id);
        }
    }

    let src = Connection::open(&db).map_err(|e| format!("打开 Codex 会话库失败: {e}"))?;
    let _ = src.busy_timeout(std::time::Duration::from_secs(3));
    let has_table: bool = src
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='session_usage_events'",
            [],
            |_| Ok(true),
        )
        .optional()
        .unwrap_or(None)
        .unwrap_or(false);
    if !has_table {
        return Ok((0, 1));
    }

    let mut session_cols: HashSet<String> = HashSet::new();
    if let Ok(mut info_stmt) = src.prepare("PRAGMA table_info(session_usage_events)") {
        if let Ok(cols) = info_stmt.query_map([], |row| row.get::<_, String>(1)) {
            for col in cols.flatten() {
                session_cols.insert(col);
            }
        }
    }
    let latency_expr = if session_cols.contains("latency_ms") {
        "latency_ms"
    } else {
        "0"
    };
    let first_token_expr = if session_cols.contains("first_token_ms") {
        "first_token_ms"
    } else {
        "NULL"
    };

    let sql = format!(
        "SELECT request_id, instance_id, session_id, model, timestamp,
                input_tokens, cached_input_tokens, output_tokens,
                {latency_expr}, {first_token_expr}
         FROM session_usage_events"
    );
    let mut stmt = src
        .prepare(&sql)
        .map_err(|e| format!("查询 Codex 会话事件失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, i64>(6)?.max(0) as u64,
                row.get::<_, i64>(7)?.max(0) as u64,
                row.get::<_, i64>(8)?.max(0) as u64,
                row.get::<_, Option<i64>>(9)?
                    .and_then(|v| (v >= 0).then_some(v as u64)),
            ))
        })
        .map_err(|e| format!("读取 Codex 会话事件失败: {e}"))?;

    let mut events = Vec::new();
    for row in rows.flatten() {
        let (
            req_id,
            inst_id,
            session_id,
            model,
            ts,
            input_tokens,
            cached_tokens,
            output_tokens,
            latency_ms,
            first_token_ms,
        ) = row;
        let fresh_input = input_tokens.saturating_sub(cached_tokens);
        if fresh_input == 0 && output_tokens == 0 && cached_tokens == 0 {
            continue;
        }
        let bound_id = instance_to_account
            .get(&inst_id)
            .and_then(|opt| opt.as_deref());
        let (account_id, account_label) = lookup.resolve("codex", bound_id);
        let (cost_usd, cache_savings_usd) =
            estimate_cost_and_savings(&model, fresh_input, output_tokens, 0, cached_tokens, 0);
        let ts_sec = if ts > 100_000_000_000 { ts / 1000 } else { ts };
        events.push(NormalizedUsageEvent {
            event_id: format!("codex_sess:{req_id}"),
            platform: "codex".to_string(),
            account_id,
            account_label,
            source_kind: "local_session".to_string(),
            model: if model.trim().is_empty() {
                "unknown".to_string()
            } else {
                model
            },
            timestamp_sec: ts_sec,
            fresh_input_tokens: fresh_input,
            output_tokens,
            cache_creation_tokens: 0,
            cache_read_tokens: cached_tokens,
            thinking_tokens: 0,
            total_tokens: fresh_input
                .saturating_add(output_tokens)
                .saturating_add(cached_tokens),
            cost_usd,
            cache_savings_usd,
            latency_ms,
            first_token_ms,
            status_code: Some(200),
            success: true,
            session_id,
        });
    }

    let imported = upsert_events_on_conn(conn, &events)?;
    set_cursor(conn, cursor_key, mtime, fsize, events.len() as i64)?;
    Ok((imported, 1))
}

/// ---------------------------------------------------------------------------
/// Source 3: Antigravity Desktop & CLI (`antigravity_token_usage` + switch history)
/// ---------------------------------------------------------------------------
fn sync_antigravity_usage(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let scan = crate::modules::antigravity_token_usage::get_scan_snapshot(true)?;
    let default_acc = lookup.resolve("antigravity", None);

    // Load Antigravity account switch history for accurate multi-account timeline attribution.
    let mut switch_timeline: Vec<(i64, String, String)> = Vec::new();
    if let Ok(hist) = crate::modules::antigravity_switch_history::load_history(false) {
        for item in hist.records {
            if !item.success {
                continue;
            }
            let ts_sec = if item.timestamp > 100_000_000_000 {
                item.timestamp / 1000
            } else {
                item.timestamp
            };
            let (acc_id, label) = if !item.account_id.trim().is_empty() {
                let (rid, rlabel) = lookup.resolve("antigravity", Some(&item.account_id));
                let best_label = if !item.target_email.trim().is_empty() {
                    item.target_email.trim().to_string()
                } else {
                    rlabel
                };
                (rid, best_label)
            } else {
                default_acc.clone()
            };
            switch_timeline.push((ts_sec, acc_id, label));
        }
    }
    switch_timeline.sort_by_key(|(ts, _, _)| *ts);

    let mut events = Vec::new();
    for conv in &scan.conversations {
        let conv_id = &conv.summary.conversation_id;
        let conv_ts_sec = conv
            .last_modified_ms
            .or(conv.created_at_ms)
            .map(|ms| ms / 1000)
            .or_else(|| {
                DateTime::parse_from_rfc3339(&conv.summary.last_modified_time)
                    .ok()
                    .map(|dt| dt.timestamp())
            })
            .unwrap_or_else(|| Utc::now().timestamp());

        if !conv.turn_groups.is_empty() {
            for (idx, tg) in conv.turn_groups.iter().enumerate() {
                let exact = tg.exact;
                if exact.total_tokens == 0
                    && exact.input_tokens == 0
                    && exact.output_tokens == 0
                    && exact.cache_read_tokens == 0
                    && exact.cache_write_tokens == 0
                {
                    continue;
                }
                let ts_sec = tg
                    .max_ts_ms
                    .map(|ms| ms / 1000)
                    .or_else(|| tg.minute_slot.map(|m| m * 60))
                    .unwrap_or(conv_ts_sec);
                let (account_id, account_label) =
                    attribute_by_switch_timeline(&switch_timeline, ts_sec, &default_acc);
                let model = if !tg.model_display_name.trim().is_empty() {
                    tg.model_display_name.trim().to_string()
                } else if !tg.model_id.trim().is_empty() {
                    tg.model_id.trim().to_string()
                } else {
                    "unknown".to_string()
                };
                let (cost_usd, cache_savings_usd) = estimate_cost_and_savings(
                    &model,
                    exact.input_tokens,
                    exact.output_tokens,
                    exact.cache_write_tokens,
                    exact.cache_read_tokens,
                    exact.thinking_tokens,
                );
                // Native timing (`gen_metadata` f11/f12):
                // - `first_token_ms` is the average TTFT across timed turns in the group.
                // - `latency_ms` is total duration `Σ(first_token + streaming)` when every exact
                //   turn in the group is timed, so `output / (latency_ms / 1000)` matches CC-Switch
                //   for both single turns and minute-merged groups.
                let first_token_ms = (tg.timed_turn_count > 0)
                    .then(|| tg.first_token_ms_sum / tg.timed_turn_count as u64);
                let latency_ms = if tg.timed_turn_count > 0
                    && tg.timed_turn_count == tg.exact_turn_count
                {
                    tg.first_token_ms_sum.saturating_add(tg.streaming_ms_sum)
                } else {
                    0
                };
                events.push(NormalizedUsageEvent {
                    event_id: format!("ag:{conv_id}:tg:{idx}:{}", tg.model_id),
                    platform: "antigravity".to_string(),
                    account_id,
                    account_label,
                    source_kind: "local_session".to_string(),
                    model,
                    timestamp_sec: ts_sec,
                    fresh_input_tokens: exact.input_tokens,
                    output_tokens: exact.output_tokens,
                    cache_creation_tokens: exact.cache_write_tokens,
                    cache_read_tokens: exact.cache_read_tokens,
                    thinking_tokens: exact.thinking_tokens,
                    total_tokens: exact.total_tokens,
                    cost_usd,
                    cache_savings_usd,
                    latency_ms,
                    first_token_ms,
                    status_code: Some(200),
                    success: true,
                    session_id: conv_id.clone(),
                });
            }
        } else if conv.summary.exact.total_tokens > 0 {
            let exact = conv.summary.exact;
            let (account_id, account_label) =
                attribute_by_switch_timeline(&switch_timeline, conv_ts_sec, &default_acc);
            let model = if !conv.summary.primary_model_display_name.trim().is_empty() {
                conv.summary.primary_model_display_name.trim().to_string()
            } else {
                conv.summary.primary_model_id.clone()
            };
            events.push(NormalizedUsageEvent {
                event_id: format!("ag:{conv_id}:summary"),
                platform: "antigravity".to_string(),
                account_id,
                account_label,
                source_kind: "local_session".to_string(),
                model,
                timestamp_sec: conv_ts_sec,
                fresh_input_tokens: exact.input_tokens,
                output_tokens: exact.output_tokens,
                cache_creation_tokens: exact.cache_write_tokens,
                cache_read_tokens: exact.cache_read_tokens,
                thinking_tokens: exact.thinking_tokens,
                total_tokens: exact.total_tokens,
                cost_usd: conv.summary.estimated_cost_usd.max(0.0),
                cache_savings_usd: conv.summary.cache_savings_usd.max(0.0),
                latency_ms: 0,
                first_token_ms: None,
                status_code: Some(200),
                success: true,
                session_id: conv_id.clone(),
            });
        }
    }

    let imported = upsert_events_on_conn(conn, &events)?;
    Ok((imported, scan.conversations.len() as u64))
}

/// ---------------------------------------------------------------------------
/// Source 4: Claude Code Sessions (`~/.claude/projects` + managed `claude_instance` dirs)
/// ---------------------------------------------------------------------------
fn sync_claude_sessions(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let mut roots: Vec<(PathBuf, Option<String>)> = Vec::new();
    let default_claude_dir = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".claude")));

    let mut default_bind: Option<String> = None;
    if let Ok(store) = crate::modules::claude_instance::load_instance_store() {
        default_bind = store.default_settings.bind_account_id.clone();
        for inst in store.instances {
            let dir = PathBuf::from(&inst.user_data_dir).join("projects");
            if dir.is_dir() {
                roots.push((dir, inst.bind_account_id));
            }
        }
    }
    if let Some(dir) = default_claude_dir {
        let proj = dir.join("projects");
        if proj.is_dir() && !roots.iter().any(|(p, _)| p == &proj) {
            roots.push((proj, default_bind));
        }
    }

    let mut total_imported = 0u64;
    let mut total_files = 0u64;
    for (projects_dir, bound_acc_id) in roots {
        let (account_id, account_label) = lookup.resolve("claude", bound_acc_id.as_deref());
        for file_path in collect_claude_jsonl_files(&projects_dir) {
            total_files += 1;
            let Ok(meta) = fs::metadata(&file_path) else {
                continue;
            };
            let mtime = file_mtime_nanos(&meta);
            let fsize = meta.len() as i64;
            let key = format!("claude:v2:{}", file_path.to_string_lossy());
            if let Some((pm, ps, _)) = get_cursor(conn, &key) {
                if pm == mtime && ps == fsize {
                    continue;
                }
            }
            if let Ok(events) = parse_claude_jsonl_file(
                &file_path,
                &account_id,
                &account_label,
                file_mtime_secs(&meta),
            ) {
                total_imported += upsert_events_on_conn(conn, &events)?;
                set_cursor(conn, &key, mtime, fsize, events.len() as i64)?;
            }
        }
    }
    Ok((total_imported, total_files))
}

/// ---------------------------------------------------------------------------
/// Source 5: GitHub Copilot CLI (`~/.copilot/session-state/*/events.jsonl`)
/// ---------------------------------------------------------------------------
fn sync_copilot_sessions(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let mut roots: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut default_bind: Option<String> = None;
    if let Ok(store) = crate::modules::github_copilot_instance::load_instance_store() {
        default_bind = store.default_settings.bind_account_id.clone();
        for inst in store.instances {
            let dir = PathBuf::from(&inst.user_data_dir).join("session-state");
            if dir.is_dir() {
                roots.push((dir, inst.bind_account_id));
            }
        }
    }
    if let Some(h) = home_dir() {
        let dir = h.join(".copilot").join("session-state");
        if dir.is_dir() && !roots.iter().any(|(p, _)| p == &dir) {
            roots.push((dir, default_bind));
        }
    }

    let mut total_imported = 0u64;
    let mut total_files = 0u64;
    for (root, bound_acc_id) in roots {
        let (account_id, account_label) = lookup.resolve("github_copilot", bound_acc_id.as_deref());
        let Ok(sessions) = fs::read_dir(&root) else {
            continue;
        };
        for session in sessions.flatten() {
            let events_file = session.path().join("events.jsonl");
            let Ok(meta) = fs::metadata(&events_file) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            total_files += 1;
            let mtime = file_mtime_nanos(&meta);
            let fsize = meta.len() as i64;
            let key = format!("copilot:v2:{}", events_file.to_string_lossy());
            if let Some((pm, ps, _)) = get_cursor(conn, &key) {
                if pm == mtime && ps == fsize {
                    continue;
                }
            }
            if let Ok(file) = File::open(&events_file) {
                let sid = session.file_name().to_string_lossy().to_string();
                let events = parse_copilot_events_reader(
                    BufReader::new(file),
                    &sid,
                    &account_id,
                    &account_label,
                    file_mtime_secs(&meta),
                );
                total_imported += upsert_events_on_conn(conn, &events)?;
                set_cursor(conn, &key, mtime, fsize, events.len() as i64)?;
            }
        }
    }
    Ok((total_imported, total_files))
}

/// ---------------------------------------------------------------------------
/// Source 6: WorkBuddy & WorkBuddy AI
/// ---------------------------------------------------------------------------
fn sync_workbuddy_sessions(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let mut roots: Vec<(PathBuf, &str, Option<String>)> = Vec::new();
    let mut default_bind: Option<String> = None;
    if let Ok(store) = crate::modules::workbuddy_instance::load_instance_store() {
        default_bind = store.default_settings.bind_account_id.clone();
        for inst in store.instances {
            let dir = PathBuf::from(&inst.user_data_dir).join("projects");
            if dir.is_dir() {
                roots.push((dir, "workbuddy", inst.bind_account_id));
            }
        }
    }
    let default_dir = std::env::var("WORKBUDDY_CONFIG_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".workbuddy")));
    if let Some(base) = default_dir {
        let proj = base.join("projects");
        if proj.is_dir() && !roots.iter().any(|(p, _, _)| p == &proj) {
            roots.push((proj, "workbuddy", default_bind));
        }
    }
    sync_codebuddy_style_roots(conn, lookup, roots)
}

/// ---------------------------------------------------------------------------
/// Source 7: CodeBuddy & CodeBuddy CN
/// ---------------------------------------------------------------------------
fn sync_codebuddy_sessions(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let mut roots: Vec<(PathBuf, &str, Option<String>)> = Vec::new();
    let mut default_bind: Option<String> = None;
    if let Ok(store) = crate::modules::codebuddy_instance::load_instance_store() {
        default_bind = store.default_settings.bind_account_id.clone();
        for inst in store.instances {
            let dir = PathBuf::from(&inst.user_data_dir).join("projects");
            if dir.is_dir() {
                roots.push((dir, "codebuddy", inst.bind_account_id));
            }
        }
    }
    if let Ok(store) = crate::modules::codebuddy_cn_instance::load_instance_store() {
        for inst in store.instances {
            let dir = PathBuf::from(&inst.user_data_dir).join("projects");
            if dir.is_dir() {
                roots.push((dir, "codebuddy_cn", inst.bind_account_id));
            }
        }
    }
    let default_dir = std::env::var("CODEBUDDY_CONFIG_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".codebuddy")));
    if let Some(base) = default_dir {
        let proj = base.join("projects");
        if proj.is_dir() && !roots.iter().any(|(p, _, _)| p == &proj) {
            // If user only has codebuddy_cn accounts and no global codebuddy accounts, attribute to codebuddy_cn.
            let platform = if !lookup.by_key.keys().any(|(platform, _)| platform == "codebuddy")
                && lookup.by_key.keys().any(|(platform, _)| platform == "codebuddy_cn")
            {
                "codebuddy_cn"
            } else {
                "codebuddy"
            };
            roots.push((proj, platform, default_bind));
        }
    }
    sync_codebuddy_style_roots(conn, lookup, roots)
}

fn sync_codebuddy_style_roots(
    conn: &mut Connection,
    lookup: &AccountLookup,
    roots: Vec<(PathBuf, &str, Option<String>)>,
) -> Result<(u64, u64), String> {
    let mut total_imported = 0u64;
    let mut total_files = 0u64;
    for (projects_dir, platform, bound_acc_id) in roots {
        let (account_id, account_label) = lookup.resolve(platform, bound_acc_id.as_deref());
        for (path, parent_session) in collect_codebuddy_style_files(&projects_dir) {
            total_files += 1;
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let mtime = file_mtime_nanos(&meta);
            let fsize = meta.len() as i64;
            let key = format!("{platform}:v1:{}", path.to_string_lossy());
            if let Some((pm, ps, _)) = get_cursor(conn, &key) {
                if pm == mtime && ps == fsize {
                    continue;
                }
            }
            if let Ok(file) = File::open(&path) {
                let events = parse_codebuddy_style_reader(
                    BufReader::new(file),
                    platform,
                    parent_session.as_deref(),
                    &account_id,
                    &account_label,
                    file_mtime_secs(&meta),
                );
                total_imported += upsert_events_on_conn(conn, &events)?;
                set_cursor(conn, &key, mtime, fsize, events.len() as i64)?;
            }
        }
    }
    Ok((total_imported, total_files))
}

/// ---------------------------------------------------------------------------
/// Source 8: Grok CLI (`~/.grok/{sessions,archived_sessions}/**/updates.jsonl`)
/// ---------------------------------------------------------------------------
fn sync_grok_sessions(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let mut roots: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut default_bind: Option<String> = None;
    if let Ok(store) = crate::modules::grok_instance::load_instance_store() {
        default_bind = store.default_settings.bind_account_id.clone();
        for inst in store.instances {
            let base = PathBuf::from(&inst.user_data_dir);
            for sub in ["sessions", "archived_sessions"] {
                let dir = base.join(sub);
                if dir.is_dir() {
                    roots.push((dir, inst.bind_account_id.clone()));
                }
            }
        }
    }
    if let Some(h) = home_dir() {
        let base = h.join(".grok");
        for sub in ["sessions", "archived_sessions"] {
            let dir = base.join(sub);
            if dir.is_dir() && !roots.iter().any(|(p, _)| p == &dir) {
                roots.push((dir, default_bind.clone()));
            }
        }
    }

    let mut total_imported = 0u64;
    let mut total_files = 0u64;
    for (root, bound_acc_id) in roots {
        let (account_id, account_label) = lookup.resolve("grok", bound_acc_id.as_deref());
        let mut files = Vec::new();
        collect_files_named(&root, "updates.jsonl", &mut files, 0);
        for path in files {
            total_files += 1;
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let mtime = file_mtime_nanos(&meta);
            let fsize = meta.len() as i64;
            let key = format!("grok:v1:{}", path.to_string_lossy());
            if let Some((pm, ps, _)) = get_cursor(conn, &key) {
                if pm == mtime && ps == fsize {
                    continue;
                }
            }
            if let Ok(file) = File::open(&path) {
                let sid = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("unknown");
                let events = parse_grok_updates_reader(
                    BufReader::new(file),
                    sid,
                    &account_id,
                    &account_label,
                    file_mtime_secs(&meta),
                );
                total_imported += upsert_events_on_conn(conn, &events)?;
                set_cursor(conn, &key, mtime, fsize, events.len() as i64)?;
            }
        }
    }
    Ok((total_imported, total_files))
}

/// ---------------------------------------------------------------------------
/// Source 9: Pelican Benchmark History (`codex_pelican/history.sqlite3`)
/// ---------------------------------------------------------------------------
fn sync_pelican_history(
    conn: &mut Connection,
    lookup: &AccountLookup,
) -> Result<(u64, u64), String> {
    let db = crate::modules::account::get_data_dir()?
        .join("codex_pelican")
        .join("history.sqlite3");
    if !db.exists() {
        return Ok((0, 0));
    }
    let (mtime, fsize) =
        sqlite_fingerprint(&db).map_err(|e| format!("读取 Pelican 历史库元数据失败: {e}"))?;
    let cursor_key = "source:pelican_history";
    if let Some((pm, ps, _)) = get_cursor(conn, cursor_key) {
        if pm == mtime && ps == fsize {
            return Ok((0, 1));
        }
    }

    let src = Connection::open(&db).map_err(|e| format!("打开 Pelican 历史库失败: {e}"))?;
    let _ = src.busy_timeout(std::time::Duration::from_secs(3));
    let mut stmt = match src.prepare("SELECT id, created_at, snapshot FROM batches") {
        Ok(s) => s,
        Err(_) => return Ok((0, 1)),
    };
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("读取 Pelican 批次失败: {e}"))?;

    let mut events = Vec::new();
    for (batch_id, created_at, snapshot_str) in rows.flatten() {
        let Ok(snap) = serde_json::from_str::<Value>(&snapshot_str) else {
            continue;
        };
        let platform = snap
            .get("platform")
            .and_then(Value::as_str)
            .and_then(|p| normalize_platform_filter(Some(p)))
            .unwrap_or_else(|| "codex".to_string());
        let default_model = snap
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let Some(items) = snap.get("items").and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let status = item.get("status").and_then(Value::as_str).unwrap_or("");
            if status != "completed" && status != "failed" {
                continue;
            }
            let Some(usage) = item.get("usage").filter(|u| u.is_object()) else {
                continue;
            };
            let input_t = usage.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
            let output_t = usage.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
            let total_t = usage.get("totalTokens").and_then(Value::as_u64).unwrap_or(0);
            if input_t == 0 && output_t == 0 && total_t == 0 {
                continue;
            }
            let raw_acc_id = item
                .get("accountId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let raw_email = item
                .get("email")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let (account_id, account_label) = if !raw_acc_id.is_empty() {
                let (rid, rlabel) = lookup.resolve(&platform, Some(raw_acc_id));
                let label = if !raw_email.is_empty() {
                    raw_email.to_string()
                } else {
                    rlabel
                };
                (rid, label)
            } else {
                lookup.resolve(&platform, None)
            };
            let item_id = item.get("id").and_then(Value::as_str).unwrap_or("0");
            let ts_sec = parse_timestamp_secs(item.get("finishedAt"))
                .or_else(|| parse_timestamp_secs(item.get("startedAt")))
                .unwrap_or(if created_at > 100_000_000_000 {
                    created_at / 1000
                } else {
                    created_at
                });
            let latency_ms = item.get("durationMs").and_then(Value::as_u64).unwrap_or(0);
            let (cost_usd, cache_savings_usd) =
                estimate_cost_and_savings(&default_model, input_t, output_t, 0, 0, 0);
            events.push(NormalizedUsageEvent {
                event_id: format!("pelican:{batch_id}:{item_id}"),
                platform: platform.clone(),
                account_id,
                account_label,
                source_kind: "pelican".to_string(),
                model: default_model.clone(),
                timestamp_sec: ts_sec,
                fresh_input_tokens: input_t,
                output_tokens: output_t,
                cache_creation_tokens: 0,
                cache_read_tokens: 0,
                thinking_tokens: 0,
                total_tokens: input_t.saturating_add(output_t).max(total_t),
                cost_usd,
                cache_savings_usd,
                latency_ms,
                first_token_ms: None,
                status_code: Some(if status == "completed" { 200 } else { 500 }),
                success: status == "completed",
                session_id: batch_id.clone(),
            });
        }
    }

    let imported = upsert_events_on_conn(conn, &events)?;
    set_cursor(conn, cursor_key, mtime, fsize, events.len() as i64)?;
    Ok((imported, 1))
}

/// Public entry points for Tauri commands.
pub fn sync_unified_usage(rebuild: bool) -> Result<UnifiedUsageSyncResult, String> {
    let store = UnifiedUsageStore::open_default()?;
    store.sync_all(rebuild)
}

pub fn query_unified_usage(query: UnifiedUsageQuery) -> Result<UnifiedUsageReport, String> {
    let store = UnifiedUsageStore::open_default()?;
    store.query(&query)
}

pub fn sync_and_query_unified_usage(
    rebuild: bool,
    query: UnifiedUsageQuery,
) -> Result<UnifiedUsageSyncAndQueryResponse, String> {
    let store = UnifiedUsageStore::open_default()?;
    let sync = store.sync_all(rebuild)?;
    let report = store.query(&query)?;
    Ok(UnifiedUsageSyncAndQueryResponse { sync, report })
}

/// Start background usage ingestion on app startup and keep SQLite warm periodically
/// so opening the Usage Statistics page renders immediately without waiting for a scan.
pub fn ensure_background_sync_started(app_handle: tauri::AppHandle) {
    if BACKGROUND_SYNC_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    tauri::async_runtime::spawn(async move {
        async fn run_once(app_handle: &tauri::AppHandle, always_emit: bool) {
            match tokio::task::spawn_blocking(|| sync_unified_usage(false)).await {
                Ok(Ok(result)) => {
                    if !result.errors.is_empty() {
                        crate::modules::logger::log_warn(&format!(
                            "[UnifiedUsage] 后台同步完成但有 {} 项告警: imported={}, files={}",
                            result.errors.len(),
                            result.imported,
                            result.files_scanned
                        ));
                    } else if always_emit || result.imported > 0 {
                        crate::modules::logger::log_info(&format!(
                            "[UnifiedUsage] 后台同步完成: imported={}, files={}",
                            result.imported, result.files_scanned
                        ));
                    }
                    if always_emit || result.imported > 0 {
                        let _ = app_handle.emit(UNIFIED_USAGE_SYNCED_EVENT, &result);
                    }
                }
                Ok(Err(err)) => {
                    crate::modules::logger::log_warn(&format!(
                        "[UnifiedUsage] 后台同步失败: {err}"
                    ));
                }
                Err(err) => {
                    crate::modules::logger::log_warn(&format!(
                        "[UnifiedUsage] 后台同步任务异常: {err}"
                    ));
                }
            }
        }

        // Initial startup sync so Usage Statistics is already populated when opened.
        run_once(&app_handle, true).await;

        let mut interval =
            tokio::time::interval(std::time::Duration::from_secs(BACKGROUND_SYNC_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await; // skip immediate first tick
        loop {
            interval.tick().await;
            run_once(&app_handle, false).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_accounts() -> Vec<RegisteredAccountInfo> {
        vec![
            RegisteredAccountInfo {
                platform: "codex".to_string(),
                account_id: "codex-a".to_string(),
                account_label: "alice@codex.dev".to_string(),
                plan: Some("PLUS".to_string()),
                is_current: true,
            },
            RegisteredAccountInfo {
                platform: "codex".to_string(),
                account_id: "codex-b".to_string(),
                account_label: "bob@codex.dev".to_string(),
                plan: Some("TEAM".to_string()),
                is_current: false,
            },
            RegisteredAccountInfo {
                platform: "claude".to_string(),
                account_id: "claude-a".to_string(),
                account_label: "alice@anthropic.dev".to_string(),
                plan: Some("MAX".to_string()),
                is_current: true,
            },
            RegisteredAccountInfo {
                platform: "cursor".to_string(),
                account_id: "cursor-a".to_string(),
                account_label: "alice@cursor.dev".to_string(),
                plan: Some("PRO".to_string()),
                is_current: true,
            },
        ]
    }

    fn make_event(
        id: &str,
        platform: &str,
        account_id: &str,
        account_label: &str,
        model: &str,
        ts: i64,
        fresh: u64,
        output: u64,
        cache_create: u64,
        cache_read: u64,
        cost: f64,
    ) -> NormalizedUsageEvent {
        NormalizedUsageEvent {
            event_id: id.to_string(),
            platform: platform.to_string(),
            account_id: account_id.to_string(),
            account_label: account_label.to_string(),
            source_kind: "local_session".to_string(),
            model: model.to_string(),
            timestamp_sec: ts,
            fresh_input_tokens: fresh,
            output_tokens: output,
            cache_creation_tokens: cache_create,
            cache_read_tokens: cache_read,
            thinking_tokens: 0,
            total_tokens: fresh + output + cache_create + cache_read,
            cost_usd: cost,
            cache_savings_usd: cost * 0.4,
            latency_ms: 850,
            first_token_ms: None,
            status_code: Some(200),
            success: true,
            session_id: "s1".to_string(),
        }
    }

    #[test]
    fn unbound_history_is_not_assigned_to_the_current_account() {
        let mut accounts = sample_accounts();
        let before = AccountLookup::from_accounts(&accounts);
        assert_eq!(before.resolve("codex", None).0, "codex:default");
        assert_eq!(before.resolve("codex", Some("codex-a")).1, "alice@codex.dev");
        accounts[0].is_current = false;
        accounts[1].is_current = true;
        let after = AccountLookup::from_accounts(&accounts);
        assert_eq!(before.resolve("codex", None), after.resolve("codex", None));
        assert_eq!(after.resolve("codex", Some("deleted-account")).0, "deleted-account");
    }

    #[test]
    fn switch_timeline_attributes_turns_to_correct_account() {
        let timeline = vec![
            (1_000, "acc-1".to_string(), "one@a.com".to_string()),
            (2_000, "acc-2".to_string(), "two@a.com".to_string()),
            (3_000, "acc-1".to_string(), "one@a.com".to_string()),
        ];
        let default = ("acc-default".to_string(), "def@a.com".to_string());
        assert_eq!(
            attribute_by_switch_timeline(&timeline, 500, &default).0,
            "acc-default"
        );
        assert_eq!(
            attribute_by_switch_timeline(&timeline, 1_500, &default).0,
            "acc-1"
        );
        assert_eq!(
            attribute_by_switch_timeline(&timeline, 2_000, &default).0,
            "acc-2"
        );
        assert_eq!(
            attribute_by_switch_timeline(&timeline, 2_999, &default).0,
            "acc-2"
        );
        assert_eq!(
            attribute_by_switch_timeline(&timeline, 3_500, &default).0,
            "acc-1"
        );
    }

    #[test]
    fn multi_platform_and_per_account_query_computes_exact_cache_hit_rates() {
        let dir = tempdir().unwrap();
        let store = UnifiedUsageStore::open_at(dir.path().join("unified_usage.sqlite"));
        let now = 1_764_200_000i64; // Fixed reference timestamp

        let events = vec![
            // Codex account A: 100 fresh + 900 cache_read => 90% cache hit rate
            make_event(
                "e1",
                "codex",
                "codex-a",
                "alice@codex.dev",
                "gpt-5.3-codex",
                now - 3600,
                100,
                200,
                0,
                900,
                0.10,
            ),
            // Codex account B: 500 fresh + 500 cache_read => 50% cache hit rate
            make_event(
                "e2",
                "codex",
                "codex-b",
                "bob@codex.dev",
                "gpt-5.3-codex",
                now - 1800,
                500,
                300,
                0,
                500,
                0.20,
            ),
            // Claude account A: 100 fresh + 100 cache_create + 1800 cache_read => 1800/2000 = 90%
            make_event(
                "e3",
                "claude",
                "claude-a",
                "alice@anthropic.dev",
                "claude-sonnet-4-5",
                now - 900,
                100,
                400,
                100,
                1800,
                0.35,
            ),
        ];

        // Upsert twice to verify idempotency and no-op conflict skipping
        let first_imported = store.upsert_events(&events).unwrap();
        let second_imported = store.upsert_events(&events).unwrap();
        assert_eq!(first_imported, 3);
        assert_eq!(second_imported, 0);

        let accounts = sample_accounts();

        // 1. Global query
        let global = store
            .query_with_accounts(
                &UnifiedUsageQuery {
                    preset: Some("7d".to_string()),
                    tz_offset_minutes: Some(480),
                    ..Default::default()
                },
                &accounts,
                now,
            )
            .unwrap();
        assert_eq!(global.summary.total_requests, 3);
        assert_eq!(global.summary.fresh_input_tokens, 700);
        assert_eq!(global.summary.cache_creation_tokens, 100);
        assert_eq!(global.summary.cache_read_tokens, 3200);
        assert_eq!(global.summary.cacheable_input_tokens, 4000);
        // 3200 / 4000 = 0.80
        assert!((global.summary.cache_hit_rate - 0.80).abs() < 1e-9);
        // All 4 registered accounts appear in `by_account` (including zero-telemetry Cursor account!)
        assert_eq!(global.by_account.len(), 4);
        assert!(global
            .by_account
            .iter()
            .any(|a| a.platform == "cursor" && !a.has_telemetry));

        // 2. Per-platform query (Codex only)
        let codex_only = store
            .query_with_accounts(
                &UnifiedUsageQuery {
                    preset: Some("7d".to_string()),
                    platform: Some("codex".to_string()),
                    tz_offset_minutes: Some(480),
                    ..Default::default()
                },
                &accounts,
                now,
            )
            .unwrap();
        assert_eq!(codex_only.summary.total_requests, 2);
        assert_eq!(codex_only.by_account.len(), 2);
        // Codex combined: 1400 cache_read / 2000 cacheable = 70%
        assert!((codex_only.summary.cache_hit_rate - 0.70).abs() < 1e-9);

        // 3. Per-account query (Codex account B only!)
        let codex_b = store
            .query_with_accounts(
                &UnifiedUsageQuery {
                    preset: Some("24h".to_string()),
                    platform: Some("codex".to_string()),
                    account_id: Some("codex-b".to_string()),
                    tz_offset_minutes: Some(480),
                    ..Default::default()
                },
                &accounts,
                now,
            )
            .unwrap();
        assert!(codex_b.is_hourly);
        assert_eq!(codex_b.summary.total_requests, 1);
        assert_eq!(codex_b.by_account.len(), 1);
        assert_eq!(codex_b.by_account[0].account_label, "bob@codex.dev");
        assert!((codex_b.summary.cache_hit_rate - 0.50).abs() < 1e-9);
        assert_eq!(codex_b.recent_logs.total, 1);
        assert_eq!(codex_b.recent_logs.items[0].account_id, "codex-b");
    }

    #[test]
    fn custom_range_swaps_inverted_bounds_and_normalizes_claude_manager() {
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        let (start, end, is_hourly) = resolve_time_window(
            &UnifiedUsageQuery {
                preset: Some("custom".to_string()),
                start_time: Some(1_764_300_000),
                end_time: Some(1_764_250_000),
                ..Default::default()
            },
            1_764_300_000,
            tz,
        );
        assert_eq!(start, Some(1_764_250_000));
        assert_eq!(end, Some(1_764_300_000));
        assert!(is_hourly);
        assert_eq!(
            normalize_platform_filter(Some("claude_manager")).as_deref(),
            Some("claude")
        );
    }

    #[test]
    fn sqlite_fingerprint_reflects_wal_updates() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("sample.sqlite");
        fs::write(&db, b"sqlite-main").unwrap();
        let before = sqlite_fingerprint(&db).unwrap();

        let wal = dir.path().join("sample.sqlite-wal");
        fs::write(&wal, b"new-uncheckpointed-frames").unwrap();
        let after = sqlite_fingerprint(&db).unwrap();

        assert_ne!(before, after);
        assert!(after.1 > before.1);
    }

    #[test]
    fn heatmap_aggregates_multi_year_history_and_read_conn_skips_schema_writes() {
        let dir = tempdir().unwrap();
        let store = UnifiedUsageStore::open_at(dir.path().join("unified_usage.sqlite"));
        let now = 1_795_737_600i64; // 2026-11-27 UTC
        let old_ts = now - 500 * 86_400; // > 1 year earlier

        let events = vec![
            make_event(
                "old-1",
                "codex",
                "codex-a",
                "alice@codex.dev",
                "gpt-5",
                old_ts,
                200,
                100,
                0,
                700,
                0.05,
            ),
            make_event(
                "new-1",
                "codex",
                "codex-a",
                "alice@codex.dev",
                "gpt-5",
                now - 3600,
                300,
                200,
                0,
                1200,
                0.15,
            ),
        ];
        assert_eq!(store.upsert_events(&events).unwrap(), 2);

        let accounts = sample_accounts();
        let report = store
            .query_with_accounts(
                &UnifiedUsageQuery {
                    preset: Some("all".to_string()),
                    tz_offset_minutes: Some(480),
                    ..Default::default()
                },
                &accounts,
                now,
            )
            .unwrap();
        assert_eq!(report.heatmap.len(), 2);
        assert!(report.heatmap[0].date < report.heatmap[1].date);
        assert_eq!(report.summary.total_requests, 2);
    }
}
