use crate::models;
use crate::modules;
use crate::utils;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tauri::Emitter;

// ==================== 辅助结构体和函数 ====================

#[derive(Debug, Deserialize)]
struct OldToolTokenData {
    #[serde(default)]
    pub access_token: String,
    #[serde(default, alias = "refreshToken")]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_in: i64,
    #[serde(default)]
    pub expiry_timestamp: i64,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default, alias = "projectId")]
    pub project_id: Option<String>,
    #[serde(default)]
    pub is_gcp_tos: Option<bool>,
    #[serde(default)]
    pub oauth_client_key: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub granted_scopes: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl OldToolTokenData {
    fn into_token_data(self, fallback_email: &str) -> models::TokenData {
        let mut token = models::TokenData {
            access_token: self.access_token,
            refresh_token: self.refresh_token.trim().to_string(),
            expires_in: self.expires_in,
            expiry_timestamp: self.expiry_timestamp,
            token_type: if self.token_type.trim().is_empty() {
                "Bearer".to_string()
            } else {
                self.token_type
            },
            email: self
                .email
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .or_else(|| Some(fallback_email.to_string())),
            project_id: self
                .project_id
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            is_gcp_tos: self.is_gcp_tos,
            oauth_client_key: self
                .oauth_client_key
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            id_token: self
                .id_token
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            granted_scopes: self
                .granted_scopes
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            session_id: self
                .session_id
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
        };
        if token.expiry_timestamp == 0 && token.expires_in > 0 {
            token.expiry_timestamp = chrono::Utc::now().timestamp() + token.expires_in;
        }
        token
    }
}

#[derive(Debug, Deserialize)]
pub struct OldToolAccount {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    token: OldToolTokenData,
}

#[derive(Debug, Deserialize)]
struct ExtensionCredentialsFile {
    accounts: HashMap<String, ExtensionCredential>,
}

const EXTENSION_SECRET_STORAGE_KEYS: [&str; 2] = [
    "antigravity.autoTrigger.credentials",
    "antigravity.autoTrigger.credential",
];
const EXTENSION_SECRET_STORAGE_EXTENSION_IDS: [&str; 2] = [
    "jlcodes.antigravity-cockpit",
    "jlcodes99.antigravity-cockpit",
];

#[derive(Debug, Deserialize)]
struct ExtensionCredential {
    pub email: Option<String>,
    #[serde(rename = "refreshToken", alias = "refresh_token")]
    pub refresh_token: Option<String>,
    #[serde(rename = "projectId", alias = "project_id")]
    pub project_id: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
pub struct ExtensionImportProgressPayload {
    pub phase: String,
    pub current: usize,
    pub total: usize,
    pub email: Option<String>,
}

fn emit_extension_import_progress(
    app: Option<&tauri::AppHandle>,
    phase: &str,
    current: usize,
    total: usize,
    email: Option<&str>,
) {
    let Some(app_handle) = app else {
        return;
    };
    let payload = ExtensionImportProgressPayload {
        phase: phase.to_string(),
        current,
        total,
        email: email.map(|value| value.to_string()),
    };
    let _ = app_handle.emit("accounts:extension-import-progress", payload);
}

fn is_probably_email(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut parts = trimmed.split('@');
    let local = parts.next().unwrap_or_default();
    let domain = parts.next().unwrap_or_default();
    if parts.next().is_some() {
        return false;
    }
    !local.is_empty() && domain.contains('.')
}

fn normalize_extension_credentials(
    accounts: HashMap<String, ExtensionCredential>,
) -> HashMap<String, ExtensionCredential> {
    let mut filtered = HashMap::new();
    for (key, mut item) in accounts {
        let email = item.email.clone().unwrap_or(key).trim().to_lowercase();
        let refresh_token = item
            .refresh_token
            .clone()
            .unwrap_or_default()
            .trim()
            .to_string();

        if !is_probably_email(&email) || refresh_token.is_empty() {
            continue;
        }

        item.email = Some(email.clone());
        item.refresh_token = Some(refresh_token);
        filtered.insert(email, item);
    }
    filtered
}

fn resolve_antigravity_user_data_dir() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        return crate::modules::antigravity_paths::default_user_data_dir()
            .ok()
            .map(|path| path.to_string_lossy().to_string());
    }
    #[cfg(target_os = "macos")]
    {
        let home = dirs::home_dir()?;
        return Some(
            home.join("Library")
                .join("Application Support")
                .join("Antigravity IDE")
                .to_string_lossy()
                .to_string(),
        );
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(xdg_config_home) = std::env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg_config_home.trim();
            if !trimmed.is_empty() {
                return Some(format!("{}/Antigravity IDE", trimmed));
            }
        }
        let home = dirs::home_dir()?;
        return Some(
            home.join(".config")
                .join("Antigravity IDE")
                .to_string_lossy()
                .to_string(),
        );
    }
    #[allow(unreachable_code)]
    None
}

fn extension_secret_storage_sources() -> Vec<(Option<String>, &'static str)> {
    resolve_antigravity_user_data_dir()
        .map(|path| vec![(Some(path), "antigravity")])
        .unwrap_or_default()
}

fn parse_extension_credentials_payload(
    payload: &str,
) -> Result<HashMap<String, ExtensionCredential>, String> {
    if let Ok(parsed) = serde_json::from_str::<ExtensionCredentialsFile>(payload) {
        return Ok(parsed.accounts);
    }

    let single: ExtensionCredential = serde_json::from_str(payload)
        .map_err(|e| format!("解析插件 SecretStorage 凭据失败: {}", e))?;
    let mut accounts = HashMap::new();
    let key = single
        .email
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "__legacy__".to_string());
    accounts.insert(key, single);
    Ok(accounts)
}

fn load_extension_credentials_from_secret_storage(
) -> Result<HashMap<String, ExtensionCredential>, String> {
    for (user_data_dir, source_label) in extension_secret_storage_sources() {
        for extension_id in EXTENSION_SECRET_STORAGE_EXTENSION_IDS {
            // 优先读取多账号 key；只有该 key 不存在时才回退 legacy key
            let mut try_keys: Vec<&str> = Vec::new();
            let multi_key = EXTENSION_SECRET_STORAGE_KEYS[0];
            match modules::vscode_inject::read_antigravity_secret_storage_value(
                extension_id,
                multi_key,
                user_data_dir.as_deref(),
            ) {
                Ok(Some(content)) => {
                    let parsed = parse_extension_credentials_payload(&content).map_err(|e| {
                        format!(
                            "解析 VS Code SecretStorage 失败 (source={}, extensionId={}, key={}): {}",
                            source_label, extension_id, multi_key, e
                        )
                    })?;
                    let normalized = normalize_extension_credentials(parsed);
                    modules::logger::log_info(&format!(
                        "从插件 SecretStorage 读取多账号凭据 source={} extensionId={} count={}",
                        source_label,
                        extension_id,
                        normalized.len()
                    ));
                    return Ok(normalized);
                }
                Ok(None) => {
                    try_keys.push(EXTENSION_SECRET_STORAGE_KEYS[1]);
                }
                Err(err) => {
                    modules::logger::log_warn(&format!(
                        "读取插件 SecretStorage 失败，尝试下一个来源 source={} extensionId={} key={} error={}",
                        source_label, extension_id, multi_key, err
                    ));
                    continue;
                }
            }

            for secret_key in try_keys {
                match modules::vscode_inject::read_antigravity_secret_storage_value(
                    extension_id,
                    secret_key,
                    user_data_dir.as_deref(),
                ) {
                    Ok(Some(content)) => {
                        let parsed = parse_extension_credentials_payload(&content).map_err(|e| {
                            format!(
                                "解析 VS Code SecretStorage 失败 (source={}, extensionId={}, key={}): {}",
                                source_label, extension_id, secret_key, e
                            )
                        })?;
                        let normalized = normalize_extension_credentials(parsed);
                        modules::logger::log_info(&format!(
                            "从插件 SecretStorage 读取 legacy 凭据 source={} extensionId={} count={}",
                            source_label,
                            extension_id,
                            normalized.len()
                        ));
                        return Ok(normalized);
                    }
                    Ok(None) => continue,
                    Err(err) => {
                        modules::logger::log_warn(&format!(
                            "读取插件 SecretStorage 失败，尝试下一个来源 source={} extensionId={} key={} error={}",
                            source_label, extension_id, secret_key, err
                        ));
                    }
                }
            }
        }
    }
    Ok(HashMap::new())
}

// ==================== 导入命令逻辑 ====================

fn extract_old_tool_fallback_oauth_state(
    raw_json: &str,
) -> Option<(Option<String>, Option<String>, ImportedLocalOAuthState)> {
    use base64::{engine::general_purpose, Engine as _};
    use serde_json::Value;

    let value: Value = serde_json::from_str(raw_json).ok()?;
    let email = value
        .get("email")
        .or_else(|| value.pointer("/token/email"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let project_id = value
        .pointer("/token/project_id")
        .or_else(|| value.get("project_id"))
        .or_else(|| value.get("projectId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_gcp_tos = value
        .pointer("/token/is_gcp_tos")
        .or_else(|| value.get("is_gcp_tos"))
        .and_then(Value::as_bool);
    let oauth_client_key = value
        .pointer("/token/oauth_client_key")
        .or_else(|| value.get("oauth_client_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut refresh_token = value
        .pointer("/token/refresh_token")
        .or_else(|| value.pointer("/token/refreshToken"))
        .or_else(|| value.get("refresh_token"))
        .or_else(|| value.get("refreshToken"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if refresh_token.is_none() {
        if let Some(state_b64) = value
            .get("jetskiStateSync.agentManagerInitState")
            .and_then(Value::as_str)
        {
            if let Ok(blob) = general_purpose::STANDARD.decode(state_b64.trim()) {
                refresh_token = utils::protobuf::extract_refresh_token_from_legacy_init_state(&blob);
            }
        }
    }

    let rt = refresh_token?;
    Some((
        email,
        name,
        ImportedLocalOAuthState {
            refresh_token: rt,
            is_gcp_tos,
            project_id,
            oauth_client_key,
        },
    ))
}

async fn import_old_tool_account_file(
    account_path: &std::path::Path,
    source_label: &str,
) -> Result<Option<models::Account>, String> {
    let account_content = std::fs::read_to_string(account_path)
        .map_err(|e| format!("读取账号文件失败 {:?}: {}", account_path, e))?;

    if let Ok(old_account) = serde_json::from_str::<OldToolAccount>(
        account_content.trim_start_matches('\u{feff}'),
    ) {
        let email = old_account.email.trim().to_string();
        if !email.is_empty() && !old_account.token.refresh_token.trim().is_empty() {
            let token = old_account.token.into_token_data(&email);
            let new_account = modules::upsert_account(email, old_account.name, token)?;
            return Ok(Some(new_account));
        }
    }

    let Some((fallback_email, fallback_name, state)) =
        extract_old_tool_fallback_oauth_state(&account_content)
    else {
        return Ok(None);
    };

    match import_from_oauth_state(state.clone(), source_label, false).await {
        Ok(account) => Ok(Some(account)),
        Err(err) => {
            if let Some(email) = fallback_email.filter(|e| is_probably_email(e)) {
                modules::logger::log_warn(&format!(
                    "旧版账号刷新失败，回退保存原始 Refresh Token ({}): {}",
                    email, err
                ));
                let mut token = models::TokenData::new(
                    String::new(),
                    state.refresh_token,
                    0,
                    Some(email.clone()),
                    state.project_id,
                    None,
                );
                token.is_gcp_tos = state.is_gcp_tos;
                token.oauth_client_key = state.oauth_client_key;
                let account = modules::upsert_account(email, fallback_name, token)?;
                Ok(Some(account))
            } else {
                Err(err)
            }
        }
    }
}

async fn import_cc_switch_agy_account_entry(
    entry: modules::local_account_discovery::CcSwitchAgyAccount,
) -> Result<models::Account, String> {
    let rt = entry.refresh_token.trim().to_string();
    if let Some(email) = entry.email.clone().filter(|e| is_probably_email(e)) {
        let mut token = models::TokenData::new(
            entry.access_token.unwrap_or_default(),
            rt,
            0,
            Some(email.clone()),
            entry.project_id,
            None,
        )
        .with_oauth_metadata(None, entry.id_token);
        token.is_gcp_tos = entry.is_gcp_tos;
        return modules::upsert_account(email, entry.name, token);
    }

    import_from_oauth_state(
        ImportedLocalOAuthState {
            refresh_token: rt,
            is_gcp_tos: entry.is_gcp_tos,
            project_id: entry.project_id,
            oauth_client_key: None,
        },
        "CC Switch",
        false,
    )
    .await
}

/// 从旧版 ~/.antigravity_tools/ (含 Antigravity-Manager v2/v3/v4 及自定义数据目录指针)、
/// ~/.antigravity-agent/ (V1) 及 CC Switch (~/.cc-switch/agy_accounts.json) 导入账号
pub async fn import_from_old_tools_logic() -> Result<Vec<models::Account>, String> {
    use modules::local_account_discovery;
    use std::path::PathBuf;

    let tools_dirs = local_account_discovery::antigravity_tools_data_dirs();
    let v1_dirs = local_account_discovery::antigravity_v1_dirs();
    let cc_switch_entries = local_account_discovery::read_cc_switch_agy_accounts();

    if tools_dirs.is_empty() && v1_dirs.is_empty() && cc_switch_entries.is_empty() {
        return Err(
            "未找到旧版数据目录 ~/.antigravity_tools/（含 Antigravity-Manager 自定义目录）、~/.antigravity-agent/ 或 ~/.cc-switch/agy_accounts.json"
                .to_string(),
        );
    }

    modules::logger::log_info("开始从旧版 Antigravity Tools / Antigravity-Manager / CC Switch 导入账号...");

    let mut imported = Vec::new();
    let mut imported_emails: HashSet<String> = HashSet::new();
    let mut scanned_paths: HashSet<PathBuf> = HashSet::new();

    // 1. 扫描所有 Antigravity Tools / Antigravity-Manager 目录
    for tools_dir in tools_dirs {
        for account_path in local_account_discovery::collect_antigravity_tools_account_files(&tools_dir) {
            if !scanned_paths.insert(account_path.clone()) {
                continue;
            }
            match import_old_tool_account_file(&account_path, "Antigravity Tools").await {
                Ok(Some(new_account)) => {
                    let email_key = new_account.email.trim().to_lowercase();
                    if imported_emails.insert(email_key) {
                        modules::logger::log_info(&format!("导入账号: {}", new_account.email));
                        imported.push(new_account);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    modules::logger::log_error(&format!(
                        "导入旧版账号文件失败 {:?}: {}",
                        account_path, e
                    ));
                }
            }
        }
    }

    // 2. 扫描 ~/.antigravity-agent/ (Antigravity-Manager V1 旧版备份)
    for v1_dir in v1_dirs {
        for backup_path in local_account_discovery::collect_antigravity_v1_account_files(&v1_dir) {
            if !scanned_paths.insert(backup_path.clone()) {
                continue;
            }
            match import_old_tool_account_file(&backup_path, "Antigravity Agent V1").await {
                Ok(Some(new_account)) => {
                    let email_key = new_account.email.trim().to_lowercase();
                    if imported_emails.insert(email_key) {
                        modules::logger::log_info(&format!(
                            "从 V1 目录导入账号: {}",
                            new_account.email
                        ));
                        imported.push(new_account);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    modules::logger::log_warn(&format!(
                        "导入 V1 账号备份失败 {:?}: {}",
                        backup_path, e
                    ));
                }
            }
        }
    }

    // 3. 扫描 CC Switch (~/.cc-switch/agy_accounts.json)
    for entry in cc_switch_entries {
        if let Some(email) = entry.email.as_deref() {
            if imported_emails.contains(&email.trim().to_lowercase()) {
                continue;
            }
        }
        match import_cc_switch_agy_account_entry(entry).await {
            Ok(new_account) => {
                let email_key = new_account.email.trim().to_lowercase();
                if imported_emails.insert(email_key) {
                    modules::logger::log_info(&format!(
                        "从 CC Switch 导入账号: {}",
                        new_account.email
                    ));
                    imported.push(new_account);
                }
            }
            Err(e) => {
                modules::logger::log_warn(&format!("从 CC Switch 导入账号失败: {}", e));
            }
        }
    }

    modules::logger::log_info(&format!("导入完成，共导入 {} 个账号", imported.len()));

    // 广播数据变更通知
    if !imported.is_empty() {
        modules::websocket::broadcast_data_changed("import_from_old_tools");
    }

    Ok(imported)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportedLocalOAuthState {
    pub refresh_token: String,
    pub is_gcp_tos: Option<bool>,
    pub project_id: Option<String>,
    pub oauth_client_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSourcesImportResult {
    pub imported: Vec<models::Account>,
    pub sources: Vec<String>,
    pub failed_count: usize,
}

pub async fn import_from_desktop_logic() -> Result<models::Account, String> {
    use modules::antigravity_legacy_instance::{resolve_auth_mode, AntigravityDesktopAuthMode};

    let state = tokio::task::spawn_blocking(|| match resolve_auth_mode() {
        AntigravityDesktopAuthMode::LegacyStateDb => {
            let path = modules::antigravity_paths::legacy_state_db_path()?;
            read_state_db_oauth_state(&path, "Antigravity")
        }
        AntigravityDesktopAuthMode::SystemCredential => {
            modules::antigravity_credential::read_antigravity_desktop_credential()?
                .map(|credential| ImportedLocalOAuthState {
                    refresh_token: credential.refresh_token,
                    is_gcp_tos: None,
                    project_id: None,
                    oauth_client_key: None,
                })
                .ok_or_else(|| "未找到登录状态，请确保 Antigravity 桌面客户端已登录".to_string())
        }
    })
    .await
    .map_err(|error| format!("读取 Antigravity 登录状态失败: {error}"))??;
    import_from_oauth_state(state, "Antigravity 桌面客户端", true).await
}

/// 从本地 Antigravity IDE 客户端导入当前账号
pub async fn import_from_local_logic() -> Result<models::Account, String> {
    let credential = tokio::task::spawn_blocking(|| {
        if cfg!(target_os = "windows")
            || (cfg!(target_os = "macos")
                && crate::commands::system::antigravity_ide_uses_shared_credentials())
        {
            modules::antigravity_credential::read_antigravity_system_credential()?
                .map(Some)
                .ok_or_else(|| "未找到系统凭据，请确保 Antigravity IDE 客户端已登录".to_string())
        } else {
            Ok(None)
        }
    })
    .await
    .map_err(|error| format!("读取 Antigravity IDE 登录状态失败: {error}"))??;
    if let Some(credential) = credential {
        return import_from_oauth_state(
            ImportedLocalOAuthState {
                refresh_token: credential.refresh_token,
                is_gcp_tos: None,
                project_id: None,
                oauth_client_key: None,
            },
            "Antigravity IDE 系统凭据",
            true,
        )
        .await;
    }
    import_from_local_state_db_logic().await
}

/// 从用户手动选择的自定义 state.vscdb 数据库导入账号（兼容新版 unified 与旧版 jetski 格式）
pub async fn import_from_custom_db_logic(path_str: String) -> Result<models::Account, String> {
    let trimmed = path_str.trim().to_string();
    if trimmed.is_empty() {
        return Err("数据库文件路径不能为空".to_string());
    }
    let state = tokio::task::spawn_blocking(move || {
        let path = std::path::PathBuf::from(&trimmed);
        if !path.exists() {
            return Err(format!("数据库文件不存在: {}", path.display()));
        }
        read_state_db_oauth_state(&path, "自定义数据库")
    })
    .await
    .map_err(|error| format!("读取自定义数据库失败: {error}"))??;

    import_from_oauth_state(state, "自定义 state.vscdb", true).await
}

fn parse_local_credential_payload(raw: &str) -> Option<ImportedLocalOAuthState> {
    use base64::{engine::general_purpose, Engine as _};
    use serde_json::Value;

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let decoded = if let Some(b64) = trimmed.strip_prefix("go-keyring-base64:") {
        let bytes = general_purpose::STANDARD.decode(b64.trim()).ok()?;
        String::from_utf8(bytes).ok()?
    } else {
        trimmed.to_string()
    };

    if let Ok(json) = serde_json::from_str::<Value>(&decoded) {
        let rt = json
            .get("refresh_token")
            .or_else(|| json.get("refreshToken"))
            .or_else(|| json.pointer("/token/refresh_token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_string();
        let project_id = json
            .get("project_id")
            .or_else(|| json.get("projectId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let is_gcp_tos = json.get("is_gcp_tos").and_then(Value::as_bool);
        let oauth_client_key = json
            .get("oauth_client_key")
            .or_else(|| json.pointer("/token/oauth_client_key"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some(ImportedLocalOAuthState {
            refresh_token: rt,
            is_gcp_tos,
            project_id,
            oauth_client_key,
        });
    }

    if decoded.starts_with("1//") && !decoded.chars().any(char::is_whitespace) {
        return Some(ImportedLocalOAuthState {
            refresh_token: decoded,
            is_gcp_tos: None,
            project_id: None,
            oauth_client_key: None,
        });
    }

    None
}

fn scan_antigravity_cli_and_acp_states() -> Vec<(&'static str, ImportedLocalOAuthState)> {
    use std::path::PathBuf;

    let mut out = Vec::new();
    let Some(home) = dirs::home_dir() else {
        return out;
    };

    // 1. Antigravity CLI (agy)
    let cli_dir = home.join(".gemini").join("antigravity-cli");
    let cli_candidates = [
        cli_dir.join("antigravity-oauth-token"),
        cli_dir.join("antigravity-oauth-token.antigravity.bak"),
        cli_dir.join("antigravity-oauth-token.bak"),
        home.join(".gemini").join("jetski-standalone-oauth-token"),
    ];
    for path in &cli_candidates {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Some(state) = parse_local_credential_payload(&content) {
                out.push(("Antigravity CLI (agy)", state));
            }
        }
    }

    // 2. Antigravity ACP IDE Plugin (`$GEMINI_HOME/antigravity-acp` or `~/.gemini/antigravity-acp`)
    let acp_dir = std::env::var("GEMINI_HOME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(|v| {
            if let Some(rest) = v.strip_prefix("~/") {
                home.join(rest)
            } else if v == "~" {
                home.clone()
            } else {
                PathBuf::from(v)
            }
        })
        .unwrap_or_else(|| home.join(".gemini"))
        .join("antigravity-acp");

    for fname in ["acp_token.json", "acp_token.json.bak"] {
        let path = acp_dir.join(fname);
        if let Ok(content) = std::fs::read_to_string(&path) {
            if let Some(state) = parse_local_credential_payload(&content) {
                out.push(("Antigravity ACP 插件", state));
            }
        }
    }

    out
}

fn collect_all_antigravity_candidate_state_dbs() -> Vec<(&'static str, std::path::PathBuf)> {
    use modules::local_account_discovery::path_dedup_key;
    use std::path::PathBuf;

    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_db = |label: &'static str, db_path: PathBuf| {
        if db_path.is_file() && seen.insert(path_dedup_key(&db_path)) {
            out.push((label, db_path));
        }
    };

    if let Ok(ide_db) = modules::db::get_db_path() {
        push_db("Antigravity IDE state.vscdb", ide_db);
    }
    if let Ok(legacy_db) = modules::antigravity_paths::legacy_state_db_path() {
        push_db("Antigravity 桌面端 state.vscdb", legacy_db);
    }
    for dir in modules::antigravity_paths::all_antigravity_user_data_dirs() {
        push_db(
            "Antigravity 本地 state.vscdb",
            dir.join("User").join("globalStorage").join("state.vscdb"),
        );
    }

    // 兼容 Antigravity-Manager 扫描的全部标准命名变体目录与便携版目录
    if let Some(config_dir) = dirs::config_dir() {
        for folder in ["Antigravity", "Antigravity IDE", "antigravity-ide", "antigravity_ide"] {
            push_db(
                "Antigravity 本地 state.vscdb",
                config_dir
                    .join(folder)
                    .join("User")
                    .join("globalStorage")
                    .join("state.vscdb"),
            );
        }
    }
    let user_cfg = modules::config::get_user_config();
    for raw_exe in [
        user_cfg.antigravity_app_path.as_str(),
        user_cfg.antigravity_legacy_app_path.as_str(),
    ] {
        let trimmed = raw_exe.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(parent) = PathBuf::from(trimmed).parent() {
            push_db(
                "Antigravity 便携版 state.vscdb",
                parent
                    .join("data")
                    .join("user-data")
                    .join("User")
                    .join("globalStorage")
                    .join("state.vscdb"),
            );
        }
    }

    // 多开实例 profile 目录（IDE + 经典版）
    if let Ok(store) = modules::instance::load_instance_store() {
        for inst in store.instances {
            let trimmed = inst.user_data_dir.trim();
            if !trimmed.is_empty() {
                push_db(
                    "Antigravity 多开实例",
                    PathBuf::from(trimmed)
                        .join("User")
                        .join("globalStorage")
                        .join("state.vscdb"),
                );
            }
        }
    }
    if let Ok(store) = modules::antigravity_legacy_instance::load_instance_store() {
        for inst in store.instances {
            let trimmed = inst.user_data_dir.trim();
            if !trimmed.is_empty() {
                push_db(
                    "Antigravity 多开实例",
                    PathBuf::from(trimmed)
                        .join("User")
                        .join("globalStorage")
                        .join("state.vscdb"),
                );
            }
        }
    }

    out
}

/// 一键扫描本机全部 Antigravity 账号来源：
/// 系统凭据、CLI (agy)、ACP 插件、IDE/桌面端及多开实例数据库、
/// VS Code 插件 SecretStorage、Antigravity Tools / Antigravity-Manager（含 V1）、CC Switch。
pub async fn import_from_all_local_sources_logic() -> Result<LocalSourcesImportResult, String> {
    use modules::local_account_discovery;
    use std::path::PathBuf;

    struct DiscoveredAntigravitySources {
        live_states: Vec<(&'static str, ImportedLocalOAuthState)>,
        extension_states: Vec<(String, ImportedLocalOAuthState)>,
        tools_files: Vec<(&'static str, PathBuf)>,
        cc_switch_entries: Vec<local_account_discovery::CcSwitchAgyAccount>,
    }

    let discovered = tokio::task::spawn_blocking(|| {
        let mut live_states: Vec<(&'static str, ImportedLocalOAuthState)> = Vec::new();

        if let Ok(Some(cred)) = modules::antigravity_credential::read_antigravity_desktop_credential()
        {
            if !cred.refresh_token.trim().is_empty() {
                live_states.push((
                    "Antigravity 桌面系统凭据",
                    ImportedLocalOAuthState {
                        refresh_token: cred.refresh_token,
                        is_gcp_tos: None,
                        project_id: None,
                        oauth_client_key: None,
                    },
                ));
            }
        }

        if let Ok(Some(cred)) = modules::antigravity_credential::read_antigravity_system_credential()
        {
            if !cred.refresh_token.trim().is_empty() {
                live_states.push((
                    "Antigravity IDE 系统凭据",
                    ImportedLocalOAuthState {
                        refresh_token: cred.refresh_token,
                        is_gcp_tos: None,
                        project_id: None,
                        oauth_client_key: None,
                    },
                ));
            }
        }

        live_states.extend(scan_antigravity_cli_and_acp_states());

        for (label, db_path) in collect_all_antigravity_candidate_state_dbs() {
            if let Ok(state) = read_state_db_oauth_state(&db_path, label) {
                live_states.push((label, state));
            }
        }

        let mut extension_states = Vec::new();
        if let Ok(ext_map) = load_extension_credentials_from_secret_storage() {
            for (email, cred) in ext_map {
                if let Some(rt) = cred.refresh_token.filter(|s| !s.trim().is_empty()) {
                    extension_states.push((
                        cred.email.unwrap_or(email),
                        ImportedLocalOAuthState {
                            refresh_token: rt,
                            is_gcp_tos: None,
                            project_id: cred.project_id,
                            oauth_client_key: None,
                        },
                    ));
                }
            }
        }

        let mut tools_files: Vec<(&'static str, PathBuf)> = Vec::new();
        let mut seen_paths: HashSet<String> = HashSet::new();
        for dir in local_account_discovery::antigravity_tools_data_dirs() {
            for file in local_account_discovery::collect_antigravity_tools_account_files(&dir) {
                if seen_paths.insert(local_account_discovery::path_dedup_key(&file)) {
                    tools_files.push(("Antigravity Tools", file));
                }
            }
        }
        for v1_dir in local_account_discovery::antigravity_v1_dirs() {
            for file in local_account_discovery::collect_antigravity_v1_account_files(&v1_dir) {
                if seen_paths.insert(local_account_discovery::path_dedup_key(&file)) {
                    tools_files.push(("Antigravity Agent V1", file));
                }
            }
        }

        let cc_switch_entries = local_account_discovery::read_cc_switch_agy_accounts();

        DiscoveredAntigravitySources {
            live_states,
            extension_states,
            tools_files,
            cc_switch_entries,
        }
    })
    .await
    .map_err(|error| format!("扫描本地 Antigravity 凭据失败: {error}"))?;

    let mut attempted_live_tokens: HashSet<String> = HashSet::new();
    let mut imported_tokens: HashSet<String> = HashSet::new();
    let mut imported_emails: HashSet<String> = HashSet::new();
    let mut imported = Vec::new();
    let mut sources = Vec::new();
    let mut failed_count = 0usize;

    let mut push_source = |label: &str| {
        if !sources.iter().any(|s| s == label) {
            sources.push(label.to_string());
        }
    };

    // 1. 先导入本机实时客户端登录态（系统凭据 / CLI / ACP / 各 state.vscdb / 多开实例）
    for (source_label, state) in discovered.live_states {
        let rt = state.refresh_token.trim().to_string();
        if rt.is_empty() || !attempted_live_tokens.insert(rt.clone()) {
            continue;
        }
        match import_from_oauth_state(state, source_label, false).await {
            Ok(account) => {
                let email_key = account.email.trim().to_lowercase();
                imported_tokens.insert(rt);
                if !account.token.refresh_token.trim().is_empty() {
                    imported_tokens.insert(account.token.refresh_token.trim().to_string());
                }
                if imported_emails.insert(email_key) {
                    push_source(source_label);
                    imported.push(account);
                }
            }
            Err(err) => {
                modules::logger::log_warn(&format!(
                    "一键扫描导入失败 ({}): {}",
                    source_label, err
                ));
                failed_count += 1;
            }
        }
    }

    // 2. 导入 Antigravity Tools / Antigravity-Manager (v1/v2/v3/v4) 本地记录的全部账号
    for (source_label, account_path) in discovered.tools_files {
        // 预先快速检查邮箱/refresh_token 去重，避免重复写入已由实时来源导入的同账号
        if let Ok(raw) = std::fs::read_to_string(&account_path) {
            let cleaned = raw.trim_start_matches('\u{feff}');
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(cleaned) {
                let rt = val
                    .pointer("/token/refresh_token")
                    .or_else(|| val.get("refresh_token"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let email = val
                    .get("email")
                    .or_else(|| val.pointer("/token/email"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_lowercase())
                    .unwrap_or_default();
                if (!rt.is_empty() && imported_tokens.contains(rt))
                    || (!email.is_empty() && imported_emails.contains(&email))
                {
                    continue;
                }
            }
        }

        match import_old_tool_account_file(&account_path, source_label).await {
            Ok(Some(account)) => {
                let email_key = account.email.trim().to_lowercase();
                if !account.token.refresh_token.trim().is_empty() {
                    imported_tokens.insert(account.token.refresh_token.trim().to_string());
                }
                if imported_emails.insert(email_key) {
                    push_source(source_label);
                    imported.push(account);
                }
            }
            Ok(None) => {}
            Err(err) => {
                modules::logger::log_warn(&format!(
                    "一键扫描导入 {} 账号失败 ({:?}): {}",
                    source_label, account_path, err
                ));
                failed_count += 1;
            }
        }
    }

    // 3. 导入 CC Switch (~/.cc-switch/agy_accounts.json) 本地记录的全部账号
    for entry in discovered.cc_switch_entries {
        let rt = entry.refresh_token.trim().to_string();
        let email_lower = entry
            .email
            .as_deref()
            .map(|e| e.trim().to_lowercase())
            .unwrap_or_default();
        if (!rt.is_empty() && imported_tokens.contains(&rt))
            || (!email_lower.is_empty() && imported_emails.contains(&email_lower))
        {
            continue;
        }
        match import_cc_switch_agy_account_entry(entry).await {
            Ok(account) => {
                let email_key = account.email.trim().to_lowercase();
                if !rt.is_empty() {
                    imported_tokens.insert(rt);
                }
                if !account.token.refresh_token.trim().is_empty() {
                    imported_tokens.insert(account.token.refresh_token.trim().to_string());
                }
                if imported_emails.insert(email_key) {
                    push_source("CC Switch");
                    imported.push(account);
                }
            }
            Err(err) => {
                modules::logger::log_warn(&format!("一键扫描导入 CC Switch 账号失败: {}", err));
                failed_count += 1;
            }
        }
    }

    // 4. 导入 VS Code 插件 SecretStorage 中的多账号凭据
    for (hint_email, state) in discovered.extension_states {
        let rt = state.refresh_token.trim().to_string();
        let email_lower = hint_email.trim().to_lowercase();
        if rt.is_empty()
            || imported_tokens.contains(&rt)
            || (!email_lower.is_empty() && imported_emails.contains(&email_lower))
        {
            continue;
        }
        match import_from_oauth_state(state.clone(), "VS Code 插件", false).await {
            Ok(account) => {
                let email_key = account.email.trim().to_lowercase();
                imported_tokens.insert(rt);
                if imported_emails.insert(email_key) {
                    push_source("VS Code 插件");
                    imported.push(account);
                }
            }
            Err(err) => {
                if is_probably_email(&hint_email) {
                    let token = models::TokenData::new(
                        String::new(),
                        rt.clone(),
                        0,
                        Some(hint_email.clone()),
                        state.project_id,
                        None,
                    );
                    if let Ok(account) = modules::upsert_account(hint_email, None, token) {
                        let email_key = account.email.trim().to_lowercase();
                        imported_tokens.insert(rt);
                        if imported_emails.insert(email_key) {
                            push_source("VS Code 插件");
                            imported.push(account);
                        }
                        continue;
                    }
                }
                modules::logger::log_warn(&format!("一键扫描导入插件账号失败: {}", err));
                failed_count += 1;
            }
        }
    }

    if imported.is_empty() {
        return Err(
            "未在本机系统凭据、Antigravity Tools / Antigravity-Manager、CC Switch、CLI (agy)、ACP 插件、VS Code 插件或 IDE/桌面端数据库中发现可用账号"
                .to_string(),
        );
    }

    modules::websocket::broadcast_data_changed("import_from_local");

    Ok(LocalSourcesImportResult {
        imported,
        sources,
        failed_count,
    })
}

async fn import_from_oauth_state(
    state: ImportedLocalOAuthState,
    source_label: &str,
    broadcast: bool,
) -> Result<models::Account, String> {
    let refresh_token = state.refresh_token.trim().to_string();
    if refresh_token.is_empty() {
        return Err(format!("{} refresh_token 为空", source_label));
    }

    modules::logger::log_info(&format!(
        "从{}获取到 refresh_token (len={})",
        source_label,
        refresh_token.len()
    ));

    // 使用 refresh_token 获取新的 access_token（优先匹配已知 OAuth client，自动在个人版 / 企业 GCP 客户端间回退识别）
    let token_response = modules::oauth::refresh_access_token_with_client(
        &refresh_token,
        state.oauth_client_key.as_deref(),
    )
    .await?;

    // 获取用户信息
    let user_info = modules::oauth::get_user_info(&token_response.access_token).await?;
    let email = user_info.email.clone();

    let is_gcp = state.is_gcp_tos.or_else(|| {
        modules::oauth::is_gcp_enterprise_client(token_response.oauth_client_key.as_deref())
            .then_some(true)
    });

    // 构建 TokenData
    let mut token = models::TokenData::new(
        token_response.access_token,
        token_response.refresh_token.unwrap_or(refresh_token),
        token_response.expires_in,
        Some(email.clone()),
        state.project_id,
        user_info.id.clone(),
    )
    .with_oauth_metadata(token_response.oauth_client_key, token_response.id_token)
    .with_granted_scopes(token_response.scope);
    token.is_gcp_tos = is_gcp;

    // 添加或更新账号
    let account = modules::upsert_account(email.clone(), user_info.get_display_name(), token)?;

    modules::logger::log_info(&format!("本地账号导入成功 ({}): {}", source_label, email));

    if broadcast {
        modules::websocket::broadcast_data_changed("import_from_local");
    }

    Ok(account)
}

pub(super) async fn import_from_local_state_db_logic() -> Result<models::Account, String> {
    modules::logger::log_info("开始从本地 Antigravity IDE 客户端导入...");
    let state = tokio::task::spawn_blocking(|| {
        let path = modules::db::get_db_path()?;
        read_state_db_oauth_state(&path, "Antigravity IDE")
    })
    .await
    .map_err(|error| format!("读取 Antigravity IDE 登录状态失败: {error}"))??;
    import_from_oauth_state(state, "Antigravity IDE state.vscdb", true).await
}

fn read_state_db_oauth_state(
    path: &std::path::Path,
    client: &str,
) -> Result<ImportedLocalOAuthState, String> {
    use base64::{engine::general_purpose, Engine as _};
    use rusqlite::{OpenFlags, OptionalExtension};

    let conn = rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("打开 {client} 数据库失败: {error}"))?;

    let project_id = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            ["antigravityUnifiedStateSync.enterprisePreferences"],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .and_then(|b64| general_purpose::STANDARD.decode(&b64).ok())
        .and_then(|blob| {
            utils::protobuf::extract_enterprise_project_id_from_unified_preferences(&blob)
        });

    // 1. 优先读取新版格式 (>= 1.16.5): antigravityUnifiedStateSync.oauthToken
    let new_data: Option<String> = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            ["antigravityUnifiedStateSync.oauthToken"],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("读取 {client} 登录状态失败: {error}"))?;

    if let Some(state_data) = new_data {
        let blob = general_purpose::STANDARD
            .decode(&state_data)
            .map_err(|e| format!("Base64 解码失败: {}", e))?;
        if let Some((refresh_token, is_gcp_tos)) =
            utils::protobuf::extract_oauth_metadata_from_unified_oauth_token(&blob)
        {
            if !refresh_token.trim().is_empty() {
                return Ok(ImportedLocalOAuthState {
                    refresh_token,
                    is_gcp_tos,
                    project_id,
                    oauth_client_key: None,
                });
            }
        }
    }

    // 2. 回退读取旧版格式 (< 1.16.5): jetskiStateSync.agentManagerInitState
    let legacy_data: Option<String> = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            ["jetskiStateSync.agentManagerInitState"],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("读取 {client} 旧版登录状态失败: {error}"))?;

    if let Some(legacy_b64) = legacy_data {
        let blob = general_purpose::STANDARD
            .decode(&legacy_b64)
            .map_err(|e| format!("旧版 Base64 解码失败: {}", e))?;
        if let Some(refresh_token) =
            utils::protobuf::extract_refresh_token_from_legacy_init_state(&blob)
        {
            if !refresh_token.trim().is_empty() {
                return Ok(ImportedLocalOAuthState {
                    refresh_token,
                    is_gcp_tos: None,
                    project_id,
                    oauth_client_key: None,
                });
            }
        }
    }

    Err(format!("未找到登录状态，请确保 {client} 客户端已登录"))
}

#[cfg(test)]
fn read_state_db_refresh_token(path: &std::path::Path, client: &str) -> Result<String, String> {
    read_state_db_oauth_state(path, client).map(|state| state.refresh_token)
}

fn nonempty_note_value(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn looks_like_google_refresh_token(value: &str) -> bool {
    value.trim().starts_with("1//")
}

fn validate_delimited_email(email: &str) -> Result<(), String> {
    if email.is_empty() || !email.contains('@') {
        return Err("账号格式无效".to_string());
    }
    let (local, domain) = email
        .split_once('@')
        .ok_or_else(|| "账号格式无效".to_string())?;
    if local.is_empty() || domain.is_empty() || !domain.contains('.') {
        return Err("账号格式无效".to_string());
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct DelimitedAccountLine {
    email: String,
    note_update: modules::account::AccountNoteUpdate,
    refresh_token: Option<String>,
}

fn parse_delimited_account_line(line: &str) -> Result<DelimitedAccountLine, String> {
    let parts: Vec<&str> = line.split("----").map(str::trim).collect();
    if parts.len() < 3 || parts.len() > 5 {
        return Err("待授权账号格式无效".to_string());
    }
    validate_delimited_email(parts[0])?;
    let email = parts[0].to_string();
    if parts.len() == 5 {
        return Ok(DelimitedAccountLine {
            email,
            note_update: modules::account::AccountNoteUpdate {
                note: None,
                account_password: nonempty_note_value(parts[1]),
                aux_email: nonempty_note_value(parts[2]),
                two_factor_secret: nonempty_note_value(parts[3]),
                phone_number: None,
                mail_url: None,
            },
            refresh_token: nonempty_note_value(parts[4]),
        });
    }
    if parts.len() == 4 && looks_like_google_refresh_token(parts[3]) {
        return Ok(DelimitedAccountLine {
            email,
            note_update: modules::account::AccountNoteUpdate {
                note: None,
                account_password: nonempty_note_value(parts[1]),
                two_factor_secret: nonempty_note_value(parts[2]),
                phone_number: None,
                mail_url: None,
                aux_email: None,
            },
            refresh_token: nonempty_note_value(parts[3]),
        });
    }
    Ok(DelimitedAccountLine {
        email,
        note_update: modules::account::AccountNoteUpdate {
            note: None,
            account_password: nonempty_note_value(parts[1]),
            two_factor_secret: nonempty_note_value(parts[2]),
            phone_number: None,
            mail_url: parts.get(3).copied().and_then(nonempty_note_value),
            aux_email: None,
        },
        refresh_token: None,
    })
}

fn find_account_by_email(email: &str) -> Result<Option<models::Account>, String> {
    Ok(modules::list_accounts()?
        .into_iter()
        .find(|account| account.email.eq_ignore_ascii_case(email)))
}

fn import_account_profile_only(
    email: String,
    note_update: modules::account::AccountNoteUpdate,
) -> Result<models::Account, String> {
    if let Some(existing) = find_account_by_email(&email)? {
        return modules::account::update_account_note(&existing.id, note_update);
    }
    modules::account::create_pending_oauth_account(email, note_update)
}

async fn import_delimited_account_line(
    parsed: DelimitedAccountLine,
) -> Result<models::Account, String> {
    if let Some(refresh_token) = parsed
        .refresh_token
        .as_deref()
        .filter(|value| looks_like_google_refresh_token(value))
        .map(str::to_string)
    {
        match modules::oauth::refresh_access_token(&refresh_token).await {
            Ok(token_response) => {
                let token = models::TokenData::new(
                    token_response.access_token,
                    token_response
                        .refresh_token
                        .unwrap_or_else(|| refresh_token.clone()),
                    token_response.expires_in,
                    Some(parsed.email.clone()),
                    None,
                    None,
                )
                .with_oauth_metadata(token_response.oauth_client_key, token_response.id_token)
                .with_granted_scopes(token_response.scope);
                let account = modules::upsert_account(parsed.email.clone(), None, token)?;
                return modules::account::update_account_note(&account.id, parsed.note_update);
            }
            Err(error) => {
                modules::logger::log_error(&format!(
                    "刷新 Token 失败 {}，改为只导入账号资料: {}",
                    parsed.email, error
                ));
            }
        }
    }
    import_account_profile_only(parsed.email, parsed.note_update)
}

/// 从 JSON 导入账号
pub async fn import_from_json_logic(json_content: String) -> Result<Vec<models::Account>, String> {
    modules::logger::log_info("开始从 JSON 导入账号...");

    let trimmed = json_content.trim();
    if trimmed.contains("----") && !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        let mut imported = Vec::new();
        for (index, line) in trimmed
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .enumerate()
        {
            let parsed = parse_delimited_account_line(line)
                .map_err(|error| format!("第 {} 行{}", index + 1, error))?;
            imported.push(import_delimited_account_line(parsed).await?);
        }
        modules::logger::log_info(&format!("分隔行导入完成，共导入 {} 个账号", imported.len()));
        if !imported.is_empty() {
            modules::websocket::broadcast_data_changed("import_from_json");
        }
        return Ok(imported);
    }

    // 简化格式: [{"email": "xxx", "refresh_token": "..."}]
    #[derive(Debug, serde::Deserialize)]
    struct SimpleAccount {
        #[serde(default)]
        email: Option<String>,
        #[serde(default, alias = "refreshToken")]
        refresh_token: Option<String>,
        #[serde(default, alias = "pendingOAuth")]
        pending_oauth: bool,
        #[serde(default, alias = "authorizationStatus")]
        authorization_status: Option<String>,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(
            default,
            alias = "account_note",
            alias = "accountNote",
            alias = "note",
            alias = "remark"
        )]
        notes: Option<String>,
        #[serde(
            default,
            alias = "twoFactorSecret",
            alias = "account_two_factor_secret",
            alias = "accountTwoFactorSecret"
        )]
        two_factor_secret: Option<String>,
        #[serde(default, alias = "accountPassword", alias = "password")]
        account_password: Option<String>,
        #[serde(
            default,
            alias = "phoneNumber",
            alias = "account_phone_number",
            alias = "accountPhoneNumber"
        )]
        phone_number: Option<String>,
        #[serde(
            default,
            alias = "mailUrl",
            alias = "mail_address",
            alias = "mailAddress",
            alias = "mail_query_url",
            alias = "mailQueryUrl"
        )]
        mail_url: Option<String>,
        #[serde(
            default,
            alias = "auxEmail",
            alias = "backup_email",
            alias = "backupEmail",
            alias = "recovery_email",
            alias = "recoveryEmail"
        )]
        aux_email: Option<String>,
    }

    // 尝试解析为简化格式数组
    let simple_accounts: Result<Vec<SimpleAccount>, _> = serde_json::from_str(&json_content)
        .or_else(|_| {
            // 单个简化账号
            serde_json::from_str::<SimpleAccount>(&json_content).map(|a| vec![a])
        });

    if let Ok(accounts) = simple_accounts {
        let mut imported = Vec::new();

        for simple in accounts {
            modules::logger::log_info(&format!(
                "正在导入账号: {}",
                simple.email.as_deref().unwrap_or("<auto>")
            ));

            let has_pending_authorization_status = simple
                .authorization_status
                .as_deref()
                .map(str::trim)
                .map(|value| {
                    value.eq_ignore_ascii_case("pending")
                        || value.eq_ignore_ascii_case("pending_oauth")
                })
                .unwrap_or(false);
            if simple.pending_oauth
                || has_pending_authorization_status
                || simple
                    .refresh_token
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .is_empty()
            {
                let Some(email) = simple.email.clone().filter(|value| value.contains('@')) else {
                    continue;
                };
                match modules::account::create_pending_oauth_account_with_tags(
                    email,
                    modules::account::AccountNoteUpdate {
                        note: simple.notes,
                        two_factor_secret: simple.two_factor_secret,
                        account_password: simple.account_password,
                        phone_number: simple.phone_number,
                        mail_url: simple.mail_url,
                        aux_email: simple.aux_email,
                    },
                    simple.tags,
                ) {
                    Ok(account) => imported.push(account),
                    Err(error) => {
                        modules::logger::log_error(&format!("保存待授权账号失败: {}", error))
                    }
                }
                continue;
            }
            let refresh_token = simple.refresh_token.clone().unwrap_or_default();
            // 使用 refresh_token 获取 access_token
            match modules::oauth::refresh_access_token(&refresh_token).await {
                Ok(token_response) => {
                    let email = match simple
                        .email
                        .clone()
                        .filter(|value| !value.trim().is_empty())
                    {
                        Some(email) => email,
                        None => match modules::oauth::get_user_info(&token_response.access_token)
                            .await
                        {
                            Ok(info) => info.email,
                            Err(error) => {
                                modules::logger::log_error(&format!(
                                    "自动识别导入账号邮箱失败: {}",
                                    error
                                ));
                                continue;
                            }
                        },
                    };
                    // 构建 TokenData
                    let token = models::TokenData::new(
                        token_response.access_token,
                        token_response.refresh_token.unwrap_or(refresh_token),
                        token_response.expires_in,
                        Some(email.clone()),
                        None,
                        None,
                    )
                    .with_oauth_metadata(token_response.oauth_client_key, token_response.id_token)
                    .with_granted_scopes(token_response.scope);

                    match modules::upsert_account(email.clone(), None, token) {
                        Ok(mut new_account) => {
                            if !simple.tags.is_empty() {
                                if let Ok(acc) = modules::account::update_account_tags(
                                    &new_account.id,
                                    simple.tags,
                                ) {
                                    new_account = acc;
                                }
                            }
                            let note_update = modules::account::AccountNoteUpdate {
                                note: simple.notes,
                                two_factor_secret: simple.two_factor_secret,
                                account_password: simple.account_password,
                                phone_number: simple.phone_number,
                                mail_url: simple.mail_url,
                                aux_email: simple.aux_email,
                            };
                            match modules::account::update_account_note(
                                &new_account.id,
                                note_update,
                            ) {
                                Ok(acc) => new_account = acc,
                                Err(error) => {
                                    modules::logger::log_error(&format!(
                                        "保存账号备注失败 {}: {}",
                                        new_account.email, error
                                    ));
                                    continue;
                                }
                            }
                            modules::logger::log_info(&format!(
                                "导入账号成功: {}",
                                new_account.email
                            ));
                            imported.push(new_account);
                        }
                        Err(e) => {
                            modules::logger::log_error(&format!("保存账号失败 {}: {}", email, e));
                        }
                    }
                }
                Err(e) => {
                    modules::logger::log_error(&format!(
                        "刷新 Token 失败 {}: {}",
                        simple.email.as_deref().unwrap_or("<auto>"),
                        e
                    ));
                }
            }
        }

        modules::logger::log_info(&format!("JSON 导入完成，共导入 {} 个账号", imported.len()));
        return Ok(imported);
    }

    // 尝试解析为完整账号格式（向后兼容）
    let accounts: Vec<models::Account> = serde_json::from_str(&json_content)
        .or_else(|_| serde_json::from_str::<models::Account>(&json_content).map(|a| vec![a]))
        .map_err(|e| format!("JSON 格式错误: {}", e))?;

    let mut imported = Vec::new();

    for old_account in accounts {
        match modules::upsert_account(
            old_account.email.clone(),
            old_account.name.clone(),
            old_account.token.clone(),
        ) {
            Ok(mut new_account) => {
                if !old_account.tags.is_empty() {
                    if let Ok(acc) =
                        modules::account::update_account_tags(&new_account.id, old_account.tags)
                    {
                        new_account = acc;
                    }
                }
                match modules::account::update_account_note(
                    &new_account.id,
                    modules::account::AccountNoteUpdate {
                        note: old_account.notes,
                        two_factor_secret: old_account.two_factor_secret,
                        account_password: old_account.account_password,
                        phone_number: old_account.phone_number,
                        mail_url: old_account.mail_url,
                        aux_email: old_account.aux_email,
                    },
                ) {
                    Ok(acc) => new_account = acc,
                    Err(error) => {
                        modules::logger::log_error(&format!(
                            "保存账号备注失败 {}: {}",
                            new_account.email, error
                        ));
                        continue;
                    }
                }
                modules::logger::log_info(&format!("导入账号: {}", new_account.email));
                imported.push(new_account);
            }
            Err(e) => {
                modules::logger::log_error(&format!("导入账号失败 {}: {}", old_account.email, e));
            }
        }
    }

    modules::logger::log_info(&format!("JSON 导入完成，共导入 {} 个账号", imported.len()));

    // 广播数据变更通知
    if !imported.is_empty() {
        modules::websocket::broadcast_data_changed("import_from_json");
    }

    Ok(imported)
}

#[derive(serde::Serialize, Clone)]
pub struct FileImportResult {
    pub imported: Vec<models::Account>,
    pub failed: Vec<FileImportFailure>,
}

#[derive(serde::Serialize, Clone)]
pub struct FileImportFailure {
    pub email: String,
    pub error: String,
}

/// 从本地文件导入账号（支持多种 JSON 格式）
pub async fn import_from_files_logic(file_paths: Vec<String>) -> Result<FileImportResult, String> {
    use std::fs;
    use std::path::Path;

    if file_paths.is_empty() {
        return Err("未选择任何文件".to_string());
    }

    modules::logger::log_info(&format!("开始从 {} 个文件导入账号...", file_paths.len()));

    // 收集所有候选条目
    let mut candidates: Vec<ImportEntry> = Vec::new();

    for file_path in &file_paths {
        let path = Path::new(file_path);
        let content = match fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                modules::logger::log_error(&format!("读取文件失败 {:?}: {}", file_path, e));
                continue;
            }
        };

        let trimmed = content.trim();
        if trimmed.is_empty() {
            continue;
        }

        // 从文件名推断 email
        let filename_email = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.replace("_at_", "@").replace("_AT_", "@"))
            .filter(|s| s.contains('@'));

        // 尝试解析为 JSON
        let parsed: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                modules::logger::log_error(&format!("JSON 解析失败 {:?}: {}", file_path, e));
                continue;
            }
        };

        match parsed {
            serde_json::Value::Array(arr) => {
                // Format B: JSON 数组
                for item in arr {
                    if let Some(entry) = extract_import_entry(&item, &filename_email) {
                        candidates.push(entry);
                    }
                }
            }
            serde_json::Value::Object(_) => {
                // Format A / D: 单个对象
                if let Some(entry) = extract_import_entry(&parsed, &filename_email) {
                    candidates.push(entry);
                }
            }
            _ => {
                modules::logger::log_error(&format!("不支持的 JSON 格式 {:?}", file_path));
            }
        }
    }

    if candidates.is_empty() {
        return Err("未找到有效的 refresh_token".to_string());
    }

    modules::logger::log_info(&format!(
        "发现 {} 个候选账号，开始导入...",
        candidates.len()
    ));

    let mut imported = Vec::new();
    let mut failed: Vec<FileImportFailure> = Vec::new();
    let total = candidates.len();

    for (index, entry) in candidates.into_iter().enumerate() {
        // 发送进度事件
        if let Some(app_handle) = crate::get_app_handle() {
            let _ = app_handle.emit(
                "accounts:file-import-progress",
                serde_json::json!({
                    "current": index + 1,
                    "total": total,
                    "email": entry.email.as_deref().unwrap_or(""),
                }),
            );
        }

        let Some(refresh_token) = entry.refresh_token else {
            let email = entry.email.unwrap_or_default();
            match modules::account::create_pending_oauth_account_with_tags(
                email.clone(),
                entry.note_update,
                entry.tags,
            ) {
                Ok(account) => imported.push(account),
                Err(error) => {
                    modules::logger::log_error(&format!("保存待授权账号失败 {}: {}", email, error));
                    failed.push(FileImportFailure { email, error });
                }
            }
            continue;
        };

        // 使用 refresh_token 获取 access_token
        match modules::oauth::refresh_access_token(&refresh_token).await {
            Ok(token_response) => {
                // 尝试获取用户信息以确定 email
                let email = if let Some(ref e) = entry.email {
                    e.clone()
                } else {
                    match modules::oauth::get_user_info(&token_response.access_token).await {
                        Ok(info) => info.email,
                        Err(e) => {
                            modules::logger::log_error(&format!(
                                "获取用户信息失败，跳过此条目: {}",
                                e
                            ));
                            continue;
                        }
                    }
                };

                let token = models::TokenData::new(
                    token_response.access_token,
                    token_response.refresh_token.unwrap_or(refresh_token),
                    token_response.expires_in,
                    Some(email.clone()),
                    None,
                    None,
                )
                .with_oauth_metadata(token_response.oauth_client_key, token_response.id_token)
                .with_granted_scopes(token_response.scope);

                match modules::upsert_account(email.clone(), None, token) {
                    Ok(mut new_account) => {
                        if !entry.tags.is_empty() {
                            if let Ok(acc) =
                                modules::account::update_account_tags(&new_account.id, entry.tags)
                            {
                                new_account = acc;
                            }
                        }
                        match modules::account::update_account_note(
                            &new_account.id,
                            entry.note_update,
                        ) {
                            Ok(acc) => new_account = acc,
                            Err(error) => {
                                let msg = format!("保存账号备注失败: {}", error);
                                modules::logger::log_error(&format!("{}: {}", email, msg));
                                failed.push(FileImportFailure { email, error: msg });
                                continue;
                            }
                        }
                        modules::logger::log_info(&format!("导入账号成功: {}", new_account.email));
                        imported.push(new_account);
                    }
                    Err(e) => {
                        let msg = format!("保存失败: {}", e);
                        modules::logger::log_error(&format!("保存账号失败 {}: {}", email, msg));
                        failed.push(FileImportFailure { email, error: msg });
                    }
                }
            }
            Err(e) => {
                let label = entry.email.as_deref().unwrap_or("unknown").to_string();
                let msg = format!("Token 刷新失败: {}", e);
                modules::logger::log_error(&format!("{}: {}", label, msg));
                failed.push(FileImportFailure {
                    email: label,
                    error: msg,
                });
            }
        }
    }

    modules::logger::log_info(&format!(
        "文件导入完成，成功 {} 个，失败 {} 个",
        imported.len(),
        failed.len()
    ));

    if !imported.is_empty() {
        modules::websocket::broadcast_data_changed("import_from_files");
    }

    Ok(FileImportResult { imported, failed })
}

struct ImportEntry {
    email: Option<String>,
    refresh_token: Option<String>,
    tags: Vec<String>,
    note_update: modules::account::AccountNoteUpdate,
}

/// 从 JSON 值中提取 ImportEntry
fn extract_import_entry(
    value: &serde_json::Value,
    fallback_email: &Option<String>,
) -> Option<ImportEntry> {
    let obj = value.as_object()?;

    let pending_oauth = obj
        .get("pending_oauth")
        .or_else(|| obj.get("pendingOAuth"))
        .and_then(|value| value.as_bool())
        .unwrap_or(false);

    // 提取 refresh_token：顶层 或 token.refresh_token
    let refresh_token = obj
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .or_else(|| {
            obj.get("token")
                .and_then(|t| t.get("refresh_token"))
                .and_then(|v| v.as_str())
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let refresh_token = if pending_oauth {
        None
    } else {
        Some(refresh_token?)
    };

    // 提取 email：顶层
    let email = obj
        .get("email")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| fallback_email.clone());

    let tags = obj
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|val| val.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<String>>()
        })
        .unwrap_or_default();

    let read_string = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| obj.get(*key).and_then(|value| value.as_str()))
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let notes = read_string(&["notes", "note", "account_note", "accountNote", "remark"]);
    let two_factor_secret = read_string(&[
        "two_factor_secret",
        "twoFactorSecret",
        "account_two_factor_secret",
        "accountTwoFactorSecret",
    ]);
    let account_password = read_string(&["account_password", "accountPassword", "password"]);
    let phone_number = read_string(&[
        "phone_number",
        "phoneNumber",
        "account_phone_number",
        "accountPhoneNumber",
    ]);
    let mail_url = read_string(&[
        "mail_url",
        "mailUrl",
        "mail_address",
        "mailAddress",
        "mail_query_url",
        "mailQueryUrl",
    ]);
    let aux_email = read_string(&[
        "aux_email",
        "auxEmail",
        "backup_email",
        "backupEmail",
        "recovery_email",
        "recoveryEmail",
    ]);

    Some(ImportEntry {
        email,
        refresh_token,
        tags,
        note_update: modules::account::AccountNoteUpdate {
            note: notes,
            two_factor_secret,
            account_password,
            phone_number,
            mail_url,
            aux_email,
        },
    })
}

/// 从 VS Code SecretStorage 导入插件账号
pub async fn import_from_extension_credentials(
    app: Option<&tauri::AppHandle>,
) -> Result<usize, String> {
    let parsed_accounts = load_extension_credentials_from_secret_storage()?;

    if parsed_accounts.is_empty() {
        return Ok(0);
    }

    // 现有账号邮箱，用于“仅新增”导入（已存在账号一律跳过，不覆盖）
    let existing_accounts = modules::list_accounts()?;
    let mut existing_emails = HashSet::new();
    for acc in existing_accounts {
        existing_emails.insert(acc.email.trim().to_lowercase());
    }

    let mut imported_count = 0;
    let mut imported_account_ids: Vec<String> = Vec::new();
    let candidates: Vec<(String, ExtensionCredential)> = parsed_accounts.into_iter().collect();
    let total_candidates = candidates.len();

    for (index, (key, item)) in candidates.into_iter().enumerate() {
        let email = item.email.unwrap_or_else(|| key.clone());
        emit_extension_import_progress(app, "import", index + 1, total_candidates, Some(&email));
        let refresh_token = match item.refresh_token {
            Some(token) if !token.trim().is_empty() => token,
            _ => continue,
        };

        if existing_emails.contains(&email.trim().to_lowercase()) {
            modules::logger::log_info(&format!("插件导入跳过已存在账号: {}", email));
            continue;
        }

        match modules::oauth::refresh_access_token(&refresh_token).await {
            Ok(token_response) => {
                let user_info = modules::oauth::get_user_info(&token_response.access_token).await?;
                let token = models::TokenData::new(
                    token_response.access_token,
                    token_response.refresh_token.unwrap_or(refresh_token),
                    token_response.expires_in,
                    Some(user_info.email.clone()),
                    item.project_id.clone(),
                    None,
                )
                .with_oauth_metadata(token_response.oauth_client_key, token_response.id_token)
                .with_granted_scopes(token_response.scope);

                match modules::add_account(
                    user_info.email.clone(),
                    user_info.get_display_name(),
                    token,
                ) {
                    Ok(account) => {
                        imported_count += 1;
                        imported_account_ids.push(account.id.clone());
                        existing_emails.insert(account.email.trim().to_lowercase());
                    }
                    Err(e) => {
                        modules::logger::log_error(&format!("导入账号失败 {}: {}", email, e));
                    }
                }
            }
            Err(e) => {
                modules::logger::log_error(&format!("刷新 Token 失败 {}: {}", email, e));
            }
        }
    }

    let total_refresh = imported_account_ids.len();
    for (index, account_id) in imported_account_ids.into_iter().enumerate() {
        let mut account = match modules::load_account(&account_id) {
            Ok(value) => value,
            Err(e) => {
                modules::logger::log_warn(&format!("导入后加载账号失败 {}: {}", account_id, e));
                continue;
            }
        };
        emit_extension_import_progress(
            app,
            "quota",
            index + 1,
            total_refresh,
            Some(&account.email),
        );
        match modules::fetch_quota_with_fresh_token(&mut account, true).await {
            Ok(quota) => {
                if let Err(e) = modules::update_account_quota(&account, quota) {
                    modules::logger::log_warn(&format!(
                        "导入后刷新订阅失败 {}: {}",
                        account.email, e
                    ));
                }
            }
            Err(e) => {
                modules::logger::log_warn(&format!("导入后刷新配额失败 {}: {}", account.email, e));
            }
        }
    }

    if imported_count > 0 {
        modules::websocket::broadcast_data_changed("extension_sync");
    }

    Ok(imported_count)
}

#[cfg(test)]
mod account_note_import_tests {
    use super::*;
    use std::fs;

    #[test]
    fn local_import_reads_only_the_selected_client_database() {
        use base64::{engine::general_purpose, Engine as _};

        let root = tempfile::tempdir().unwrap();
        let desktop = root.path().join("Antigravity.vscdb");
        let ide = root.path().join("Antigravity IDE.vscdb");
        for (path, token) in [(&desktop, "desktop-login"), (&ide, "ide-login")] {
            let connection = rusqlite::Connection::open(path).unwrap();
            connection
                .execute("CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)", [])
                .unwrap();
            let payload = utils::protobuf::create_oauth_info("fixture-access", token, 1);
            let topic = utils::protobuf::create_unified_topic_entry("oauthTokenInfoSentinelKey", &payload);
            connection
                .execute(
                    "INSERT INTO ItemTable (key, value) VALUES ('antigravityUnifiedStateSync.oauthToken', ?)",
                    [general_purpose::STANDARD.encode(topic)],
                )
                .unwrap();
        }
        assert_eq!(read_state_db_refresh_token(&desktop, "Antigravity").unwrap(), "desktop-login");
        assert_eq!(read_state_db_refresh_token(&ide, "Antigravity IDE").unwrap(), "ide-login");
        fs::remove_file(&desktop).unwrap();
        assert!(read_state_db_refresh_token(&desktop, "Antigravity").is_err());
        assert!(!desktop.exists());
        assert_eq!(read_state_db_refresh_token(&ide, "Antigravity IDE").unwrap(), "ide-login");
    }

    fn with_test_data_dir<T>(name: &str, run: impl FnOnce() -> T) -> T {
        let _lock = crate::modules::test_support::env_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let data_dir = std::env::temp_dir().join(format!(
            "{}-{}-{}",
            name,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&data_dir);
        fs::create_dir_all(&data_dir).expect("create test data dir");
        std::env::set_var("COCKPIT_TOOLS_TEST_DATA_DIR", &data_dir);
        let result = run();
        std::env::remove_var("COCKPIT_TOOLS_TEST_DATA_DIR");
        let _ = fs::remove_dir_all(&data_dir);
        result
    }

    #[test]
    fn import_pending_oauth_json_preserves_tags_and_notes() {
        with_test_data_dir("antigravity-pending-json-import-test", || {
            let runtime = tokio::runtime::Runtime::new().expect("create runtime");
            let accounts = runtime
                .block_on(import_from_json_logic(
                    r#"{
                      "email": "pending-json@example.com",
                      "pending_oauth": true,
                      "tags": ["test", "work"],
                      "notes": "delivery note",
                      "account_password": "password-1",
                      "two_factor_secret": "JBSWY3DPEHPK3PXP",
                      "phone_number": "13800000000",
                      "mail_url": "https://mail.example.test/inbox"
                    }"#
                    .to_string(),
                ))
                .expect("import pending JSON");
            assert_eq!(accounts.len(), 1);
            let account = &accounts[0];
            assert!(account.pending_oauth);
            assert_eq!(account.tags, ["test", "work"]);
            assert_eq!(account.notes.as_deref(), Some("delivery note"));
            assert_eq!(account.account_password.as_deref(), Some("password-1"));
            assert_eq!(
                account.two_factor_secret.as_deref(),
                Some("JBSWY3DPEHPK3PXP")
            );
            assert_eq!(account.phone_number.as_deref(), Some("13800000000"));
            assert_eq!(
                account.mail_url.as_deref(),
                Some("https://mail.example.test/inbox")
            );
        });
    }

    #[test]
    fn pending_oauth_file_round_trip_preserves_tags_and_notes() {
        with_test_data_dir("antigravity-pending-file-import-test", || {
            let data_dir = std::env::var_os("COCKPIT_TOOLS_TEST_DATA_DIR").unwrap();
            let data_dir = std::path::Path::new(&data_dir);
            let source = modules::account::create_pending_oauth_account_with_tags(
                "pending-file@example.test".to_string(),
                modules::account::AccountNoteUpdate {
                    note: Some("delivery note".to_string()),
                    ..Default::default()
                },
                vec!["work".to_string()],
            )
            .expect("create source account");
            let runtime = tokio::runtime::Runtime::new().expect("create runtime");
            let json = runtime
                .block_on(crate::commands::import::export_accounts(vec![source.id]))
                .expect("export source account");
            let path = data_dir.join("accounts_export.json");
            fs::write(&path, json).expect("write account export");

            std::env::set_var("COCKPIT_TOOLS_TEST_DATA_DIR", data_dir.join("restored"));
            let result = runtime
                .block_on(import_from_files_logic(vec![path.to_string_lossy().into_owned()]))
                .expect("import account file");
            assert!(result.failed.is_empty(), "{}", serde_json::json!(result.failed));
            assert_eq!(result.imported.len(), 1);
            let account = modules::account::load_account(&result.imported[0].id).unwrap();
            assert!(account.pending_oauth);
            assert_eq!(account.tags, ["work"]);
            assert_eq!(account.notes.as_deref(), Some("delivery note"));
        });
    }

    #[test]
    fn import_pending_oauth_delimited_line_preserves_fields() {
        with_test_data_dir("antigravity-pending-line-import-test", || {
            let runtime = tokio::runtime::Runtime::new().expect("create runtime");
            let accounts = runtime
                .block_on(import_from_json_logic(
                    "line@example.com----password-2----JBSWY3DPEHPK3PXP----https://mail.example.test/open"
                        .to_string(),
                ))
                .expect("import pending line");
            assert_eq!(accounts.len(), 1);
            let account = &accounts[0];
            assert!(account.pending_oauth);
            assert_eq!(account.account_password.as_deref(), Some("password-2"));
            assert_eq!(
                account.two_factor_secret.as_deref(),
                Some("JBSWY3DPEHPK3PXP")
            );
            assert_eq!(
                account.mail_url.as_deref(),
                Some("https://mail.example.test/open")
            );
        });
    }

    #[test]
    fn parse_delimited_credential_line_maps_aux_email_and_refresh_token() {
        let parsed = super::parse_delimited_account_line(
            "user@example.com----pwd123----backup@smailbox.us----JBSWY3DPEHPK3PXP----1//05abcTOKEN",
        )
        .expect("parse 5-part line");
        assert_eq!(parsed.email, "user@example.com");
        assert_eq!(
            parsed.note_update.account_password.as_deref(),
            Some("pwd123")
        );
        assert_eq!(
            parsed.note_update.aux_email.as_deref(),
            Some("backup@smailbox.us")
        );
        assert_eq!(
            parsed.note_update.two_factor_secret.as_deref(),
            Some("JBSWY3DPEHPK3PXP")
        );
        assert_eq!(parsed.refresh_token.as_deref(), Some("1//05abcTOKEN"));
        assert!(parsed.note_update.mail_url.is_none());
    }

    #[test]
    fn import_credential_line_without_rt_saves_account_profile() {
        with_test_data_dir("antigravity-credential-line-profile-only-test", || {
            let runtime = tokio::runtime::Runtime::new().expect("create runtime");
            let accounts = runtime
                .block_on(import_from_json_logic(
                    "profile@example.com----pwd----aux@smailbox.us----JBSWY3DPEHPK3PXP----"
                        .to_string(),
                ))
                .expect("import profile-only line");
            assert_eq!(accounts.len(), 1);
            let account = &accounts[0];
            assert!(account.pending_oauth);
            assert_eq!(account.account_password.as_deref(), Some("pwd"));
            assert_eq!(account.aux_email.as_deref(), Some("aux@smailbox.us"));
            assert_eq!(
                account.two_factor_secret.as_deref(),
                Some("JBSWY3DPEHPK3PXP")
            );
        });
    }

    #[test]
    fn read_state_db_oauth_state_supports_unified_with_gcp_project_and_legacy_protobuf() {
        use base64::{engine::general_purpose, Engine as _};

        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Unified state.vscdb with enterpriseGcpProjectId & is_gcp_tos
        let unified_path = dir.path().join("unified.vscdb");
        {
            let conn = rusqlite::Connection::open(&unified_path).unwrap();
            conn.execute(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)",
                [],
            )
            .unwrap();
            let oauth_info = utils::protobuf::create_oauth_info_with_metadata(
                "acc-1",
                "1//0gUnifiedRT",
                1_800_000_000,
                Some(true),
                None,
                None,
            );
            let oauth_topic =
                utils::protobuf::create_unified_topic_entry("oauthTokenInfoSentinelKey", &oauth_info);
            let proj_payload = utils::protobuf::create_string_value_payload("my-gcp-project-42");
            let proj_topic =
                utils::protobuf::create_unified_topic_entry("enterpriseGcpProjectId", &proj_payload);
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                [
                    "antigravityUnifiedStateSync.oauthToken",
                    &general_purpose::STANDARD.encode(oauth_topic),
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                [
                    "antigravityUnifiedStateSync.enterprisePreferences",
                    &general_purpose::STANDARD.encode(proj_topic),
                ],
            )
            .unwrap();
        }
        let unified = read_state_db_oauth_state(&unified_path, "test").unwrap();
        assert_eq!(unified.refresh_token, "1//0gUnifiedRT");
        assert_eq!(unified.is_gcp_tos, Some(true));
        assert_eq!(unified.project_id.as_deref(), Some("my-gcp-project-42"));

        // 2. Legacy state.vscdb (`jetskiStateSync.agentManagerInitState`)
        let legacy_path = dir.path().join("legacy.vscdb");
        {
            let conn = rusqlite::Connection::open(&legacy_path).unwrap();
            conn.execute(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)",
                [],
            )
            .unwrap();
            let oauth_info = utils::protobuf::create_oauth_info("acc-2", "1//0gLegacyRT", 1_800_000_000);
            let init_state = utils::protobuf::encode_len_delim_field(6, &oauth_info);
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                [
                    "jetskiStateSync.agentManagerInitState",
                    &general_purpose::STANDARD.encode(init_state),
                ],
            )
            .unwrap();
        }
        let legacy = read_state_db_oauth_state(&legacy_path, "test").unwrap();
        assert_eq!(legacy.refresh_token, "1//0gLegacyRT");
    }

    #[test]
    fn parse_local_credential_payload_handles_json_go_keyring_and_raw_rt() {
        use base64::{engine::general_purpose, Engine as _};

        let json_state = parse_local_credential_payload(
            r#"{"refresh_token":"1//0gJsonRT","project_id":"proj-1"}"#,
        )
        .unwrap();
        assert_eq!(json_state.refresh_token, "1//0gJsonRT");
        assert_eq!(json_state.project_id.as_deref(), Some("proj-1"));

        let b64 = general_purpose::STANDARD
            .encode(r#"{"refreshToken":"1//0gKeyringRT"}"#.as_bytes());
        let kr_state = parse_local_credential_payload(&format!("go-keyring-base64:{b64}")).unwrap();
        assert_eq!(kr_state.refresh_token, "1//0gKeyringRT");

        let raw_state = parse_local_credential_payload("1//0gRawToken123").unwrap();
        assert_eq!(raw_state.refresh_token, "1//0gRawToken123");
    }

    #[test]
    fn extract_old_tool_fallback_handles_v1_protobuf_and_manager_json() {
        use base64::{engine::general_purpose, Engine as _};

        // 1. Antigravity-Manager V1 backup with jetskiStateSync.agentManagerInitState
        let oauth_info = utils::protobuf::create_oauth_info("acc-v1", "1//0gV1LegacyRT", 1_800_000_000);
        let init_state = utils::protobuf::encode_len_delim_field(6, &oauth_info);
        let v1_json = serde_json::json!({
            "email": "v1@example.com",
            "jetskiStateSync.agentManagerInitState": general_purpose::STANDARD.encode(init_state),
        })
        .to_string();
        let (email, _name, state) = extract_old_tool_fallback_oauth_state(&v1_json).unwrap();
        assert_eq!(email.as_deref(), Some("v1@example.com"));
        assert_eq!(state.refresh_token, "1//0gV1LegacyRT");

        // 2. Antigravity-Manager v3/v4 account json with enterprise GCP metadata
        let v4_json = serde_json::json!({
            "email": "corp@company.com",
            "name": "Corp User",
            "token": {
                "refresh_token": "1//0gCorpRT",
                "project_id": "gcp-enterprise-1",
                "is_gcp_tos": true
            }
        })
        .to_string();
        let (email2, name2, state2) = extract_old_tool_fallback_oauth_state(&v4_json).unwrap();
        assert_eq!(email2.as_deref(), Some("corp@company.com"));
        assert_eq!(name2.as_deref(), Some("Corp User"));
        assert_eq!(state2.refresh_token, "1//0gCorpRT");
        assert_eq!(state2.project_id.as_deref(), Some("gcp-enterprise-1"));
        assert_eq!(state2.is_gcp_tos, Some(true));
    }

    #[test]
    fn import_old_tool_account_file_preserves_manager_v4_fields_offline() {
        with_test_data_dir("antigravity-tools-v4-offline-test", || {
            let data_dir = std::env::var_os("COCKPIT_TOOLS_TEST_DATA_DIR").unwrap();
            let tools_dir = std::path::Path::new(&data_dir).join("mock_antigravity_tools");
            let accounts_dir = tools_dir.join("accounts");
            fs::create_dir_all(&accounts_dir).expect("create mock tools dir");

            let acc1_path = accounts_dir.join("acc-1.json");
            fs::write(
                &acc1_path,
                serde_json::json!({
                    "id": "acc-1",
                    "email": "enterprise@example.test",
                    "name": "Enterprise User",
                    "token": {
                        "access_token": "ya29.ent",
                        "refresh_token": "1//0gEntRT",
                        "expires_in": 3599,
                        "expiry_timestamp": 1_900_000_000i64,
                        "project_id": "proj-ent-1",
                        "oauth_client_key": "antigravity_enterprise",
                        "is_gcp_tos": false
                    }
                })
                .to_string(),
            )
            .expect("write acc-1");

            let acc2_path = accounts_dir.join("acc-2.json");
            fs::write(
                &acc2_path,
                serde_json::json!({
                    "email": "minimal@example.test",
                    "token": {
                        "refresh_token": "1//0gMinRT"
                    }
                })
                .to_string(),
            )
            .expect("write acc-2");

            let runtime = tokio::runtime::Runtime::new().expect("create runtime");
            let imported1 = runtime
                .block_on(import_old_tool_account_file(&acc1_path, "Antigravity Tools"))
                .expect("import acc-1")
                .expect("acc-1 account");
            let imported2 = runtime
                .block_on(import_old_tool_account_file(&acc2_path, "Antigravity Tools"))
                .expect("import acc-2")
                .expect("acc-2 account");

            assert_eq!(imported1.email, "enterprise@example.test");
            assert_eq!(imported1.name.as_deref(), Some("Enterprise User"));
            assert_eq!(imported1.token.refresh_token, "1//0gEntRT");
            assert_eq!(imported1.token.project_id.as_deref(), Some("proj-ent-1"));
            assert_eq!(
                imported1.token.oauth_client_key.as_deref(),
                Some("antigravity_enterprise")
            );
            assert_eq!(imported1.token.is_gcp_tos, Some(false));

            assert_eq!(imported2.email, "minimal@example.test");
            assert_eq!(imported2.token.refresh_token, "1//0gMinRT");

            let all = modules::list_accounts().expect("list accounts");
            assert_eq!(all.len(), 2);
        });
    }

    #[test]
    fn import_cc_switch_agy_account_entry_upserts_account_offline() {
        with_test_data_dir("antigravity-cc-switch-offline-test", || {
            let entry = modules::local_account_discovery::CcSwitchAgyAccount {
                email: Some("ccswitch@example.test".to_string()),
                name: Some("CC Switch User".to_string()),
                access_token: Some("ya29.cc".to_string()),
                refresh_token: "1//0gCcSwitchRT".to_string(),
                id_token: Some("eyJ.test.id".to_string()),
                project_id: Some("proj-cc-1".to_string()),
                is_gcp_tos: Some(true),
            };
            let runtime = tokio::runtime::Runtime::new().expect("create runtime");
            let account = runtime
                .block_on(import_cc_switch_agy_account_entry(entry))
                .expect("import cc switch entry");
            assert_eq!(account.email, "ccswitch@example.test");
            assert_eq!(account.name.as_deref(), Some("CC Switch User"));
            assert_eq!(account.token.refresh_token, "1//0gCcSwitchRT");
            assert_eq!(account.token.project_id.as_deref(), Some("proj-cc-1"));
            assert_eq!(account.token.id_token.as_deref(), Some("eyJ.test.id"));
            assert_eq!(account.token.is_gcp_tos, Some(true));
        });
    }
}
