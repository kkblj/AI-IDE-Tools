//! DeepSeek Harness (`$DSH_HOME/.credentials.yaml`) credential reading & multi-account switching.
//!
//! DeepSeek Harness Web and Desktop both share `$DSH_HOME/.credentials.yaml` under:
//! - `records["deepseek-account-platform/default"]`: `{ kind: "grant", payload: { version: 1, token, issuer } }`
//! - `records["deepseek-account-platform/device"]`: `{ kind: "grant", payload: { id: "<uuid>" } }`
//!
//! Writing `deepseek-account-platform/default` atomically allows Cockpit Tools to switch between
//! multiple saved DeepSeek OAuth accounts seamlessly while preserving every other record & ref.

use serde_json::{json, Value};
use serde_yaml::Value as Yaml;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DSH_ACCOUNT_RECORD: &str = "deepseek-account-platform/default";
const DSH_DEVICE_RECORD: &str = "deepseek-account-platform/device";

lazy_static::lazy_static! {
    static ref DSH_CREDENTIALS_LOCK: Mutex<()> = Mutex::new(());
}

/// Resolve `$DSH_HOME`, falling back to `~/.dsh`.
pub fn dsh_home_dir() -> Result<PathBuf, String> {
    if let Some(custom) = std::env::var_os("DSH_HOME") {
        let trimmed = custom.to_string_lossy().trim().to_string();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let home = dirs::home_dir().ok_or_else(|| "无法获取用户主目录".to_string())?;
    Ok(home.join(".dsh"))
}

pub fn dsh_credentials_path() -> Result<PathBuf, String> {
    Ok(dsh_home_dir()?.join(".credentials.yaml"))
}

pub fn dsh_sessions_dir() -> Result<PathBuf, String> {
    Ok(dsh_home_dir()?.join("sessions"))
}

fn read_text_optional(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!("读取 DeepSeek Harness 凭据文件失败 ({}): {err}", path.display())),
    }
}

fn parse_credential_document(text: &str) -> Result<Yaml, String> {
    if text.trim().is_empty() {
        return Ok(serde_yaml::to_value(json!({"version": 1, "refs": {}, "records": {}}))
            .map_err(|e| format!("初始化 DeepSeek 凭据文档失败: {e}"))?);
    }
    let doc: Yaml = serde_yaml::from_str(text)
        .map_err(|e| format!("解析 DeepSeek Harness .credentials.yaml 失败: {e}"))?;
    if doc["version"].as_u64() != Some(1)
        || (!doc["refs"].is_null() && !doc["refs"].is_mapping())
    {
        return Err(
            "不支持的 DeepSeek Harness .credentials.yaml 格式，请先更新 DeepSeek Harness"
                .to_string(),
        );
    }
    Ok(doc)
}

fn set_record(document: &mut Yaml, key: &str, record: Value) -> Result<(), String> {
    if !document["records"].is_mapping() {
        document["records"] = Yaml::Mapping(Default::default());
    }
    document["records"][key] = serde_yaml::to_value(record)
        .map_err(|e| format!("序列化 DeepSeek 凭据记录失败: {e}"))?;
    Ok(())
}

fn write_credential_document(path: &Path, document: &Yaml) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建 DeepSeek Harness 目录失败 ({}): {e}", parent.display()))?;
    }
    // Keep a single backup of pre-existing credentials before first modification.
    let backup_path = path.with_file_name(".credentials.yaml.cockpit.bak");
    if path.exists() && !backup_path.exists() {
        let _ = fs::copy(path, &backup_path);
    }

    let yaml = serde_yaml::to_string(document)
        .map_err(|e| format!("序列化 DeepSeek 凭据 YAML 失败: {e}"))?;
    crate::modules::atomic_write::write_string_atomic(path, &yaml)
        .map_err(|e| format!("写入 DeepSeek Harness 凭据失败 ({}): {e}", path.display()))
}

pub fn read_account_grant_at(path: &Path) -> Result<Option<(String, String)>, String> {
    let text = read_text_optional(path)?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    let document = parse_credential_document(&text)?;
    let record = &document["records"][DSH_ACCOUNT_RECORD];
    if record.is_null() {
        return Ok(None);
    }
    let payload = &record["payload"];
    match (
        record["kind"].as_str(),
        payload["token"].as_str(),
        payload["issuer"].as_str(),
    ) {
        (Some("grant"), Some(token), Some(issuer)) if !token.trim().is_empty() => {
            Ok(Some((token.trim().to_string(), issuer.trim().to_string())))
        }
        _ => Err("无法识别 .credentials.yaml 中的 DeepSeek 账号登录记录".to_string()),
    }
}

pub fn read_dsh_account_grant() -> Result<Option<(String, String)>, String> {
    let _guard = DSH_CREDENTIALS_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 凭据锁失败".to_string())?;
    let path = dsh_credentials_path()?;
    read_account_grant_at(&path)
}

pub fn ensure_device_id_at(path: &Path) -> Result<String, String> {
    let text = read_text_optional(path)?;
    let mut document = parse_credential_document(&text)?;
    if let Some(existing) = document["records"][DSH_DEVICE_RECORD]["payload"]["id"].as_str() {
        if uuid::Uuid::parse_str(existing).is_ok() {
            return Ok(existing.to_string());
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    set_record(
        &mut document,
        DSH_DEVICE_RECORD,
        json!({ "kind": "grant", "payload": { "id": id } }),
    )?;
    write_credential_document(path, &document)?;
    Ok(id)
}

pub fn ensure_dsh_device_id() -> Result<String, String> {
    let _guard = DSH_CREDENTIALS_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 凭据锁失败".to_string())?;
    let path = dsh_credentials_path()?;
    ensure_device_id_at(&path)
}

pub fn write_account_grant_at(path: &Path, token: &str, issuer: &str) -> Result<(), String> {
    let text = read_text_optional(path)?;
    let mut document = parse_credential_document(&text)?;
    set_record(
        &mut document,
        DSH_ACCOUNT_RECORD,
        json!({
            "kind": "grant",
            "payload": {
                "version": 1,
                "token": token.trim(),
                "issuer": issuer.trim(),
            }
        }),
    )?;
    write_credential_document(path, &document)
}

pub fn write_dsh_account_grant(token: &str, issuer: &str) -> Result<PathBuf, String> {
    let _guard = DSH_CREDENTIALS_LOCK
        .lock()
        .map_err(|_| "获取 DeepSeek 凭据锁失败".to_string())?;
    let path = dsh_credentials_path()?;
    write_account_grant_at(&path, token, issuer)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsh_credentials_round_trip_preserves_device_and_other_records() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".credentials.yaml");

        // Pre-seed another provider record to ensure switching never clobbers unrelated entries.
        let initial = "version: 1\nrefs:\n  custom: my-ref\nrecords:\n  other-provider/key:\n    kind: secret\n    payload:\n      value: keep-me\n";
        fs::write(&path, initial).unwrap();

        let device_id = ensure_device_id_at(&path).unwrap();
        assert!(uuid::Uuid::parse_str(&device_id).is_ok());
        assert_eq!(ensure_device_id_at(&path).unwrap(), device_id);

        write_account_grant_at(&path, "dsh-tok-alpha", "https://platform.deepseek.com").unwrap();
        assert_eq!(
            read_account_grant_at(&path).unwrap(),
            Some((
                "dsh-tok-alpha".to_string(),
                "https://platform.deepseek.com".to_string()
            ))
        );

        // Switch to second account and verify first backup & other records stay intact.
        write_account_grant_at(&path, "dsh-tok-beta", "https://platform.deepseek.com").unwrap();
        assert_eq!(
            read_account_grant_at(&path).unwrap(),
            Some((
                "dsh-tok-beta".to_string(),
                "https://platform.deepseek.com".to_string()
            ))
        );

        let raw = fs::read_to_string(&path).unwrap();
        let parsed: Yaml = serde_yaml::from_str(&raw).unwrap();
        assert_eq!(parsed["refs"]["custom"].as_str(), Some("my-ref"));
        assert_eq!(
            parsed["records"]["other-provider/key"]["payload"]["value"].as_str(),
            Some("keep-me")
        );
        assert_eq!(
            parsed["records"][DSH_DEVICE_RECORD]["payload"]["id"].as_str(),
            Some(device_id.as_str())
        );
        assert!(dir.path().join(".credentials.yaml.cockpit.bak").exists());
    }
}
