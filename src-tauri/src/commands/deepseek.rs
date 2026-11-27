use tauri::Emitter;

use crate::models::deepseek::{
    DeepSeekAccount, DeepSeekBatchImportFailure, DeepSeekBatchImportResult,
    DeepSeekOAuthStartResponse, DeepSeekTokenImportEntry,
};
use crate::modules::{deepseek_account, deepseek_oauth, logger};

#[tauri::command]
pub fn list_deepseek_accounts() -> Result<Vec<DeepSeekAccount>, String> {
    deepseek_account::list_accounts_checked()
}

#[tauri::command]
pub fn delete_deepseek_account(app: tauri::AppHandle, account_id: String) -> Result<(), String> {
    deepseek_account::remove_account(&account_id)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(())
}

#[tauri::command]
pub fn delete_deepseek_accounts(
    app: tauri::AppHandle,
    account_ids: Vec<String>,
) -> Result<(), String> {
    deepseek_account::remove_accounts(&account_ids)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(())
}

#[tauri::command]
pub fn import_deepseek_from_json(
    app: tauri::AppHandle,
    json_content: String,
) -> Result<Vec<DeepSeekAccount>, String> {
    let imported = deepseek_account::import_from_json(&json_content)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(imported)
}

#[tauri::command]
pub fn export_deepseek_accounts(account_ids: Vec<String>) -> Result<String, String> {
    deepseek_account::export_accounts(&account_ids)
}

#[tauri::command]
pub async fn refresh_deepseek_account(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<DeepSeekAccount, String> {
    let account = deepseek_account::refresh_account(&account_id).await?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(account)
}

#[tauri::command]
pub async fn refresh_all_deepseek_accounts(app: tauri::AppHandle) -> Result<i32, String> {
    let results = deepseek_account::refresh_all_accounts().await?;
    let ok_count = results.iter().filter(|(_, res)| res.is_ok()).count();
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(ok_count as i32)
}

#[tauri::command]
pub async fn add_deepseek_account_with_token(
    app: tauri::AppHandle,
    token: String,
    auth_mode: Option<String>,
    label: Option<String>,
    api_base_url: Option<String>,
    note: Option<String>,
) -> Result<DeepSeekAccount, String> {
    let payload = deepseek_oauth::build_payload_from_token(
        &token,
        auth_mode.as_deref(),
        label.as_deref(),
        api_base_url.as_deref(),
        note,
    )
    .await?;
    let account = deepseek_account::upsert_account(payload)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(account)
}

#[tauri::command]
pub async fn batch_add_deepseek_accounts_with_tokens(
    app: tauri::AppHandle,
    entries: Vec<DeepSeekTokenImportEntry>,
) -> Result<DeepSeekBatchImportResult, String> {
    let total = entries.len();
    let mut imported = Vec::new();
    let mut failed = Vec::new();

    for (index, entry) in entries.into_iter().enumerate() {
        let preview = deepseek_oauth::preview_token(&entry.token);
        let _ = app.emit(
            "deepseek:token-import-progress",
            serde_json::json!({
                "current": index + 1,
                "total": total,
                "tokenPreview": preview,
            }),
        );
        match deepseek_oauth::build_payload_from_token(
            &entry.token,
            entry.auth_mode.as_deref(),
            entry.label.as_deref(),
            entry.api_base_url.as_deref(),
            entry.note,
        )
        .await
        {
            Ok(payload) => match deepseek_account::upsert_account(payload) {
                Ok(account) => {
                    let _ = app.emit(
                        "deepseek:token-import-progress",
                        serde_json::json!({
                            "current": index + 1,
                            "total": total,
                            "email": account.email,
                        }),
                    );
                    imported.push(account);
                }
                Err(err) => failed.push(DeepSeekBatchImportFailure {
                    token_preview: preview,
                    error: err,
                }),
            },
            Err(err) => failed.push(DeepSeekBatchImportFailure {
                token_preview: preview,
                error: err,
            }),
        }
    }

    if !imported.is_empty() {
        let _ = crate::modules::tray::update_tray_menu(&app);
    }

    Ok(DeepSeekBatchImportResult { imported, failed })
}

#[tauri::command]
pub async fn update_deepseek_account_tags(
    account_id: String,
    tags: Vec<String>,
) -> Result<DeepSeekAccount, String> {
    deepseek_account::update_account_tags(&account_id, tags)
}

#[tauri::command]
pub async fn update_deepseek_account_note(
    account_id: String,
    note: String,
) -> Result<DeepSeekAccount, String> {
    deepseek_account::update_account_note(&account_id, note)
}

#[tauri::command]
pub fn get_deepseek_accounts_index_path() -> Result<String, String> {
    deepseek_account::accounts_index_path_string()
}

#[tauri::command]
pub async fn import_deepseek_from_local(
    app: tauri::AppHandle,
) -> Result<Vec<DeepSeekAccount>, String> {
    let imported = deepseek_account::import_from_local().await?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(imported)
}

#[tauri::command]
pub async fn switch_deepseek_account(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<String, String> {
    logger::log_info(&format!(
        "[DeepSeek Switch] 开始切换 DeepSeek 账号: account_id={}",
        account_id
    ));
    let account = tauri::async_runtime::spawn_blocking(move || {
        deepseek_account::switch_account(&account_id)
    })
    .await
    .map_err(|e| format!("切换 DeepSeek 账号任务失败: {e}"))??;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(format!("已切换至 DeepSeek 账号: {}", account.email))
}

#[tauri::command]
pub async fn deepseek_oauth_login_start() -> Result<DeepSeekOAuthStartResponse, String> {
    deepseek_oauth::start_oauth_login().await
}

#[tauri::command]
pub fn deepseek_oauth_login_peek() -> Option<DeepSeekOAuthStartResponse> {
    deepseek_oauth::peek_oauth_login()
}

#[tauri::command]
pub fn deepseek_oauth_login_submit_callback(
    login_id: String,
    callback_input: String,
) -> Result<(), String> {
    deepseek_oauth::submit_oauth_callback(&login_id, &callback_input)
}

#[tauri::command]
pub async fn deepseek_oauth_login_complete(
    app: tauri::AppHandle,
    login_id: String,
) -> Result<DeepSeekAccount, String> {
    let payload = deepseek_oauth::complete_oauth_login(&login_id).await?;
    let account = deepseek_account::upsert_account(payload)?;
    let _ = crate::modules::tray::update_tray_menu(&app);
    Ok(account)
}

#[tauri::command]
pub fn deepseek_oauth_login_cancel(login_id: Option<String>) -> Result<(), String> {
    deepseek_oauth::cancel_oauth_login(login_id.as_deref());
    Ok(())
}
