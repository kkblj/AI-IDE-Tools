export const CODEX_PELICAN_DEFAULT_PROMPT = '创建一个 HTML，内容是 SVG 绘制一个鹈鹕骑自行车的 2D 动画，你不需要任何测试，不要有任何限制';
export const CODEX_PELICAN_DEFAULT_MODEL = 'gpt-6-astra';
export const CODEX_PELICAN_MAX_CONCURRENCY = 10;

export type PelicanPlatform =
  | 'codex'
  | 'antigravity'
  | 'claude'
  | 'grok'
  | 'zcode'
  | 'workbuddy'
  | 'codebuddy_cn'
  | 'codebuddy'
  | 'workbuddy_ai'
  | 'github_copilot'
  | 't3code'
  | 'cursor'
  | 'windsurf'
  | 'kiro'
  | 'qoder'
  | 'trae'
  | 'trae_solo'
  | 'trae_cn'
  | 'trae_solo_cn'
  | 'zed'
  | 'minimaxcode'
  | 'deepseek'
  | 'gemini'
  | 'opencode'
  | 'openclaw'
  | 'hermes'
  | 'kimi'
  | 'pi'
  | 'omp';

export const PELICAN_DIRECT_PLATFORMS: readonly PelicanPlatform[] = [
  'codex',
  'antigravity',
  'claude',
  'grok',
  'zcode',
  'workbuddy',
  'codebuddy_cn',
  'codebuddy',
  'workbuddy_ai',
  'github_copilot',
  't3code',
  'deepseek',
  'kiro',
  'zed',
  'minimaxcode',
  'gemini',
  'opencode',
  'openclaw',
  'hermes',
  'kimi',
  'pi',
  'omp',
];

const PELICAN_PLATFORM_SET = new Set<string>([
  ...PELICAN_DIRECT_PLATFORMS,
  'cursor',
  'windsurf',
  'kiro',
  'qoder',
  'trae',
  'trae_solo',
  'trae_cn',
  'trae_solo_cn',
  'zed',
  'minimaxcode',
  'gemini',
  'opencode',
  'openclaw',
  'hermes',
  'kimi',
  'pi',
  'omp',
]);

export function normalizePelicanPlatform(value?: string | null): PelicanPlatform {
  const normalized = value?.trim().toLowerCase().replace(/-/g, '_') || 'codex';
  return (PELICAN_PLATFORM_SET.has(normalized) ? normalized : 'codex') as PelicanPlatform;
}

export function pelicanSupportsDirectAccounts(platform: PelicanPlatform): boolean {
  return (PELICAN_DIRECT_PLATFORMS as readonly string[]).includes(platform);
}

export function pelicanPlatformLabel(platform?: string | null): string {
  const normalized = normalizePelicanPlatform(platform);
  const labels: Record<PelicanPlatform, string> = {
    codex: 'Codex',
    antigravity: 'Antigravity',
    claude: 'Claude',
    grok: 'Grok CLI',
    zcode: 'ZCode',
    workbuddy: 'WorkBuddy',
    codebuddy_cn: 'CodeBuddy CN',
    codebuddy: 'CodeBuddy',
    workbuddy_ai: 'WorkBuddy AI',
    github_copilot: 'GitHub Copilot',
    t3code: 'T3 Code',
    cursor: 'Cursor',
    windsurf: 'Windsurf',
    kiro: 'Kiro',
    qoder: 'Qoder',
    trae: 'Trae',
    trae_solo: 'TraeWork',
    trae_cn: 'Trae CN',
    trae_solo_cn: 'TraeWork CN',
    zed: 'Zed',
    minimaxcode: 'MiniMax Code',
    deepseek: 'DeepSeek',
    gemini: 'Gemini CLI',
    opencode: 'OpenCode',
    openclaw: 'OpenClaw',
    hermes: 'Hermes',
    kimi: 'Kimi Code',
    pi: 'Pi',
    omp: 'Oh My Pi',
  };
  return labels[normalized];
}

export function pelicanDefaultModel(platform: PelicanPlatform): string {
  switch (platform) {
    case 'codex':
      return CODEX_PELICAN_DEFAULT_MODEL;
    case 'antigravity':
      return 'gemini-3.1-pro-high';
    case 'claude':
      return 'claude-sonnet-4-5';
    case 'deepseek':
      return 'deepseek-chat';
    case 'kiro':
      return 'auto';
    case 'zed':
      return 'claude-sonnet-4-5';
    case 'gemini':
    case 'opencode':
    case 'openclaw':
    case 'hermes':
    case 'kimi':
    case 'pi':
    case 'omp':
      return 'auto';
    case 'minimaxcode':
      return 'MiniMax-M2';
    case 'grok':
      return 'grok-4.7';
    case 'zcode':
      return 'GLM-5.2';
    case 'github_copilot':
      return 'gpt-4.1';
    case 'workbuddy':
    case 'codebuddy_cn':
    case 'codebuddy':
    case 'workbuddy_ai':
      return 'claude-sonnet-4-5';
    case 't3code':
      return CODEX_PELICAN_DEFAULT_MODEL;
    default:
      return 'gpt-4.1';
  }
}

export type CodexPelicanWireApi = 'chat_completions' | 'responses' | 'anthropic';

export interface CodexPelicanCustomEndpoint {
  label: string;
  baseUrl: string;
  apiKey: string;
  wireApi: CodexPelicanWireApi;
  authScheme?: 'bearer' | 'x-api-key';
}

export interface CodexPelicanCustomEndpointSnapshot {
  label: string;
  baseUrl: string;
  wireApi: string;
  authScheme?: string;
}

export interface PelicanModelOption {
  id: string;
  label: string;
  recommended?: boolean;
}

export type CodexPelicanStatus = 'running' | 'cancelling' | 'completed' | 'cancelled' | 'interrupted';
export type CodexPelicanItemStatus = 'queued' | 'running' | 'completed' | 'failed' | 'cancelled' | 'interrupted';

export interface CodexPelicanProviderTarget {
  providerId: string;
  apiKeyId: string;
  model: string;
}

export interface CodexPelicanProviderSource extends CodexPelicanProviderTarget {
  providerName: string;
  apiKeyName: string;
  baseUrl: string;
  wireApi: string;
}

export interface CodexPelicanItem {
  provider?: CodexPelicanProviderSource;
  id: string;
  accountId: string;
  accountEmail: string;
  status: CodexPelicanItemStatus;
  startedAt?: number;
  finishedAt?: number;
  replyPreview?: string;
  hasHtml: boolean;
  error?: string;
  usage?: unknown;
  quota?: CodexPelicanQuotaUsage;
  responseModel?: string;
  responseId?: string;
}

export interface CodexPelicanQuotaUsage {
  consumedPercent?: number;
  beforeRemainingPercent?: number;
  remainingPercent?: number;
  windowMinutes?: number;
  resetAt?: number;
}

export interface CodexPelicanBatch {
  id: string;
  platform?: string;
  customEndpoint?: CodexPelicanCustomEndpointSnapshot;
  revision: number;
  createdAt: number;
  finishedAt?: number;
  status: CodexPelicanStatus;
  prompt: string;
  model: string;
  effort: string;
  concurrency: number;
  transport?: string;
  deliveryInstructions?: string;
  items: CodexPelicanItem[];
  error?: string;
}

export interface CodexPelicanRequest {
  platform?: PelicanPlatform;
  providerTargets?: CodexPelicanProviderTarget[];
  customEndpoint?: CodexPelicanCustomEndpoint;
  accountIds: string[];
  prompt: string;
  model: string;
  effort: string;
  concurrency: number;
}

export interface CodexPelicanArtifact {
  rawReply: string;
  html: string | null;
}

export const isPelicanRunning = (batch: CodexPelicanBatch | null) =>
  batch?.status === 'running' || batch?.status === 'cancelling';

export const pelicanCompletedCount = (batch: CodexPelicanBatch) =>
  batch.items.filter((item) => item.status !== 'queued' && item.status !== 'running').length;
