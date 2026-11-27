//! Pure session-log parsers, cache-hit-rate normalization, and pricing calculator
//! for the unified multi-platform / multi-account usage statistics engine.
//!
//! Token normalization invariant (matching CC Switch & Antigravity semantics):
//! - `fresh_input_tokens`: non-cached new input tokens ONLY.
//! - `cache_creation_tokens`: tokens written into prompt cache (Anthropic / Bedrock / WorkBuddy).
//! - `cache_read_tokens`: tokens served from prompt cache (hits).
//! - `output_tokens`: completion tokens (excluding separated `thinking_tokens` when distinct).
//! - `thinking_tokens`: separated reasoning tokens (e.g. Antigravity; 0 when already inside `output_tokens`).
//! - `real_total_tokens = fresh_input + output + cache_creation + cache_read + thinking`.
//! - `cacheable_input_tokens = fresh_input + cache_creation + cache_read`.
//! - `cache_hit_rate = if cacheable_input > 0 { cache_read / cacheable_input } else { 0.0 }`.

use chrono::DateTime;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// Normalized usage event ready to be persisted into `unified_usage.sqlite`.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedUsageEvent {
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
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub cache_savings_usd: f64,
    pub latency_ms: u64,
    pub first_token_ms: Option<u64>,
    pub status_code: Option<i32>,
    pub success: bool,
    pub session_id: String,
}

impl NormalizedUsageEvent {
    pub fn compute_total_tokens(&self) -> u64 {
        self.fresh_input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_creation_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.thinking_tokens)
    }
}

/// Standard cache hit rate: `cache_read / (fresh_input + cache_creation + cache_read)`.
/// Returns `0.0` when `cacheable_input == 0`.
pub fn compute_cache_hit_rate(
    fresh_input: u64,
    cache_creation: u64,
    cache_read: u64,
) -> f64 {
    let cacheable = fresh_input
        .saturating_add(cache_creation)
        .saturating_add(cache_read);
    if cacheable == 0 {
        return 0.0;
    }
    (cache_read as f64 / cacheable as f64).clamp(0.0, 1.0)
}

/// Pricing rates in USD per 1,000,000 tokens.
#[derive(Debug, Clone, Copy)]
pub struct ModelPriceRates {
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub cache_write_per_million: f64,
    pub cache_read_per_million: f64,
}

/// Resolve approximate list pricing (USD / 1M tokens) for cost & cache-savings estimation.
pub fn resolve_model_pricing(model: &str) -> ModelPriceRates {
    let m = model.trim().to_ascii_lowercase();

    // Anthropic Claude family
    if m.contains("claude") || m.starts_with("sonnet") || m.starts_with("opus") || m.starts_with("haiku") {
        if m.contains("opus-4-5") || m.contains("opus-4.5") || m.contains("opus-4-6") || m.contains("opus-4.6") {
            return ModelPriceRates {
                input_per_million: 5.0,
                output_per_million: 25.0,
                cache_write_per_million: 6.25,
                cache_read_per_million: 0.50,
            };
        }
        if m.contains("opus") {
            return ModelPriceRates {
                input_per_million: 15.0,
                output_per_million: 75.0,
                cache_write_per_million: 18.75,
                cache_read_per_million: 1.50,
            };
        }
        if m.contains("haiku-4") || m.contains("haiku-3-5") || m.contains("haiku-3.5") {
            return ModelPriceRates {
                input_per_million: 1.0,
                output_per_million: 5.0,
                cache_write_per_million: 1.25,
                cache_read_per_million: 0.10,
            };
        }
        if m.contains("haiku") {
            return ModelPriceRates {
                input_per_million: 0.25,
                output_per_million: 1.25,
                cache_write_per_million: 0.30,
                cache_read_per_million: 0.03,
            };
        }
        // Default Claude Sonnet (3.5 / 3.7 / 4 / 4.5 / 4.6)
        return ModelPriceRates {
            input_per_million: 3.0,
            output_per_million: 15.0,
            cache_write_per_million: 3.75,
            cache_read_per_million: 0.30,
        };
    }

    // OpenAI / Codex family
    if m.contains("gpt-5") || m.contains("codex") {
        if m.contains("mini") || m.contains("nano") {
            return ModelPriceRates {
                input_per_million: 0.25,
                output_per_million: 2.0,
                cache_write_per_million: 0.25,
                cache_read_per_million: 0.025,
            };
        }
        if m.contains("pro") {
            return ModelPriceRates {
                input_per_million: 15.0,
                output_per_million: 120.0,
                cache_write_per_million: 15.0,
                cache_read_per_million: 1.5,
            };
        }
        return ModelPriceRates {
            input_per_million: 1.25,
            output_per_million: 10.0,
            cache_write_per_million: 1.25,
            cache_read_per_million: 0.125,
        };
    }
    if m.contains("gpt-4.1-mini") || m.contains("gpt-4o-mini") {
        return ModelPriceRates {
            input_per_million: 0.40,
            output_per_million: 1.60,
            cache_write_per_million: 0.40,
            cache_read_per_million: 0.10,
        };
    }
    if m.contains("gpt-4.1") || m.contains("gpt-4o") {
        return ModelPriceRates {
            input_per_million: 2.0,
            output_per_million: 8.0,
            cache_write_per_million: 2.0,
            cache_read_per_million: 0.50,
        };
    }
    if m.starts_with("o3") || m.starts_with("o4-mini") || m.contains("o3-mini") {
        return ModelPriceRates {
            input_per_million: 1.10,
            output_per_million: 4.40,
            cache_write_per_million: 1.10,
            cache_read_per_million: 0.275,
        };
    }

    // Google Gemini family
    if m.contains("gemini") {
        if m.contains("flash-lite") {
            return ModelPriceRates {
                input_per_million: 0.10,
                output_per_million: 0.40,
                cache_write_per_million: 0.10,
                cache_read_per_million: 0.025,
            };
        }
        if m.contains("flash") {
            return ModelPriceRates {
                input_per_million: 0.30,
                output_per_million: 2.50,
                cache_write_per_million: 0.30,
                cache_read_per_million: 0.075,
            };
        }
        return ModelPriceRates {
            input_per_million: 1.25,
            output_per_million: 10.0,
            cache_write_per_million: 1.25,
            cache_read_per_million: 0.3125,
        };
    }

    // xAI Grok family
    if m.contains("grok") {
        if m.contains("fast") || m.contains("mini") {
            return ModelPriceRates {
                input_per_million: 0.30,
                output_per_million: 0.50,
                cache_write_per_million: 0.30,
                cache_read_per_million: 0.075,
            };
        }
        return ModelPriceRates {
            input_per_million: 2.0,
            output_per_million: 6.0,
            cache_write_per_million: 2.0,
            cache_read_per_million: 0.30,
        };
    }

    // DeepSeek / GLM / Qwen / Kimi / MiniMax
    if m.contains("deepseek") {
        return ModelPriceRates {
            input_per_million: 0.28,
            output_per_million: 0.42,
            cache_write_per_million: 0.28,
            cache_read_per_million: 0.028,
        };
    }
    if m.contains("glm") || m.contains("qwen") || m.contains("kimi") || m.contains("minimax") {
        return ModelPriceRates {
            input_per_million: 0.60,
            output_per_million: 2.20,
            cache_write_per_million: 0.60,
            cache_read_per_million: 0.15,
        };
    }

    // Fallback conservative default
    ModelPriceRates {
        input_per_million: 1.50,
        output_per_million: 6.00,
        cache_write_per_million: 1.50,
        cache_read_per_million: 0.30,
    }
}

/// Estimate `(cost_usd, cache_savings_usd)` for normalized fresh/output/cache tokens.
pub fn estimate_cost_and_savings(
    model: &str,
    fresh_input: u64,
    output: u64,
    cache_creation: u64,
    cache_read: u64,
    thinking: u64,
) -> (f64, f64) {
    let rates = resolve_model_pricing(model);
    let per_m = 1_000_000.0;
    let cost = (fresh_input as f64 * rates.input_per_million
        + (output.saturating_add(thinking)) as f64 * rates.output_per_million
        + cache_creation as f64 * rates.cache_write_per_million
        + cache_read as f64 * rates.cache_read_per_million)
        / per_m;
    let saved_per_m = (rates.input_per_million - rates.cache_read_per_million).max(0.0);
    let savings = (cache_read as f64 * saved_per_m) / per_m;
    (cost.max(0.0), savings.max(0.0))
}

pub fn parse_timestamp_secs(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    if let Some(n) = value.as_f64() {
        if n.is_finite() && n > 0.0 {
            let secs = if n > 100_000_000_000.0 {
                (n / 1000.0) as i64
            } else {
                n as i64
            };
            return Some(secs);
        }
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.timestamp());
    }
    if let Ok(n) = raw.parse::<i64>() {
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    None
}

const MIN_PLAUSIBLE_LATENCY_MS: i64 = 100;
const MAX_PLAUSIBLE_LATENCY_MS: i64 = 60 * 60 * 1000;
const MAX_CHAIN_HOPS: usize = 32;

pub fn parse_timestamp_millis(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        return Some(if n > 100_000_000_000 { n } else { n * 1000 });
    }
    if let Some(n) = value.as_f64() {
        if n.is_finite() && n > 0.0 {
            return Some(if n > 100_000_000_000.0 {
                n.round() as i64
            } else {
                (n * 1000.0).round() as i64
            });
        }
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.timestamp_millis());
    }
    if let Ok(n) = raw.parse::<i64>() {
        return Some(if n > 100_000_000_000 { n } else { n * 1000 });
    }
    None
}

fn estimated_latency_ms(start_ms: i64, end_ms: i64) -> Option<i64> {
    let latency = end_ms.checked_sub(start_ms)?;
    (MIN_PLAUSIBLE_LATENCY_MS..=MAX_PLAUSIBLE_LATENCY_MS)
        .contains(&latency)
        .then_some(latency)
}

fn estimated_first_token_ms(start_ms: i64, first_output_ms: i64, latency_ms: i64) -> Option<i64> {
    let first_token = first_output_ms.checked_sub(start_ms)?;
    (first_token > 0 && first_token <= latency_ms).then_some(first_token)
}

fn strip_custom_prefix(model: &str) -> &str {
    match model.split_once(':') {
        Some((prefix, id)) if prefix.starts_with("custom-") && !id.trim().is_empty() => id.trim(),
        _ => model,
    }
}

fn json_u64(value: &Value, pointer: &str) -> u64 {
    value.pointer(pointer).and_then(Value::as_u64).unwrap_or(0)
}

/// ---------------------------------------------------------------------------
/// 1. Claude Code JSONL parser (`~/.claude/projects/<proj>/*.jsonl` + subagents)
/// ---------------------------------------------------------------------------

#[derive(Debug)]
struct ClaudeParsedMessage {
    message_id: String,
    model: String,
    fresh_input: u64,
    output: u64,
    cache_creation: u64,
    cache_read: u64,
    stop_reason: Option<String>,
    timestamp_sec: i64,
    session_id: String,
}

/// Collect Claude session JSONL files up to Workflow subagents depth without symlinks/loops.
pub fn collect_claude_jsonl_files(projects_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(projects_dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Ok(sub_entries) = fs::read_dir(&path) {
            for sub_entry in sub_entries.flatten() {
                let sub_path = sub_entry.path();
                if sub_path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    files.push(sub_path);
                } else if sub_path.is_dir() {
                    let subagents_dir = sub_path.join("subagents");
                    if subagents_dir.is_dir() {
                        push_jsonl_children(&subagents_dir, &mut files);
                        let workflows_dir = subagents_dir.join("workflows");
                        if workflows_dir.is_dir() {
                            if let Ok(wf_entries) = fs::read_dir(&workflows_dir) {
                                for wf_entry in wf_entries.flatten() {
                                    let wf_path = wf_entry.path();
                                    if wf_path.is_dir() {
                                        push_jsonl_children(&wf_path, &mut files);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    files
}

fn push_jsonl_children(dir: &Path, files: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
    }
}

struct ClaudeChainNode {
    parent: Option<String>,
    timestamp_ms: Option<i64>,
    is_attachment: bool,
}

struct ClaudeMessageTiming {
    first_parent: Option<String>,
    request_ref: Option<String>,
    starts_at_first_block: bool,
    first_output_ms: Option<i64>,
    end_ms: Option<i64>,
}

fn claude_non_empty_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn claude_thinking_block_start_ms(value: &Value, block_end_ms: i64) -> Option<i64> {
    let duration_ms = value.get("thinkingDurationMs")?.as_i64()?;
    let first_block_type = value
        .get("message")?
        .get("content")?
        .get(0)?
        .get("type")?
        .as_str()?;
    (first_block_type == "thinking" && duration_ms > 0).then(|| block_end_ms - duration_ms)
}

fn resolve_claude_chain_start_ms(
    chain: &HashMap<String, ClaudeChainNode>,
    first_parent: Option<&str>,
) -> Option<i64> {
    let mut cursor = first_parent?;
    for _ in 0..MAX_CHAIN_HOPS {
        let node = chain.get(cursor)?;
        if !node.is_attachment {
            return node.timestamp_ms;
        }
        cursor = node.parent.as_deref()?;
    }
    None
}

fn resolve_claude_request_start_ms(
    chain: &HashMap<String, ClaudeChainNode>,
    api_requests: &HashMap<String, i64>,
    timing: &ClaudeMessageTiming,
) -> Option<i64> {
    let chain_start = resolve_claude_chain_start_ms(chain, timing.first_parent.as_deref());
    let sent_ms = timing
        .request_ref
        .as_deref()
        .and_then(|id| api_requests.get(id).copied());
    match (chain_start, sent_ms) {
        (Some(chain_start), Some(sent_ms)) => Some(chain_start.max(sent_ms)),
        (chain_start, sent_ms) => chain_start.or(sent_ms),
    }
}

pub fn parse_claude_jsonl_reader<R: BufRead>(
    reader: R,
    fallback_session: &str,
    account_id: &str,
    account_label: &str,
    fallback_ts: i64,
) -> Vec<NormalizedUsageEvent> {
    let mut messages: HashMap<String, ClaudeParsedMessage> = HashMap::new();
    let mut chain: HashMap<String, ClaudeChainNode> = HashMap::new();
    let mut api_requests: HashMap<String, i64> = HashMap::new();
    let mut timings: HashMap<String, ClaudeMessageTiming> = HashMap::new();
    let mut current_session_id: Option<String> = None;

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if current_session_id.is_none() {
            if let Some(sid) = value.get("sessionId").and_then(Value::as_str) {
                if !sid.trim().is_empty() {
                    current_session_id = Some(sid.trim().to_string());
                }
            }
        }
        let line_type = value.get("type").and_then(Value::as_str);
        let line_ts_ms = parse_timestamp_millis(value.get("timestamp"));
        if let Some(uuid) = claude_non_empty_str(&value, "uuid") {
            chain.insert(
                uuid,
                ClaudeChainNode {
                    parent: claude_non_empty_str(&value, "parentUuid"),
                    timestamp_ms: line_ts_ms,
                    is_attachment: line_type == Some("attachment"),
                },
            );
        }
        if line_type == Some("api-request") {
            if let (Some(id), Some(sent_ms)) = (claude_non_empty_str(&value, "id"), line_ts_ms) {
                api_requests.insert(id, sent_ms);
            }
        }
        if line_type != Some("assistant") {
            continue;
        }
        let Some(message) = value.get("message") else {
            continue;
        };
        let Some(msg_id) = message.get("id").and_then(Value::as_str) else {
            continue;
        };
        let timing_entry = timings.entry(msg_id.to_string()).or_insert_with(|| {
            let starts_at_first_block = value
                .get("apiBlockIndex")
                .is_none_or(|index| index.as_u64() == Some(0));
            ClaudeMessageTiming {
                first_parent: claude_non_empty_str(&value, "parentUuid"),
                request_ref: claude_non_empty_str(&value, "requestRef"),
                starts_at_first_block,
                first_output_ms: starts_at_first_block
                    .then(|| claude_thinking_block_start_ms(&value, line_ts_ms?))
                    .flatten(),
                end_ms: None,
            }
        });
        timing_entry.end_ms = timing_entry.end_ms.max(line_ts_ms);

        let Some(usage) = message.get("usage") else {
            continue;
        };

        let fresh_input = usage.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
        let output = usage.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
        let cache_creation = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if fresh_input == 0 && output == 0 && cache_creation == 0 && cache_read == 0 {
            continue;
        }

        let model = message
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        if model == "<synthetic>" {
            continue;
        }
        let stop_reason = message
            .get("stop_reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        let timestamp_sec = parse_timestamp_secs(value.get("timestamp")).unwrap_or(fallback_ts);
        let session_id = current_session_id
            .clone()
            .unwrap_or_else(|| fallback_session.to_string());

        let parsed = ClaudeParsedMessage {
            message_id: msg_id.to_string(),
            model,
            fresh_input,
            output,
            cache_creation,
            cache_read,
            stop_reason,
            timestamp_sec,
            session_id,
        };

        let should_replace = match messages.get(msg_id) {
            None => true,
            Some(existing) => {
                if parsed.stop_reason.is_some() && existing.stop_reason.is_none() {
                    true
                } else if parsed.stop_reason.is_some() == existing.stop_reason.is_some() {
                    parsed.output > existing.output
                        || (parsed.output == existing.output
                            && parsed.cache_read > existing.cache_read)
                } else {
                    false
                }
            }
        };
        if should_replace {
            messages.insert(msg_id.to_string(), parsed);
        }
    }

    messages
        .into_values()
        .map(|msg| {
            let (cost_usd, cache_savings_usd) = estimate_cost_and_savings(
                &msg.model,
                msg.fresh_input,
                msg.output,
                msg.cache_creation,
                msg.cache_read,
                0,
            );
            let total_tokens = msg
                .fresh_input
                .saturating_add(msg.output)
                .saturating_add(msg.cache_creation)
                .saturating_add(msg.cache_read);
            let resolved_timing = timings
                .get(&msg.message_id)
                .filter(|t| msg.stop_reason.is_some() && t.starts_at_first_block)
                .and_then(|t| {
                    let start_ms = resolve_claude_request_start_ms(&chain, &api_requests, t)?;
                    let latency_ms = estimated_latency_ms(start_ms, t.end_ms?)?;
                    let first_token_ms = t
                        .first_output_ms
                        .and_then(|first_out| {
                            estimated_first_token_ms(start_ms, first_out, latency_ms)
                        })
                        .map(|v| v as u64);
                    Some((latency_ms as u64, first_token_ms))
                });
            let (latency_ms, first_token_ms) = resolved_timing.unwrap_or((0, None));
            NormalizedUsageEvent {
                event_id: format!("claude:{}:{}", msg.session_id, msg.message_id),
                platform: "claude".to_string(),
                account_id: account_id.to_string(),
                account_label: account_label.to_string(),
                source_kind: "local_session".to_string(),
                model: msg.model,
                timestamp_sec: msg.timestamp_sec,
                fresh_input_tokens: msg.fresh_input,
                output_tokens: msg.output,
                cache_creation_tokens: msg.cache_creation,
                cache_read_tokens: msg.cache_read,
                thinking_tokens: 0,
                total_tokens,
                cost_usd,
                cache_savings_usd,
                latency_ms,
                first_token_ms,
                status_code: Some(200),
                success: true,
                session_id: msg.session_id,
            }
        })
        .collect()
}

pub fn parse_claude_jsonl_file(
    path: &Path,
    account_id: &str,
    account_label: &str,
    fallback_ts: i64,
) -> Result<Vec<NormalizedUsageEvent>, String> {
    let file = File::open(path).map_err(|e| format!("打开 Claude 会话文件失败: {e}"))?;
    let fallback_session = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    Ok(parse_claude_jsonl_reader(
        BufReader::new(file),
        fallback_session,
        account_id,
        account_label,
        fallback_ts,
    ))
}

/// ---------------------------------------------------------------------------
/// 2. GitHub Copilot CLI (`~/.copilot/session-state/<session>/events.jsonl`)
/// ---------------------------------------------------------------------------

pub fn parse_copilot_events_reader<R: BufRead>(
    reader: R,
    session_id: &str,
    account_id: &str,
    account_label: &str,
    fallback_ts: i64,
) -> Vec<NormalizedUsageEvent> {
    let mut events = Vec::new();
    for (idx, line) in reader.lines().map_while(Result::ok).enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if event.get("type").and_then(Value::as_str) != Some("session.usage_record") {
            continue;
        }
        let usage = &event["data"]["usage"];
        if !usage.is_object() {
            continue;
        }
        let count = |field: &str| usage.get(field).and_then(Value::as_u64).unwrap_or(0);
        let detail = |kind: &str| {
            usage
                .pointer("/copilotUsage/tokenDetails")
                .and_then(Value::as_array)?
                .iter()
                .find(|item| item.get("tokenType").and_then(Value::as_str) == Some(kind))?
                .get("tokenCount")?
                .as_u64()
        };
        let cache_read = detail("cache_read").unwrap_or_else(|| count("cacheReadTokens"));
        let cache_write = detail("cache_write").unwrap_or_else(|| count("cacheWriteTokens"));
        let fresh_input = detail("input").unwrap_or_else(|| {
            count("inputTokens")
                .saturating_sub(cache_read)
                .saturating_sub(cache_write)
        });
        let output = detail("output").unwrap_or_else(|| count("outputTokens"));
        if fresh_input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
            continue;
        }
        let model = usage
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let req_key = event
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("line-{idx}"));
        let timestamp_sec = parse_timestamp_secs(event.get("timestamp")).unwrap_or(fallback_ts);
        let latency_ms = usage
            .get("duration")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let first_token_ms = usage
            .get("timeToFirstTokenMs")
            .and_then(Value::as_f64)
            .filter(|ms| ms.is_finite() && *ms > 0.0)
            .map(|ms| ms.round() as u64);
        let (cost_usd, cache_savings_usd) = estimate_cost_and_savings(
            &model,
            fresh_input,
            output,
            cache_write,
            cache_read,
            0,
        );
        let total_tokens = fresh_input
            .saturating_add(output)
            .saturating_add(cache_write)
            .saturating_add(cache_read);

        events.push(NormalizedUsageEvent {
            event_id: format!("copilot:{session_id}:{req_key}"),
            platform: "github_copilot".to_string(),
            account_id: account_id.to_string(),
            account_label: account_label.to_string(),
            source_kind: "local_session".to_string(),
            model,
            timestamp_sec,
            fresh_input_tokens: fresh_input,
            output_tokens: output,
            cache_creation_tokens: cache_write,
            cache_read_tokens: cache_read,
            thinking_tokens: 0,
            total_tokens,
            cost_usd,
            cache_savings_usd,
            latency_ms,
            first_token_ms,
            status_code: Some(200),
            success: true,
            session_id: session_id.to_string(),
        });
    }
    events
}

/// ---------------------------------------------------------------------------
/// 3. CodeBuddy / CodeBuddy CN / WorkBuddy / WorkBuddy AI JSONL parser
/// ---------------------------------------------------------------------------

pub fn collect_codebuddy_style_files(projects_dir: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut results = Vec::new();
    let Ok(project_entries) = fs::read_dir(projects_dir) else {
        return results;
    };
    for proj in project_entries.flatten() {
        let proj_path = proj.path();
        if !proj_path.is_dir() {
            continue;
        }
        let Ok(children) = fs::read_dir(&proj_path) else {
            continue;
        };
        for child in children.flatten() {
            let path = child.path();
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                results.push((path.clone(), None));
                if let Some(parent_session) = stem {
                    let sub_dir = proj_path.join(&parent_session).join("subagents");
                    if let Ok(sub_entries) = fs::read_dir(sub_dir) {
                        for sub in sub_entries.flatten() {
                            let sp = sub.path();
                            if sp.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                                results.push((sp, Some(parent_session.clone())));
                            }
                        }
                    }
                }
            }
        }
    }
    results
}

pub fn parse_codebuddy_style_reader<R: BufRead>(
    reader: R,
    platform: &str,
    parent_session: Option<&str>,
    account_id: &str,
    account_label: &str,
    fallback_ts: i64,
) -> Vec<NormalizedUsageEvent> {
    let mut events = Vec::new();
    for (idx, line) in reader.lines().map_while(Result::ok).enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(provider_data) = record.get("providerData").filter(|v| v.is_object()) else {
            continue;
        };
        let (fresh_input, output, cache_read, cache_write) =
            if let Some(raw) = provider_data.get("rawUsage").filter(|v| v.is_object()) {
                let prompt = json_u64(raw, "/prompt_tokens");
                let cache_read = [
                    "/prompt_cache_hit_tokens",
                    "/cache_read_input_tokens",
                    "/cached_tokens",
                    "/prompt_tokens_details/cached_tokens",
                ]
                .iter()
                .map(|p| json_u64(raw, p))
                .max()
                .unwrap_or(0);
                let cache_write = json_u64(raw, "/prompt_cache_write_tokens")
                    .max(json_u64(raw, "/cache_creation_input_tokens"));
                let fresh = prompt.saturating_sub(cache_read.saturating_add(cache_write));
                let output = json_u64(raw, "/completion_tokens");
                (fresh, output, cache_read, cache_write)
            } else if let Some(usage) = provider_data.get("usage").filter(|v| v.is_object()) {
                let prompt = json_u64(usage, "/inputTokens");
                let cache_read = usage
                    .get("inputTokensDetails")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|detail| json_u64(detail, "/cached_tokens"))
                    .sum::<u64>();
                let fresh = prompt.saturating_sub(cache_read);
                let output = json_u64(usage, "/outputTokens");
                (fresh, output, cache_read, 0)
            } else {
                continue;
            };

        if fresh_input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
            continue;
        }

        let model = ["requestModelId", "model"]
            .iter()
            .find_map(|key| provider_data.get(*key).and_then(Value::as_str))
            .map(|m| strip_custom_prefix(m.trim()))
            .filter(|m| !m.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let session_id = parent_session
            .or_else(|| record.get("sessionId").and_then(Value::as_str))
            .unwrap_or("unknown")
            .to_string();
        let rec_id = record
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("line-{idx}"));
        let timestamp_sec = parse_timestamp_secs(record.get("timestamp")).unwrap_or(fallback_ts);
        let (cost_usd, cache_savings_usd) = estimate_cost_and_savings(
            &model,
            fresh_input,
            output,
            cache_write,
            cache_read,
            0,
        );
        let total_tokens = fresh_input
            .saturating_add(output)
            .saturating_add(cache_write)
            .saturating_add(cache_read);

        events.push(NormalizedUsageEvent {
            event_id: format!("{platform}:{session_id}:{rec_id}"),
            platform: platform.to_string(),
            account_id: account_id.to_string(),
            account_label: account_label.to_string(),
            source_kind: "local_session".to_string(),
            model,
            timestamp_sec,
            fresh_input_tokens: fresh_input,
            output_tokens: output,
            cache_creation_tokens: cache_write,
            cache_read_tokens: cache_read,
            thinking_tokens: 0,
            total_tokens,
            cost_usd,
            cache_savings_usd,
            latency_ms: 0,
            first_token_ms: None,
            status_code: Some(200),
            success: true,
            session_id,
        });
    }
    events
}

/// ---------------------------------------------------------------------------
/// 4. Grok CLI (`~/.grok/{sessions,archived_sessions}/**/updates.jsonl`)
/// ---------------------------------------------------------------------------

pub fn collect_files_named(dir: &Path, filename: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_named(&path, filename, out, depth + 1);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(filename) {
            out.push(path);
        }
    }
}

pub fn parse_grok_updates_reader<R: BufRead>(
    reader: R,
    session_id: &str,
    account_id: &str,
    account_label: &str,
    fallback_ts: i64,
) -> Vec<NormalizedUsageEvent> {
    let mut events = Vec::new();
    let mut turn_idx = 0usize;

    for line in reader.lines().map_while(Result::ok) {
        if line.len() > 256 * 1024 {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if record.get("method").and_then(Value::as_str) != Some("_x.ai/session/update") {
            continue;
        }
        let Some(update) = record.get("params").and_then(|p| p.get("update")) else {
            continue;
        };
        let kind = update.get("sessionUpdate").and_then(Value::as_str);
        if kind.is_some() && kind != Some("turn_completed") {
            continue;
        }
        let Some(usage) = update.get("usage").filter(|u| u.is_object()) else {
            continue;
        };
        let timestamp_sec = parse_timestamp_secs(record.get("timestamp")).unwrap_or(fallback_ts);
        let prompt_id = update
            .get("prompt_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let turn_key = if prompt_id.is_empty() {
            let key = format!("idx{turn_idx}");
            turn_idx += 1;
            key
        } else {
            turn_idx += 1;
            prompt_id.to_string()
        };
        let event_cost_partial = usage
            .get("costIsPartial")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut per_model: Vec<(String, &Value)> = usage
            .get("modelUsage")
            .and_then(Value::as_object)
            .map(|map| map.iter().map(|(k, v)| (k.clone(), v)).collect())
            .unwrap_or_default();
        if per_model.is_empty() {
            per_model.push(("grok".to_string(), usage));
        }
        per_model.sort_by(|a, b| a.0.cmp(&b.0));

        for (model, counters) in per_model {
            let get = |k: &str| counters.get(k).and_then(Value::as_u64).unwrap_or(0);
            let total_input = get("inputTokens");
            let output = get("outputTokens");
            let cache_read = get("cachedReadTokens");
            let fresh_input = total_input.saturating_sub(cache_read);
            if fresh_input == 0 && output == 0 && cache_read == 0 {
                continue;
            }
            let api_ms = get("apiDurationMs");
            let cost_ticks = get("costUsdTicks");
            let is_partial = event_cost_partial
                || counters
                    .get("costIsPartial")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let (est_cost, cache_savings_usd) =
                estimate_cost_and_savings(&model, fresh_input, output, 0, cache_read, 0);
            let cost_usd = if cost_ticks > 0 && !is_partial {
                cost_ticks as f64 / 10_000_000_000.0
            } else if est_cost > 0.0 {
                est_cost
            } else {
                cost_ticks as f64 / 10_000_000_000.0
            };
            let total_tokens = fresh_input
                .saturating_add(output)
                .saturating_add(cache_read);

            events.push(NormalizedUsageEvent {
                event_id: format!("grok:{session_id}:{turn_key}:{model}"),
                platform: "grok".to_string(),
                account_id: account_id.to_string(),
                account_label: account_label.to_string(),
                source_kind: "local_session".to_string(),
                model,
                timestamp_sec,
                fresh_input_tokens: fresh_input,
                output_tokens: output,
                cache_creation_tokens: 0,
                cache_read_tokens: cache_read,
                thinking_tokens: 0,
                total_tokens,
                cost_usd,
                cache_savings_usd,
                latency_ms: api_ms,
                first_token_ms: None,
                status_code: Some(200),
                success: true,
                session_id: session_id.to_string(),
            });
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn cache_hit_rate_matches_cc_switch_formula() {
        assert_eq!(compute_cache_hit_rate(0, 0, 0), 0.0);
        // 900 cached out of (50 fresh + 50 write + 900 read) = 90%
        let rate = compute_cache_hit_rate(50, 50, 900);
        assert!((rate - 0.90).abs() < 1e-9);
        assert!((compute_cache_hit_rate(0, 0, 1000) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn claude_jsonl_dedupes_by_message_id_and_preserves_cache_fields() {
        let jsonl = concat!(
            r#"{"type":"system","sessionId":"sess-1","timestamp":"2026-11-20T10:00:00Z"}"#, "\n",
            r#"{"type":"assistant","timestamp":"2026-11-20T10:00:02Z","message":{"id":"msg_1","model":"claude-sonnet-4-5-20250929","stop_reason":null,"usage":{"input_tokens":120,"output_tokens":10,"cache_creation_input_tokens":500,"cache_read_input_tokens":4000}}}"#, "\n",
            r#"{"type":"assistant","timestamp":"2026-11-20T10:00:05Z","message":{"id":"msg_1","model":"claude-sonnet-4-5-20250929","stop_reason":"end_turn","usage":{"input_tokens":120,"output_tokens":260,"cache_creation_input_tokens":500,"cache_read_input_tokens":4000}}}"#, "\n",
            r#"{"type":"assistant","timestamp":"2026-11-20T10:01:00Z","message":{"id":"msg_2","model":"<synthetic>","stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":5}}}"#, "\n"
        );
        let events = parse_claude_jsonl_reader(
            Cursor::new(jsonl),
            "fallback",
            "acc-claude-1",
            "alice@example.com",
            0,
        );
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.event_id, "claude:sess-1:msg_1");
        assert_eq!(e.platform, "claude");
        assert_eq!(e.account_id, "acc-claude-1");
        assert_eq!(e.fresh_input_tokens, 120);
        assert_eq!(e.output_tokens, 260);
        assert_eq!(e.cache_creation_tokens, 500);
        assert_eq!(e.cache_read_tokens, 4000);
        assert_eq!(e.total_tokens, 4880);
        assert!(e.cost_usd > 0.0);
        assert!(e.cache_savings_usd > 0.0);
    }

    #[test]
    fn copilot_events_normalizes_fresh_input_and_cache() {
        let jsonl = concat!(
            r#"{"id":"ev1","type":"session.usage_record","timestamp":"2026-11-21T08:00:00Z","data":{"usage":{"model":"gpt-5.2","inputTokens":10000,"outputTokens":400,"cacheReadTokens":8500,"cacheWriteTokens":200,"duration":2988,"timeToFirstTokenMs":1420.6}}}"#, "\n"
        );
        let events = parse_copilot_events_reader(
            Cursor::new(jsonl),
            "cop-sess-1",
            "gh-acc-1",
            "octocat",
            0,
        );
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.fresh_input_tokens, 1300);
        assert_eq!(e.cache_read_tokens, 8500);
        assert_eq!(e.cache_creation_tokens, 200);
        assert_eq!(e.output_tokens, 400);
        assert_eq!(e.latency_ms, 2988);
        assert_eq!(e.first_token_ms, Some(1421));
        let rate = compute_cache_hit_rate(
            e.fresh_input_tokens,
            e.cache_creation_tokens,
            e.cache_read_tokens,
        );
        assert!((rate - 0.85).abs() < 1e-9);
    }

    #[test]
    fn codebuddy_and_workbuddy_raw_usage_subtracts_cache_from_prompt() {
        let jsonl = r#"{"id":"evt-9","timestamp":1763700000000,"sessionId":"wb-1","providerData":{"requestModelId":"custom-local:deepseek-v3","rawUsage":{"prompt_tokens":5000,"completion_tokens":300,"prompt_cache_hit_tokens":4200,"prompt_cache_write_tokens":100}}}"#;
        let events = parse_codebuddy_style_reader(
            Cursor::new(jsonl),
            "workbuddy",
            None,
            "wb-acc-1",
            "bob@company.com",
            0,
        );
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.model, "deepseek-v3");
        assert_eq!(e.fresh_input_tokens, 700);
        assert_eq!(e.cache_read_tokens, 4200);
        assert_eq!(e.cache_creation_tokens, 100);
        assert_eq!(e.output_tokens, 300);
        assert_eq!(e.timestamp_sec, 1763700000);
    }

    #[test]
    fn grok_turn_completed_extracts_model_usage_and_cost_ticks() {
        let jsonl = r#"{"method":"_x.ai/session/update","timestamp":1763712345,"params":{"update":{"sessionUpdate":"turn_completed","prompt_id":"p-uuid-1","usage":{"modelUsage":{"grok-4.5-build":{"inputTokens":20000,"outputTokens":1000,"cachedReadTokens":16000,"apiDurationMs":3400,"costUsdTicks":188000000}}}}}}"#;
        let events = parse_grok_updates_reader(
            Cursor::new(jsonl),
            "grok-s1",
            "grok-acc-1",
            "xai@user.dev",
            0,
        );
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.model, "grok-4.5-build");
        assert_eq!(e.fresh_input_tokens, 4000);
        assert_eq!(e.cache_read_tokens, 16000);
        assert_eq!(e.output_tokens, 1000);
        assert!((e.cost_usd - 0.0188).abs() < 1e-9);
        let rate = compute_cache_hit_rate(
            e.fresh_input_tokens,
            e.cache_creation_tokens,
            e.cache_read_tokens,
        );
        assert!((rate - 0.80).abs() < 1e-9);
    }

    #[test]
    fn claude_jsonl_estimates_latency_and_thinking_first_token_time() {
        let jsonl = concat!(
            r#"{"type":"user","uuid":"u1","sessionId":"sess-t","timestamp":"2026-11-20T10:00:00.000Z"}"#, "\n",
            r#"{"type":"attachment","uuid":"att1","parentUuid":"u1","timestamp":"2026-11-20T10:00:01.000Z"}"#, "\n",
            // Thinking-first response: starts after u1 (skips attachment), thinkingDurationMs=2500 ending at 10:00:04.000 -> first_output=10:00:01.500 (TTFT=1500ms), text block ends 10:00:08.000 (latency=8000ms)
            r#"{"type":"assistant","uuid":"a1","parentUuid":"att1","apiBlockIndex":0,"thinkingDurationMs":2500,"timestamp":"2026-11-20T10:00:04.000Z","message":{"id":"msg_think","model":"claude-sonnet-4-5","content":[{"type":"thinking","thinking":"..."}],"stop_reason":null,"usage":{"input_tokens":100,"output_tokens":50,"cache_read_input_tokens":1000}}}"#, "\n",
            r#"{"type":"assistant","uuid":"a2","parentUuid":"a1","apiBlockIndex":1,"timestamp":"2026-11-20T10:00:08.000Z","message":{"id":"msg_think","model":"claude-sonnet-4-5","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn","usage":{"input_tokens":100,"output_tokens":320,"cache_read_input_tokens":1000}}}"#, "\n",
            // Text-first response with newer api-request retry timestamp -> latency from api-request, no TTFT
            r#"{"type":"api-request","id":"req_retry","timestamp":"2026-11-20T10:01:00.000Z"}"#, "\n",
            r#"{"type":"assistant","uuid":"a3","parentUuid":"a2","requestRef":"req_retry","apiBlockIndex":0,"timestamp":"2026-11-20T10:01:05.000Z","message":{"id":"msg_text","model":"claude-sonnet-4-5","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":80,"output_tokens":260}}}"#, "\n"
        );
        let mut events = parse_claude_jsonl_reader(
            Cursor::new(jsonl),
            "fallback",
            "acc-claude-1",
            "alice@example.com",
            0,
        );
        events.sort_by(|a, b| a.event_id.cmp(&b.event_id));
        assert_eq!(events.len(), 2);
        let text_ev = events.iter().find(|e| e.event_id.ends_with("msg_text")).unwrap();
        let think_ev = events.iter().find(|e| e.event_id.ends_with("msg_think")).unwrap();
        assert_eq!(think_ev.latency_ms, 8_000);
        assert_eq!(think_ev.first_token_ms, Some(1_500));
        assert_eq!(text_ev.latency_ms, 5_000);
        assert_eq!(text_ev.first_token_ms, None);
    }
}
