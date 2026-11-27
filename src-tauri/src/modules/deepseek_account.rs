//! Multi-account storage, switching, refreshing, and import/export for DeepSeek accounts.
//!
//! Supports unlimited DeepSeek accounts across BOTH authentication modes:
//! - Official DeepSeek OAuth accounts (`x-dsh-auth-token`), with seamless live switching written
//!   to `$DSH_HOME/.credentials.yaml` (`records["deepseek-account-platform/default"]`).
//! - Official/compatible DeepSeek API Key accounts (`sk-...`), with real-time `/user/balance`
//!   and `/models` tracking.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::models::deepseek::{
    DeepSeekAccount, DeepSeekAccountIndex, DeepSeekAccountPayload, DEEPSEEK_AUTH_MODE_API_KEY,
    DEEPSEEK_AUTH_MODE_OAUTH, DEEPSEEK_DEFAULT_API_BASE, DEEPSEEK_PLATFORM_ORIGIN,
};
use crate::modules::{account, deepseek_dsh_config, deepseek_oauth, logger, provider_current_state};

const ACCOUNTS_INDEX_FILE: &str = "deepseek_accounts.json";
const ACCOUNTS_DIR: &str = "deepseek_accounts";

lazy_static::lazy_static! {
    static ref DEEPSEEK_ACCOUNT_LOCK: Mutex<()> = Mutex::new(());
}

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

fn get_data_dir() -> Result<PathBuf, String> {
    account::get_data_dir()
}

fn get_accounts_dir() -> Result<PathBuf, String> {
    let dir = get_data_dir()?.join(ACCOUNTS_DIR);
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| format!("创建 DeepSeek 账号目录失败: {e}"))?;
    }
    Ok(dir)
}

fn get_accounts_index_path() -> Result<PathBuf, String> {
    Ok(get_data_dir()?.join(ACCOUNTS_INDEX_FILE))
}

pub fn accounts_index_path_string() -> Result<String, String> {
    Ok(
        crate::modules::provider_account_index::storage_path::<DeepSeekAccountIndex>(
            &get_accounts_index_path()?,
        )?
        .to_string_lossy()
        .into_owned(),
    )
}

fn normalize_account_id(account_id: &str) -> Result<String, String> {
    let trimmed = account_id.trim();
    if trimmed.is_empty() {
        return Err("账号 ID 不能为空".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err("账号 ID 非法，包含路径字符".to_string());
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
    {
        return Err("账号 ID 非法，仅允许字母/数字/._-".to_string());
    }
    Ok(trimmed.to_string())
}

fn resolve_account_file_path(account_id: &str) -> Result<PathBuf, String> {
    let normalized = normalize_account_id(account_id)?;
    Ok(get_accounts_dir()?.join(format!("{normalized}.json")))
}

fn stable_hash_prefix(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

fn compute_account_id(payload: &DeepSeekAccountPayload) -> String {
    if let Some(explicit) = payload.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if normalize_account_id(explicit).is_ok() {
            return explicit.to_string();
        }
    }
    if payload
        .auth_mode
        .eq_ignore_ascii_case(DEEPSEEK_AUTH_MODE_API_KEY)
    {
        let base = deepseek_oauth::normalize_api_base_url(payload.api_base_url.as_deref());
        let seed = format!("api_key|{}|{}", base, payload.access_token.trim());
        format!("deepseek_key_{}", stable_hash_prefix(&seed))
    } else if let Some(uid) = payload.uid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        format!("deepseek_oauth_{}", stable_hash_prefix(uid))
    } else {
        format!(
            "deepseek_oauth_{}",
            stable_hash_prefix(payload.access_token.trim())
        )
    }
}

pub fn load_account(account_id: &str) -> Option<DeepSeekAccount> {
    let path = resolve_account_file_path(account_id).ok()?;
    if !path.exists() {
        return None;
    }
    let content = fs::read_to_string(&path).ok()?;
    match crate::modules::secure_account_storage::deserialize_account_file::<DeepSeekAccount>(
        &path, &content,
    ) {
        Ok((account, needs_rotation)) => {
            if needs_rotation {
                let account_for_rewrite = account.clone();
                crate::modules::deferred_account_rewrite::schedule_account_rewrite_if_unchanged(
                    "deepseek",
                    account_for_rewrite.id.clone(),
                    path.clone(),
                    content.as_bytes(),
                    move || {
                        crate::modules::secure_account_storage::serialize_account_file(
                            "deepseek",
                            &account_for_rewrite,
                        )
                    },
                );
            }
            Some(account)
        }
        Err(_) => None,
    }
}

fn save_account_file(account: &DeepSeekAccount) -> Result<(), String> {
    let path = resolve_account_file_path(&account.id)?;
    crate::modules::secure_account_storage::write_account_preserving_switch_time(
        &path, "deepseek", account,
    )
    .map_err(|e| format!("保存 DeepSeek 账号失败: {e}"))
}

fn delete_account_file(account_id: &str) -> Result<(), String> {
    let path = resolve_account_file_path(account_id)?;
    if path.exists() {
        crate::modules::atomic_write::remove_file_locked(&path)
            .map_err(|e| format!("删除 DeepSeek 账号文件失败: {e}"))?;
    }
    Ok(())
}

fn load_account_index_checked() -> Result<DeepSeekAccountIndex, String> {
    crate::modules::provider_account_index::checked(
        &get_accounts_index_path()?,
        crate::modules::provider_index_maintenance::schedule,
        repair_account_index_from_details,
        |index| index.accounts.is_empty(),
    )
}

fn load_account_index() -> DeepSeekAccountIndex {
    load_account_index_checked().unwrap_or_else(|error| {
        logger::log_warn(&format!("[DeepSeek Account] {error}"));
        DeepSeekAccountIndex::new()
    })
}

fn save_account_index(index: &DeepSeekAccountIndex) -> Result<(), String> {
    crate::modules::provider_account_index::save(&get_accounts_index_path()?, index)
}

fn repair_account_index_from_details(reason: &str) -> Option<DeepSeekAccountIndex> {
    let accounts_dir = get_accounts_dir().ok()?;
    let mut accounts = crate::modules::account_index_repair::load_accounts_from_details(
        &accounts_dir,
        |account_id| load_account(account_id),
    )
    .ok()?;
    if accounts.is_empty() {
        return None;
    }
    crate::modules::account_index_repair::sort_accounts_by_recency(
        &mut accounts,
        |a| a.last_used,
        |a| a.created_at,
        |a| a.id.as_str(),
    );
    let mut index = DeepSeekAccountIndex::new();
    index.accounts = accounts.iter().map(DeepSeekAccount::summary).collect();
    if let Err(err) = save_account_index(&index) {
        logger::log_warn(&format!(
            "[DeepSeek Account] 保存恢复索引失败: reason={reason}, error={err}"
        ));
        return None;
    }
    Some(index)
}

fn refresh_summary(index: &mut DeepSeekAccountIndex, account: &DeepSeekAccount) {
    if let Some(item) = index.accounts.iter_mut().find(|a| a.id == account.id) {
        *item = account.summary();
        return;
    }
    index.accounts.push(account.summary());
}

pub fn list_accounts() -> Vec<DeepSeekAccount> {
    list_accounts_checked().unwrap_or_default()
}

pub fn list_accounts_checked() -> Result<Vec<DeepSeekAccount>, String> {
    let index = load_account_index_checked()?;
    let mut accounts = Vec::with_capacity(index.accounts.len());
    let mut seen = HashSet::new();
    for summary in &index.accounts {
        if !seen.insert(summary.id.clone()) {
            continue;
        }
        if let Some(acc) = load_account(&summary.id) {
            accounts.push(acc);
        }
    }
    Ok(accounts)
}

pub fn resolve_current_account_id(accounts: &[DeepSeekAccount]) -> Option<String> {
    let existing = provider_current_state::resolve_existing_current_account_id(
        "deepseek",
        accounts.iter().map(|a| a.id.as_str()),
    );
    if existing.is_some() {
        return existing;
    }
    // Fall back to matching the live `$DSH_HOME/.credentials.yaml` grant if present.
    if let Ok(Some((live_token, _))) = deepseek_dsh_config::read_dsh_account_grant() {
        if let Some(matched) = accounts
            .iter()
            .find(|a| a.is_oauth() && a.access_token.trim() == live_token.trim())
        {
            let _ = provider_current_state::set_current_account_id("deepseek", Some(&matched.id));
            return Some(matched.id.clone());
        }
    }
    None
}

fn find_matching_existing<'a>(
    accounts: &'a [DeepSeekAccount],
    payload: &DeepSeekAccountPayload,
    computed_id: &str,
) -> Option<&'a DeepSeekAccount> {
    if let Some(found) = accounts.iter().find(|a| a.id == computed_id) {
        return Some(found);
    }
    if payload.auth_mode == DEEPSEEK_AUTH_MODE_API_KEY {
        let base = deepseek_oauth::normalize_api_base_url(payload.api_base_url.as_deref());
        return accounts.iter().find(|a| {
            a.auth_mode == payload.auth_mode
                && a.access_token.trim() == payload.access_token.trim()
                && deepseek_oauth::normalize_api_base_url(a.api_base_url.as_deref()) == base
        });
    }
    if let Some(uid) = payload.uid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = accounts
            .iter()
            .find(|a| a.auth_mode == payload.auth_mode && a.uid.as_deref() == Some(uid))
        {
            return Some(found);
        }
    }
    accounts.iter().find(|a| {
        a.auth_mode == payload.auth_mode && a.access_token.trim() == payload.access_token.trim()
    })
}

pub fn upsert_account(payload: DeepSeekAccountPayload) -> Result<DeepSeekAccount, String> {
    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;

    let mut index = load_account_index();
    let existing_list: Vec<DeepSeekAccount> = index
        .accounts
        .iter()
        .filter_map(|s| load_account(&s.id))
        .collect();

    let computed_id = compute_account_id(&payload);
    let now = now_ts();
    let existing = find_matching_existing(&existing_list, &payload, &computed_id).cloned();

    let account = if let Some(mut prev) = existing {
        prev.email = payload.email;
        if payload.uid.is_some() {
            prev.uid = payload.uid;
        }
        if payload.nickname.is_some() {
            prev.nickname = payload.nickname;
        }
        if payload.contact.is_some() {
            prev.contact = payload.contact;
        }
        if payload.avatar_url.is_some() {
            prev.avatar_url = payload.avatar_url;
        }
        prev.auth_mode = payload.auth_mode;
        prev.access_token = payload.access_token;
        if payload.issuer.is_some() {
            prev.issuer = payload.issuer;
        }
        if payload.api_base_url.is_some() {
            prev.api_base_url = payload.api_base_url;
        }
        prev.wallets = payload.wallets;
        prev.bonus_wallets = payload.bonus_wallets;
        prev.topped_up_wallets = payload.topped_up_wallets;
        prev.is_available = payload.is_available;
        if !payload.models.is_empty() {
            prev.models = payload.models;
        }
        if let Some(note) = payload.note.filter(|n| !n.trim().is_empty()) {
            prev.note = Some(note);
        }
        prev.status = payload.status;
        prev.status_reason = payload.status_reason;
        if payload.usage_url.is_some() {
            prev.usage_url = payload.usage_url;
        }
        if payload.top_up_url.is_some() {
            prev.top_up_url = payload.top_up_url;
        }
        prev.quota_query_last_error = payload.quota_query_last_error;
        prev.quota_query_last_error_at = payload.quota_query_last_error_at;
        prev.usage_updated_at = payload.usage_updated_at.or(Some(now));
        prev.last_used = now;
        prev
    } else {
        DeepSeekAccount {
            id: computed_id,
            email: payload.email,
            uid: payload.uid,
            nickname: payload.nickname,
            contact: payload.contact,
            avatar_url: payload.avatar_url,
            auth_mode: payload.auth_mode,
            access_token: payload.access_token,
            issuer: payload.issuer,
            api_base_url: payload.api_base_url,
            wallets: payload.wallets,
            bonus_wallets: payload.bonus_wallets,
            topped_up_wallets: payload.topped_up_wallets,
            is_available: payload.is_available,
            models: payload.models,
            note: payload.note.filter(|n| !n.trim().is_empty()),
            tags: None,
            status: payload.status,
            status_reason: payload.status_reason,
            usage_url: payload.usage_url,
            top_up_url: payload.top_up_url,
            quota_query_last_error: payload.quota_query_last_error,
            quota_query_last_error_at: payload.quota_query_last_error_at,
            usage_updated_at: payload.usage_updated_at.or(Some(now)),
            created_at: now,
            last_used: now,
            last_switched_at: None,
        }
    };

    save_account_file(&account)?;
    refresh_summary(&mut index, &account);
    save_account_index(&index)?;
    Ok(account)
}

pub fn remove_account(account_id: &str) -> Result<(), String> {
    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;

    let mut index = load_account_index();
    index.accounts.retain(|item| item.id != account_id);
    save_account_index(&index)?;
    delete_account_file(account_id)?;

    if provider_current_state::get_current_account_id("deepseek")
        .ok()
        .flatten()
        .as_deref()
        == Some(account_id)
    {
        let _ = provider_current_state::set_current_account_id("deepseek", None);
    }
    Ok(())
}

pub fn remove_accounts(account_ids: &[String]) -> Result<(), String> {
    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;

    let remove_set: HashSet<&str> = account_ids.iter().map(String::as_str).collect();
    let mut index = load_account_index();
    index
        .accounts
        .retain(|item| !remove_set.contains(item.id.as_str()));
    save_account_index(&index)?;

    for id in account_ids {
        let _ = delete_account_file(id);
    }
    if let Ok(Some(current)) = provider_current_state::get_current_account_id("deepseek") {
        if remove_set.contains(current.as_str()) {
            let _ = provider_current_state::set_current_account_id("deepseek", None);
        }
    }
    Ok(())
}

pub fn update_account_tags(account_id: &str, tags: Vec<String>) -> Result<DeepSeekAccount, String> {
    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;

    let mut account =
        load_account(account_id).ok_or_else(|| format!("DeepSeek 账号不存在: {account_id}"))?;
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();
    for raw in tags {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen.insert(lower) {
            normalized.push(trimmed.to_string());
        }
    }
    account.tags = if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    };
    save_account_file(&account)?;
    let mut index = load_account_index();
    refresh_summary(&mut index, &account);
    save_account_index(&index)?;
    Ok(account)
}

pub fn update_account_note(account_id: &str, note: String) -> Result<DeepSeekAccount, String> {
    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;

    let mut account =
        load_account(account_id).ok_or_else(|| format!("DeepSeek 账号不存在: {account_id}"))?;
    let trimmed = note.trim().to_string();
    account.note = (!trimmed.is_empty()).then_some(trimmed);
    save_account_file(&account)?;
    Ok(account)
}

/// Switch active DeepSeek account.
/// - For OAuth accounts: atomically writes `deepseek-account-platform/default` into
///   `$DSH_HOME/.credentials.yaml` so DeepSeek Harness Web & Desktop immediately switch accounts.
/// - For API Key accounts: sets active account in Cockpit Tools without clobbering DSH OAuth.
pub fn switch_account(account_id: &str) -> Result<DeepSeekAccount, String> {
    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;

    let mut account =
        load_account(account_id).ok_or_else(|| format!("DeepSeek 账号不存在: {account_id}"))?;

    if account.is_oauth() {
        let issuer = account
            .issuer
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEEPSEEK_PLATFORM_ORIGIN);
        let written_path =
            deepseek_dsh_config::write_dsh_account_grant(&account.access_token, issuer)?;
        logger::log_info(&format!(
            "[DeepSeek Switch] 已将 OAuth 账号 {} 写入 {}",
            account.email,
            written_path.display()
        ));
    } else {
        logger::log_info(&format!(
            "[DeepSeek Switch] 已将 API Key 账号 {} 设为当前活跃账号",
            account.email
        ));
    }

    let now = now_ts();
    account.last_switched_at = Some(now);
    account.last_used = now;
    save_account_file(&account)?;
    let mut index = load_account_index();
    refresh_summary(&mut index, &account);
    save_account_index(&index)?;
    provider_current_state::set_current_account_id("deepseek", Some(&account.id))?;
    Ok(account)
}

pub async fn refresh_account(account_id: &str) -> Result<DeepSeekAccount, String> {
    let mut account =
        load_account(account_id).ok_or_else(|| format!("DeepSeek 账号不存在: {account_id}"))?;
    let now = now_ts();

    if account.is_api_key() {
        let base_url = account
            .api_base_url
            .as_deref()
            .unwrap_or(DEEPSEEK_DEFAULT_API_BASE);
        match deepseek_oauth::fetch_api_key_balance_and_models(&account.access_token, base_url).await
        {
            Ok(snapshot) => {
                if !snapshot.is_valid {
                    account.status = Some("expired".to_string());
                    account.status_reason = snapshot.error.clone();
                    account.quota_query_last_error = snapshot.error;
                    account.quota_query_last_error_at = Some(now);
                    account.is_available = Some(false);
                } else {
                    account.wallets = snapshot.wallets;
                    account.bonus_wallets = snapshot.bonus_wallets;
                    account.topped_up_wallets = snapshot.topped_up_wallets;
                    account.is_available = snapshot.is_available;
                    if !snapshot.models.is_empty() {
                        account.models = snapshot.models;
                    }
                    account.quota_query_last_error = snapshot.error.clone();
                    account.quota_query_last_error_at = snapshot.error.as_ref().map(|_| now);
                    account.status = if snapshot.error.is_some() {
                        Some("error".to_string())
                    } else if snapshot.is_available == Some(false) {
                        Some("insufficient".to_string())
                    } else {
                        Some("normal".to_string())
                    };
                    account.status_reason = snapshot.error;
                    account.usage_updated_at = Some(now);
                }
            }
            Err(err) => {
                account.quota_query_last_error = Some(err.clone());
                account.quota_query_last_error_at = Some(now);
                account.status = Some("error".to_string());
                account.status_reason = Some(err);
            }
        }
    } else {
        let issuer = account
            .issuer
            .as_deref()
            .unwrap_or(DEEPSEEK_PLATFORM_ORIGIN);
        match deepseek_oauth::fetch_oauth_snapshot(&account.access_token, issuer).await {
            Ok(snapshot) => {
                if snapshot.expired {
                    account.status = Some("expired".to_string());
                    account.status_reason =
                        Some("DeepSeek 账号登录已过期，请重新授权".to_string());
                    account.quota_query_last_error = account.status_reason.clone();
                    account.quota_query_last_error_at = Some(now);
                    account.is_available = Some(false);
                } else {
                    if let Some(profile) = snapshot.profile {
                        if profile.id.is_some() {
                            account.uid = profile.id;
                        }
                        if profile.name.is_some() {
                            account.nickname = profile.name;
                        }
                        if profile.contact.is_some() {
                            account.contact = profile.contact;
                        }
                        if profile.avatar_url.is_some() {
                            account.avatar_url = profile.avatar_url;
                        }
                        if let Some(best) = account
                            .contact
                            .clone()
                            .or_else(|| account.nickname.clone())
                        {
                            account.email = best;
                        }
                    }
                    account.wallets = snapshot.wallets;
                    account.bonus_wallets = snapshot.bonus_wallets;
                    let available = if account.wallets.is_empty() && account.bonus_wallets.is_empty()
                    {
                        None
                    } else {
                        Some(
                            deepseek_oauth::has_positive_wallet(&account.wallets)
                                || deepseek_oauth::has_positive_wallet(&account.bonus_wallets),
                        )
                    };
                    account.is_available = available;
                    account.quota_query_last_error = snapshot.error.clone();
                    account.quota_query_last_error_at = snapshot.error.as_ref().map(|_| now);
                    account.status = if snapshot.error.is_some() {
                        Some("error".to_string())
                    } else if available == Some(false) {
                        Some("insufficient".to_string())
                    } else {
                        Some("normal".to_string())
                    };
                    account.status_reason = snapshot.error;
                    account.usage_updated_at = Some(now);
                }
            }
            Err(err) => {
                account.quota_query_last_error = Some(err.clone());
                account.quota_query_last_error_at = Some(now);
                account.status = Some("error".to_string());
                account.status_reason = Some(err);
            }
        }
    }

    let _guard = DEEPSEEK_ACCOUNT_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 账号锁失败".to_string())?;
    save_account_file(&account)?;
    let mut index = load_account_index();
    refresh_summary(&mut index, &account);
    save_account_index(&index)?;
    Ok(account)
}

pub async fn refresh_all_accounts() -> Result<Vec<(String, Result<DeepSeekAccount, String>)>, String> {
    let accounts = list_accounts_checked()?;
    let mut results = Vec::with_capacity(accounts.len());
    for account in accounts {
        let id = account.id.clone();
        let res = refresh_account(&id).await;
        results.push((id, res));
    }
    Ok(results)
}

/// Import the currently logged-in DeepSeek Harness account from `$DSH_HOME/.credentials.yaml`.
pub async fn import_from_local() -> Result<Vec<DeepSeekAccount>, String> {
    let grant = tokio::task::spawn_blocking(deepseek_dsh_config::read_dsh_account_grant)
        .await
        .map_err(|e| format!("读取本机 DeepSeek 凭据后台任务失败: {e}"))??;

    let Some((token, issuer)) = grant else {
        return Err(
            "未在 $DSH_HOME/.credentials.yaml (~/.dsh/.credentials.yaml) 中发现已登录的 DeepSeek 账号"
                .to_string(),
        );
    };

    let snapshot = deepseek_oauth::fetch_oauth_snapshot(&token, &issuer).await?;
    let payload = deepseek_oauth::build_oauth_payload(token, issuer, snapshot, None, None)?;
    let account = upsert_account(payload)?;
    let _ = provider_current_state::set_current_account_id("deepseek", Some(&account.id));
    Ok(vec![account])
}

pub fn export_accounts(account_ids: &[String]) -> Result<String, String> {
    let accounts = if account_ids.is_empty() {
        list_accounts_checked()?
    } else {
        account_ids
            .iter()
            .filter_map(|id| load_account(id))
            .collect()
    };
    serde_json::to_string_pretty(&accounts)
        .map_err(|e| format!("序列化 DeepSeek 账号导出数据失败: {e}"))
}

fn parse_import_json_entries(json_content: &str) -> Result<Vec<DeepSeekAccountPayload>, String> {
    let parsed: Value = serde_json::from_str(json_content.trim())
        .map_err(|e| format!("解析 DeepSeek JSON 失败: {e}"))?;

    let items: Vec<&Value> = match &parsed {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(map) => {
            if let Some(arr) = map.get("accounts").and_then(Value::as_array) {
                arr.iter().collect()
            } else {
                vec![&parsed]
            }
        }
        _ => return Err("JSON 必须是对象或数组".to_string()),
    };

    let mut payloads = Vec::new();
    for item in items {
        if let Ok(full) = serde_json::from_value::<DeepSeekAccount>(item.clone()) {
            if !full.access_token.trim().is_empty() {
                payloads.push(DeepSeekAccountPayload {
                    id: Some(full.id),
                    email: full.email,
                    uid: full.uid,
                    nickname: full.nickname,
                    contact: full.contact,
                    avatar_url: full.avatar_url,
                    auth_mode: full.auth_mode,
                    access_token: full.access_token,
                    issuer: full.issuer,
                    api_base_url: full.api_base_url,
                    wallets: full.wallets,
                    bonus_wallets: full.bonus_wallets,
                    topped_up_wallets: full.topped_up_wallets,
                    is_available: full.is_available,
                    models: full.models,
                    note: full.note,
                    status: full.status,
                    status_reason: full.status_reason,
                    usage_url: full.usage_url,
                    top_up_url: full.top_up_url,
                    quota_query_last_error: full.quota_query_last_error,
                    quota_query_last_error_at: full.quota_query_last_error_at,
                    usage_updated_at: full.usage_updated_at,
                });
                continue;
            }
        }

        let Some(obj) = item.as_object() else {
            continue;
        };
        let token = obj
            .get("access_token")
            .or_else(|| obj.get("api_key"))
            .or_else(|| obj.get("apiKey"))
            .or_else(|| obj.get("token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(token) = token else {
            continue;
        };

        let explicit_mode = obj
            .get("auth_mode")
            .or_else(|| obj.get("authMode"))
            .and_then(Value::as_str)
            .map(str::trim);
        let auth_mode = match explicit_mode {
            Some(m) if m.eq_ignore_ascii_case("api_key") || m.eq_ignore_ascii_case("apikey") => {
                DEEPSEEK_AUTH_MODE_API_KEY
            }
            Some(m) if m.eq_ignore_ascii_case("oauth") || m.eq_ignore_ascii_case("dsh") => {
                DEEPSEEK_AUTH_MODE_OAUTH
            }
            _ if token.starts_with("sk-") => DEEPSEEK_AUTH_MODE_API_KEY,
            _ => DEEPSEEK_AUTH_MODE_OAUTH,
        };

        let email = obj
            .get("email")
            .or_else(|| obj.get("name"))
            .or_else(|| obj.get("label"))
            .or_else(|| obj.get("nickname"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if auth_mode == DEEPSEEK_AUTH_MODE_API_KEY {
                    format!("DeepSeek API ({})", deepseek_oauth::preview_token(token))
                } else {
                    format!("DeepSeek OAuth ({})", deepseek_oauth::preview_token(token))
                }
            });

        let api_base_url = obj
            .get("api_base_url")
            .or_else(|| obj.get("apiBaseUrl"))
            .or_else(|| obj.get("base_url"))
            .or_else(|| obj.get("baseUrl"))
            .and_then(Value::as_str)
            .map(|u| deepseek_oauth::normalize_api_base_url(Some(u)))
            .or_else(|| {
                (auth_mode == DEEPSEEK_AUTH_MODE_API_KEY)
                    .then(|| DEEPSEEK_DEFAULT_API_BASE.to_string())
            });

        let note = obj
            .get("note")
            .or_else(|| obj.get("notes"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        payloads.push(DeepSeekAccountPayload {
            id: None,
            email,
            uid: obj.get("uid").and_then(Value::as_str).map(str::to_string),
            nickname: obj.get("nickname").and_then(Value::as_str).map(str::to_string),
            contact: obj.get("contact").and_then(Value::as_str).map(str::to_string),
            avatar_url: obj.get("avatar_url").and_then(Value::as_str).map(str::to_string),
            auth_mode: auth_mode.to_string(),
            access_token: token.to_string(),
            issuer: (auth_mode == DEEPSEEK_AUTH_MODE_OAUTH)
                .then(|| DEEPSEEK_PLATFORM_ORIGIN.to_string()),
            api_base_url,
            wallets: Vec::new(),
            bonus_wallets: Vec::new(),
            topped_up_wallets: Vec::new(),
            is_available: None,
            models: Vec::new(),
            note,
            status: Some("normal".to_string()),
            status_reason: None,
            usage_url: Some(format!("{DEEPSEEK_PLATFORM_ORIGIN}/usage")),
            top_up_url: Some(format!("{DEEPSEEK_PLATFORM_ORIGIN}/top_up")),
            quota_query_last_error: None,
            quota_query_last_error_at: None,
            usage_updated_at: None,
        });
    }

    if payloads.is_empty() {
        return Err("未在 JSON 中找到有效的 DeepSeek 账号记录（需包含 access_token / api_key / token）".to_string());
    }

    Ok(payloads)
}

pub fn import_from_json(json_content: &str) -> Result<Vec<DeepSeekAccount>, String> {
    let payloads = parse_import_json_entries(json_content)?;
    let mut imported = Vec::with_capacity(payloads.len());
    for payload in payloads {
        imported.push(upsert_account(payload)?);
    }
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_identity_is_scoped_to_endpoint_including_case_sensitive_paths() {
        let mut payload = parse_import_json_entries(r#"{"api_key":"sk-test","api_base_url":"https://proxy.example/TeamA"}"#)
            .unwrap().remove(0);
        // Set explicitly so this test isolates matching from import aliases.
        payload.api_base_url = Some("https://proxy.example/TeamA".into());
        let first_id = compute_account_id(&payload);
        let account: DeepSeekAccount = serde_json::from_value(serde_json::json!({
            "id": first_id, "email": "A", "auth_mode": "api_key",
            "access_token": "sk-test", "api_base_url": "https://proxy.example/TeamA",
            "created_at": 1, "last_used": 1
        })).unwrap();
        let accounts = vec![account];
        assert!(find_matching_existing(&accounts, &payload, &compute_account_id(&payload)).is_some());
        payload.api_base_url = Some("https://proxy.example/teama".into());
        assert_ne!(first_id, compute_account_id(&payload));
        assert!(find_matching_existing(&accounts, &payload, &compute_account_id(&payload)).is_none());
        payload.api_base_url = Some("https://other.example".into());
        assert!(find_matching_existing(&accounts, &payload, &compute_account_id(&payload)).is_none());
    }

    #[test]
    fn import_json_parses_mixed_api_key_and_oauth_accounts() {
        let raw = r#"[
            {"email": "Work Key", "api_key": "sk-deepseek-test-1234567890", "note": "prod"},
            {"name": "Personal OAuth", "token": "dsh_grant_token_abcdef", "auth_mode": "oauth"}
        ]"#;
        let parsed = parse_import_json_entries(raw).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].auth_mode, DEEPSEEK_AUTH_MODE_API_KEY);
        assert_eq!(parsed[0].email, "Work Key");
        assert_eq!(parsed[0].note.as_deref(), Some("prod"));
        assert_eq!(
            parsed[0].api_base_url.as_deref(),
            Some(DEEPSEEK_DEFAULT_API_BASE)
        );
        assert_eq!(parsed[1].auth_mode, DEEPSEEK_AUTH_MODE_OAUTH);
        assert_eq!(parsed[1].email, "Personal OAuth");
        assert_eq!(
            parsed[1].issuer.as_deref(),
            Some(DEEPSEEK_PLATFORM_ORIGIN)
        );
    }
}
