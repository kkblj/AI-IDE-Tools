import { invoke } from '@tauri-apps/api/core';
import { KiroAccount } from '../types/kiro';
import i18n from '../i18n';
import { formatKiroImportError } from './kiroImportErrors';

export interface KiroOAuthLoginStartResponse {
  loginId: string;
  userCode: string;
  verificationUri: string;
  verificationUriComplete?: string | null;
  expiresIn: number;
  intervalSeconds: number;
  callbackUrl?: string | null;
}

/** 列出所有 Kiro 账号 */
export async function listKiroAccounts(): Promise<KiroAccount[]> {
  return await invoke('list_kiro_accounts');
}

/** 删除 Kiro 账号 */
export async function deleteKiroAccount(accountId: string): Promise<void> {
  return await invoke('delete_kiro_account', { accountId });
}

/** 批量删除 Kiro 账号 */
export async function deleteKiroAccounts(accountIds: string[]): Promise<void> {
  return await invoke('delete_kiro_accounts', { accountIds });
}

/** 从 JSON 字符串导入账号 */
export async function importKiroFromJson(jsonContent: string): Promise<KiroAccount[]> {
  try {
    return await invoke('import_kiro_from_json', { jsonContent });
  } catch (error) {
    throw new Error(formatKiroImportError(error instanceof Error ? error.message : String(error), i18n.t.bind(i18n)));
  }
}

/** 从本机 Kiro 客户端导入当前登录账号 */
export async function importKiroFromLocal(): Promise<KiroAccount[]> {
  return await invoke('import_kiro_from_local');
}

/** 导出 Kiro 账号 */
export async function exportKiroAccounts(accountIds: string[]): Promise<string> {
  return await invoke('export_kiro_accounts', { accountIds });
}

/** 刷新单个账号 token/usage */
export async function refreshKiroToken(accountId: string): Promise<KiroAccount> {
  try {
    return await invoke('refresh_kiro_token', { accountId });
  } catch (error) {
    throw new Error(formatKiroImportError(error instanceof Error ? error.message : String(error), i18n.t.bind(i18n)));
  }
}

/** 刷新全部账号 token/usage */
export async function refreshAllKiroTokens(): Promise<number> {
  return await invoke('refresh_all_kiro_tokens');
}

/** Kiro OAuth：开始登录（浏览器授权 + 本地回调） */
export type KiroOAuthLoginStartOptions = {
  method: 'social' | 'builderId' | 'enterprise';
  region?: string;
  startUrl?: string;
};

export async function startKiroOAuthLogin(
  options?: KiroOAuthLoginStartOptions,
): Promise<KiroOAuthLoginStartResponse> {
  return await invoke('kiro_oauth_login_start', { options: options ?? null });
}

/** Kiro OAuth：完成登录（等待本地回调，直到成功/失败/超时） */
export async function completeKiroOAuthLogin(loginId: string): Promise<KiroAccount> {
  return await invoke('kiro_oauth_login_complete', { loginId });
}

/** Kiro OAuth：取消登录 */
export async function cancelKiroOAuthLogin(loginId?: string): Promise<void> {
  return await invoke('kiro_oauth_login_cancel', { loginId: loginId ?? null });
}

/** Kiro OAuth：手动提交回调链接 */
export async function submitKiroOAuthCallbackUrl(
  loginId: string,
  callbackUrl: string,
): Promise<void> {
  return await invoke('kiro_oauth_submit_callback_url', { loginId, callbackUrl });
}

/** 通过 Kiro access token 添加账号 */
export async function addKiroAccountWithToken(accessToken: string): Promise<KiroAccount> {
  return await invoke('add_kiro_account_with_token', {
    accessToken,
    access_token: accessToken,
  });
}

export type KiroOidcLoginType = 'builderId' | 'enterprise' | 'social';
export type KiroSocialProvider = 'Google' | 'Github';

export interface KiroOidcCredentialInput {
  refreshToken: string;
  clientId?: string;
  clientSecret?: string;
  region?: string;
  loginType?: KiroOidcLoginType;
  socialProvider?: KiroSocialProvider;
  startUrl?: string;
  clientIdHash?: string;
  label?: string;
}

export interface KiroLocalOidcCredentials {
  refreshToken: string;
  accessToken?: string;
  clientId: string;
  clientSecret: string;
  region: string;
  loginType: KiroOidcLoginType;
  socialProvider?: KiroSocialProvider;
  startUrl?: string;
  clientIdHash?: string;
  sourcePath: string;
}

export interface KiroBatchImportItemFailure {
  index: number;
  label: string;
  error: string;
}

export interface KiroBatchImportResult {
  imported: KiroAccount[];
  failed: KiroBatchImportItemFailure[];
}

export interface KiroBatchImportProgressEvent {
  current: number;
  total: number;
  label: string;
  success: number;
  failed: number;
}

/** 读取本机 ~/.aws/sso/cache/kiro-auth-token.json 及客户端注册凭证 */
export async function readLocalKiroOidcCredentials(): Promise<KiroLocalOidcCredentials> {
  return await invoke('read_local_kiro_oidc_credentials');
}

/** 通过 OIDC 凭证（Builder ID / Enterprise / Social）添加单个 Kiro 账号 */
export async function addKiroAccountWithOidc(
  input: KiroOidcCredentialInput,
): Promise<KiroAccount> {
  return await invoke('add_kiro_account_with_oidc', { input });
}

/** 通过 OIDC 凭证批量添加 Kiro 账号 */
export async function batchAddKiroAccountsWithOidc(
  entries: KiroOidcCredentialInput[],
): Promise<KiroBatchImportResult> {
  return await invoke('batch_add_kiro_accounts_with_oidc', { entries });
}

/** 通过 AWS SSO Token (x-amz-sso_authn) 添加单个 Kiro 账号 */
export async function addKiroAccountWithSsoToken(
  ssoToken: string,
  region?: string,
): Promise<KiroAccount> {
  return await invoke('add_kiro_account_with_sso_token', {
    ssoToken,
    region: region ?? null,
  });
}

/** 通过 AWS SSO Token 批量添加 Kiro 账号 */
export async function batchAddKiroAccountsWithSsoTokens(
  ssoTokens: string[],
  region?: string,
): Promise<KiroBatchImportResult> {
  return await invoke('batch_add_kiro_accounts_with_sso_tokens', {
    ssoTokens,
    region: region ?? null,
  });
}

export async function updateKiroAccountTags(accountId: string, tags: string[]): Promise<KiroAccount> {
  return await invoke('update_kiro_account_tags', { accountId, tags });
}

export async function getKiroAccountsIndexPath(): Promise<string> {
  return await invoke('get_kiro_accounts_index_path');
}

/** 将 Kiro 账号注入到 Kiro 默认实例 */
export async function injectKiroToVSCode(accountId: string): Promise<string> {
  return await invoke('inject_kiro_to_vscode', { accountId });
}
