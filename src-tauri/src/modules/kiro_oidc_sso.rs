use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest as Sha1Digest, Sha1};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::models::kiro::{KiroAccount, KiroOAuthCompletePayload};
use crate::modules::{kiro_account, logger};

use super::{
    build_payload_from_snapshot, compute_idc_client_id_hash, enrich_payload_with_runtime_usage,
    ensure_expires_at_from_expires_in, idc_http_client, idc_token, import_credentials,
    normalize_idc_region, normalize_non_empty, now_timestamp, pick_string,
    refresh_token_via_remote, unwrap_token_response, KiroIdcClientRegistrationResponse,
    KiroIdcDeviceAuthorizationResponse, KiroIdcErrorResponse, KiroIdcTokenResponse,
    KIRO_AWS_OIDC_CLIENT_REGISTER_ENDPOINT_FMT, KIRO_AWS_OIDC_DEVICE_AUTH_ENDPOINT_FMT,
    KIRO_AWS_OIDC_TOKEN_ENDPOINT_FMT, KIRO_IDC_BUILDER_ID_START_URL,
};

const KIRO_AWS_SSO_PORTAL_BASE: &str = "https://portal.sso.us-east-1.amazonaws.com";
const KIRO_AWS_OIDC_ACCEPT_USER_CODE_ENDPOINT_FMT: &str =
    "https://oidc.{region}.amazonaws.com/device_authorization/accept_user_code";
const KIRO_AWS_OIDC_ASSOCIATE_TOKEN_ENDPOINT_FMT: &str =
    "https://oidc.{region}.amazonaws.com/device_authorization/associate_token";
const SSO_DEVICE_AUTH_TIMEOUT_SECS: u64 = 120;
const AWS_SSO_CLIENT_ID_HASH_LENGTH: usize = 40;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroOidcCredentialInput {
    pub refresh_token: String,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub login_type: Option<String>,
    #[serde(default)]
    pub social_provider: Option<String>,
    #[serde(default)]
    pub start_url: Option<String>,
    #[serde(default)]
    pub client_id_hash: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KiroLocalOidcCredentials {
    pub refresh_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    pub client_id: String,
    pub client_secret: String,
    pub region: String,
    pub login_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub social_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id_hash: Option<String>,
    pub source_path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroBatchImportItemFailure {
    pub index: usize,
    pub label: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroBatchImportResult {
    pub imported: Vec<KiroAccount>,
    pub failed: Vec<KiroBatchImportItemFailure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OidcLoginKind {
    BuilderId,
    Enterprise,
    Social,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AwsPortalDeviceSessionResponse {
    token: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AwsOidcDeviceContext {
    #[serde(default)]
    device_context_id: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AwsOidcAcceptUserCodeResponse {
    #[serde(default)]
    device_context: Option<AwsOidcDeviceContext>,
}

fn is_valid_client_id_hash(value: &str) -> bool {
    value.len() == AWS_SSO_CLIENT_ID_HASH_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn compute_aws_cli_json_client_id_hash(start_url: &str) -> String {
    let payload = json!({ "startUrl": start_url }).to_string();
    let digest = Sha1::digest(payload.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn resolve_login_kind(
    login_type: Option<&str>,
    social_provider: Option<&str>,
    client_id: Option<&str>,
    client_secret: Option<&str>,
) -> OidcLoginKind {
    if let Some(raw) = normalize_non_empty(login_type) {
        match raw.to_ascii_lowercase().as_str() {
            "social" | "google" | "github" => return OidcLoginKind::Social,
            "enterprise" | "iam_sso" | "internal" | "external_idp" => {
                return OidcLoginKind::Enterprise
            }
            "builderid" | "builder_id" | "awsidc" | "idc" => return OidcLoginKind::BuilderId,
            _ => {}
        }
    }

    if let Some(raw) = normalize_non_empty(social_provider) {
        match raw.to_ascii_lowercase().as_str() {
            "google" | "github" => {
                if normalize_non_empty(client_id).is_none()
                    && normalize_non_empty(client_secret).is_none()
                {
                    return OidcLoginKind::Social;
                }
            }
            "enterprise" | "iam_sso" | "internal" => return OidcLoginKind::Enterprise,
            _ => {}
        }
    }

    if normalize_non_empty(client_id).is_none() && normalize_non_empty(client_secret).is_none() {
        return OidcLoginKind::Social;
    }

    OidcLoginKind::BuilderId
}

fn resolve_social_provider_name(login_type: Option<&str>, social_provider: Option<&str>) -> String {
    for candidate in [social_provider, login_type] {
        if let Some(raw) = normalize_non_empty(candidate) {
            match raw.to_ascii_lowercase().as_str() {
                "github" => return "Github".to_string(),
                "google" => return "Google".to_string(),
                _ => {}
            }
        }
    }
    "Google".to_string()
}

fn normalize_enterprise_start_url(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(value) = normalize_non_empty(raw) else {
        return Ok(None);
    };
    let parsed =
        url::Url::parse(&value).map_err(|_| "IAM Identity Center Start URL 无效".to_string())?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "IAM Identity Center Start URL 缺少域名".to_string())?;
    if parsed.scheme() != "https" || !host.ends_with(".awsapps.com") {
        return Err("IAM Identity Center Start URL 必须是 https://*.awsapps.com 地址".to_string());
    }
    Ok(Some(value))
}

pub(crate) fn clean_sso_bearer_token(raw: &str) -> Result<String, String> {
    let mut trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请输入 SSO Token (x-amz-sso_authn)".to_string());
    }
    if let Some((prefix, rest)) = trimmed.split_once([':', '=']) {
        if prefix.trim().eq_ignore_ascii_case("cookie") {
            trimmed = rest.trim();
        }
    }
    if let Some(value) = trimmed.split(';').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        name.trim().eq_ignore_ascii_case("x-amz-sso_authn").then_some(value)
    }) {
        trimmed = value.trim();
    }
    if let Some(idx) = trimmed.find(';') {
        trimmed = trimmed[..idx].trim();
    }
    let trimmed = trimmed.trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() {
        return Err("请输入有效的 SSO Token (x-amz-sso_authn)".to_string());
    }
    Ok(trimmed.to_string())
}

fn find_client_registration_in_cache_dir(
    cache_dir: &Path,
    token_data: &Value,
    start_url: Option<&str>,
) -> Option<(Value, Option<String>)> {
    // 1. Inline clientId / clientSecret in kiro-auth-token.json
    let inline_id = pick_string(
        Some(token_data),
        &[&["clientId"], &["client_id"], &["clientRegistration", "clientId"]],
    );
    let inline_secret = pick_string(
        Some(token_data),
        &[
            &["clientSecret"],
            &["client_secret"],
            &["clientRegistration", "clientSecret"],
        ],
    );
    if let (Some(client_id), Some(client_secret)) = (inline_id, inline_secret) {
        let hash = pick_string(Some(token_data), &[&["clientIdHash"], &["client_id_hash"]])
            .filter(|h| is_valid_client_id_hash(h));
        return Some((
            json!({
                "clientId": client_id,
                "clientSecret": client_secret,
            }),
            hash,
        ));
    }

    // 2. Candidate hash files: token's clientIdHash, AWS CLI JSON sha1, plain startUrl sha1
    let effective_start_url = start_url.unwrap_or(KIRO_IDC_BUILDER_ID_START_URL);
    let mut candidate_hashes = Vec::new();
    if let Some(hash) = pick_string(Some(token_data), &[&["clientIdHash"], &["client_id_hash"]]) {
        if is_valid_client_id_hash(&hash) {
            candidate_hashes.push(hash);
        }
    }
    let aws_cli_hash = compute_aws_cli_json_client_id_hash(effective_start_url);
    if !candidate_hashes.contains(&aws_cli_hash) {
        candidate_hashes.push(aws_cli_hash);
    }
    let plain_hash = compute_idc_client_id_hash(effective_start_url);
    if !candidate_hashes.contains(&plain_hash) {
        candidate_hashes.push(plain_hash);
    }

    for hash in candidate_hashes {
        let path = cache_dir.join(format!("{hash}.json"));
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&content) {
                let has_id = pick_string(Some(&parsed), &[&["clientId"], &["client_id"]]).is_some();
                let has_secret =
                    pick_string(Some(&parsed), &[&["clientSecret"], &["client_secret"]]).is_some();
                if has_id && has_secret {
                    return Some((parsed, Some(hash)));
                }
            }
        }
    }

    // 3. Fallback: scan other *.json files in ~/.aws/sso/cache/ for clientId + clientSecret
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return None;
    };
    let mut file_paths: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("json"))
                .unwrap_or(false)
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| !name.eq_ignore_ascii_case("kiro-auth-token.json"))
                    .unwrap_or(false)
        })
        .collect();
    file_paths.sort();

    for path in file_paths {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&content) else {
            continue;
        };
        let has_id = pick_string(Some(&parsed), &[&["clientId"], &["client_id"]]).is_some();
        let has_secret =
            pick_string(Some(&parsed), &[&["clientSecret"], &["client_secret"]]).is_some();
        if has_id && has_secret {
            let file_hash = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|stem| is_valid_client_id_hash(stem))
                .map(str::to_string);
            return Some((parsed, file_hash));
        }
    }

    None
}

pub(crate) fn read_local_oidc_credentials_from_dir(
    cache_dir: &Path,
) -> Result<KiroLocalOidcCredentials, String> {
    let token_path = cache_dir.join("kiro-auth-token.json");
    let raw = fs::read_to_string(&token_path).map_err(|_| {
        format!(
            "找不到 kiro-auth-token.json 文件（{}），请先在 Kiro IDE 中登录",
            token_path.display()
        )
    })?;
    let token_data = serde_json::from_str::<Value>(&raw)
        .map_err(|e| format!("解析 kiro-auth-token.json 失败: {}", e))?;

    let refresh_token = pick_string(
        Some(&token_data),
        &[&["refreshToken"], &["refresh_token"], &["refreshTokenJwt"]],
    )
    .ok_or_else(|| "kiro-auth-token.json 中缺少 refreshToken".to_string())?;

    let access_token = pick_string(
        Some(&token_data),
        &[&["accessToken"], &["access_token"], &["token"]],
    );
    let region = pick_string(
        Some(&token_data),
        &[&["region"], &["idcRegion"], &["idc_region"]],
    )
    .unwrap_or_else(|| "us-east-1".to_string());
    let auth_method = pick_string(Some(&token_data), &[&["authMethod"], &["auth_method"]]);
    let provider = pick_string(
        Some(&token_data),
        &[&["provider"], &["loginProvider"], &["login_option"]],
    );
    let mut start_url = pick_string(
        Some(&token_data),
        &[&["startUrl"], &["start_url"], &["issuerUrl"], &["issuer_url"]],
    );

    let is_social = auth_method
        .as_deref()
        .map(|v| v.eq_ignore_ascii_case("social"))
        .unwrap_or(false)
        || provider
            .as_deref()
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "google" | "github"))
            .unwrap_or(false);

    if is_social {
        let social_provider = resolve_social_provider_name(provider.as_deref(), None);
        return Ok(KiroLocalOidcCredentials {
            refresh_token,
            access_token,
            client_id: String::new(),
            client_secret: String::new(),
            region,
            login_type: "social".to_string(),
            social_provider: Some(social_provider),
            start_url: None,
            client_id_hash: None,
            source_path: token_path.to_string_lossy().to_string(),
        });
    }

    let (client_data, resolved_hash) =
        find_client_registration_in_cache_dir(cache_dir, &token_data, start_url.as_deref())
            .ok_or_else(|| {
                "找不到客户端注册文件（<clientIdHash>.json），请确保已在 Kiro IDE 中完成登录"
                    .to_string()
            })?;

    let client_id = pick_string(Some(&client_data), &[&["clientId"], &["client_id"]])
        .ok_or_else(|| "客户端注册文件中缺少 clientId".to_string())?;
    let client_secret = pick_string(Some(&client_data), &[&["clientSecret"], &["client_secret"]])
        .ok_or_else(|| "客户端注册文件中缺少 clientSecret".to_string())?;

    if start_url.is_none() {
        start_url = import_credentials::start_url_from_registration(&client_secret);
    }

    let is_enterprise = provider
        .as_deref()
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "enterprise" | "iam_sso" | "internal"))
        .unwrap_or(false)
        || start_url.as_deref().is_some_and(|raw_url| {
            url::Url::parse(raw_url).ok().is_some_and(|parsed| {
                parsed.scheme() == "https"
                    && parsed
                        .host_str()
                        .is_some_and(|host| host.ends_with(".awsapps.com") && host != "view.awsapps.com")
            })
        });

    Ok(KiroLocalOidcCredentials {
        refresh_token,
        access_token,
        client_id,
        client_secret,
        region,
        login_type: if is_enterprise {
            "enterprise".to_string()
        } else {
            "builderId".to_string()
        },
        social_provider: None,
        start_url,
        client_id_hash: resolved_hash,
        source_path: token_path.to_string_lossy().to_string(),
    })
}

pub fn read_local_oidc_credentials() -> Result<KiroLocalOidcCredentials, String> {
    let token_path = kiro_account::get_default_kiro_auth_token_path()?;
    let cache_dir = token_path
        .parent()
        .ok_or_else(|| "无法解析 AWS SSO 缓存目录".to_string())?;
    read_local_oidc_credentials_from_dir(cache_dir)
}

fn finalize_payload_identity(
    mut payload: KiroOAuthCompletePayload,
    fallback_provider: &str,
    fallback_label: Option<&str>,
) -> KiroOAuthCompletePayload {
    if payload.email.trim().is_empty() {
        if let Some(label) = normalize_non_empty(fallback_label) {
            if label.contains('@') {
                payload.email = label.clone();
                if payload.login_hint.is_none() {
                    payload.login_hint = Some(label);
                }
            }
        }
    }
    if payload
        .login_provider
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .is_none()
    {
        payload.login_provider = Some(fallback_provider.to_string());
    }
    payload
}

pub async fn build_payload_from_oidc_credentials(
    input: &KiroOidcCredentialInput,
) -> Result<KiroOAuthCompletePayload, String> {
    let refresh_token = normalize_non_empty(Some(input.refresh_token.as_str()))
        .ok_or_else(|| "请填写 Refresh Token".to_string())?;
    let kind = resolve_login_kind(
        input.login_type.as_deref(),
        input.social_provider.as_deref(),
        input.client_id.as_deref(),
        input.client_secret.as_deref(),
    );

    if kind == OidcLoginKind::Social {
        let provider = resolve_social_provider_name(
            input.login_type.as_deref(),
            input.social_provider.as_deref(),
        );
        let region = normalize_idc_region(input.region.as_deref()).unwrap_or_else(|_| "us-east-1".to_string());
        logger::log_info(&format!(
            "[Kiro OIDC] 正在通过 Social Refresh Token 刷新凭证: provider={}",
            provider
        ));
        let mut token = refresh_token_via_remote(&refresh_token).await?;
        if !token.is_object() {
            token = json!({});
        }
        if let Some(obj) = token.as_object_mut() {
            obj.entry("refreshToken".to_string())
                .or_insert_with(|| Value::String(refresh_token.clone()));
            obj.insert("authMethod".to_string(), Value::String("social".to_string()));
            obj.insert("provider".to_string(), Value::String(provider.clone()));
            obj.insert("loginProvider".to_string(), Value::String(provider.clone()));
            obj.entry("region".to_string())
                .or_insert_with(|| Value::String(region));
        }
        ensure_expires_at_from_expires_in(&mut token);

        let payload = build_payload_from_snapshot(token, None, None)?;
        let payload = enrich_payload_with_runtime_usage(payload).await;
        return Ok(finalize_payload_identity(
            payload,
            &provider,
            input.label.as_deref(),
        ));
    }

    let client_id = normalize_non_empty(input.client_id.as_deref())
        .ok_or_else(|| "请填写 Client ID".to_string())?;
    let client_secret = normalize_non_empty(input.client_secret.as_deref())
        .ok_or_else(|| "请填写 Client Secret".to_string())?;
    let region = normalize_idc_region(input.region.as_deref())?;
    let provider = match kind {
        OidcLoginKind::Enterprise => "Enterprise",
        OidcLoginKind::BuilderId => "BuilderId",
        OidcLoginKind::Social => unreachable!(),
    };

    let start_url = match kind {
        OidcLoginKind::BuilderId => KIRO_IDC_BUILDER_ID_START_URL.to_string(),
        OidcLoginKind::Enterprise => normalize_enterprise_start_url(input.start_url.as_deref())?
            .or_else(|| import_credentials::start_url_from_registration(&client_secret))
            .unwrap_or_default(),
        OidcLoginKind::Social => unreachable!(),
    };

    logger::log_info(&format!(
        "[Kiro OIDC] 正在通过 AWS OIDC 刷新凭证: provider={}, region={}",
        provider, region
    ));

    let endpoint = KIRO_AWS_OIDC_TOKEN_ENDPOINT_FMT.replace("{region}", region.as_str());
    let response = idc_token::request(
        &idc_http_client()?,
        endpoint.as_str(),
        idc_token::TokenRequest {
            client_id: client_id.as_str(),
            client_secret: client_secret.as_str(),
            grant: idc_token::Grant::RefreshToken {
                value: refresh_token.as_str(),
            },
        },
    )
    .send()
    .await
    .map_err(|e| format!("请求 AWS OIDC 令牌接口失败: {}", e))?;

    let status = response.status();
    let body = response
        .text()
        .await
        .unwrap_or_else(|_| "<no-body>".to_string());
    if !status.is_success() {
        let detail = serde_json::from_str::<KiroIdcErrorResponse>(&body)
            .ok()
            .and_then(|err| {
                err.error_description
                    .filter(|v| !v.trim().is_empty())
                    .or(err.error)
            })
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        return Err(format!("AWS OIDC 令牌刷新失败: {}", detail));
    }

    let mut token = unwrap_token_response(
        serde_json::from_str::<Value>(&body)
            .map_err(|e| format!("解析 AWS OIDC 令牌响应失败: {}", e))?,
    );
    if !token.is_object() {
        token = json!({});
    }
    ensure_expires_at_from_expires_in(&mut token);

    let client_id_hash = normalize_non_empty(input.client_id_hash.as_deref())
        .filter(|h| is_valid_client_id_hash(h))
        .unwrap_or_else(|| {
            if !start_url.is_empty() {
                compute_idc_client_id_hash(&start_url)
            } else {
                compute_idc_client_id_hash(&client_id)
            }
        });

    let client_registration = json!({
        "clientId": client_id.clone(),
        "clientSecret": client_secret.clone(),
    });

    if let Some(obj) = token.as_object_mut() {
        obj.entry("refreshToken".to_string())
            .or_insert_with(|| Value::String(refresh_token.clone()));
        obj.insert("authMethod".to_string(), Value::String("IdC".to_string()));
        obj.insert("provider".to_string(), Value::String(provider.to_string()));
        obj.insert(
            "loginProvider".to_string(),
            Value::String(provider.to_string()),
        );
        obj.insert("region".to_string(), Value::String(region.clone()));
        obj.insert("idcRegion".to_string(), Value::String(region.clone()));
        obj.insert("idc_region".to_string(), Value::String(region.clone()));
        obj.insert("clientId".to_string(), Value::String(client_id.clone()));
        obj.insert("client_id".to_string(), Value::String(client_id.clone()));
        obj.insert(
            "clientSecret".to_string(),
            Value::String(client_secret.clone()),
        );
        obj.insert(
            "client_secret".to_string(),
            Value::String(client_secret.clone()),
        );
        obj.insert(
            "clientIdHash".to_string(),
            Value::String(client_id_hash.clone()),
        );
        obj.insert("clientRegistration".to_string(), client_registration);
        if !start_url.is_empty() {
            obj.insert("startUrl".to_string(), Value::String(start_url.clone()));
            obj.insert("issuerUrl".to_string(), Value::String(start_url.clone()));
            obj.insert("issuer_url".to_string(), Value::String(start_url));
        }
    }

    let payload = build_payload_from_snapshot(token, None, None)?;
    let payload = enrich_payload_with_runtime_usage(payload).await;
    Ok(finalize_payload_identity(
        payload,
        provider,
        input.label.as_deref(),
    ))
}

pub async fn build_payload_from_sso_token(
    raw_token: &str,
    raw_region: Option<&str>,
) -> Result<KiroOAuthCompletePayload, String> {
    let bearer_token = clean_sso_bearer_token(raw_token)?;
    let region = normalize_idc_region(raw_region)?;
    let start_url = KIRO_IDC_BUILDER_ID_START_URL;
    let client = idc_http_client()?;

    // Step 1: Register OIDC public client
    logger::log_info(&format!(
        "[Kiro SSO] Step 1/7 注册 AWS OIDC 客户端: region={}",
        region
    ));
    let register_endpoint =
        KIRO_AWS_OIDC_CLIENT_REGISTER_ENDPOINT_FMT.replace("{region}", region.as_str());
    let reg_res = client
        .post(&register_endpoint)
        .header("Content-Type", "application/json")
        .json(&json!({
            "clientName": "AI IDE Tools Kiro",
            "clientType": "public",
            "scopes": [
                "codewhisperer:analysis",
                "codewhisperer:completions",
                "codewhisperer:conversations",
                "codewhisperer:taskassist",
                "codewhisperer:transformations"
            ],
            "grantTypes": [
                "urn:ietf:params:oauth:grant-type:device_code",
                "refresh_token"
            ],
            "issuerUrl": start_url
        }))
        .send()
        .await
        .map_err(|e| format!("注册 AWS OIDC 客户端失败: {}", e))?;
    let reg_status = reg_res.status();
    let reg_body = reg_res
        .text()
        .await
        .map_err(|e| format!("读取客户端注册响应失败: {}", e))?;
    if !reg_status.is_success() {
        return Err(format!(
            "注册 AWS OIDC 客户端失败: HTTP {}",
            reg_status.as_u16()
        ));
    }
    let registration: KiroIdcClientRegistrationResponse = serde_json::from_str(&reg_body)
        .map_err(|e| format!("解析 AWS OIDC 客户端注册响应失败: {}", e))?;
    let client_registration = serde_json::to_value(&registration)
        .map_err(|e| format!("序列化客户端注册信息失败: {}", e))?;

    // Step 2: Start device authorization
    logger::log_info("[Kiro SSO] Step 2/7 发起设备授权");
    let dev_endpoint =
        KIRO_AWS_OIDC_DEVICE_AUTH_ENDPOINT_FMT.replace("{region}", region.as_str());
    let dev_res = client
        .post(&dev_endpoint)
        .header("Content-Type", "application/json")
        .json(&json!({
            "clientId": registration.client_id.clone(),
            "clientSecret": registration.client_secret.clone(),
            "startUrl": start_url
        }))
        .send()
        .await
        .map_err(|e| format!("发起设备授权失败: {}", e))?;
    let dev_status = dev_res.status();
    let dev_body = dev_res
        .text()
        .await
        .map_err(|e| format!("读取设备授权响应失败: {}", e))?;
    if !dev_status.is_success() {
        return Err(format!("设备授权失败: HTTP {}", dev_status.as_u16()));
    }
    let device: KiroIdcDeviceAuthorizationResponse = serde_json::from_str(&dev_body)
        .map_err(|e| format!("解析设备授权响应失败: {}", e))?;
    if device.device_code.trim().is_empty() || device.user_code.trim().is_empty() {
        return Err("设备授权响应缺少 deviceCode 或 userCode".to_string());
    }

    // Step 3: Verify SSO bearer token via portal.sso.us-east-1.amazonaws.com/token/whoAmI
    logger::log_info("[Kiro SSO] Step 3/7 验证 SSO Token");
    let who_res = client
        .get(format!("{KIRO_AWS_SSO_PORTAL_BASE}/token/whoAmI"))
        .header("Authorization", format!("Bearer {bearer_token}"))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("验证 SSO Token 失败: {}", e))?;
    if !who_res.status().is_success() {
        return Err(format!(
            "SSO Token 无效或已过期 (whoAmI HTTP {})",
            who_res.status().as_u16()
        ));
    }

    // Step 4: Create device session token
    logger::log_info("[Kiro SSO] Step 4/7 获取设备会话 Token");
    let sess_res = client
        .post(format!("{KIRO_AWS_SSO_PORTAL_BASE}/session/device"))
        .header("Authorization", format!("Bearer {bearer_token}"))
        .header("Content-Type", "application/json")
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| format!("获取设备会话失败: {}", e))?;
    let sess_status = sess_res.status();
    let sess_body = sess_res
        .text()
        .await
        .map_err(|e| format!("读取设备会话响应失败: {}", e))?;
    if !sess_status.is_success() {
        return Err(format!("获取设备会话失败: HTTP {}", sess_status.as_u16()));
    }
    let session: AwsPortalDeviceSessionResponse = serde_json::from_str(&sess_body)
        .map_err(|e| format!("解析设备会话响应失败: {}", e))?;
    if session.token.trim().is_empty() {
        return Err("获取设备会话失败：返回 token 为空".to_string());
    }

    // Step 5: Accept user code
    logger::log_info("[Kiro SSO] Step 5/7 确认设备授权码");
    let accept_endpoint =
        KIRO_AWS_OIDC_ACCEPT_USER_CODE_ENDPOINT_FMT.replace("{region}", region.as_str());
    let accept_res = client
        .post(&accept_endpoint)
        .header("Content-Type", "application/json")
        .header("Referer", "https://view.awsapps.com/")
        .json(&json!({
            "userCode": device.user_code.clone(),
            "userSessionId": session.token.clone()
        }))
        .send()
        .await
        .map_err(|e| format!("接受用户代码失败: {}", e))?;
    let accept_status = accept_res.status();
    let accept_body = accept_res
        .text()
        .await
        .map_err(|e| format!("读取接受用户代码响应失败: {}", e))?;
    if !accept_status.is_success() {
        return Err(format!("接受用户代码失败: HTTP {}", accept_status.as_u16()));
    }
    let accept_data: AwsOidcAcceptUserCodeResponse =
        serde_json::from_str(&accept_body).unwrap_or(AwsOidcAcceptUserCodeResponse {
            device_context: None,
        });

    // Step 6: Approve authorization via associate_token when deviceContextId is present
    if let Some(ctx) = accept_data.device_context {
        if let Some(device_context_id) = normalize_non_empty(ctx.device_context_id.as_deref()) {
            logger::log_info("[Kiro SSO] Step 6/7 批准设备授权");
            let associate_endpoint =
                KIRO_AWS_OIDC_ASSOCIATE_TOKEN_ENDPOINT_FMT.replace("{region}", region.as_str());
            let approve_res = client
                .post(&associate_endpoint)
                .header("Content-Type", "application/json")
                .header("Referer", "https://view.awsapps.com/")
                .json(&json!({
                    "deviceContext": {
                        "deviceContextId": device_context_id,
                        "clientId": ctx.client_id.unwrap_or_else(|| registration.client_id.clone()),
                        "clientType": ctx.client_type.unwrap_or_else(|| "public".to_string())
                    },
                    "userSessionId": session.token.clone()
                }))
                .send()
                .await
                .map_err(|e| format!("批准授权失败: {}", e))?;
            if !approve_res.status().is_success() {
                return Err(format!(
                    "批准授权失败: HTTP {}",
                    approve_res.status().as_u16()
                ));
            }
        }
    }

    // Step 7: Poll /token until issued
    logger::log_info("[Kiro SSO] Step 7/7 轮询获取 Access/Refresh Token");
    let token_endpoint = KIRO_AWS_OIDC_TOKEN_ENDPOINT_FMT.replace("{region}", region.as_str());
    let mut interval_secs = device.interval.unwrap_or(1).max(1);
    let started_at = Instant::now();
    let timeout = Duration::from_secs(SSO_DEVICE_AUTH_TIMEOUT_SECS);

    let token = loop {
        if started_at.elapsed() >= timeout {
            return Err("SSO 授权超时，请检查 Token 有效性后重试".to_string());
        }
        tokio::time::sleep(Duration::from_secs(interval_secs)).await;

        let token_res = idc_token::request(
            &client,
            &token_endpoint,
            idc_token::TokenRequest {
                client_id: registration.client_id.as_str(),
                client_secret: registration.client_secret.as_str(),
                grant: idc_token::Grant::DeviceCode {
                    value: device.device_code.as_str(),
                },
            },
        )
        .send()
        .await
        .map_err(|e| format!("轮询 AWS OIDC Token 失败: {}", e))?;

        let status = token_res.status();
        let body = token_res
            .text()
            .await
            .unwrap_or_else(|_| "<no-body>".to_string());
        if status.is_success() {
            let parsed: KiroIdcTokenResponse = serde_json::from_str(&body)
                .map_err(|e| format!("解析 AWS OIDC Token 响应失败: {}", e))?;
            break parsed;
        }
        if status.as_u16() == 400 {
            let err_data = serde_json::from_str::<KiroIdcErrorResponse>(&body).ok();
            let err_code = err_data
                .as_ref()
                .and_then(|e| e.error.as_deref())
                .unwrap_or("");
            if err_code == "authorization_pending" {
                continue;
            }
            if err_code == "slow_down" {
                interval_secs = interval_secs.saturating_add(5);
                continue;
            }
            let desc = err_data
                .as_ref()
                .and_then(|e| e.error_description.as_deref())
                .unwrap_or("");
            return Err(if desc.is_empty() {
                format!("SSO Token 获取失败: {}", if err_code.is_empty() { "HTTP 400" } else { err_code })
            } else {
                format!("SSO Token 获取失败: {} ({})", err_code, desc)
            });
        }
        return Err(format!("SSO Token 轮询异常: HTTP {}", status.as_u16()));
    };

    let expires_at = now_timestamp() + token.expires_in.max(1) as i64;
    let client_id_hash = compute_idc_client_id_hash(start_url);
    let mut auth_token = json!({
        "accessToken": token.access_token,
        "refreshToken": token.refresh_token,
        "expiresIn": token.expires_in,
        "expiresAt": expires_at,
        "authMethod": "IdC",
        "provider": "BuilderId",
        "loginProvider": "BuilderId",
        "idc_region": region.clone(),
        "idcRegion": region.clone(),
        "region": region.clone(),
        "issuer_url": start_url,
        "issuerUrl": start_url,
        "startUrl": start_url,
        "clientId": registration.client_id.clone(),
        "client_id": registration.client_id.clone(),
        "clientSecret": registration.client_secret.clone(),
        "client_secret": registration.client_secret.clone(),
        "clientIdHash": client_id_hash,
        "clientRegistration": client_registration,
    });
    if let Some(id_token) = token.id_token {
        auth_token["idToken"] = Value::String(id_token);
    }
    if let Some(token_type) = token.token_type {
        auth_token["tokenType"] = Value::String(token_type);
    }

    let payload = build_payload_from_snapshot(auth_token, None, None)?;
    let payload = enrich_payload_with_runtime_usage(payload).await;
    Ok(finalize_payload_identity(payload, "BuilderId", None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn create_temp_cache_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cockpit_tools_kiro_oidc_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp cache dir");
        dir
    }

    #[test]
    fn clean_sso_bearer_token_strips_cookie_prefix_and_semicolon() {
        assert_eq!(
            clean_sso_bearer_token("  x-amz-sso_authn=eyJlbmMiOiJBMjU2; Path=/; HttpOnly ").unwrap(),
            "eyJlbmMiOiJBMjU2"
        );
        assert_eq!(
            clean_sso_bearer_token("eyJlbmMiOiJBMjU2").unwrap(),
            "eyJlbmMiOiJBMjU2"
        );
        assert!(clean_sso_bearer_token("   ").is_err());
        assert!(clean_sso_bearer_token("x-amz-sso_authn= ;").is_err());
        assert_eq!(
            clean_sso_bearer_token("Cookie: session=other; x-amz-sso_authn=token==; theme=dark").unwrap(),
            "token=="
        );
        assert_eq!(clean_sso_bearer_token("Cookie=x-amz-sso_authn=token==").unwrap(), "token==");
    }

    #[test]
    fn resolve_login_kind_handles_builder_enterprise_and_social() {
        assert_eq!(
            resolve_login_kind(Some("builderId"), None, Some("cid"), Some("sec")),
            OidcLoginKind::BuilderId
        );
        assert_eq!(
            resolve_login_kind(Some("enterprise"), None, Some("cid"), Some("sec")),
            OidcLoginKind::Enterprise
        );
        assert_eq!(
            resolve_login_kind(Some("social"), Some("Github"), None, None),
            OidcLoginKind::Social
        );
        assert_eq!(
            resolve_login_kind(None, None, None, None),
            OidcLoginKind::Social
        );
        assert_eq!(
            resolve_login_kind(None, None, Some("cid"), Some("sec")),
            OidcLoginKind::BuilderId
        );
    }

    #[test]
    fn read_local_oidc_credentials_loads_builder_id_via_aws_cli_json_hash() {
        let dir = create_temp_cache_dir("builder_cli_hash");
        let hash = compute_aws_cli_json_client_id_hash(KIRO_IDC_BUILDER_ID_START_URL);
        fs::write(
            dir.join("kiro-auth-token.json"),
            json!({
                "accessToken": "at_local",
                "refreshToken": "rt_local",
                "region": "us-west-2",
                "authMethod": "IdC",
                "provider": "BuilderId"
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.join(format!("{hash}.json")),
            json!({
                "clientId": "cid_123",
                "clientSecret": "csec_456"
            })
            .to_string(),
        )
        .unwrap();

        let creds = read_local_oidc_credentials_from_dir(&dir).expect("should read credentials");
        assert_eq!(creds.refresh_token, "rt_local");
        assert_eq!(creds.client_id, "cid_123");
        assert_eq!(creds.client_secret, "csec_456");
        assert_eq!(creds.region, "us-west-2");
        assert_eq!(creds.login_type, "builderId");
        assert_eq!(creds.client_id_hash.as_deref(), Some(hash.as_str()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_local_oidc_credentials_loads_social_without_client_registration() {
        let dir = create_temp_cache_dir("social_local");
        fs::write(
            dir.join("kiro-auth-token.json"),
            json!({
                "refreshToken": "rt_social_123",
                "authMethod": "social",
                "provider": "Github"
            })
            .to_string(),
        )
        .unwrap();

        let creds = read_local_oidc_credentials_from_dir(&dir).expect("should read social creds");
        assert_eq!(creds.refresh_token, "rt_social_123");
        assert_eq!(creds.login_type, "social");
        assert_eq!(creds.social_provider.as_deref(), Some("Github"));
        assert!(creds.client_id.is_empty());
        assert!(creds.client_secret.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_local_oidc_credentials_scans_fallback_registration_and_detects_enterprise() {
        let dir = create_temp_cache_dir("enterprise_scan");
        let random_hash = "0123456789abcdef0123456789abcdef01234567";
        fs::write(
            dir.join("kiro-auth-token.json"),
            json!({
                "refreshToken": "rt_ent",
                "region": "eu-central-1",
                "startUrl": "https://acme.awsapps.com/start"
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.join(format!("{random_hash}.json")),
            json!({
                "clientId": "ent_cid",
                "clientSecret": "ent_secret"
            })
            .to_string(),
        )
        .unwrap();

        let creds = read_local_oidc_credentials_from_dir(&dir).expect("should detect enterprise");
        assert_eq!(creds.login_type, "enterprise");
        assert_eq!(creds.region, "eu-central-1");
        assert_eq!(
            creds.start_url.as_deref(),
            Some("https://acme.awsapps.com/start")
        );
        assert_eq!(creds.client_id, "ent_cid");
        assert_eq!(creds.client_secret, "ent_secret");

        let _ = fs::remove_dir_all(&dir);
    }
}
