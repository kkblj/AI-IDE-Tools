import { invoke } from '@tauri-apps/api/core';
import type { DeepSeekAccount } from '../types/deepseek';

export interface DeepSeekOAuthStartResponse {
  loginId: string;
  authUrl: string;
  expiresIn: number;
}

export interface DeepSeekTokenImportEntry {
  token: string;
  authMode?: 'auto' | 'oauth' | 'api_key' | null;
  label?: string | null;
  apiBaseUrl?: string | null;
  note?: string | null;
}

export interface DeepSeekBatchImportFailure {
  tokenPreview: string;
  error: string;
}

export interface DeepSeekBatchImportResult {
  imported: DeepSeekAccount[];
  failed: DeepSeekBatchImportFailure[];
}

export async function listDeepSeekAccounts(): Promise<DeepSeekAccount[]> {
  return await invoke('list_deepseek_accounts');
}

export async function deleteDeepSeekAccount(accountId: string): Promise<void> {
  return await invoke('delete_deepseek_account', { accountId });
}

export async function deleteDeepSeekAccounts(accountIds: string[]): Promise<void> {
  return await invoke('delete_deepseek_accounts', { accountIds });
}

export async function importDeepSeekFromJson(jsonContent: string): Promise<DeepSeekAccount[]> {
  return await invoke('import_deepseek_from_json', { jsonContent });
}

export async function importDeepSeekFromLocal(): Promise<DeepSeekAccount[]> {
  return await invoke('import_deepseek_from_local');
}

export async function exportDeepSeekAccounts(accountIds: string[]): Promise<string> {
  return await invoke('export_deepseek_accounts', { accountIds });
}

export async function refreshDeepSeekAccount(accountId: string): Promise<DeepSeekAccount> {
  return await invoke('refresh_deepseek_account', { accountId });
}

export async function refreshAllDeepSeekAccounts(): Promise<number> {
  return await invoke('refresh_all_deepseek_accounts');
}

export async function addDeepSeekAccountWithToken(
  token: string,
  options?: {
    authMode?: 'auto' | 'oauth' | 'api_key' | null;
    label?: string | null;
    apiBaseUrl?: string | null;
    note?: string | null;
  },
): Promise<DeepSeekAccount> {
  return await invoke('add_deepseek_account_with_token', {
    token,
    authMode: options?.authMode && options.authMode !== 'auto' ? options.authMode : null,
    label: options?.label ?? null,
    apiBaseUrl: options?.apiBaseUrl ?? null,
    note: options?.note ?? null,
  });
}

export async function batchAddDeepSeekAccountsWithTokens(
  entries: DeepSeekTokenImportEntry[],
): Promise<DeepSeekBatchImportResult> {
  return await invoke('batch_add_deepseek_accounts_with_tokens', {
    entries: entries.map((e) => ({
      token: e.token,
      authMode: e.authMode && e.authMode !== 'auto' ? e.authMode : null,
      label: e.label ?? null,
      apiBaseUrl: e.apiBaseUrl ?? null,
      note: e.note ?? null,
    })),
  });
}

export async function updateDeepSeekAccountTags(
  accountId: string,
  tags: string[],
): Promise<DeepSeekAccount> {
  return await invoke('update_deepseek_account_tags', { accountId, tags });
}

export async function updateDeepSeekAccountNote(
  accountId: string,
  note: string,
): Promise<DeepSeekAccount> {
  return await invoke('update_deepseek_account_note', { accountId, note });
}

export async function getDeepSeekAccountsIndexPath(): Promise<string> {
  return await invoke('get_deepseek_accounts_index_path');
}

export async function switchDeepSeekAccount(accountId: string): Promise<string> {
  return await invoke('switch_deepseek_account', { accountId });
}

export async function startDeepSeekOAuthLogin(): Promise<DeepSeekOAuthStartResponse> {
  return await invoke('deepseek_oauth_login_start');
}

export async function peekDeepSeekOAuthLogin(): Promise<DeepSeekOAuthStartResponse | null> {
  return await invoke('deepseek_oauth_login_peek');
}

export async function submitDeepSeekOAuthCallback(
  loginId: string,
  callbackInput: string,
): Promise<void> {
  return await invoke('deepseek_oauth_login_submit_callback', {
    loginId,
    callbackInput,
  });
}

export async function completeDeepSeekOAuthLogin(loginId: string): Promise<DeepSeekAccount> {
  return await invoke('deepseek_oauth_login_complete', { loginId });
}

export async function cancelDeepSeekOAuthLogin(loginId?: string): Promise<void> {
  return await invoke('deepseek_oauth_login_cancel', { loginId: loginId ?? null });
}
