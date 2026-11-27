export type UsageRangePreset = 'today' | '24h' | '7d' | '14d' | '30d' | 'all' | 'custom';

export type UsageMetricKey = 'tokens' | 'hitRate' | 'requests' | 'cost';

export type UsageSourceKind = 'all' | 'local_session' | 'api_gateway' | 'pelican';

export type UsageDetailTab = 'accounts' | 'platforms' | 'models' | 'logs';

export interface UnifiedUsageQuery {
  preset?: UsageRangePreset;
  startTime?: number | null;
  endTime?: number | null;
  platform?: string | null;
  accountId?: string | null;
  model?: string | null;
  sourceKind?: string | null;
  statusCode?: number | null;
  search?: string | null;
  logsPage?: number;
  logsPageSize?: number;
  tzOffsetMinutes?: number;
}

export interface UnifiedUsageSyncResult {
  imported: number;
  filesScanned: number;
  sourcesSynced: string[];
  errors: string[];
  lastSyncedAt: number;
  rebuilt: boolean;
}

export interface UnifiedUsageSummary {
  totalRequests: number;
  successRequests: number;
  successRate: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  thinkingTokens: number;
  realTotalTokens: number;
  cacheableInputTokens: number;
  /** Fraction in [0, 1]: cacheRead / (freshInput + cacheCreation + cacheRead). */
  cacheHitRate: number;
  totalCostUsd: number;
  cacheSavingsUsd: number;
  avgLatencyMs: number;
}

export interface PlatformUsageRow {
  platform: string;
  accountCount: number;
  activeAccountCount: number;
  supportsTelemetry: boolean;
  hasTelemetry: boolean;
  requests: number;
  successRate: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  thinkingTokens: number;
  realTotalTokens: number;
  cacheableInputTokens: number;
  cacheHitRate: number;
  totalCostUsd: number;
  cacheSavingsUsd: number;
  lastActiveAt: number | null;
}

export interface AccountUsageRow {
  platform: string;
  accountId: string;
  accountLabel: string;
  plan: string | null;
  isCurrent: boolean;
  supportsTelemetry: boolean;
  hasTelemetry: boolean;
  requests: number;
  successRate: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  thinkingTokens: number;
  realTotalTokens: number;
  cacheableInputTokens: number;
  cacheHitRate: number;
  totalCostUsd: number;
  cacheSavingsUsd: number;
  lastActiveAt: number | null;
}

export interface ModelUsageRow {
  model: string;
  platforms: string[];
  requests: number;
  successRate: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  thinkingTokens: number;
  realTotalTokens: number;
  cacheableInputTokens: number;
  cacheHitRate: number;
  totalCostUsd: number;
  cacheSavingsUsd: number;
}

export interface UsageTrendPoint {
  bucketKey: string;
  label: string;
  timestampSec: number;
  requests: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  thinkingTokens: number;
  realTotalTokens: number;
  cacheableInputTokens: number;
  cacheHitRate: number | null;
  costUsd: number;
  cacheSavingsUsd: number;
}

export interface UsageHeatmapDay {
  date: string;
  requests: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  realTotalTokens: number;
  cacheableInputTokens: number;
  cacheHitRate: number | null;
  costUsd: number;
}

export interface UsageLogItem {
  eventId: string;
  platform: string;
  accountId: string;
  accountLabel: string;
  sourceKind: string;
  model: string;
  timestampSec: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  thinkingTokens: number;
  realTotalTokens: number;
  cacheHitRate: number | null;
  costUsd: number;
  cacheSavingsUsd: number;
  latencyMs: number;
  firstTokenMs?: number | null;
  statusCode?: number | null;
  success: boolean;
  sessionId: string;
}

export interface UsageLogsPage {
  items: UsageLogItem[];
  total: number;
  page: number;
  pageSize: number;
}

export interface PlatformFilterOption {
  platform: string;
  accountCount: number;
  hasTelemetry: boolean;
  supportsTelemetry: boolean;
}

export interface AccountFilterOption {
  platform: string;
  accountId: string;
  accountLabel: string;
  plan: string | null;
  isCurrent: boolean;
  hasTelemetry: boolean;
}

export interface UnifiedUsageReport {
  summary: UnifiedUsageSummary;
  byPlatform: PlatformUsageRow[];
  byAccount: AccountUsageRow[];
  byModel: ModelUsageRow[];
  trends: UsageTrendPoint[];
  heatmap: UsageHeatmapDay[];
  recentLogs: UsageLogsPage;
  availablePlatforms: PlatformFilterOption[];
  availableAccounts: AccountFilterOption[];
  availableModels: string[];
  startTime: number | null;
  endTime: number | null;
  isHourly: boolean;
  lastSyncedAt: number | null;
}

export interface UnifiedUsageSyncAndQueryResponse {
  sync: UnifiedUsageSyncResult;
  report: UnifiedUsageReport;
}
