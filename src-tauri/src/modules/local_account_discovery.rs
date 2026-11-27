//! 共享的本机多账号来源发现与解析模块（纯只读）。
//!
//! 统一封装对第三方单机客户端 / 账号管理工具及本机多实例存储目录的发现与只读解析：
//! - Antigravity Tools / Antigravity-Manager（含 `ABV_DATA_DIR`、`~/.antigravity_tools_location`、
//!   `<config>/antigravity-tools/data_dir.txt`、`~/.antigravity_tools`、`~/.antigravity-agent`）
//! - CC Switch（`~/.cc-switch/` 下的 `agy_accounts.json`、`codex_oauth_auth.json`、`copilot_auth.json`、
//!   `xai_oauth_auth.json`、`codebuddy_accounts.json`、`workbuddy_accounts.json`、
//!   `claude_accounts.json` + `claude-accounts/*/config/`、`cc-switch.db`）
//! - Kiro Account Manager（`kiro-accounts.json` electron-store AES-256-CBC + PBKDF2-SHA512 只读解密）
//! - Kirox（`<config>/kirox/accounts.json`）
//! - GitHub Copilot CLI（`hosts.json` / `apps.json`）
//! - CodeBuddy CLI 原生凭据文件（`CodeBuddyExtension/Data/Public/auth/Tencent-Cloud.coding-copilot.info`）
//! - Qoder / QoderCN 候选目录

use aes::Aes256;
use base64::{engine::general_purpose, Engine as _};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use pbkdf2::pbkdf2_hmac;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::Sha512;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Aes256CbcDec = cbc::Decryptor<Aes256>;

const KIRO_ACCOUNT_MANAGER_ENCRYPTION_KEY: &str = "kiro-account-manager-secret-key";

/// 规范化路径字符串：去引号 / BOM / Windows `\\?\` 前缀并展开 `~`。
pub fn normalize_user_path(raw: &str) -> PathBuf {
    let trimmed = raw
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'' || ch == '\u{feff}');
    let stripped = if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("//?/UNC/") {
        format!("//{}", rest)
    } else if let Some(rest) = trimmed.strip_prefix("//?/") {
        rest.to_string()
    } else {
        trimmed.to_string()
    };

    if stripped == "~" || stripped.starts_with("~/") || stripped.starts_with("~\\") {
        if let Some(home) = dirs::home_dir() {
            let rest = stripped
                .trim_start_matches('~')
                .trim_start_matches(['/', '\\']);
            return if rest.is_empty() {
                home
            } else {
                home.join(rest)
            };
        }
    }

    PathBuf::from(stripped)
}

pub fn path_dedup_key(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let normalized = normalize_user_path(&canonical.to_string_lossy());
    let mut key = normalized.to_string_lossy().replace('\\', "/");
    while key.len() > 1 && key.ends_with('/') {
        key.pop();
    }
    #[cfg(windows)]
    {
        key = key.to_ascii_lowercase();
    }
    key
}

pub fn push_unique_existing_dir(out: &mut Vec<PathBuf>, seen: &mut HashSet<String>, path: PathBuf) {
    if !path.is_dir() {
        return;
    }
    if seen.insert(path_dedup_key(&path)) {
        out.push(path);
    }
}

pub fn push_unique_existing_file(out: &mut Vec<PathBuf>, seen: &mut HashSet<String>, path: PathBuf) {
    if !path.is_file() {
        return;
    }
    if seen.insert(path_dedup_key(&path)) {
        out.push(path);
    }
}

// ==================== Antigravity Tools / Antigravity-Manager ====================

/// 解析本机所有存在的 Antigravity Tools / Antigravity-Manager 数据目录。
///
/// 按 Antigravity-Manager 的真实路径优先级依次探测：
/// 1. `ABV_DATA_DIR` 环境变量
/// 2. `~/.antigravity_tools_location` 指针文件
/// 3. `<config_dir>/antigravity-tools/data_dir.txt` 指针文件
/// 4. 默认 `~/.antigravity_tools`
pub fn antigravity_tools_data_dirs() -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(env_dir) = std::env::var("ABV_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            push_unique_existing_dir(&mut dirs_out, &mut seen, normalize_user_path(trimmed));
        }
    }

    if let Some(home) = dirs::home_dir() {
        let pointer = home.join(".antigravity_tools_location");
        if let Ok(content) = fs::read_to_string(&pointer) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                push_unique_existing_dir(&mut dirs_out, &mut seen, normalize_user_path(trimmed));
            }
        }
    }

    if let Some(config_dir) = dirs::config_dir() {
        let pointer = config_dir.join("antigravity-tools").join("data_dir.txt");
        if let Ok(content) = fs::read_to_string(&pointer) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                push_unique_existing_dir(&mut dirs_out, &mut seen, normalize_user_path(trimmed));
            }
        }
    }

    if let Some(home) = dirs::home_dir() {
        push_unique_existing_dir(&mut dirs_out, &mut seen, home.join(".antigravity_tools"));
    }

    dirs_out
}

pub fn antigravity_v1_dirs() -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(home) = dirs::home_dir() {
        push_unique_existing_dir(&mut dirs_out, &mut seen, home.join(".antigravity-agent"));
    }
    dirs_out
}

/// 收集指定 Antigravity Tools 目录下的所有账号 JSON 文件（先按 accounts.json 索引，再兜底扫描 accounts/*.json）。
pub fn collect_antigravity_tools_account_files(dir: &Path) -> Vec<PathBuf> {
    let accounts_dir = dir.join("accounts");
    let index_path = dir.join("accounts.json");
    let mut files = Vec::new();
    let mut seen = HashSet::new();

    if index_path.is_file() && accounts_dir.is_dir() {
        if let Ok(content) = fs::read_to_string(&index_path) {
            let cleaned = content.trim_start_matches('\u{feff}').trim_start_matches('\0');
            if let Ok(value) = serde_json::from_str::<Value>(cleaned) {
                if let Some(items) = value.get("accounts").and_then(Value::as_array) {
                    for item in items {
                        if let Some(id) = item
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let candidate = accounts_dir.join(format!("{id}.json"));
                            push_unique_existing_file(&mut files, &mut seen, candidate);
                        }
                    }
                }
            }
        }
    }

    if accounts_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&accounts_dir) {
            let mut extra: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect();
            extra.sort();
            for path in extra {
                push_unique_existing_file(&mut files, &mut seen, path);
            }
        }
    }

    files
}

/// 收集 Antigravity-Manager V1 (`~/.antigravity-agent/`) 中的所有账号备份文件。
pub fn collect_antigravity_v1_account_files(v1_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();

    for index_name in ["antigravity_accounts.json", "accounts.json"] {
        let index_path = v1_dir.join(index_name);
        let Ok(content) = fs::read_to_string(&index_path) else {
            continue;
        };
        let Ok(v1_index) = serde_json::from_str::<Value>(&content) else {
            continue;
        };
        let Some(root_map) = v1_index.as_object() else {
            continue;
        };
        let accounts_map = root_map
            .get("accounts")
            .and_then(Value::as_object)
            .unwrap_or(root_map);

        for (_id, acc_info) in accounts_map {
            if !acc_info.is_object() {
                continue;
            }
            let target_file = acc_info
                .get("backup_file")
                .and_then(Value::as_str)
                .or_else(|| acc_info.get("data_file").and_then(Value::as_str));
            let Some(target_file) = target_file else {
                continue;
            };

            let mut backup_path = PathBuf::from(target_file);
            if !backup_path.is_file() {
                let file_name = backup_path.file_name().unwrap_or_default().to_os_string();
                let candidates = [
                    v1_dir.join(&file_name),
                    v1_dir.join("backups").join(&file_name),
                    v1_dir.join("accounts").join(&file_name),
                ];
                if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
                    backup_path = found;
                }
            }
            push_unique_existing_file(&mut files, &mut seen, backup_path);
        }
    }

    // 兜底扫描 V1 目录下的 accounts/*.json 和 backups/*.json
    for sub in ["accounts", "backups"] {
        let dir = v1_dir.join(sub);
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut extra: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect();
            extra.sort();
            for path in extra {
                push_unique_existing_file(&mut files, &mut seen, path);
            }
        }
    }

    files
}

// ==================== CC Switch (~/.cc-switch/) ====================

pub fn cc_switch_data_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("CC_SWITCH_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let path = normalize_user_path(trimmed);
            if path.is_dir() {
                return Some(path);
            }
        }
    }
    let home = dirs::home_dir()?;
    let default_dir = home.join(".cc-switch");
    default_dir.is_dir().then_some(default_dir)
}

#[derive(Debug, Clone)]
pub struct CcSwitchAgyAccount {
    pub email: Option<String>,
    pub name: Option<String>,
    pub refresh_token: String,
    pub access_token: Option<String>,
    pub id_token: Option<String>,
    pub project_id: Option<String>,
    pub is_gcp_tos: Option<bool>,
}

pub fn read_cc_switch_agy_accounts_from_dir(dir: &Path) -> Vec<CcSwitchAgyAccount> {
    let path = dir.join("agy_accounts.json");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };

    let entries: Vec<&Value> = match root.get("accounts") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        _ => return Vec::new(),
    };

    let mut out = Vec::new();
    let mut seen_rt = HashSet::new();
    for entry in entries {
        let cred = entry.get("credential").unwrap_or(entry);
        let refresh_token = cred
            .pointer("/token/refresh_token")
            .or_else(|| cred.pointer("/token/refreshToken"))
            .or_else(|| cred.get("refresh_token"))
            .or_else(|| cred.get("refreshToken"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let Some(refresh_token) = refresh_token else {
            continue;
        };
        if !seen_rt.insert(refresh_token.clone()) {
            continue;
        }
        let email = entry
            .get("email")
            .or_else(|| cred.get("id_token_email"))
            .or_else(|| cred.get("email"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let access_token = cred
            .pointer("/token/access_token")
            .or_else(|| cred.get("access_token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let id_token = cred
            .get("id_token")
            .or_else(|| cred.pointer("/token/id_token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let project_id = cred
            .get("project_id")
            .or_else(|| cred.pointer("/token/project_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let is_gcp_tos = cred
            .get("is_gcp_tos")
            .or_else(|| cred.pointer("/token/is_gcp_tos"))
            .and_then(Value::as_bool);

        out.push(CcSwitchAgyAccount {
            email,
            name,
            refresh_token,
            access_token,
            id_token,
            project_id,
            is_gcp_tos,
        });
    }

    out
}

pub fn read_cc_switch_agy_accounts() -> Vec<CcSwitchAgyAccount> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_agy_accounts_from_dir(&dir))
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct CcSwitchCodexOAuthAccount {
    pub account_id: Option<String>,
    pub chatgpt_account_id: Option<String>,
    pub email: Option<String>,
    pub refresh_token: String,
    pub id_token: Option<String>,
}

pub fn read_cc_switch_codex_oauth_accounts_from_dir(dir: &Path) -> Vec<CcSwitchCodexOAuthAccount> {
    let path = dir.join("codex_oauth_auth.json");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let entries: Vec<&Value> = match root.get("accounts") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        _ => return Vec::new(),
    };

    let mut out = Vec::new();
    let mut seen_rt = HashSet::new();
    for entry in entries {
        let Some(refresh_token) = entry
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        if !seen_rt.insert(refresh_token.clone()) {
            continue;
        }
        out.push(CcSwitchCodexOAuthAccount {
            account_id: entry
                .get("account_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            chatgpt_account_id: entry
                .get("chatgpt_account_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            email: entry
                .get("email")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            refresh_token,
            id_token: entry
                .get("id_token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        });
    }
    out
}

pub fn read_cc_switch_codex_oauth_accounts() -> Vec<CcSwitchCodexOAuthAccount> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_codex_oauth_accounts_from_dir(&dir))
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct CcSwitchCopilotAccount {
    pub github_token: String,
    pub login: Option<String>,
    pub github_domain: Option<String>,
}

pub fn read_cc_switch_copilot_accounts_from_dir(dir: &Path) -> Vec<CcSwitchCopilotAccount> {
    let path = dir.join("copilot_auth.json");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let entries: Vec<&Value> = match root.get("accounts") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        _ => return Vec::new(),
    };

    let mut out = Vec::new();
    let mut seen_tokens = HashSet::new();
    for entry in entries {
        let Some(token) = entry
            .get("github_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        if !seen_tokens.insert(token.clone()) {
            continue;
        }
        let login = entry
            .pointer("/user/login")
            .or_else(|| entry.get("login"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let github_domain = entry
            .get("github_domain")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push(CcSwitchCopilotAccount {
            github_token: token,
            login,
            github_domain,
        });
    }
    out
}

pub fn read_cc_switch_copilot_accounts() -> Vec<CcSwitchCopilotAccount> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_copilot_accounts_from_dir(&dir))
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct CcSwitchXaiAccount {
    pub account_id: String,
    pub login: Option<String>,
    pub refresh_token: String,
}

pub fn read_cc_switch_xai_accounts_from_dir(dir: &Path) -> Vec<CcSwitchXaiAccount> {
    let path = dir.join("xai_oauth_auth.json");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let entries: Vec<&Value> = match root.get("accounts") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        _ => return Vec::new(),
    };

    let mut out = Vec::new();
    let mut seen_rt = HashSet::new();
    for entry in entries {
        let Some(refresh_token) = entry
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        if !seen_rt.insert(refresh_token.clone()) {
            continue;
        }
        let account_id = entry
            .get("account_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let login = entry
            .get("login")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push(CcSwitchXaiAccount {
            account_id,
            login,
            refresh_token,
        });
    }
    out
}

pub fn read_cc_switch_xai_accounts() -> Vec<CcSwitchXaiAccount> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_xai_accounts_from_dir(&dir))
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct CcSwitchCodebuddyAccount {
    pub uid: String,
    pub domain: Option<String>,
    pub raw: String,
}

pub fn read_cc_switch_codebuddy_accounts_from_dir(dir: &Path) -> Vec<CcSwitchCodebuddyAccount> {
    let path = dir.join("codebuddy_accounts.json");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let entries: Vec<&Value> = match root.get("accounts") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(raw) = entry
            .get("raw")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let uid = entry
            .get("uid")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let domain = entry
            .get("domain")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push(CcSwitchCodebuddyAccount { uid, domain, raw });
    }
    out
}

pub fn read_cc_switch_codebuddy_accounts() -> Vec<CcSwitchCodebuddyAccount> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_codebuddy_accounts_from_dir(&dir))
        .unwrap_or_default()
}

pub fn read_cc_switch_workbuddy_raw_infos_from_dir(dir: &Path) -> Vec<String> {
    let path = dir.join("workbuddy_accounts.json");
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let entries: Vec<&Value> = match root.get("accounts") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(info_b64) = entry
            .pointer("/bundle/info")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if let Ok(bytes) = general_purpose::STANDARD.decode(info_b64) {
            if let Ok(text) = String::from_utf8(bytes) {
                if !text.trim().is_empty() {
                    out.push(text);
                }
            }
        }
    }
    out
}

pub fn read_cc_switch_workbuddy_raw_infos() -> Vec<String> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_workbuddy_raw_infos_from_dir(&dir))
        .unwrap_or_default()
}

/// 发现 CC Switch 托管的全部 Claude Code 配置目录（`<cc-switch>/claude-accounts/<local_id>/config`）。
pub fn discover_cc_switch_claude_config_dirs_from_dir(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let root = dir.join("claude-accounts");

    let index_path = dir.join("claude_accounts.json");
    if let Ok(content) = fs::read_to_string(&index_path) {
        if let Ok(json) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) {
            if let Some(map) = json.get("accounts").and_then(Value::as_object) {
                for entry in map.values() {
                    if let Some(local_id) = entry
                        .get("localId")
                        .or_else(|| entry.get("local_id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.contains(".."))
                    {
                        push_unique_existing_dir(
                            &mut out,
                            &mut seen,
                            root.join(local_id).join("config"),
                        );
                    }
                }
            }
        }
    }

    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let config = entry.path().join("config");
            push_unique_existing_dir(&mut out, &mut seen, config);
        }
    }

    out
}

pub fn discover_cc_switch_claude_config_dirs() -> Vec<PathBuf> {
    cc_switch_data_dir()
        .map(|dir| discover_cc_switch_claude_config_dirs_from_dir(&dir))
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct CcSwitchDbProvider {
    pub id: String,
    pub app_type: String,
    pub name: String,
    pub settings_config: Value,
}

pub fn read_cc_switch_db_providers_from_path(
    db_path: &Path,
    app_types: &[&str],
) -> Vec<CcSwitchDbProvider> {
    if !db_path.is_file() || app_types.is_empty() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_secs(2));
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, app_type, name, settings_config FROM providers ORDER BY sort_index ASC, id ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, app_type, name, raw_cfg) = row;
        if !app_types.iter().any(|target| target.eq_ignore_ascii_case(&app_type)) {
            continue;
        }
        if raw_cfg.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(settings_config) = serde_json::from_str::<Value>(&raw_cfg) else {
            continue;
        };
        out.push(CcSwitchDbProvider {
            id,
            app_type,
            name,
            settings_config,
        });
    }
    out
}

pub fn read_cc_switch_db_providers(app_types: &[&str]) -> Vec<CcSwitchDbProvider> {
    cc_switch_data_dir()
        .map(|dir| read_cc_switch_db_providers_from_path(&dir.join("cc-switch.db"), app_types))
        .unwrap_or_default()
}

// ==================== Kiro Account Manager & Kirox ====================

/// 解密 Node `conf` / `electron-store` 加密文件（`<16字节IV>:<AES-256-CBC(PKCS7)>`，密钥为 PBKDF2-HMAC-SHA512 10000 轮）。
pub fn decrypt_electron_store(raw: &[u8], encryption_key: &str) -> Result<String, String> {
    if raw.len() <= 17 || raw[16] != b':' {
        return Err("不是有效的 electron-store 加密格式".to_string());
    }
    let iv = &raw[..16];
    let ciphertext = &raw[17..];
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err("electron-store 密文长度无效".to_string());
    }

    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha512>(encryption_key.as_bytes(), iv, 10_000, &mut key);

    let mut buffer = ciphertext.to_vec();
    let plaintext = Aes256CbcDec::new_from_slices(&key, iv)
        .map_err(|_| "初始化 electron-store 解密器失败".to_string())?
        .decrypt_padded_mut::<Pkcs7>(&mut buffer)
        .map_err(|_| "解密 electron-store 文件失败".to_string())?;

    String::from_utf8(plaintext.to_vec())
        .map_err(|_| "electron-store 解密结果不是有效的 UTF-8 JSON".to_string())
}

fn parse_kiro_manager_store_json(content: &str) -> Vec<Value> {
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let accounts_node = root
        .pointer("/accountData/accounts")
        .or_else(|| root.get("accounts"));
    match accounts_node {
        Some(Value::Object(map)) => map.values().filter(|v| v.is_object()).cloned().collect(),
        Some(Value::Array(arr)) => arr.iter().filter(|v| v.is_object()).cloned().collect(),
        _ => Vec::new(),
    }
}

pub fn read_kiro_account_manager_entries_from_dir(dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for file_name in ["kiro-accounts.json", "kiro-accounts.backup.json"] {
        let path = dir.join(file_name);
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let decoded = if let Ok(text) = std::str::from_utf8(&raw) {
            if text.trim_start_matches('\u{feff}').trim_start().starts_with('{') {
                Some(text.to_string())
            } else {
                decrypt_electron_store(&raw, KIRO_ACCOUNT_MANAGER_ENCRYPTION_KEY).ok()
            }
        } else {
            decrypt_electron_store(&raw, KIRO_ACCOUNT_MANAGER_ENCRYPTION_KEY).ok()
        };
        if let Some(json_text) = decoded {
            let entries = parse_kiro_manager_store_json(&json_text);
            if !entries.is_empty() {
                out.extend(entries);
                break;
            }
        }
    }
    out
}

pub fn read_kiro_account_manager_entries() -> Vec<Value> {
    let Some(config_dir) = dirs::config_dir() else {
        return Vec::new();
    };
    let dir = config_dir.join("kiro-account-manager");
    if !dir.is_dir() {
        return Vec::new();
    }
    read_kiro_account_manager_entries_from_dir(&dir)
}

pub fn read_kirox_entries_from_path(path: &Path) -> Vec<Value> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let items: Vec<Value> = match root {
        Value::Array(arr) => arr,
        Value::Object(mut obj) => obj
            .remove("accounts")
            .and_then(|v| match v {
                Value::Array(arr) => Some(arr),
                Value::Object(map) => Some(map.into_values().collect()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter(|item| {
            let has_rt = item
                .get("refreshToken")
                .or_else(|| item.get("refresh_token"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            let has_at = item
                .get("accessToken")
                .or_else(|| item.get("access_token"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            has_rt || has_at
        })
        .collect()
}

pub fn read_kirox_entries() -> Vec<Value> {
    let Some(config_dir) = dirs::config_dir() else {
        return Vec::new();
    };
    let path = config_dir.join("kirox").join("accounts.json");
    if !path.is_file() {
        return Vec::new();
    }
    read_kirox_entries_from_path(&path)
}

// ==================== GitHub Copilot CLI (hosts.json / apps.json) ====================

pub fn read_github_copilot_hosts_tokens_from_file(path: &Path) -> Vec<String> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(Value::Object(map)) =
        serde_json::from_str::<Value>(content.trim_start_matches('\u{feff}'))
    else {
        return Vec::new();
    };
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    for entry in map.values() {
        if let Some(token) = entry
            .get("oauth_token")
            .or_else(|| entry.get("oauthToken"))
            .or_else(|| entry.get("token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if seen.insert(token.to_string()) {
                tokens.push(token.to_string());
            }
        }
    }
    tokens
}

pub fn read_github_copilot_hosts_tokens() -> Vec<String> {
    let mut candidate_files = Vec::new();
    let mut seen_files = HashSet::new();

    if let Some(home) = dirs::home_dir() {
        let config_dir = home.join(".config").join("github-copilot");
        push_unique_existing_file(&mut candidate_files, &mut seen_files, config_dir.join("hosts.json"));
        push_unique_existing_file(&mut candidate_files, &mut seen_files, config_dir.join("apps.json"));
    }
    #[cfg(target_os = "windows")]
    if let Some(local_app_data) = dirs::data_local_dir() {
        let dir = local_app_data.join("github-copilot");
        push_unique_existing_file(&mut candidate_files, &mut seen_files, dir.join("hosts.json"));
        push_unique_existing_file(&mut candidate_files, &mut seen_files, dir.join("apps.json"));
    }

    let mut tokens = Vec::new();
    let mut seen_tokens = HashSet::new();
    for file in candidate_files {
        for token in read_github_copilot_hosts_tokens_from_file(&file) {
            if seen_tokens.insert(token.clone()) {
                tokens.push(token);
            }
        }
    }
    tokens
}

// ==================== CodeBuddy CLI 原生凭据文件 ====================

pub fn codebuddy_cli_auth_file() -> Option<PathBuf> {
    let base = {
        #[cfg(target_os = "macos")]
        {
            dirs::home_dir()?.join("Library").join("Application Support")
        }
        #[cfg(target_os = "windows")]
        {
            dirs::data_local_dir()?
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            dirs::data_local_dir()?
        }
    };
    let auth_dir = base
        .join("CodeBuddyExtension")
        .join("Data")
        .join("Public")
        .join("auth");
    let auth_file = auth_dir.join("Tencent-Cloud.coding-copilot.info");
    let logout_marker = auth_dir.join("Tencent-Cloud.coding-copilot.info.logged-out");
    if auth_file.is_file() && !logout_marker.is_file() {
        Some(auth_file)
    } else {
        None
    }
}

/// 判断 CodeBuddy 凭据 domain 是否属于中国区（CodeBuddy CN）。
pub fn is_codebuddy_cn_domain(domain: Option<&str>, raw_secret: &str) -> bool {
    if let Some(domain) = domain.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = domain.to_ascii_lowercase();
        if lower.contains("copilot.tencent.com") || lower.ends_with(".cn") {
            return true;
        }
        if lower.contains("codebuddy.ai") {
            return false;
        }
    }
    let lower_raw = raw_secret.to_ascii_lowercase();
    lower_raw.contains("copilot.tencent.com") || lower_raw.contains("genie-ide-cn")
}

// ==================== Qoder / QoderCN 候选用户目录 ====================

pub fn qoder_candidate_user_data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(default_dir) = crate::modules::qoder_instance::get_default_qoder_user_data_dir() {
        push_unique_existing_dir(&mut out, &mut seen, default_dir);
    }

    if let Some(config_dir) = dirs::config_dir() {
        for folder in ["Qoder", "QoderCN"] {
            push_unique_existing_dir(&mut out, &mut seen, config_dir.join(folder));
        }
    }

    if let Ok(store) = crate::modules::qoder_instance::load_instance_store() {
        for instance in store.instances {
            let trimmed = instance.user_data_dir.trim();
            if !trimmed.is_empty() {
                push_unique_existing_dir(&mut out, &mut seen, PathBuf::from(trimmed));
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::BlockEncryptMut;
    use serde_json::json;

    type Aes256CbcEnc = cbc::Encryptor<Aes256>;

    fn encrypt_electron_store_for_test(plaintext: &str, password: &str, iv: [u8; 16]) -> Vec<u8> {
        let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha512>(password.as_bytes(), &iv, 10_000, &mut key);
        let msg = plaintext.as_bytes();
        let mut buf = vec![0u8; msg.len() + 16];
        buf[..msg.len()].copy_from_slice(msg);
        let encrypted = Aes256CbcEnc::new_from_slices(&key, &iv)
            .unwrap()
            .encrypt_padded_mut::<Pkcs7>(&mut buf, msg.len())
            .unwrap();
        let mut out = Vec::with_capacity(17 + encrypted.len());
        out.extend_from_slice(&iv);
        out.push(b':');
        out.extend_from_slice(encrypted);
        out
    }

    #[test]
    fn electron_store_roundtrip_and_kiro_manager_parse() {
        let dir = tempfile::tempdir().unwrap();
        let payload = json!({
            "accountData": {
                "accounts": {
                    "acc-1": {
                        "id": "acc-1",
                        "email": "one@example.com",
                        "credentials": {
                            "accessToken": "at-1",
                            "refreshToken": "rt-1",
                            "region": "us-east-1"
                        }
                    },
                    "acc-2": {
                        "id": "acc-2",
                        "email": "two@example.com",
                        "credentials": {
                            "accessToken": "at-2",
                            "refreshToken": "rt-2",
                            "region": "us-east-1"
                        }
                    }
                }
            }
        })
        .to_string();
        let iv = [0x11u8; 16];
        let encrypted =
            encrypt_electron_store_for_test(&payload, KIRO_ACCOUNT_MANAGER_ENCRYPTION_KEY, iv);
        fs::write(dir.path().join("kiro-accounts.json"), encrypted).unwrap();

        let entries = read_kiro_account_manager_entries_from_dir(dir.path());
        assert_eq!(entries.len(), 2);
        let emails: HashSet<String> = entries
            .iter()
            .filter_map(|v| v.get("email").and_then(Value::as_str).map(str::to_string))
            .collect();
        assert!(emails.contains("one@example.com"));
        assert!(emails.contains("two@example.com"));
    }

    #[test]
    fn cc_switch_multi_platform_stores_parse_cleanly() {
        let dir = tempfile::tempdir().unwrap();

        fs::write(
            dir.path().join("agy_accounts.json"),
            json!({
                "version": 1,
                "accounts": {
                    "sub-1": {
                        "sub": "sub-1",
                        "email": "agy1@example.com",
                        "credential": {
                            "token": {
                                "access_token": "ya29.1",
                                "refresh_token": "1//rt-1"
                            },
                            "id_token_email": "agy1@example.com"
                        }
                    },
                    "sub-2": {
                        "sub": "sub-2",
                        "email": "agy2@example.com",
                        "credential": {
                            "token": {
                                "refresh_token": "1//rt-2"
                            }
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let agy = read_cc_switch_agy_accounts_from_dir(dir.path());
        assert_eq!(agy.len(), 2);

        fs::write(
            dir.path().join("copilot_auth.json"),
            json!({
                "accounts": {
                    "gh-1": {
                        "github_token": "gho_test_1",
                        "user": { "login": "alice", "id": 1 }
                    },
                    "gh-2": {
                        "github_token": "gho_test_2",
                        "user": { "login": "bob", "id": 2 }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(read_cc_switch_copilot_accounts_from_dir(dir.path()).len(), 2);

        fs::write(
            dir.path().join("codex_oauth_auth.json"),
            json!({
                "accounts": {
                    "cx-1": {
                        "account_id": "cx-1",
                        "chatgpt_account_id": "ws-1",
                        "email": "cx1@example.com",
                        "refresh_token": "rt-codex-1"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            read_cc_switch_codex_oauth_accounts_from_dir(dir.path()).len(),
            1
        );

        let claude_cfg = dir.path().join("claude-accounts").join("abcdef").join("config");
        fs::create_dir_all(&claude_cfg).unwrap();
        let claude_dirs = discover_cc_switch_claude_config_dirs_from_dir(dir.path());
        assert_eq!(claude_dirs.len(), 1);
    }

    #[test]
    fn collect_antigravity_tools_files_merges_index_and_orphan_files() {
        let dir = tempfile::tempdir().unwrap();
        let accounts_dir = dir.path().join("accounts");
        fs::create_dir_all(&accounts_dir).unwrap();
        fs::write(
            dir.path().join("accounts.json"),
            json!({
                "version": "2.0",
                "accounts": [{ "id": "id-1", "email": "a@example.com" }]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(accounts_dir.join("id-1.json"), "{}").unwrap();
        fs::write(accounts_dir.join("id-2.json"), "{}").unwrap();

        let files = collect_antigravity_tools_account_files(dir.path());
        assert_eq!(files.len(), 2);
        assert!(files[0].ends_with("id-1.json"));
        assert!(files[1].ends_with("id-2.json"));
    }

    #[test]
    fn kirox_entries_filters_empty_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(
            &path,
            json!([
                { "email": "a@example.com", "refreshToken": "rt-a", "clientId": "cid-a" },
                { "email": "empty@example.com", "refreshToken": "" }
            ])
            .to_string(),
        )
        .unwrap();
        let entries = read_kirox_entries_from_path(&path);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["email"], "a@example.com");
    }

    #[test]
    fn cc_switch_db_providers_reads_filtered_app_types() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("cc-switch.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "CREATE TABLE providers (id TEXT PRIMARY KEY, app_type TEXT NOT NULL, name TEXT NOT NULL, settings_config TEXT NOT NULL, sort_index INTEGER)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    "cx-1",
                    "codex",
                    "Codex Relay",
                    r#"{"auth":{"OPENAI_API_KEY":"sk-test"},"config":"base_url = \"https://relay.example/v1\""}"#,
                    1
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    "cl-2",
                    "claude-desktop",
                    "Claude Desk",
                    r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"sk-ant-2"}}"#,
                    2
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    "cl-1",
                    "claude",
                    "Claude Main",
                    r#"{"env":{"ANTHROPIC_API_KEY":"sk-ant-1"}}"#,
                    0
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params!["gm-1", "gemini", "Gemini", r#"{}"#, 3],
            )
            .unwrap();
        }

        let codex = read_cc_switch_db_providers_from_path(&db_path, &["codex"]);
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].name, "Codex Relay");
        assert_eq!(codex[0].settings_config["auth"]["OPENAI_API_KEY"], "sk-test");

        let claude = read_cc_switch_db_providers_from_path(&db_path, &["claude", "claude-desktop"]);
        assert_eq!(claude.len(), 2);
        assert_eq!(claude[0].id, "cl-1");
        assert_eq!(claude[1].id, "cl-2");
    }

    #[test]
    fn copilot_hosts_and_codebuddy_domain_helpers_work() {
        let dir = tempfile::tempdir().unwrap();
        let hosts_path = dir.path().join("hosts.json");
        fs::write(
            &hosts_path,
            json!({
                "github.com": { "oauth_token": "gho_first" },
                "github.com:work": { "oauthToken": "gho_first" },
                "enterprise.example.com": { "token": "gho_second" }
            })
            .to_string(),
        )
        .unwrap();
        let tokens = read_github_copilot_hosts_tokens_from_file(&hosts_path);
        assert_eq!(tokens.len(), 2);
        assert!(tokens.contains(&"gho_first".to_string()));
        assert!(tokens.contains(&"gho_second".to_string()));

        assert!(is_codebuddy_cn_domain(Some("https://copilot.tencent.com"), ""));
        assert!(!is_codebuddy_cn_domain(Some("https://www.codebuddy.ai"), ""));
        assert!(is_codebuddy_cn_domain(None, r#"{"endpoint":"genie-ide-cn"}"#));
        assert!(!is_codebuddy_cn_domain(None, r#"{"endpoint":"codebuddy.ai"}"#));
    }
}
