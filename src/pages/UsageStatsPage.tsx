import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  BarChart3,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Columns3,
  HelpCircle,
  ListFilter,
  ListTree,
  RefreshCw,
  RotateCcw,
  Search,
  X,
} from 'lucide-react';
import { UsageAnnualHeatmap, UsageTrendSvgChart } from '../components/usage/UsageCharts';
import { UsageDateRangePicker } from '../components/usage/UsageDateRangePicker';
import { UsageHelpTip } from '../components/usage/UsageHelpTip';
import {
  formatCacheHitRate,
  formatCompactTokens,
  formatExactInt,
  formatLatencyMs,
  formatTimestampLocal,
  formatUsd,
  getPlatformDisplayName,
} from '../services/unifiedUsageService';
import { useUnifiedUsageStore } from '../stores/useUnifiedUsageStore';
import { ALL_PLATFORM_IDS, type PlatformId } from '../types/platform';
import type {
  UsageDetailTab,
  UsageLogItem,
  UsageMetricKey,
  UsageSourceKind,
} from '../types/unifiedUsage';
import { renderPlatformIcon } from '../utils/platformMeta';
import { subscribeTauriEvent } from '../utils/tauriEventListener';
import { animateLogTableDiff } from '../utils/usageLogAnimation';
import {
  computeLogSpeed,
  formatLogFirstToken,
  formatLogTokensCompact,
  getLogTimingDetails,
  resolveLogStatusCode,
} from '../utils/usageLogMetrics';
import './UsageStatsPage.css';

const LIVE_REFRESH_INTERVAL_MS = 5_000;

const SOURCE_KINDS: UsageSourceKind[] = ['all', 'local_session', 'api_gateway', 'pelican'];
const STATUS_CODE_OPTIONS = [200, 400, 401, 403, 404, 429, 500, 502, 503, 504, 520, 529] as const;
const LOG_PAGE_SIZE_OPTIONS = [20, 50, 100] as const;
const KNOWN_PLATFORM_ID_SET = new Set<string>(ALL_PLATFORM_IDS);
const LOG_COLUMNS_STORAGE_KEY = 'cockpit.usage.logColumns.v1';

type LogColumnId =
  | 'time'
  | 'app'
  | 'account'
  | 'model'
  | 'cost'
  | 'freshInput'
  | 'output'
  | 'cacheRead'
  | 'cacheWrite'
  | 'hitRate'
  | 'speed'
  | 'firstToken'
  | 'duration'
  | 'statusCode';

interface LogColumnDef {
  id: LogColumnId;
  defaultVisible: boolean;
  locked?: boolean;
  groupStart?: boolean;
}

const LOG_COLUMNS: readonly LogColumnDef[] = [
  { id: 'time', defaultVisible: true, locked: true },
  { id: 'app', defaultVisible: true },
  { id: 'account', defaultVisible: true },
  { id: 'model', defaultVisible: true },
  { id: 'cost', defaultVisible: true, groupStart: true },
  { id: 'freshInput', defaultVisible: true, groupStart: true },
  { id: 'output', defaultVisible: true },
  { id: 'cacheRead', defaultVisible: true },
  { id: 'cacheWrite', defaultVisible: false },
  { id: 'hitRate', defaultVisible: false },
  { id: 'speed', defaultVisible: true, groupStart: true },
  { id: 'firstToken', defaultVisible: true },
  { id: 'duration', defaultVisible: false },
  { id: 'statusCode', defaultVisible: false },
];

const LOG_COLUMN_GROUP = new Map<LogColumnId, number>();
LOG_COLUMNS.reduce((group, col) => {
  const next = col.groupStart ? group + 1 : group;
  LOG_COLUMN_GROUP.set(col.id, next);
  return next;
}, 0);

function readSavedColumnOverrides(): Record<string, boolean> {
  if (typeof window === 'undefined' || typeof window.localStorage === 'undefined') return {};
  try {
    const raw = window.localStorage.getItem(LOG_COLUMNS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, boolean>) : {};
  } catch {
    return {};
  }
}

function saveColumnOverrides(overrides: Record<string, boolean>) {
  if (typeof window === 'undefined' || typeof window.localStorage === 'undefined') return;
  try {
    if (Object.keys(overrides).length === 0) {
      window.localStorage.removeItem(LOG_COLUMNS_STORAGE_KEY);
    } else {
      window.localStorage.setItem(LOG_COLUMNS_STORAGE_KEY, JSON.stringify(overrides));
    }
  } catch {
    // ignore quota errors
  }
}

function toPlatformIconId(rawPlatform: string): PlatformId | null {
  const normalized = rawPlatform.trim().toLowerCase().replace(/-/g, '_');
  if (normalized === 'claude' || normalized === 'claude_manager') return 'claude_manager';
  if (normalized === 'github_copilot' || normalized === 'ghcp') return 'github-copilot';
  if (KNOWN_PLATFORM_ID_SET.has(normalized)) return normalized as PlatformId;
  return null;
}

function renderUsagePlatformGlyph(rawPlatform: string, size = 16): React.ReactNode {
  const iconId = toPlatformIconId(rawPlatform);
  const rendered = iconId ? renderPlatformIcon(iconId, size) : null;
  if (rendered) return rendered;
  const initials = getPlatformDisplayName(rawPlatform).slice(0, 2).toUpperCase();
  return <span className="usage-cc-app-fallback">{initials}</span>;
}

function pad2(v: number): string {
  return String(v).padStart(2, '0');
}

function formatLogTimeShort(tsSec: number, now: Date): string {
  const d = new Date(tsSec * 1000);
  const isToday =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (isToday) {
    return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  }
  return `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function formatLogFullTime(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

function formatLogCost(usd: number): string {
  if (!Number.isFinite(usd) || usd <= 0) return '$0.0000';
  return `$${usd.toFixed(4)}`;
}

function formatUsdPrecise(usd: number): string {
  if (!Number.isFinite(usd) || usd <= 0) return '$0.000000';
  return `$${usd.toFixed(6)}`;
}

export const UsageStatsPage: React.FC = () => {
  const { t } = useTranslation();
  const {
    preset,
    customStartTs,
    customEndTs,
    customLiveEnd,
    platform,
    accountId,
    model,
    sourceKind,
    statusCode,
    logsPage,
    logsPageSize,
    activeMetric,
    activeTab,
    showTokenBreakdown,
    report,
    lastSync,
    loading,
    syncing,
    error,
    setPreset,
    setCustomTimestampRange,
    setPlatform,
    setScope,
    setModel,
    setSourceKind,
    setStatusCode,
    setLogsPage,
    setLogsPageSize,
    setActiveMetric,
    setActiveTab,
    toggleTokenBreakdown,
    syncAndLoad,
    silentSyncAndLoad,
    ensureInitialSync,
  } = useUnifiedUsageStore();

  const [accountFilterText, setAccountFilterText] = useState('');
  const [onlyActiveAccounts, setOnlyActiveAccounts] = useState(false);
  const [openPopover, setOpenPopover] = useState<'scope' | 'status' | 'columns' | null>(null);
  const [columnOverrides, setColumnOverrides] = useState<Record<string, boolean>>(() =>
    readSavedColumnOverrides(),
  );
  const [globalEarliestDate, setGlobalEarliestDate] = useState<string | null>(null);

  const scopeMenuRef = useRef<HTMLDivElement | null>(null);
  const statusMenuRef = useRef<HTMLDivElement | null>(null);
  const columnsMenuRef = useRef<HTMLDivElement | null>(null);
  const logsTbodyRef = useRef<HTMLTableSectionElement | null>(null);
  const shownLogsRef = useRef<{ view: string; ids: string[] } | null>(null);

  useEffect(() => {
    void ensureInitialSync();
  }, [ensureInitialSync]);

  // Real-time refresh: poll incremental usage sources while visible, refresh immediately
  // on window focus / visibility return, and subscribe to Codex API gateway commits.
  useEffect(() => {
    if (typeof window === 'undefined' || typeof silentSyncAndLoad !== 'function') return;
    let disposed = false;

    const triggerLiveRefresh = () => {
      if (disposed) return;
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      void silentSyncAndLoad();
    };

    const timer = window.setInterval(triggerLiveRefresh, LIVE_REFRESH_INTERVAL_MS);
    const handleFocus = () => triggerLiveRefresh();
    const handleVisibility = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'visible') {
        triggerLiveRefresh();
      }
    };
    window.addEventListener('focus', handleFocus);
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', handleVisibility);
    }

    let stopGatewayListener: (() => void) | null = null;
    if ('__TAURI_INTERNALS__' in window) {
      stopGatewayListener = subscribeTauriEvent(
        'codex-local-access-usage-committed',
        triggerLiveRefresh,
      );
    }

    return () => {
      disposed = true;
      window.clearInterval(timer);
      window.removeEventListener('focus', handleFocus);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', handleVisibility);
      }
      stopGatewayListener?.();
    };
  }, [silentSyncAndLoad]);

  useEffect(() => {
    if (typeof document === 'undefined' || !openPopover) return;
    const handlePointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (openPopover === 'scope' && scopeMenuRef.current?.contains(target)) return;
      if (openPopover === 'status' && statusMenuRef.current?.contains(target)) return;
      if (openPopover === 'columns' && columnsMenuRef.current?.contains(target)) return;
      setOpenPopover(null);
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setOpenPopover(null);
      }
    };
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [openPopover]);

  const summary = report?.summary;
  const isUnfilteredScope = !platform && !accountId && !model && sourceKind === 'all';
  const currentEarliestDate = report?.heatmap?.[0]?.date ?? null;

  useEffect(() => {
    if (isUnfilteredScope && currentEarliestDate) {
      setGlobalEarliestDate((prev) =>
        !prev || currentEarliestDate < prev ? currentEarliestDate : prev,
      );
    }
  }, [isUnfilteredScope, currentEarliestDate]);

  const pickerEarliestDate = globalEarliestDate ?? (isUnfilteredScope ? currentEarliestDate : null);

  const activeAccountObj = useMemo(() => {
    if (!accountId || !report) return null;
    return (
      report.availableAccounts.find(
        (a) => a.accountId === accountId && (!platform || a.platform === platform),
      ) ?? null
    );
  }, [accountId, platform, report]);

  const filteredAccountRows = useMemo(() => {
    const rows = report?.byAccount ?? [];
    const q = accountFilterText.trim().toLowerCase();
    return rows.filter((row) => {
      if (onlyActiveAccounts && !row.hasTelemetry) return false;
      if (!q) return true;
      return (
        row.accountLabel.toLowerCase().includes(q) ||
        row.accountId.toLowerCase().includes(q) ||
        getPlatformDisplayName(row.platform).toLowerCase().includes(q) ||
        (row.plan ?? '').toLowerCase().includes(q)
      );
    });
  }, [report?.byAccount, accountFilterText, onlyActiveAccounts]);

  const visibleLogColumns = useMemo<LogColumnId[]>(() => {
    return LOG_COLUMNS.filter((col) => {
      if (col.locked) return true;
      const override = columnOverrides[col.id];
      return typeof override === 'boolean' ? override : col.defaultVisible;
    }).map((col) => col.id);
  }, [columnOverrides]);

  const logGroupBreaks = useMemo(() => {
    return new Set<LogColumnId>(
      visibleLogColumns.filter(
        (id, index) =>
          index > 0 &&
          LOG_COLUMN_GROUP.get(id) !== LOG_COLUMN_GROUP.get(visibleLogColumns[index - 1]),
      ),
    );
  }, [visibleLogColumns]);

  const toggleLogColumn = (colId: LogColumnId) => {
    const def = LOG_COLUMNS.find((c) => c.id === colId);
    if (!def || def.locked) return;
    const currentlyVisible = visibleLogColumns.includes(colId);
    const nextVisible = !currentlyVisible;
    const next = { ...columnOverrides };
    if (nextVisible === def.defaultVisible) {
      delete next[colId];
    } else {
      next[colId] = nextVisible;
    }
    setColumnOverrides(next);
    saveColumnOverrides(next);
  };

  const resetLogColumns = () => {
    setColumnOverrides({});
    saveColumnOverrides({});
  };

  const sourceLabel = (src: string): string => {
    switch (src) {
      case 'local_session':
        return t('usageStats.source.localSession', '本地会话');
      case 'api_gateway':
        return t('usageStats.source.apiGateway', 'API 网关');
      case 'pelican':
        return t('usageStats.source.pelican', '账号测智');
      default:
        return t('usageStats.source.all', '全部来源');
    }
  };

  const metricLabel = (m: UsageMetricKey): string => {
    switch (m) {
      case 'hitRate':
        return t('usageStats.cacheHitRate', '缓存命中率');
      case 'tokens':
        return 'Tokens';
      case 'requests':
        return t('usageStats.requests', '请求数');
      case 'cost':
        return t('usageStats.estimatedCost', '估算花费');
    }
  };

  const logColumnLabel = (colId: LogColumnId): string => {
    switch (colId) {
      case 'time':
        return t('usageStats.col.time', '时间');
      case 'app':
        return t('usageStats.logs.app', '应用');
      case 'account':
        return t('usageStats.col.account', '账号');
      case 'model':
        return t('usageStats.col.model', '模型');
      case 'cost':
        return t('usageStats.col.cost', '成本');
      case 'freshInput':
        return t('usageStats.col.freshInput', '新增输入');
      case 'output':
        return t('usageStats.col.output', '输出');
      case 'cacheRead':
        return t('usageStats.logs.cacheHit', '缓存命中');
      case 'cacheWrite':
        return t('usageStats.col.cacheWrite', '缓存写入');
      case 'hitRate':
        return t('usageStats.col.cacheHitRate', '缓存命中率');
      case 'speed':
        return t('usageStats.logs.speed', '速度');
      case 'firstToken':
        return t('usageStats.logs.firstToken', '首字');
      case 'duration':
        return t('usageStats.logs.duration', '耗时');
      case 'statusCode':
        return t('usageStats.logs.statusCode', '状态码');
    }
  };

  const scopeTriggerLabel = useMemo(() => {
    const accountText = accountId
      ? activeAccountObj?.accountLabel ?? accountId
      : t('usageStats.col.account', '账号');
    const modelText = model ?? t('usageStats.col.model', '模型');
    return `${accountText} / ${modelText}`;
  }, [accountId, activeAccountObj, model, t]);

  const effectivePageSize = report?.recentLogs.pageSize ?? logsPageSize ?? 20;
  const totalLogPages = Math.max(
    1,
    Math.ceil((report?.recentLogs.total ?? 0) / Math.max(1, effectivePageSize)),
  );

  // Clamp page index if a live rolling-window refresh reduces total pages.
  useEffect(() => {
    if (report && logsPage > totalLogPages) {
      setLogsPage(totalLogPages);
    }
  }, [report, logsPage, totalLogPages, setLogsPage]);

  // Animate newly arrived rows on page 1 when filters/view stay unchanged.
  const logViewKey = useMemo(
    () =>
      JSON.stringify([
        activeTab,
        logsPage,
        logsPageSize,
        platform,
        accountId,
        model,
        sourceKind,
        statusCode,
        preset,
        customStartTs,
        customEndTs,
        customLiveEnd,
      ]),
    [
      activeTab,
      logsPage,
      logsPageSize,
      platform,
      accountId,
      model,
      sourceKind,
      statusCode,
      preset,
      customStartTs,
      customEndTs,
      customLiveEnd,
    ],
  );

  useLayoutEffect(() => {
    if (activeTab !== 'logs') {
      shownLogsRef.current = null;
      return;
    }
    if (!report) return;
    const ids = report.recentLogs.items.map((item) => item.eventId);
    const prev = shownLogsRef.current;
    shownLogsRef.current = { view: logViewKey, ids };
    if (logsPage !== 1 || !prev || prev.view !== logViewKey) return;
    const tbody = logsTbodyRef.current;
    if (!tbody || typeof window === 'undefined' || typeof getComputedStyle !== 'function') return;
    const highlightColor =
      getComputedStyle(tbody).getPropertyValue('--usage-log-new-highlight').trim() || '#fff1e6';
    const reduceMotion =
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
    animateLogTableDiff({
      tbody,
      prevIds: prev.ids,
      nextIds: ids,
      highlightColor,
      reduceMotion,
      getBoxShadow: (cell) => getComputedStyle(cell as Element).boxShadow,
    });
  }, [report, activeTab, logsPage, logViewKey]);

  const renderHitRateCell = (rate: number | null, hasCacheable: boolean) => {
    const pct = rate != null && hasCacheable ? Math.round(rate * 1000) / 10 : null;
    const tone =
      pct == null
        ? 'muted'
        : pct >= 75
          ? 'high'
          : pct >= 40
            ? 'mid'
            : 'low';
    return (
      <div className={`usage-hitrate-cell tone-${tone}`}>
        <div className="usage-hitrate-bar-track">
          <div
            className="usage-hitrate-bar-fill"
            style={{ width: `${pct != null ? Math.min(100, Math.max(2, pct)) : 0}%` }}
          />
        </div>
        <span className="usage-hitrate-pct">
          {formatCacheHitRate(rate, hasCacheable)}
        </span>
      </div>
    );
  };

  // Exact tab order requested: 请求日志 -> 按平台 -> 按账号 -> 按模型
  const tabItems: Array<{ key: UsageDetailTab; label: string; count: number }> = [
    {
      key: 'logs',
      label: t('usageStats.tabs.logs', '请求日志'),
      count: report?.recentLogs.total ?? 0,
    },
    {
      key: 'platforms',
      label: t('usageStats.tabs.platforms', '按平台'),
      count: report?.byPlatform.length ?? 0,
    },
    {
      key: 'accounts',
      label: t('usageStats.tabs.accounts', '按账号'),
      count: report?.byAccount.length ?? 0,
    },
    {
      key: 'models',
      label: t('usageStats.tabs.models', '按模型'),
      count: report?.byModel.length ?? 0,
    },
  ];

  const hasSecondaryScope = Boolean(accountId || model || sourceKind !== 'all');
  const lastSyncTooltip = report?.lastSyncedAt
    ? `${t('usageStats.lastSynced', '最近同步')}: ${formatTimestampLocal(report.lastSyncedAt)}`
    : t('usageStats.syncNow', '同步用量');

  const now = new Date();
  const showStatusInTime = !visibleLogColumns.includes('statusCode');

  const buildLogTimingTip = (item: UsageLogItem, hasEstimatedSpeed: boolean): string | undefined => {
    const timing = getLogTimingDetails(item);
    if (!timing) return undefined;
    if (!timing.isSession) {
      if (timing.ttftSec == null) return undefined;
      return t('usageStats.logs.timingTip', '耗时 {{duration}}s · 首字 {{ttft}}s', {
        duration: timing.durationSec,
        ttft: timing.ttftSec,
      });
    }
    if (timing.ttftSec != null) {
      return t(
        'usageStats.logs.estimatedTimingTipWithFirstToken',
        '耗时约 {{duration}}s · 首字约 {{ttft}}s（按会话日志的时间戳估算）',
        {
          duration: timing.durationSec,
          ttft: timing.ttftSec,
        },
      );
    }
    if (hasEstimatedSpeed) {
      return t(
        'usageStats.logs.estimatedTimingTip',
        '耗时约 {{duration}}s（按会话日志的时间戳估算，含首字等待）',
        { duration: timing.durationSec },
      );
    }
    return undefined;
  };

  const renderLogCell = (item: UsageLogItem, colId: LogColumnId) => {
    const code = resolveLogStatusCode(item);
    const isOk = code >= 200 && code < 300;
    const isGroupBreak = logGroupBreaks.has(colId);
    const groupClass = isGroupBreak ? ' usage-log-group-gap' : '';
    const spd = colId === 'speed' || colId === 'firstToken' ? computeLogSpeed(item) : null;
    const timingTip =
      colId === 'speed' || colId === 'firstToken'
        ? buildLogTimingTip(item, spd?.estimated ?? false)
        : undefined;

    switch (colId) {
      case 'time':
        return (
          <td key={colId} className={`mono usage-log-time-cell${groupClass}`} title={formatLogFullTime(item.timestampSec)}>
            <span>{formatLogTimeShort(item.timestampSec, now)}</span>
            {showStatusInTime && !isOk && (
              <span className="usage-status-badge error">{code}</span>
            )}
          </td>
        );
      case 'app':
        return (
          <td key={colId} className={`usage-log-app-cell${groupClass}`}>
            <button
              type="button"
              className="usage-cc-app-inline-btn"
              title={getPlatformDisplayName(item.platform)}
              onClick={() => setScope(item.platform, null)}
            >
              <span className="usage-cc-inline-icon">
                {renderUsagePlatformGlyph(item.platform, 14)}
              </span>
              <span>{getPlatformDisplayName(item.platform)}</span>
            </button>
          </td>
        );
      case 'account': {
        const displayAccount =
          item.accountLabel && item.accountLabel !== `${item.platform}:default`
            ? item.accountLabel
            : sourceLabel(item.sourceKind);
        return (
          <td key={colId} className={`usage-log-account-cell${groupClass}`}>
            <button
              type="button"
              className="usage-log-plain-link"
              onClick={() => setScope(item.platform, item.accountId)}
              title={`${displayAccount} · ${sourceLabel(item.sourceKind)}`}
            >
              {displayAccount}
            </button>
          </td>
        );
      }
      case 'model':
        return (
          <td key={colId} className={`mono usage-log-model-cell${groupClass}`} title={item.model}>
            <button
              type="button"
              className="usage-log-plain-link mono"
              onClick={() => setModel(model === item.model ? null : item.model)}
            >
              {item.model}
            </button>
          </td>
        );
      case 'cost':
        return (
          <td
            key={colId}
            className={`usage-log-cost-cell${groupClass}`}
            title={formatUsdPrecise(item.costUsd)}
          >
            {formatLogCost(item.costUsd)}
          </td>
        );
      case 'freshInput':
        return (
          <td key={colId} className={`usage-log-num-cell${groupClass}`} title={formatExactInt(item.freshInputTokens)}>
            {formatLogTokensCompact(item.freshInputTokens)}
          </td>
        );
      case 'output': {
        const out = item.outputTokens + item.thinkingTokens;
        return (
          <td key={colId} className={`usage-log-num-cell${groupClass}`} title={formatExactInt(out)}>
            {formatLogTokensCompact(out)}
          </td>
        );
      }
      case 'cacheRead':
        return (
          <td
            key={colId}
            className={`usage-log-num-cell${item.cacheReadTokens <= 0 ? ' muted' : ''}${groupClass}`}
            title={formatExactInt(item.cacheReadTokens)}
          >
            {item.cacheReadTokens > 0 ? formatLogTokensCompact(item.cacheReadTokens) : '—'}
          </td>
        );
      case 'cacheWrite':
        return (
          <td
            key={colId}
            className={`usage-log-num-cell${item.cacheCreationTokens <= 0 ? ' muted' : ''}${groupClass}`}
            title={formatExactInt(item.cacheCreationTokens)}
          >
            {item.cacheCreationTokens > 0 ? formatLogTokensCompact(item.cacheCreationTokens) : '—'}
          </td>
        );
      case 'hitRate':
        return (
          <td
            key={colId}
            className={`usage-log-num-cell${item.cacheHitRate == null ? ' muted' : ''}${groupClass}`}
          >
            {formatCacheHitRate(item.cacheHitRate, item.cacheHitRate != null)}
          </td>
        );
      case 'speed': {
        return (
          <td
            key={colId}
            className={`usage-log-num-cell${spd == null ? ' muted' : ''}${groupClass}`}
            title={timingTip}
          >
            {spd == null ? (
              '—'
            ) : (
              <>
                {spd.estimated ? '≈' : ''}
                {spd.value}
                <span className="usage-log-unit">tok/s</span>
              </>
            )}
          </td>
        );
      }
      case 'firstToken': {
        const ttft = formatLogFirstToken(item);
        return (
          <td
            key={colId}
            className={`usage-log-num-cell${ttft == null ? ' muted' : ''}${groupClass}`}
            title={timingTip}
          >
            {ttft ? ttft.text : '—'}
          </td>
        );
      }
      case 'duration': {
        const timing = getLogTimingDetails(item);
        return (
          <td
            key={colId}
            className={`usage-log-num-cell${timing == null ? ' muted' : ''}${groupClass}`}
            title={
              timing != null
                ? `${timing.isSession ? '≈' : ''}${formatExactInt(item.latencyMs)} ms`
                : undefined
            }
          >
            {timing != null ? `${timing.isSession ? '≈' : ''}${timing.durationSec}s` : '—'}
          </td>
        );
      }
      case 'statusCode':
        return (
          <td key={colId} className={`usage-log-num-cell${groupClass}`}>
            {isOk ? (
              <span className="usage-status-ok">{code}</span>
            ) : (
              <span className="usage-status-badge error">{code}</span>
            )}
          </td>
        );
    }
  };

  return (
    <div className="usage-stats-page">
      {/* 1. Compact 52px CC-Switch Header Bar */}
      <header className="usage-cc-header">
        <div className="usage-cc-header-left">
          <BarChart3 size={18} className="usage-cc-header-icon" />
          <h1>{t('nav.usageStats', '用量统计')}</h1>
          <span
            className="usage-cc-help-badge"
            title={t(
              'usageStats.subtitle',
              '统一汇总各平台与多账号的真实 Token 消耗、提示词缓存命中率、缓存节省金额及历史趋势',
            )}
            aria-label={t(
              'usageStats.subtitle',
              '统一汇总各平台与多账号的真实 Token 消耗、提示词缓存命中率、缓存节省金额及历史趋势',
            )}
          >
            <HelpCircle size={14} />
          </span>
        </div>

        <div className="usage-cc-action-group">
          <button
            type="button"
            className="usage-cc-sync-btn"
            onClick={() => void syncAndLoad(false)}
            disabled={syncing}
            title={lastSyncTooltip}
          >
            <RefreshCw size={13} className={syncing ? 'usage-spin' : ''} />
            <span>
              {syncing
                ? t('usageStats.syncing', '同步中...')
                : t('usageStats.syncNow', '同步用量')}
            </span>
          </button>
          <span className="usage-cc-action-sep" aria-hidden="true" />
          <button
            type="button"
            className="usage-cc-rebuild-btn"
            onClick={() => {
              shownLogsRef.current = null;
              void syncAndLoad(true);
            }}
            disabled={syncing}
            title={t('usageStats.rebuildHint', '清空本地用量索引并全量重扫')}
            aria-label={t('usageStats.rebuild', '重建索引')}
          >
            <RotateCcw size={13} />
          </button>
        </div>
      </header>

      <div className="usage-stats-content">
        {/* 2. Single-Row CC-Switch Filter Toolbar */}
        <section className="usage-cc-filter-row" aria-label={t('usageStats.filterPlatform', '选择平台')}>
          <UsageDateRangePicker
            preset={preset}
            customStartTs={customStartTs}
            customEndTs={customEndTs}
            customLiveEnd={customLiveEnd}
            earliestDate={pickerEarliestDate}
            onSelectPreset={setPreset}
            onApplyCustomRange={setCustomTimestampRange}
          />

          <span className="usage-cc-divider" aria-hidden="true" />

          {/* Inline Platform Icon Strip */}
          <div
            className="usage-cc-app-strip"
            role="group"
            aria-label={t('usageStats.filterPlatform', '选择平台')}
          >
            <button
              type="button"
              className={`usage-cc-app-all${!platform ? ' active' : ''}`}
              aria-pressed={!platform}
              onClick={() => setScope(null, null)}
            >
              {t('usageStats.range.all', '全部')}
            </button>
            {(report?.availablePlatforms ?? []).map((opt) => {
              const displayName = getPlatformDisplayName(opt.platform);
              const isSelected = platform === opt.platform;
              const isActivePlatform = opt.hasTelemetry || opt.accountCount > 0;
              const tooltip = opt.accountCount > 0 ? `${displayName} (${opt.accountCount})` : displayName;
              return (
                <button
                  key={opt.platform}
                  type="button"
                  data-platform={opt.platform}
                  className={`usage-cc-app-btn${isSelected ? ' active' : ''}${isActivePlatform ? ' has-activity' : ' is-idle'}`}
                  aria-pressed={isSelected}
                  aria-label={displayName}
                  title={tooltip}
                  onClick={() => setPlatform(isSelected ? null : opt.platform)}
                >
                  <span className="usage-cc-app-icon">
                    {renderUsagePlatformGlyph(opt.platform, 22)}
                  </span>
                  {opt.hasTelemetry && <span className="usage-cc-telemetry-dot" aria-hidden="true" />}
                </button>
              );
            })}
          </div>

          {/* Combined Account / Model / Source Popover */}
          <div className="usage-cc-popover-anchor" ref={scopeMenuRef}>
            <button
              type="button"
              className={`usage-cc-trigger usage-cc-scope-trigger${openPopover === 'scope' ? ' open' : ''}${hasSecondaryScope ? ' has-selection' : ''}`}
              aria-label={t('usageStats.filterAccount', '选择账号')}
              aria-expanded={openPopover === 'scope'}
              aria-haspopup="dialog"
              onClick={() => setOpenPopover((cur) => (cur === 'scope' ? null : 'scope'))}
            >
              <ListTree size={16} className="usage-cc-trigger-icon" />
              <span className="usage-cc-scope-label">{scopeTriggerLabel}</span>
              {sourceKind !== 'all' && (
                <span className="usage-cc-active-dot" title={sourceLabel(sourceKind)} />
              )}
              <ChevronDown size={14} className="usage-cc-trigger-chevron" />
            </button>

            {openPopover === 'scope' && (
              <div className="usage-cc-popover usage-cc-scope-popover" role="dialog">
                <div className="usage-cc-scope-columns">
                  <div className="usage-cc-scope-col">
                    <div className="usage-cc-popover-section-label">
                      {t('usageStats.col.account', '账号')}
                    </div>
                    <div className="usage-cc-checklist">
                      <button
                        type="button"
                        className={`usage-cc-check-item${!accountId ? ' active' : ''}`}
                        aria-pressed={!accountId}
                        onClick={() => {
                          setScope(platform, null);
                          setOpenPopover(null);
                        }}
                      >
                        <span className="usage-cc-check-main">
                          {platform
                            ? t('usageStats.allAccountsInPlatform', '该平台全部账号')
                            : t('usageStats.allAccountsGlobal', '全部账号')}
                        </span>
                        {!accountId && <Check size={13} className="usage-cc-check-mark" />}
                      </button>
                      {(report?.availableAccounts ?? []).map((acc) => {
                        const isSelected =
                          accountId === acc.accountId && (!platform || platform === acc.platform);
                        return (
                          <button
                            key={`${acc.platform}:${acc.accountId}`}
                            type="button"
                            data-account-scope={`${acc.platform}:${acc.accountId}`}
                            className={`usage-cc-check-item${isSelected ? ' active' : ''}`}
                            aria-pressed={isSelected}
                            onClick={() => {
                              setScope(acc.platform, acc.accountId);
                              setOpenPopover(null);
                            }}
                          >
                            <span className="usage-cc-check-main">
                              {!platform && (
                                <span className="usage-cc-inline-icon">
                                  {renderUsagePlatformGlyph(acc.platform, 14)}
                                </span>
                              )}
                              <span className="usage-cc-check-text" title={acc.accountLabel}>
                                {acc.accountLabel}
                              </span>
                              {acc.isCurrent && (
                                <span className="usage-mini-badge current">
                                  {t('usageStats.currentBadge', '当前')}
                                </span>
                              )}
                            </span>
                            {isSelected && <Check size={13} className="usage-cc-check-mark" />}
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <div className="usage-cc-scope-col">
                    <div className="usage-cc-popover-section-label">
                      {t('usageStats.col.model', '模型')}
                    </div>
                    <div className="usage-cc-checklist">
                      <button
                        type="button"
                        className={`usage-cc-check-item${!model ? ' active' : ''}`}
                        aria-pressed={!model}
                        onClick={() => {
                          setModel(null);
                          setOpenPopover(null);
                        }}
                      >
                        <span className="usage-cc-check-main">
                          {t('usageStats.allModels', '全部模型')}
                        </span>
                        {!model && <Check size={13} className="usage-cc-check-mark" />}
                      </button>
                      {(report?.availableModels ?? []).map((m) => {
                        const isSelected = model === m;
                        return (
                          <button
                            key={m}
                            type="button"
                            className={`usage-cc-check-item${isSelected ? ' active' : ''}`}
                            aria-pressed={isSelected}
                            onClick={() => {
                              setModel(isSelected ? null : m);
                              setOpenPopover(null);
                            }}
                          >
                            <span className="usage-cc-check-main">
                              <span className="usage-cc-check-text mono" title={m}>
                                {m}
                              </span>
                            </span>
                            {isSelected && <Check size={13} className="usage-cc-check-mark" />}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </div>

                <div className="usage-cc-popover-divider" />
                <div className="usage-cc-source-footer">
                  <span className="usage-cc-popover-section-label">
                    {t('usageStats.col.source', '来源')}
                  </span>
                  <div className="usage-cc-source-pills">
                    {SOURCE_KINDS.map((src) => (
                      <button
                        key={src}
                        type="button"
                        className={`usage-cc-source-pill${sourceKind === src ? ' active' : ''}`}
                        onClick={() => setSourceKind(src)}
                      >
                        {sourceLabel(src)}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            )}
          </div>

          {hasSecondaryScope && (
            <div className="usage-cc-active-pills">
              {accountId && (
                <button
                  type="button"
                  className="usage-cc-chip"
                  onClick={() => setScope(platform, null)}
                >
                  <span>{activeAccountObj?.accountLabel ?? accountId}</span>
                  <X size={11} />
                </button>
              )}
              {model && (
                <button
                  type="button"
                  className="usage-cc-chip"
                  onClick={() => setModel(null)}
                >
                  <span>{model}</span>
                  <X size={11} />
                </button>
              )}
              {sourceKind !== 'all' && (
                <button
                  type="button"
                  className="usage-cc-chip"
                  onClick={() => setSourceKind('all')}
                >
                  <span>{sourceLabel(sourceKind)}</span>
                  <X size={11} />
                </button>
              )}
            </div>
          )}
        </section>

        {error && (
          <div className="usage-error-banner">
            <span>{error}</span>
          </div>
        )}

        {lastSync && lastSync.errors.length > 0 && (
          <div className="usage-warn-banner">
            <span>
              {t('usageStats.partialSyncWarn', '部分数据源同步跳过')}: {lastSync.errors.join(' · ')}
            </span>
          </div>
        )}

        {/* 3. Unified CC-Switch Overview Card (Hero + Collapsible Sub-Row + Trend Chart / 53-Week Heatmap) */}
        <section className="usage-cc-overview-card">
          <div className="usage-cc-hero">
            <div className="usage-cc-hero-grid">
              <button
                type="button"
                data-metric="cost"
                className={`usage-cc-hero-cell${activeMetric === 'cost' ? ' active' : ''}`}
                aria-pressed={activeMetric === 'cost'}
                onClick={() => setActiveMetric('cost')}
                title={`${formatUsdPrecise(summary?.totalCostUsd ?? 0)} · ${t('usageStats.cacheSavingsLabel', '缓存已省')} ${formatUsd(summary?.cacheSavingsUsd ?? 0)}`}
              >
                <span className="usage-cc-hero-label">
                  {t('usageStats.estimatedCost', '估算花费')}
                </span>
                <span className="usage-cc-hero-value">
                  {!report && (loading || syncing)
                    ? '…'
                    : formatUsd(summary?.totalCostUsd ?? 0)}
                </span>
              </button>

              <button
                type="button"
                data-metric="requests"
                className={`usage-cc-hero-cell${activeMetric === 'requests' ? ' active' : ''}`}
                aria-pressed={activeMetric === 'requests'}
                onClick={() => setActiveMetric('requests')}
                title={`${t('usageStats.successRate', '成功率')} ${
                  summary && summary.totalRequests > 0
                    ? `${(summary.successRate * 100).toFixed(1)}%`
                    : '—'
                } · ${t('usageStats.avgLatency', '平均耗时')} ${formatLatencyMs(summary?.avgLatencyMs ?? 0)}`}
              >
                <span className="usage-cc-hero-label">
                  {t('usageStats.requests', '请求数')}
                </span>
                <span className="usage-cc-hero-value">
                  {!report && (loading || syncing)
                    ? '…'
                    : formatExactInt(summary?.totalRequests ?? 0)}
                </span>
              </button>

              <button
                type="button"
                data-metric="tokens"
                className={`usage-cc-hero-cell${activeMetric === 'tokens' ? ' active' : ''}`}
                aria-pressed={activeMetric === 'tokens'}
                onClick={() => setActiveMetric('tokens')}
                title={formatExactInt(summary?.realTotalTokens ?? 0)}
              >
                <span className="usage-cc-hero-label">
                  <span>{t('usageStats.realTotalTokens', '真实总 Token')}</span>
                  <HelpCircle size={12} className="usage-cc-metric-help" />
                </span>
                <span className="usage-cc-hero-value">
                  {!report && (loading || syncing)
                    ? '…'
                    : formatCompactTokens(summary?.realTotalTokens ?? 0)}
                </span>
              </button>

              <button
                type="button"
                data-metric="hitRate"
                className={`usage-cc-hero-cell${activeMetric === 'hitRate' ? ' active' : ''}`}
                aria-pressed={activeMetric === 'hitRate'}
                onClick={() => setActiveMetric('hitRate')}
                title={`${t('usageStats.hitRateFormula', '命中率公式')}: ${t('usageStats.hitRateFormulaShort', '缓存读 ÷ (新输入+缓存写+缓存读)')}`}
              >
                <span className="usage-cc-hero-label">
                  <span>{t('usageStats.cacheHitRate', '缓存命中率')}</span>
                  <HelpCircle size={12} className="usage-cc-metric-help" />
                </span>
                <span className="usage-cc-hero-value">
                  {!report && (loading || syncing)
                    ? '…'
                    : formatCacheHitRate(
                        summary?.cacheHitRate ?? null,
                        (summary?.cacheableInputTokens ?? 0) > 0,
                      )}
                </span>
              </button>
            </div>

            {/* Clean 4-Column Aligned Sub-Metrics Drawer (Exact CC-Switch Image 2) */}
            <div className={`usage-cc-hero-drawer${showTokenBreakdown ? ' open' : ''}`}>
              <div className="usage-cc-hero-drawer-inner">
                <div className="usage-cc-submetrics-row">
                  <div className="usage-cc-submetric-cell" title={formatExactInt(summary?.freshInputTokens ?? 0)}>
                    <span className="usage-cc-submetric-label">
                      {t('usageStats.freshInput', '新增输入')}
                    </span>
                    <strong className="usage-cc-submetric-val">
                      {formatCompactTokens(summary?.freshInputTokens ?? 0)}
                    </strong>
                  </div>
                  <div
                    className="usage-cc-submetric-cell"
                    title={formatExactInt((summary?.outputTokens ?? 0) + (summary?.thinkingTokens ?? 0))}
                  >
                    <span className="usage-cc-submetric-label">
                      {t('usageStats.outputTokens', '输出')}
                    </span>
                    <strong className="usage-cc-submetric-val">
                      {formatCompactTokens((summary?.outputTokens ?? 0) + (summary?.thinkingTokens ?? 0))}
                    </strong>
                  </div>
                  <div className="usage-cc-submetric-cell" title={formatExactInt(summary?.cacheCreationTokens ?? 0)}>
                    <span className="usage-cc-submetric-label">
                      {t('usageStats.cacheWrite', '缓存写入')}
                    </span>
                    <strong className="usage-cc-submetric-val">
                      {formatCompactTokens(summary?.cacheCreationTokens ?? 0)}
                    </strong>
                  </div>
                  <div className="usage-cc-submetric-cell" title={formatExactInt(summary?.cacheReadTokens ?? 0)}>
                    <span className="usage-cc-submetric-label">
                      {t('usageStats.logs.cacheHit', '缓存命中')}
                    </span>
                    <strong className="usage-cc-submetric-val">
                      {formatCompactTokens(summary?.cacheReadTokens ?? 0)}
                    </strong>
                  </div>
                </div>
              </div>
            </div>

            <button
              type="button"
              className={`usage-cc-hero-toggle${showTokenBreakdown ? ' open' : ''}`}
              onClick={toggleTokenBreakdown}
              aria-expanded={showTokenBreakdown}
              aria-label={t('usageStats.tokenComposition', 'Token 构成与缓存细分')}
              title={t('usageStats.tokenComposition', 'Token 构成与缓存细分')}
            >
              <ChevronDown size={13} />
            </button>
          </div>

          {preset === 'all' ? (
            <UsageAnnualHeatmap
              days={report?.heatmap ?? []}
              metric={activeMetric}
              loading={!report && (loading || syncing)}
            />
          ) : (
            <div className="usage-cc-chart-body">
              <div className="usage-cc-chart-caption">
                <span>
                  {metricLabel(activeMetric)} ·{' '}
                  {report?.isHourly
                    ? t('usageStats.granularityHourly', '按小时')
                    : t('usageStats.granularityDaily', '按天')}
                </span>
              </div>
              <UsageTrendSvgChart
                points={report?.trends ?? []}
                metric={activeMetric}
                isHourly={report?.isHourly ?? false}
                loading={!report && (loading || syncing)}
              />
            </div>
          )}
        </section>

        {/* 4. CC-Switch Details Panel: 请求日志 | 按平台 | 按账号 | 按模型 */}
        <section className="usage-cc-details-card">
          <div className="usage-tabs-bar">
            <div className="usage-tabs-list" role="tablist">
              {tabItems.map((tab) => (
                <button
                  key={tab.key}
                  type="button"
                  role="tab"
                  data-tab={tab.key}
                  aria-selected={activeTab === tab.key}
                  className={`usage-tab-btn${activeTab === tab.key ? ' active' : ''}`}
                  onClick={() => setActiveTab(tab.key)}
                >
                  <span>{tab.label}</span>
                  <span className="usage-tab-count">{formatExactInt(tab.count)}</span>
                </button>
              ))}
            </div>

            {activeTab === 'logs' && (
              <div className="usage-tab-tools">
                {/* Status Code Dropdown (Exact CC-Switch Image 4) */}
                <div className="usage-cc-popover-anchor" ref={statusMenuRef}>
                  <button
                    type="button"
                    data-status-filter-trigger="true"
                    className={`usage-cc-quiet-btn${statusCode != null ? ' active' : ''}`}
                    aria-expanded={openPopover === 'status'}
                    aria-haspopup="listbox"
                    aria-label={t('usageStats.logs.statusCode', '状态码')}
                    onClick={() => setOpenPopover((cur) => (cur === 'status' ? null : 'status'))}
                  >
                    <ListFilter size={13} />
                    <span>
                      {statusCode == null
                        ? t('usageStats.logs.statusCode', '状态码')
                        : `${t('usageStats.logs.statusCode', '状态码')} · ${statusCode}`}
                    </span>
                    <ChevronDown size={13} />
                  </button>

                  {openPopover === 'status' && (
                    <div className="usage-cc-popover usage-cc-popover-right usage-cc-status-popover" role="listbox">
                      <button
                        type="button"
                        data-status-option="all"
                        className={`usage-cc-check-item${statusCode == null ? ' active' : ''}`}
                        onClick={() => {
                          setStatusCode(null);
                          setOpenPopover(null);
                        }}
                      >
                        <Check size={13} className={statusCode == null ? 'usage-cc-check-mark' : 'usage-cc-check-hidden'} />
                        <span className="usage-cc-check-text">
                          {t('usageStats.logs.allStatusCodes', '全部状态码')}
                        </span>
                      </button>
                      {STATUS_CODE_OPTIONS.map((code) => (
                        <button
                          key={code}
                          type="button"
                          data-status-option={String(code)}
                          className={`usage-cc-check-item${statusCode === code ? ' active' : ''}`}
                          onClick={() => {
                            setStatusCode(code);
                            setOpenPopover(null);
                          }}
                        >
                          <Check size={13} className={statusCode === code ? 'usage-cc-check-mark' : 'usage-cc-check-hidden'} />
                          <span className="usage-cc-check-text mono">{code}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>

                <span className="usage-cc-divider" aria-hidden="true" />

                {/* Column Visibility Menu (Exact CC-Switch Image 3 & 4) */}
                <div className="usage-cc-popover-anchor" ref={columnsMenuRef}>
                  <button
                    type="button"
                    data-columns-menu-trigger="true"
                    className={`usage-cc-icon-btn${openPopover === 'columns' ? ' active' : ''}`}
                    aria-expanded={openPopover === 'columns'}
                    aria-label={t('usageStats.logs.columns', '显示的列')}
                    title={t('usageStats.logs.columns', '显示的列')}
                    onClick={() => setOpenPopover((cur) => (cur === 'columns' ? null : 'columns'))}
                  >
                    <Columns3 size={15} />
                  </button>

                  {openPopover === 'columns' && (
                    <div className="usage-cc-popover usage-cc-popover-right usage-cc-columns-popover" role="dialog">
                      <div className="usage-cc-columns-header">
                        <span className="usage-cc-popover-section-label">
                          {t('usageStats.logs.columns', '显示的列')}
                        </span>
                        {Object.keys(columnOverrides).length > 0 && (
                          <button
                            type="button"
                            className="usage-cc-columns-reset"
                            onClick={resetLogColumns}
                          >
                            {t('usageStats.logs.resetColumns', '恢复默认')}
                          </button>
                        )}
                      </div>
                      <div className="usage-cc-checklist">
                        {LOG_COLUMNS.filter((c) => !c.locked).map((col) => {
                          const checked = visibleLogColumns.includes(col.id);
                          return (
                            <button
                              key={col.id}
                              type="button"
                              className={`usage-cc-check-item${checked ? ' active' : ''}`}
                              onClick={() => toggleLogColumn(col.id)}
                            >
                              <Check size={13} className={checked ? 'usage-cc-check-mark' : 'usage-cc-check-hidden'} />
                              <span className="usage-cc-check-text">{logColumnLabel(col.id)}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  )}
                </div>
              </div>
            )}

            {activeTab === 'accounts' && (
              <div className="usage-tab-tools">
                <label className="usage-checkbox-inline">
                  <input
                    type="checkbox"
                    checked={onlyActiveAccounts}
                    onChange={(e) => setOnlyActiveAccounts(e.target.checked)}
                  />
                  <span>{t('usageStats.onlyWithUsage', '仅看有用量账号')}</span>
                </label>
                <div className="usage-search-box">
                  <Search size={13} />
                  <input
                    type="text"
                    value={accountFilterText}
                    onChange={(e) => setAccountFilterText(e.target.value)}
                    placeholder={t('usageStats.searchAccountsPlaceholder', '搜索账号或平台...')}
                  />
                </div>
              </div>
            )}
          </div>

          {loading && !report ? (
            <div className="usage-table-empty">{t('usageStats.loading', '正在加载用量统计...')}</div>
          ) : activeTab === 'logs' ? (
            <>
              <div className="usage-table-scroll">
                {(report?.recentLogs.items.length ?? 0) === 0 ? (
                  <div className="usage-table-empty">
                    {t('usageStats.emptyLogs', '当前筛选条件下暂无请求明细')}
                  </div>
                ) : (
                  <table className="usage-table usage-cc-logs-table">
                    <thead>
                      <tr>
                        {visibleLogColumns.map((colId) => {
                          const gapClass = logGroupBreaks.has(colId) ? 'usage-log-group-gap' : '';
                          const helpCard =
                            colId === 'speed'
                              ? {
                                  title: t('usageStats.logs.speedHelpTitle', '速度怎么算'),
                                  body: t(
                                    'usageStats.logs.speedHelp',
                                    '每秒输出多少 token，从首字算到结束。只算经路由服务、输出不少于 100 token 的请求；思考过程不外露的模型是近似值。带 ≈ 的是没开路由时按会话日志的时间戳估算的：等首字的时间也算在内，所以偏低；只估输出不少于 200 token 的请求。',
                                  ),
                                }
                              : colId === 'firstToken'
                                ? {
                                    title: t('usageStats.logs.firstTokenHelpTitle', '首字时间'),
                                    body: t(
                                      'usageStats.logs.firstTokenHelp',
                                      '从路由服务收到请求，到上游开始输出的时间。带 ≈ 的是没开路由时按会话日志的时间戳推出来的：起点是上一条日志写盘的时刻，含客户端组装请求的时间，所以偏高；Claude Code 只有回复以思考开头时推得出，Codex 只有新版日志、而且回复不是一开头就调工具时推得出。',
                                    ),
                                  }
                                : colId === 'hitRate'
                                  ? {
                                      title: t('usageStats.logs.hitRateHelpTitle', '缓存命中率'),
                                      body: t('usageStats.hitRateFormulaShort', '缓存读 ÷ (新输入+缓存写+缓存读)'),
                                    }
                                  : undefined;
                          return (
                            <th key={colId} className={gapClass}>
                              <span className="usage-th-inline">
                                <span>{logColumnLabel(colId)}</span>
                                {helpCard && (
                                  <UsageHelpTip
                                    title={helpCard.title}
                                    body={helpCard.body}
                                    align="end"
                                  />
                                )}
                              </span>
                            </th>
                          );
                        })}
                      </tr>
                    </thead>
                    <tbody ref={logsTbodyRef}>
                      {(report?.recentLogs.items ?? []).map((item) => (
                        <tr key={item.eventId}>
                          {visibleLogColumns.map((colId) => renderLogCell(item, colId))}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </div>

              {(report?.recentLogs.total ?? 0) > 0 && (
                <div className="usage-pagination">
                  <span>
                    {t('usageStats.pageInfo', '第 {{page}} / {{total}} 页（共 {{count}} 条）', {
                      page: logsPage,
                      total: totalLogPages,
                      count: report?.recentLogs.total ?? 0,
                    })}
                  </span>
                  <div className="usage-pagination-right">
                    <div className="usage-page-size-pills">
                      {LOG_PAGE_SIZE_OPTIONS.map((size) => (
                        <button
                          key={size}
                          type="button"
                          className={`usage-page-size-btn${effectivePageSize === size ? ' active' : ''}`}
                          onClick={() => setLogsPageSize(size)}
                          title={t('usageStats.logs.perPage', '每页 {{count}} 条', { count: size })}
                        >
                          {size}
                        </button>
                      ))}
                    </div>
                    {totalLogPages > 1 && (
                      <div className="usage-pagination-btns">
                        <button
                          type="button"
                          className="usage-cc-icon-btn"
                          disabled={logsPage <= 1}
                          onClick={() => setLogsPage(logsPage - 1)}
                        >
                          <ChevronLeft size={14} />
                        </button>
                        <button
                          type="button"
                          className="usage-cc-icon-btn"
                          disabled={logsPage >= totalLogPages}
                          onClick={() => setLogsPage(logsPage + 1)}
                        >
                          <ChevronRight size={14} />
                        </button>
                      </div>
                    )}
                  </div>
                </div>
              )}
            </>
          ) : activeTab === 'platforms' ? (
            <div className="usage-table-scroll">
              {(report?.byPlatform.length ?? 0) === 0 ? (
                <div className="usage-table-empty">
                  {t('usageStats.emptyPlatforms', '暂无平台用量数据')}
                </div>
              ) : (
                <table className="usage-table">
                  <thead>
                    <tr>
                      <th>{t('usageStats.col.platform', '平台')}</th>
                      <th className="num">{t('usageStats.col.accounts', '活跃 / 账号数')}</th>
                      <th className="num">{t('usageStats.col.requests', '请求')}</th>
                      <th className="num">{t('usageStats.col.realTokens', '真实总 Token')}</th>
                      <th className="num">{t('usageStats.col.cacheRead', '缓存读取')}</th>
                      <th>{t('usageStats.col.cacheHitRate', '缓存命中率')}</th>
                      <th className="num">{t('usageStats.col.cost', '估算花费')}</th>
                      <th className="num">{t('usageStats.col.action', '操作')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(report?.byPlatform ?? []).map((row) => (
                      <tr key={row.platform}>
                        <td>
                          <div className="usage-account-cell">
                            <span className="usage-cc-app-inline-btn">
                              <span className="usage-cc-inline-icon">
                                {renderUsagePlatformGlyph(row.platform, 14)}
                              </span>
                              <span>{getPlatformDisplayName(row.platform)}</span>
                            </span>
                            {!row.supportsTelemetry && (
                              <span className="usage-mini-badge muted">
                                {t('usageStats.noLocalLogTag', '无本地日志')}
                              </span>
                            )}
                          </div>
                        </td>
                        <td className="num">
                          {row.activeAccountCount} / {row.accountCount}
                        </td>
                        <td className="num">{formatExactInt(row.requests)}</td>
                        <td className="num strong">{formatCompactTokens(row.realTotalTokens)}</td>
                        <td className="num usage-text-emerald">
                          {formatCompactTokens(row.cacheReadTokens)}
                        </td>
                        <td>
                          {renderHitRateCell(
                            row.cacheableInputTokens > 0 ? row.cacheHitRate : null,
                            row.cacheableInputTokens > 0,
                          )}
                        </td>
                        <td className="num">
                          <div>{formatUsd(row.totalCostUsd)}</div>
                          {row.cacheSavingsUsd > 0 && (
                            <small className="usage-text-emerald">
                              -{formatUsd(row.cacheSavingsUsd)}
                            </small>
                          )}
                        </td>
                        <td className="num">
                          <button
                            type="button"
                            className="usage-drill-btn"
                            onClick={() => setScope(row.platform, null)}
                          >
                            {t('usageStats.viewPlatformAccounts', '查看各账号')}
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          ) : activeTab === 'accounts' ? (
            <div className="usage-table-scroll">
              {filteredAccountRows.length === 0 ? (
                <div className="usage-table-empty">
                  {t('usageStats.emptyAccounts', '当前筛选条件下没有可展示的账号')}
                </div>
              ) : (
                <table className="usage-table">
                  <thead>
                    <tr>
                      <th>{t('usageStats.col.platform', '平台')}</th>
                      <th>{t('usageStats.col.account', '账号')}</th>
                      <th className="num">{t('usageStats.col.requests', '请求')}</th>
                      <th className="num">{t('usageStats.col.realTokens', '真实总 Token')}</th>
                      <th className="num">{t('usageStats.col.freshInput', '新增输入')}</th>
                      <th className="num">{t('usageStats.col.cacheWrite', '缓存写入')}</th>
                      <th className="num">{t('usageStats.col.cacheRead', '缓存读取')}</th>
                      <th>{t('usageStats.col.cacheHitRate', '缓存命中率')}</th>
                      <th className="num">{t('usageStats.col.cost', '估算花费')}</th>
                      <th className="num">{t('usageStats.col.action', '操作')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredAccountRows.map((row) => {
                      const isFocused = platform === row.platform && accountId === row.accountId;
                      return (
                        <tr
                          key={`${row.platform}:${row.accountId}`}
                          className={isFocused ? 'usage-row-selected' : ''}
                        >
                          <td>
                            <button
                              type="button"
                              className="usage-cc-app-inline-btn"
                              onClick={() => setScope(row.platform, null)}
                            >
                              <span className="usage-cc-inline-icon">
                                {renderUsagePlatformGlyph(row.platform, 14)}
                              </span>
                              <span>{getPlatformDisplayName(row.platform)}</span>
                            </button>
                          </td>
                          <td>
                            <div className="usage-account-cell">
                              <span className="usage-account-label" title={row.accountLabel}>
                                {row.accountLabel}
                              </span>
                              <div className="usage-account-badges">
                                {row.isCurrent && (
                                  <span className="usage-mini-badge current">
                                    {t('usageStats.currentBadge', '当前')}
                                  </span>
                                )}
                                {row.plan && (
                                  <span className="usage-mini-badge plan">{row.plan}</span>
                                )}
                                {!row.hasTelemetry && (
                                  <span
                                    className="usage-mini-badge muted"
                                    title={
                                      row.supportsTelemetry
                                        ? t('usageStats.noDataInRange', '所选时间段内无使用记录')
                                        : t('usageStats.noLocalLogTip', '该客户端不落盘本地 Token 缓存日志，仅统计账号测智用量')
                                    }
                                  >
                                    {row.supportsTelemetry
                                      ? t('usageStats.noUsageTag', '无记录')
                                      : t('usageStats.noLocalLogTag', '无本地日志')}
                                  </span>
                                )}
                              </div>
                            </div>
                          </td>
                          <td className="num">{formatExactInt(row.requests)}</td>
                          <td className="num strong">{formatCompactTokens(row.realTotalTokens)}</td>
                          <td className="num">{formatCompactTokens(row.freshInputTokens)}</td>
                          <td className="num">{formatCompactTokens(row.cacheCreationTokens)}</td>
                          <td className="num usage-text-emerald">
                            {formatCompactTokens(row.cacheReadTokens)}
                          </td>
                          <td>
                            {renderHitRateCell(
                              row.cacheableInputTokens > 0 ? row.cacheHitRate : null,
                              row.cacheableInputTokens > 0,
                            )}
                          </td>
                          <td className="num">
                            <div>{formatUsd(row.totalCostUsd)}</div>
                            {row.cacheSavingsUsd > 0 && (
                              <small className="usage-text-emerald">
                                -{formatUsd(row.cacheSavingsUsd)}
                              </small>
                            )}
                          </td>
                          <td className="num">
                            <button
                              type="button"
                              className={`usage-drill-btn${isFocused ? ' active' : ''}`}
                              onClick={() =>
                                isFocused
                                  ? setScope(row.platform, null)
                                  : setScope(row.platform, row.accountId)
                              }
                            >
                              {isFocused
                                ? t('usageStats.unfocusAccount', '取消聚焦')
                                : t('usageStats.focusAccount', '单独查看')}
                            </button>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
            </div>
          ) : (
            <div className="usage-table-scroll">
              {(report?.byModel.length ?? 0) === 0 ? (
                <div className="usage-table-empty">
                  {t('usageStats.emptyModels', '当前筛选条件下暂无模型用量')}
                </div>
              ) : (
                <table className="usage-table">
                  <thead>
                    <tr>
                      <th>{t('usageStats.col.model', '模型')}</th>
                      <th>{t('usageStats.col.platform', '平台')}</th>
                      <th className="num">{t('usageStats.col.requests', '请求')}</th>
                      <th className="num">{t('usageStats.col.realTokens', '真实总 Token')}</th>
                      <th className="num">{t('usageStats.col.freshInput', '新增输入')}</th>
                      <th className="num">{t('usageStats.col.cacheRead', '缓存读取')}</th>
                      <th className="num">{t('usageStats.col.output', '输出')}</th>
                      <th>{t('usageStats.col.cacheHitRate', '缓存命中率')}</th>
                      <th className="num">{t('usageStats.col.cost', '估算花费')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(report?.byModel ?? []).map((row) => (
                      <tr key={row.model}>
                        <td>
                          <button
                            type="button"
                            className="usage-model-link mono"
                            onClick={() => setModel(model === row.model ? null : row.model)}
                          >
                            {row.model}
                          </button>
                        </td>
                        <td>
                          <div className="usage-platform-tag-group">
                            {row.platforms.map((p) => (
                              <span key={p} className="usage-mini-badge plan">
                                {getPlatformDisplayName(p)}
                              </span>
                            ))}
                          </div>
                        </td>
                        <td className="num">{formatExactInt(row.requests)}</td>
                        <td className="num strong">{formatCompactTokens(row.realTotalTokens)}</td>
                        <td className="num">{formatCompactTokens(row.freshInputTokens)}</td>
                        <td className="num usage-text-emerald">
                          {formatCompactTokens(row.cacheReadTokens)}
                        </td>
                        <td className="num">
                          {formatCompactTokens(row.outputTokens + row.thinkingTokens)}
                        </td>
                        <td>
                          {renderHitRateCell(
                            row.cacheableInputTokens > 0 ? row.cacheHitRate : null,
                            row.cacheableInputTokens > 0,
                          )}
                        </td>
                        <td className="num">{formatUsd(row.totalCostUsd)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
};
