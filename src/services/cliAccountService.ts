import { invoke } from '@tauri-apps/api/core';
import type { CliAccount, CliAccountState, CliApiInput, CliImportResult, CliPlatformId } from '../types/cliAccounts';

export const listAccounts = (platform: CliPlatformId) => invoke<CliAccountState>('cli_accounts_list', { platform });
export const createAccount = (platform: CliPlatformId, name: string, api: CliApiInput | null) =>
  invoke<CliAccount>('cli_accounts_create', { platform, name, api });
export const renameAccount = (platform: CliPlatformId, accountId: string, name: string) =>
  invoke<void>('cli_accounts_rename', { platform, accountId, name });
export const deleteAccount = (platform: CliPlatformId, accountId: string) =>
  invoke<void>('cli_accounts_delete', { platform, accountId });
export const browserLogin = (platform: CliPlatformId, accountId: string) =>
  invoke<void>('cli_accounts_browser_login', { platform, accountId });
export const launchAccount = (platform: CliPlatformId, accountId: string, login: boolean, workingDir?: string) =>
  invoke<void>('cli_accounts_launch', { platform, accountId, login, workingDir: workingDir || null });
export const importLocal = (platform: CliPlatformId, name: string, sourceDir?: string) =>
  invoke<CliAccount>('cli_accounts_import_local', { platform, name, sourceDir: sourceDir || null });
export const importCcSwitch = (platform: CliPlatformId, databasePath?: string) =>
  invoke<CliImportResult>('cli_accounts_import_cc_switch', { platform, databasePath: databasePath || null });
export const setExecutable = (platform: CliPlatformId, executable: string) =>
  invoke<void>('cli_accounts_set_executable', { platform, executable });
export const exportAccounts = (platform: CliPlatformId, accountIds: string[]) =>
  invoke<string>('cli_accounts_export', { platform, accountIds });
export const importFromJson = async (platform: CliPlatformId, jsonContent: string) => {
  try {
    return await invoke<CliAccount[]>('cli_accounts_import_json', { platform, jsonContent });
  } finally {
    if (typeof window !== 'undefined') window.dispatchEvent(new CustomEvent('cli-accounts-changed'));
  }
};
