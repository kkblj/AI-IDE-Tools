use serde::{Deserialize, Serialize};

pub const DEEPSEEK_PLATFORM_ORIGIN: &str = "https://platform.deepseek.com";
pub const DEEPSEEK_DEFAULT_API_BASE: &str = "https://api.deepseek.com";
pub const DEEPSEEK_AUTH_MODE_OAUTH: &str = "oauth";
pub const DEEPSEEK_AUTH_MODE_API_KEY: &str = "api_key";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeepSeekWallet {
    pub currency: String,
    pub balance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepSeekAccount {
    pub id: String,
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,

    pub access_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_base_url: Option<String>,

    #[serde(default)]
    pub wallets: Vec<DeepSeekWallet>,
    #[serde(default)]
    pub bonus_wallets: Vec<DeepSeekWallet>,
    #[serde(default)]
    pub topped_up_wallets: Vec<DeepSeekWallet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_available: Option<bool>,
    #[serde(default)]
    pub models: Vec<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_up_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota_query_last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota_query_last_error_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_updated_at: Option<i64>,

    pub created_at: i64,
    pub last_used: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_switched_at: Option<i64>,
}

fn default_auth_mode() -> String {
    DEEPSEEK_AUTH_MODE_OAUTH.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepSeekAccountSummary {
    pub id: String,
    pub email: String,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    pub created_at: i64,
    pub last_used: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepSeekAccountIndex {
    pub version: String,
    pub accounts: Vec<DeepSeekAccountSummary>,
    #[serde(skip)]
    pub(crate) storage_revision: crate::modules::provider_account_index::Revision,
}

impl DeepSeekAccountIndex {
    pub fn new() -> Self {
        Self {
            version: "1.0".to_string(),
            accounts: Vec::new(),
            storage_revision: Default::default(),
        }
    }
}

impl Default for DeepSeekAccountIndex {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekOAuthStartResponse {
    pub login_id: String,
    pub auth_url: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekTokenImportEntry {
    pub token: String,
    #[serde(default)]
    pub auth_mode: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub api_base_url: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekBatchImportFailure {
    pub token_preview: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekBatchImportResult {
    pub imported: Vec<DeepSeekAccount>,
    pub failed: Vec<DeepSeekBatchImportFailure>,
}

#[derive(Debug, Clone)]
pub struct DeepSeekAccountPayload {
    pub id: Option<String>,
    pub email: String,
    pub uid: Option<String>,
    pub nickname: Option<String>,
    pub contact: Option<String>,
    pub avatar_url: Option<String>,
    pub auth_mode: String,
    pub access_token: String,
    pub issuer: Option<String>,
    pub api_base_url: Option<String>,
    pub wallets: Vec<DeepSeekWallet>,
    pub bonus_wallets: Vec<DeepSeekWallet>,
    pub topped_up_wallets: Vec<DeepSeekWallet>,
    pub is_available: Option<bool>,
    pub models: Vec<String>,
    pub note: Option<String>,
    pub status: Option<String>,
    pub status_reason: Option<String>,
    pub usage_url: Option<String>,
    pub top_up_url: Option<String>,
    pub quota_query_last_error: Option<String>,
    pub quota_query_last_error_at: Option<i64>,
    pub usage_updated_at: Option<i64>,
}

impl DeepSeekAccount {
    pub fn summary(&self) -> DeepSeekAccountSummary {
        DeepSeekAccountSummary {
            id: self.id.clone(),
            email: self.email.clone(),
            auth_mode: self.auth_mode.clone(),
            tags: self.tags.clone(),
            created_at: self.created_at,
            last_used: self.last_used,
        }
    }

    pub fn is_oauth(&self) -> bool {
        self.auth_mode.eq_ignore_ascii_case(DEEPSEEK_AUTH_MODE_OAUTH)
    }

    pub fn is_api_key(&self) -> bool {
        self.auth_mode.eq_ignore_ascii_case(DEEPSEEK_AUTH_MODE_API_KEY)
    }
}
