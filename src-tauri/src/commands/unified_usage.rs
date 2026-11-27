//! Tauri IPC commands for unified multi-platform & multi-account usage statistics and cache hit rate.

use crate::modules::unified_usage::{
    self, UnifiedUsageQuery, UnifiedUsageReport, UnifiedUsageSyncAndQueryResponse,
    UnifiedUsageSyncResult,
};

#[tauri::command]
pub async fn unified_usage_sync(rebuild: Option<bool>) -> Result<UnifiedUsageSyncResult, String> {
    let rebuild = rebuild.unwrap_or(false);
    tokio::task::spawn_blocking(move || unified_usage::sync_unified_usage(rebuild))
        .await
        .map_err(|e| format!("同步统一用量任务失败: {e}"))?
}

#[tauri::command]
pub async fn unified_usage_query(
    query: Option<UnifiedUsageQuery>,
) -> Result<UnifiedUsageReport, String> {
    let query = query.unwrap_or_default();
    tokio::task::spawn_blocking(move || unified_usage::query_unified_usage(query))
        .await
        .map_err(|e| format!("查询统一用量任务失败: {e}"))?
}

#[tauri::command]
pub async fn unified_usage_sync_and_query(
    rebuild: Option<bool>,
    query: Option<UnifiedUsageQuery>,
) -> Result<UnifiedUsageSyncAndQueryResponse, String> {
    let rebuild = rebuild.unwrap_or(false);
    let query = query.unwrap_or_default();
    tokio::task::spawn_blocking(move || unified_usage::sync_and_query_unified_usage(rebuild, query))
        .await
        .map_err(|e| format!("同步并查询统一用量任务失败: {e}"))?
}
