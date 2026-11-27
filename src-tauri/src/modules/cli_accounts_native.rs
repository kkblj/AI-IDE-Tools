//! Native, isolated account directories for the seven additional CC Switch apps.
//! Deliberately independent of CC Switch's database writers and proxy lifecycle.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PLATFORMS: [&str; 7] = [
    "gemini", "opencode", "openclaw", "hermes", "kimi", "pi", "omp",
];
pub const MAX_FILE_SIZE: u64 = 16 * 1024 * 1024;

pub fn validate_platform(platform: &str) -> Result<(), String> {
    PLATFORMS
        .contains(&platform)
        .then_some(())
        .ok_or_else(|| "不支持的平台".into())
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn native_dir(platform: &str) -> Result<PathBuf, String> {
    validate_platform(platform)?;
    let home = dirs::home_dir().ok_or("无法确定用户目录")?;
    let dir = match platform {
        "gemini" => env_dir("GEMINI_CLI_HOME").unwrap_or(home).join(".gemini"),
        "opencode" => env_dir("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("opencode"),
        "openclaw" => env_dir("OPENCLAW_STATE_DIR").unwrap_or_else(|| home.join(".openclaw")),
        "hermes" => env_dir("HERMES_HOME").unwrap_or_else(|| {
            if cfg!(windows) {
                env_dir("LOCALAPPDATA")
                    .unwrap_or_else(|| home.join("AppData/Local"))
                    .join("hermes")
            } else {
                home.join(".hermes")
            }
        }),
        "kimi" => env_dir("KIMI_CODE_HOME").unwrap_or_else(|| home.join(".kimi-code")),
        "pi" => env_dir("PI_CODING_AGENT_DIR").unwrap_or_else(|| home.join(".pi/agent")),
        "omp" => {
            let root = home.join(std::env::var("PI_CONFIG_DIR").unwrap_or_else(|_| ".omp".into()));
            let profile = std::env::var("OMP_PROFILE")
                .or_else(|_| std::env::var("PI_PROFILE"))
                .unwrap_or_default();
            if !profile.is_empty() && profile != "default" {
                if !profile
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                {
                    return Err("Oh My Pi profile 名称无效，请选择导入目录".into());
                }
                root.join("profiles").join(profile).join("agent")
            } else {
                env_dir("PI_CODING_AGENT_DIR").unwrap_or_else(|| root.join("agent"))
            }
        }
        _ => unreachable!(),
    };
    if !dir.is_absolute() {
        return Err("平台数据目录必须是绝对路径".into());
    }
    Ok(dir)
}

pub fn profile_config_dir(platform: &str, profile: &Path) -> PathBuf {
    match platform {
        "gemini" => profile.join("home/.gemini"),
        "opencode" => profile.join("config/opencode"),
        _ => profile.join("config"),
    }
}

pub fn environment(platform: &str, profile: &Path) -> BTreeMap<String, String> {
    let config = profile_config_dir(platform, profile);
    let pairs = match platform {
        "gemini" => vec![("GEMINI_CLI_HOME", profile.join("home"))],
        "opencode" => vec![
            ("XDG_CONFIG_HOME", profile.join("config")),
            ("XDG_DATA_HOME", profile.join("data")),
            ("XDG_STATE_HOME", profile.join("state")),
            ("XDG_CACHE_HOME", profile.join("cache")),
            ("OPENCODE_CONFIG_DIR", config.clone()),
        ],
        "openclaw" => vec![
            ("OPENCLAW_STATE_DIR", config.clone()),
            ("OPENCLAW_CONFIG_PATH", config.join("openclaw.json")),
        ],
        "hermes" => vec![("HERMES_HOME", config)],
        "kimi" => vec![("KIMI_CODE_HOME", config)],
        "pi" | "omp" => vec![("PI_CODING_AGENT_DIR", config)],
        _ => vec![],
    };
    pairs
        .into_iter()
        .map(|(k, v)| (k.into(), v.to_string_lossy().into_owned()))
        .collect()
}

// Inherited provider tokens / alternate config paths must not override the selected account.
pub const CLEAR_ENV: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GOOGLE_GENAI_USE_GCA",
    "GEMINI_CLI_USE_KEYCHAIN",
    "GEMINI_FORCE_ENCRYPTED_FILE_STORAGE",
    "GOOGLE_CLOUD_ACCESS_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENROUTER_API_KEY",
    "KIMI_API_KEY",
    "MINIMAX_API_KEY",
    "XAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_DB",
    "OPENCODE_SERVER_URL",
    "OPENCODE_SERVER_PASSWORD",
    "OMP_PROFILE",
    "PI_PROFILE",
    "PI_CONFIG_DIR",
    "OPENCLAW_PROFILE",
    "OPENCLAW_AGENT_DIR",
    "HERMES_PROFILE",
    "HERMES_ACTIVE_PROFILE",
    "OPENCLAW_GATEWAY_URL",
    "OPENCLAW_GATEWAY_PORT",
    "OPENCLAW_GATEWAY_TOKEN",
    "OPENCLAW_GATEWAY_PASSWORD",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CODEX_API_KEY",
    "OPENCODE_API_KEY",
    "GH_TOKEN",
    "GITHUB_TOKEN",
];

pub fn login_args(platform: &str) -> &'static [&'static str] {
    match platform {
        "opencode" => &["auth", "login"],
        "openclaw" => &["models", "auth", "login", "--set-default"],
        "hermes" => &["setup"],
        "kimi" => &["login"],
        _ => &[], // Gemini prompts on first launch; Pi and OMP expose /login in their TUI.
    }
}

pub fn run_args(platform: &str) -> &'static [&'static str] {
    match platform {
        "openclaw" => &["tui", "--local"],
        _ => &[],
    }
}

pub fn binary_name(platform: &str) -> &str {
    platform
}

/// Export/import allowlist. Never accept paths supplied by a backup unchecked.
pub fn allowed_file(platform: &str, key: &str) -> bool {
    if key.contains('\\')
        || key
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == ".." || s.contains(':'))
    {
        return false;
    }
    match platform {
        "gemini" => [
            "settings.json",
            ".env",
            "oauth_creds.json",
            "google_accounts.json",
        ]
        .contains(&key),
        "opencode" => [
            "opencode.json",
            "opencode.jsonc",
            "data/auth.json",
            "data/opencode.db",
        ]
        .contains(&key),
        "openclaw" => [
            "openclaw.json",
            ".env",
            "agents/main/agent/auth-profiles.json",
            "agents/main/agent/auth.json",
            "agents/main/agent/openclaw-agent.sqlite",
        ]
        .contains(&key),
        "hermes" => ["config.yaml", ".env", "auth.json"].contains(&key),
        "kimi" => {
            ["config.toml", "device_id"].contains(&key)
                || key.strip_prefix("credentials/").is_some_and(|s| {
                    s.ends_with(".json")
                        && !s.contains('/')
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                })
        }
        "pi" => ["models.json", "settings.json", "auth.json"].contains(&key),
        "omp" => [
            "models.yml",
            "models.yaml",
            "models.json",
            "config.yml",
            "config.yaml",
            "auth.json",
            "auth.db",
            "agent.db",
        ]
        .contains(&key),
        _ => false,
    }
}

pub fn file_names(platform: &str) -> &'static [&'static str] {
    match platform {
        "gemini" => &[
            "settings.json",
            ".env",
            "oauth_creds.json",
            "google_accounts.json",
        ],
        "opencode" => &[
            "opencode.json",
            "opencode.jsonc",
            "data/auth.json",
            "data/opencode.db",
        ],
        "openclaw" => &[
            "openclaw.json",
            ".env",
            "agents/main/agent/auth-profiles.json",
            "agents/main/agent/auth.json",
            "agents/main/agent/openclaw-agent.sqlite",
        ],
        "hermes" => &["config.yaml", ".env", "auth.json"],
        "kimi" => &["config.toml", "device_id"],
        "pi" => &["models.json", "settings.json", "auth.json"],
        "omp" => &[
            "models.yml",
            "models.yaml",
            "models.json",
            "config.yml",
            "config.yaml",
            "auth.json",
            "auth.db",
            "agent.db",
        ],
        _ => &[],
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiInput {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub protocol: String,
}

pub fn api_files(platform: &str, api: &ApiInput) -> Result<BTreeMap<String, String>, String> {
    validate_platform(platform)?;
    let key = api.api_key.trim();
    let model = api.model.trim();
    if key.is_empty()
        || model.is_empty()
        || key.contains(['\n', '\r', '\0'])
        || model.chars().any(char::is_control)
    {
        return Err("请填写有效的 API Key 和模型 ID".into());
    }
    portable_key(key)?;
    let url = url::Url::parse(api.base_url.trim()).map_err(|_| "API 地址无效")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("API 地址需要完整的 HTTP(S) 地址，不可包含凭据、查询参数或片段".into());
    }
    let base = api.base_url.trim().trim_end_matches('/');
    if !["openai", "anthropic", "gemini", "kimi"].contains(&api.protocol.as_str()) {
        return Err("不支持的 API 协议".into());
    }
    if platform == "gemini" && api.protocol != "gemini" {
        return Err("Gemini CLI 需要 Gemini 协议".into());
    }
    let mut files = BTreeMap::new();
    let mut put = |name: &str, value: Value| {
        files.insert(name.into(), serde_json::to_string_pretty(&value).unwrap());
    };
    let api_name = match api.protocol.as_str() {
        "anthropic" => "anthropic-messages",
        "gemini" => "google-generative-ai",
        _ => "openai-completions",
    };
    match platform {
        "gemini" => {
            put(
                "settings.json",
                json!({"security":{"auth":{"selectedType":"gemini-api-key"}},"model":{"name":model}}),
            );
            files.insert(
                ".env".into(),
                format!(
                    "GEMINI_API_KEY={}\nGOOGLE_GEMINI_BASE_URL={}\n",
                    dotenv_quote(key)?,
                    dotenv_quote(base)?
                ),
            );
        }
        "opencode" => {
            let npm = match api.protocol.as_str() {
                "anthropic" => "@ai-sdk/anthropic",
                "gemini" => "@ai-sdk/google",
                _ => "@ai-sdk/openai-compatible",
            };
            put(
                "opencode.json",
                json!({"$schema":"https://opencode.ai/config.json", "provider":{"cockpit":{"npm":npm,"name":"Cockpit","options":{"apiKey":key,"baseURL":base},"models":{model:{"name":model}}}},"model":format!("cockpit/{model}")}),
            );
        }
        "openclaw" => {
            put(
                "openclaw.json",
                json!({"models":{"mode":"merge","providers":{"cockpit":{"baseUrl":base,"apiKey":key,"api":api_name,"models":[{"id":model,"name":model}]}}},"agents":{"defaults":{"model":{"primary":format!("cockpit/{model}")}}}}),
            );
        }
        "hermes" => {
            if api.protocol != "openai" {
                return Err(
                    "Hermes 的快捷 API 配置使用 OpenAI 兼容协议；其他协议请使用官方登录向导".into(),
                );
            }
            let config = json!({"model":{"default":model,"provider":"cockpit","base_url":base},"custom_providers":[{"name":"cockpit","base_url":base,"api_key":key,"api_mode":"chat_completions","models":{model:{}}}]});
            files.insert(
                "config.yaml".into(),
                serde_yaml::to_string(&config).map_err(|_| "生成 Hermes 配置失败")?,
            );
            files.insert(
                ".env".into(),
                format!(
                    "OPENAI_API_KEY={}\nOPENAI_BASE_URL={}\n",
                    dotenv_quote(key)?,
                    dotenv_quote(base)?
                ),
            );
        }
        "kimi" => {
            let kind = match api.protocol.as_str() {
                "gemini" => "google-genai",
                v => v,
            };
            files.insert("config.toml".into(), format!("default_model = \"cockpit\"\n[providers.cockpit]\ntype = {}\nbase_url = {}\napi_key = {}\n[models.cockpit]\nprovider = \"cockpit\"\nmodel = {}\nmax_context_size = 128000\n", toml_string(kind), toml_string(base), toml_string(key), toml_string(model)));
        }
        "pi" | "omp" => {
            let config = json!({"providers":{"cockpit":{"baseUrl":base,"apiKey":key,"api":api_name,"models":[{"id":model,"name":model,"reasoning":false,"input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":128000,"maxTokens":8192}]}}});
            if platform == "pi" {
                put("models.json", config);
                put(
                    "settings.json",
                    json!({"defaultProvider":"cockpit","defaultModel":model}),
                );
            } else {
                files.insert(
                    "models.yml".into(),
                    serde_yaml::to_string(&config).map_err(|_| "生成 Oh My Pi 配置失败")?,
                );
                files.insert(
                    "config.yml".into(),
                    serde_yaml::to_string(
                        &json!({"modelRoles":{"default":format!("cockpit/{model}")}}),
                    )
                    .map_err(|_| "生成 Oh My Pi 配置失败")?,
                );
            }
        }
        _ => unreachable!(),
    }
    Ok(files)
}

fn toml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap()
}

// Kimi provider/model nodes contain nested options and capability arrays. Keep
// them intact when converting CC Switch JSON to native TOML, including keys
// containing dots or slashes (which must remain literal TOML keys).
fn native_toml_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::String(value) => toml_edit::Value::from(value.as_str()),
        Value::Bool(value) => toml_edit::Value::from(*value),
        Value::Number(value) => {
            if let Some(number) = value.as_i64() {
                toml_edit::Value::from(number)
            } else if value.is_f64() {
                toml_edit::Value::from(value.as_f64().ok_or("无效模型数字")?)
            } else {
                return Err("模型配置中的整数超出 TOML 范围".into());
            }
        }
        Value::Array(values) => {
            let mut array = toml_edit::Array::new();
            for value in values {
                array.push(native_toml_value(value)?);
            }
            toml_edit::Value::Array(array)
        }
        Value::Object(values) => {
            let mut table = toml_edit::InlineTable::new();
            for (key, value) in values {
                table.insert(key, native_toml_value(value)?);
            }
            toml_edit::Value::InlineTable(table)
        }
        Value::Null => return Err("Kimi 配置不能包含 null".into()),
    })
}

fn dotenv_quote(value: &str) -> Result<String, String> {
    if value.contains(['\n', '\r', '\0', '\'']) {
        return Err("此平台的密钥不能包含换行或单引号".into());
    }
    Ok(format!("'{value}'"))
}

fn portable_key(value: &str) -> Result<(), String> {
    if value.trim_start().starts_with('!')
        || value.contains("{env:")
        || value.contains("${")
        || value.starts_with('$')
    {
        return Err("API Key 是命令或环境变量引用，请填写实际密钥或通过官方客户端登录".into());
    }
    Ok(())
}

/// Convert only the provider node, never CC Switch's MCP/hooks/commands metadata.
pub fn cc_switch_files(platform: &str, value: &Value) -> Result<BTreeMap<String, String>, String> {
    if !value.is_object() {
        return Err("配置不是对象".into());
    }
    let mut files = BTreeMap::new();
    match platform {
        "gemini" => {
            let env = &value["env"];
            let key = env["GEMINI_API_KEY"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("该卡片需要在独立目录重新完成 Google 登录")?;
            portable_key(key)?;
            let base = env["GOOGLE_GEMINI_BASE_URL"]
                .as_str()
                .unwrap_or("https://generativelanguage.googleapis.com");
            let mut settings = json!({"security":{"auth":{"selectedType":"gemini-api-key"}}});
            if let Some(model) = env["GEMINI_MODEL"].as_str().filter(|s| !s.is_empty()) {
                settings["model"] = json!({"name": model});
            }
            files.insert("settings.json".into(), settings.to_string());
            files.insert(
                ".env".into(),
                format!(
                    "GEMINI_API_KEY={}\nGOOGLE_GEMINI_BASE_URL={}\n",
                    dotenv_quote(key)?,
                    dotenv_quote(base)?
                ),
            );
        }
        "opencode" => {
            let node = value
                .get("options")
                .and_then(Value::as_object)
                .ok_or("缺少 OpenCode options")?;
            if node
                .get("apiKey")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                return Err("该配置没有可迁移的 API Key，请重新登录".into());
            }
            portable_key(node["apiKey"].as_str().unwrap())?;
            let model = value["models"]
                .as_object()
                .and_then(|v| v.keys().next())
                .ok_or("缺少模型配置")?;
            files.insert(
                "opencode.json".into(),
                serde_json::to_string_pretty(
                    &json!({"provider":{"cockpit":value},"model":format!("cockpit/{model}")}),
                )
                .unwrap(),
            );
        }
        "openclaw" => {
            if value["apiKey"].as_str().is_none_or(str::is_empty) {
                return Err("该配置没有可迁移的 API Key，请重新登录".into());
            }
            portable_key(value["apiKey"].as_str().unwrap())?;
            let model = value["models"]
                .as_array()
                .and_then(|v| v.first())
                .and_then(|v| v["id"].as_str())
                .ok_or("缺少模型配置")?;
            files.insert("openclaw.json".into(), serde_json::to_string_pretty(&json!({"models":{"mode":"merge","providers":{"cockpit":value}},"agents":{"defaults":{"model":{"primary":format!("cockpit/{model}")}}}})).unwrap());
        }
        "pi" | "omp" => {
            if value["apiKey"].as_str().is_none_or(str::is_empty) {
                return Err("该配置没有可迁移的 API Key，请重新登录".into());
            }
            portable_key(value["apiKey"].as_str().unwrap())?;
            let model = value["models"]
                .as_array()
                .and_then(|v| v.first())
                .and_then(|v| v["id"].as_str())
                .ok_or("缺少模型配置")?;
            let config = json!({"providers":{"cockpit":value}});
            if platform == "pi" {
                files.insert(
                    "models.json".into(),
                    serde_json::to_string_pretty(&config).unwrap(),
                );
                files.insert(
                    "settings.json".into(),
                    json!({"defaultProvider":"cockpit","defaultModel":model}).to_string(),
                );
            } else {
                files.insert(
                    "models.yml".into(),
                    serde_yaml::to_string(&config).map_err(|_| "配置转换失败")?,
                );
                files.insert(
                    "config.yml".into(),
                    serde_yaml::to_string(
                        &json!({"modelRoles":{"default":format!("cockpit/{model}")}}),
                    )
                    .map_err(|_| "配置转换失败")?,
                );
            }
        }
        "kimi" => {
            let provider = &value["provider"];
            let key = provider["api_key"]
                .as_str()
                .filter(|key| !key.trim().is_empty())
                .ok_or("OAuth 或环境变量引用需要在新目录重新登录或填写实际密钥")?;
            portable_key(key)?;
            if provider.get("oauth").is_some() || provider.get("api_key_env").is_some() {
                return Err("OAuth 或环境变量引用需要在新目录重新登录或填写实际密钥".into());
            }
            if !matches!(
                provider["type"].as_str(),
                Some(
                    "kimi"
                        | "openai"
                        | "openai_responses"
                        | "anthropic"
                        | "google-genai"
                        | "vertexai"
                )
            ) {
                return Err("不支持的 Kimi provider 类型".into());
            }
            let models = value["models"]
                .as_object()
                .filter(|models| !models.is_empty())
                .ok_or("缺少模型配置")?;
            let mut document = toml_edit::Document::new();
            document["default_model"] = toml_edit::value(models.keys().next().unwrap().as_str());
            let mut providers = toml_edit::Table::new();
            providers.insert(
                "cockpit",
                toml_edit::Item::Value(native_toml_value(provider)?),
            );
            document["providers"] = toml_edit::Item::Table(providers);
            let mut native_models = toml_edit::Table::new();
            for (alias, model) in models {
                if alias.trim().is_empty()
                    || model["model"]
                        .as_str()
                        .is_none_or(|id| id.trim().is_empty())
                {
                    return Err("Kimi 模型名称或 ID 无效".into());
                }
                let mut model = model.clone();
                model["provider"] = json!("cockpit");
                native_models.insert(alias, toml_edit::Item::Value(native_toml_value(&model)?));
            }
            document["models"] = toml_edit::Item::Table(native_models);
            files.insert("config.toml".into(), document.to_string());
        }
        "hermes" => {
            let model = value["models"]
                .as_array()
                .and_then(|models| models.first())
                .and_then(|m| m["id"].as_str())
                .or_else(|| value["model"].as_str())
                .ok_or("缺少模型配置")?;
            let mut provider = value.clone();
            provider["name"] = json!("cockpit");
            if provider["api_key"].as_str().is_none_or(str::is_empty) {
                return Err("缺少可迁移的 API Key".into());
            }
            portable_key(provider["api_key"].as_str().unwrap())?;
            if let Some(models) = value["models"].as_array() {
                let mut model_map = serde_json::Map::new();
                for model in models {
                    if let Some(id) = model["id"].as_str() {
                        let mut details = model.clone();
                        if let Some(object) = details.as_object_mut() {
                            object.remove("id");
                            object.remove("name");
                        }
                        model_map.insert(id.into(), details);
                    }
                }
                provider["models"] = Value::Object(model_map);
            }
            let config = json!({"model":{"default":model,"provider":"cockpit"},"custom_providers":[provider]});
            files.insert(
                "config.yaml".into(),
                serde_yaml::to_string(&config).map_err(|_| "配置转换失败")?,
            );
        }
        _ => return Err("不支持的平台".into()),
    }
    Ok(files)
}

#[cfg(test)]
#[path = "cli_accounts_native_tests.rs"]
mod tests;
