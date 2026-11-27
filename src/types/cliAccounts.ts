/** Applications in CC Switch that do not already have an account manager here. */
export const CLI_PLATFORM_IDS = ['gemini', 'opencode', 'openclaw', 'hermes', 'kimi', 'pi', 'omp'] as const;
export type CliPlatformId = typeof CLI_PLATFORM_IDS[number];

export const CLI_PLATFORMS: Record<CliPlatformId, { name: string; command: string; loginHint: string; api: string }> = {
  gemini: { name: 'Gemini CLI', command: 'gemini', loginHint: '在终端选择 Google 登录并完成浏览器授权。', api: 'gemini' },
  opencode: { name: 'OpenCode', command: 'opencode', loginHint: '在官方登录向导中选择服务商，完成授权。', api: 'openai' },
  openclaw: { name: 'OpenClaw', command: 'openclaw', loginHint: '在官方模型授权向导中选择服务商。', api: 'openai' },
  hermes: { name: 'Hermes', command: 'hermes', loginHint: '在官方设置向导中选择模型服务商并登录。', api: 'openai' },
  kimi: { name: 'Kimi Code', command: 'kimi', loginHint: '点击确认后将自动在浏览器打开 Kimi 授权页，授权完成即可，无需终端。', api: 'kimi' },
  pi: { name: 'Pi', command: 'pi', loginHint: '进入终端后输入 /login，选择服务商并完成授权。', api: 'openai' },
  omp: { name: 'Oh My Pi', command: 'omp', loginHint: '进入终端后输入 /login，选择服务商并完成授权。', api: 'openai' },
};

export function isCliPlatform(value: string): value is CliPlatformId {
  return (CLI_PLATFORM_IDS as readonly string[]).includes(value);
}

export interface CliAccount {
  id: string;
  platform: CliPlatformId;
  name: string;
  source: 'login' | 'api_key' | 'local' | 'cc_switch' | 'import';
  createdAt: number;
  lastUsed: number | null;
  profileDir: string;
  credentialStatus: 'detected' | 'pending' | 'client_managed';
}

export interface CliAccountState {
  accounts: CliAccount[];
  currentAccountId: string | null;
  executable: string | null;
  configuredExecutable: string;
}

export interface CliApiInput {
  apiKey: string;
  baseUrl: string;
  model: string;
  protocol: 'openai' | 'anthropic' | 'gemini' | 'kimi';
}

export interface CliImportResult {
  accounts: CliAccount[];
  skipped: number;
  warnings: string[];
}
