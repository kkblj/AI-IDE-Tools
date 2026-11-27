import { create } from 'zustand';
import {
  normalizeUsagePlatformKey,
  queryUnifiedUsage,
  syncAndQueryUnifiedUsage,
} from '../services/unifiedUsageService';
import type {
  UnifiedUsageQuery,
  UnifiedUsageReport,
  UnifiedUsageSyncResult,
  UsageDetailTab,
  UsageMetricKey,
  UsageRangePreset,
  UsageSourceKind,
} from '../types/unifiedUsage';

interface UnifiedUsageState {
  preset: UsageRangePreset;
  customStartDate: string;
  customEndDate: string;
  customStartTs: number | null;
  customEndTs: number | null;
  customLiveEnd: boolean;
  platform: string | null;
  accountId: string | null;
  model: string | null;
  sourceKind: UsageSourceKind;
  statusCode: number | null;
  search: string;
  logsPage: number;
  logsPageSize: number;
  activeMetric: UsageMetricKey;
  activeTab: UsageDetailTab;
  showTokenBreakdown: boolean;

  report: UnifiedUsageReport | null;
  lastSync: UnifiedUsageSyncResult | null;
  loading: boolean;
  syncing: boolean;
  hasAutoSynced: boolean;
  error: string | null;

  setPreset: (preset: UsageRangePreset) => void;
  setCustomRange: (startDate: string, endDate: string) => void;
  setCustomTimestampRange: (startTs: number, endTs: number | null, liveEnd?: boolean) => void;
  setPlatform: (platform: string | null) => void;
  setAccountId: (accountId: string | null) => void;
  setScope: (platform: string | null, accountId: string | null) => void;
  setModel: (model: string | null) => void;
  setSourceKind: (sourceKind: UsageSourceKind) => void;
  setStatusCode: (statusCode: number | null) => void;
  setSearch: (search: string) => void;
  setLogsPage: (page: number) => void;
  setLogsPageSize: (size: number) => void;
  setActiveMetric: (metric: UsageMetricKey) => void;
  setActiveTab: (tab: UsageDetailTab) => void;
  toggleTokenBreakdown: () => void;

  buildQuery: () => UnifiedUsageQuery;
  loadReport: () => Promise<void>;
  /** Warm the in-memory report from SQLite WAL immediately on app launch. */
  preloadOnStartup: () => Promise<void>;
  /** Silently refresh in-memory report when backend background sync finishes. */
  handleBackgroundSynced: (sync?: UnifiedUsageSyncResult | null) => Promise<void>;
  syncAndLoad: (rebuild?: boolean) => Promise<void>;
  /** Silent incremental sync + reload for real-time log polling without UI spinners. */
  silentSyncAndLoad: () => Promise<void>;
  ensureInitialSync: () => Promise<void>;
  /** Jump to the unified Usage Statistics page pre-filtered to a platform and/or account. */
  openForScope: (platform?: string | null, accountId?: string | null) => void;
}

function toLocalDateInputValue(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function parseDateInputToRange(
  startDate: string,
  endDate: string,
): { startTime: number | null; endTime: number | null } {
  const startMs = startDate ? new Date(`${startDate}T00:00:00`).getTime() : NaN;
  const endMs = endDate ? new Date(`${endDate}T23:59:59`).getTime() : NaN;
  let startTime = Number.isFinite(startMs) ? Math.floor(startMs / 1000) : null;
  let endTime = Number.isFinite(endMs) ? Math.floor(endMs / 1000) : null;
  if (startTime != null && endTime != null && startTime > endTime) {
    const startDateSwapMs = new Date(`${endDate}T00:00:00`).getTime();
    const endDateSwapMs = new Date(`${startDate}T23:59:59`).getTime();
    startTime = Number.isFinite(startDateSwapMs) ? Math.floor(startDateSwapMs / 1000) : endTime;
    endTime = Number.isFinite(endDateSwapMs) ? Math.floor(endDateSwapMs / 1000) : startTime;
  }
  return { startTime, endTime };
}

let activeQueryToken = 0;
let inFlightSilentSync = false;
let hasStartedPreload = false;
const RECENT_STARTUP_SYNC_WINDOW_SEC = 60;

export const useUnifiedUsageStore = create<UnifiedUsageState>((set, get) => ({
  preset: '7d',
  customStartDate: '',
  customEndDate: '',
  customStartTs: null,
  customEndTs: null,
  customLiveEnd: false,
  platform: null,
  accountId: null,
  model: null,
  sourceKind: 'all',
  statusCode: null,
  search: '',
  logsPage: 1,
  logsPageSize: 20,
  activeMetric: 'tokens',
  activeTab: 'logs',
  showTokenBreakdown: false,

  report: null,
  lastSync: null,
  loading: false,
  syncing: false,
  hasAutoSynced: false,
  error: null,

  setPreset: (preset) => {
    if (preset === 'custom') {
      const current = get();
      if (!current.customStartDate && !current.customEndDate) {
        const end = new Date();
        const start = new Date(end);
        start.setDate(end.getDate() - 6);
        set({
          preset,
          customStartDate: toLocalDateInputValue(start),
          customEndDate: toLocalDateInputValue(end),
          logsPage: 1,
        });
      } else {
        set({ preset, logsPage: 1 });
      }
      void get().loadReport();
      return;
    }
    set({ preset, customLiveEnd: false, logsPage: 1 });
    void get().loadReport();
  },

  setCustomRange: (customStartDate, customEndDate) => {
    const parsed = parseDateInputToRange(customStartDate, customEndDate);
    set({
      preset: 'custom',
      customStartDate,
      customEndDate,
      customStartTs: parsed.startTime,
      customEndTs: parsed.endTime,
      customLiveEnd: false,
      logsPage: 1,
    });
    if (customStartDate || customEndDate) {
      void get().loadReport();
    }
  },

  setCustomTimestampRange: (startTs, endTs, liveEnd = false) => {
    const startDateStr = toLocalDateInputValue(new Date(startTs * 1000));
    const endDateStr = endTs != null ? toLocalDateInputValue(new Date(endTs * 1000)) : '';
    set({
      preset: 'custom',
      customStartDate: startDateStr,
      customEndDate: endDateStr,
      customStartTs: startTs,
      customEndTs: liveEnd ? null : endTs,
      customLiveEnd: liveEnd,
      logsPage: 1,
    });
    void get().loadReport();
  },

  setPlatform: (rawPlatform) => {
    const platform = normalizeUsagePlatformKey(rawPlatform);
    set({
      platform,
      accountId: null,
      model: null,
      logsPage: 1,
    });
    void get().loadReport();
  },

  setAccountId: (rawAccountId) => {
    const accountId = rawAccountId && rawAccountId.trim() && rawAccountId !== 'all'
      ? rawAccountId.trim()
      : null;
    set({ accountId, logsPage: 1 });
    void get().loadReport();
  },

  setScope: (rawPlatform, rawAccountId) => {
    const platform = normalizeUsagePlatformKey(rawPlatform);
    const accountId = rawAccountId && rawAccountId.trim() && rawAccountId !== 'all'
      ? rawAccountId.trim()
      : null;
    set({
      platform,
      accountId,
      model: null,
      logsPage: 1,
    });
    void get().loadReport();
  },

  setModel: (rawModel) => {
    const model = rawModel && rawModel.trim() && rawModel !== 'all' ? rawModel.trim() : null;
    set({ model, logsPage: 1 });
    void get().loadReport();
  },

  setSourceKind: (sourceKind) => {
    set({ sourceKind, logsPage: 1 });
    void get().loadReport();
  },

  setStatusCode: (statusCode) => {
    set({ statusCode, logsPage: 1 });
    void get().loadReport();
  },

  setSearch: (search) => {
    set({ search, logsPage: 1 });
    void get().loadReport();
  },

  setLogsPage: (logsPage) => {
    set({ logsPage: Math.max(1, logsPage) });
    void get().loadReport();
  },

  setLogsPageSize: (logsPageSize) => {
    set({ logsPageSize: Math.max(1, Math.min(200, logsPageSize)), logsPage: 1 });
    void get().loadReport();
  },

  setActiveMetric: (activeMetric) => set({ activeMetric }),
  setActiveTab: (activeTab) => set({ activeTab }),
  toggleTokenBreakdown: () => set((s) => ({ showTokenBreakdown: !s.showTokenBreakdown })),

  buildQuery: () => {
    const s = get();
    const custom =
      s.preset === 'custom'
        ? s.customStartTs != null
          ? {
              startTime: s.customStartTs,
              endTime: s.customLiveEnd ? null : s.customEndTs,
            }
          : parseDateInputToRange(s.customStartDate, s.customEndDate)
        : { startTime: null, endTime: null };
    return {
      preset: s.preset,
      startTime: custom.startTime,
      endTime: custom.endTime,
      platform: s.platform,
      accountId: s.accountId,
      model: s.model,
      sourceKind: s.sourceKind === 'all' ? null : s.sourceKind,
      statusCode: s.statusCode,
      search: s.search.trim() || null,
      logsPage: s.logsPage,
      logsPageSize: s.logsPageSize,
    };
  },

  loadReport: async () => {
    const token = ++activeQueryToken;
    set({ loading: true, error: null });
    try {
      const report = await queryUnifiedUsage(get().buildQuery());
      if (token === activeQueryToken) {
        set({ report, loading: false });
      }
    } catch (err) {
      if (token === activeQueryToken) {
        set({
          loading: false,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    }
  },

  preloadOnStartup: async () => {
    if (hasStartedPreload) return;
    hasStartedPreload = true;
    const token = activeQueryToken;
    try {
      const report = await queryUnifiedUsage(get().buildQuery());
      if (token !== activeQueryToken) return;
      const nowSec = Math.floor(Date.now() / 1000);
      const syncedRecently =
        typeof report.lastSyncedAt === 'number' &&
        nowSec - report.lastSyncedAt <= RECENT_STARTUP_SYNC_WINDOW_SEC;
      set((state) => ({
        report,
        loading: false,
        hasAutoSynced: state.hasAutoSynced || syncedRecently,
      }));
    } catch (err) {
      console.warn('[UnifiedUsage] startup preload failed:', err);
    }
  },

  handleBackgroundSynced: async (sync) => {
    const prev = get();
    const shouldRefresh =
      prev.report == null || !prev.hasAutoSynced || (sync != null && sync.imported > 0);
    set({
      lastSync: sync ?? prev.lastSync,
      hasAutoSynced: true,
    });
    if (!shouldRefresh) return;
    const token = activeQueryToken;
    try {
      const report = await queryUnifiedUsage(get().buildQuery());
      if (token === activeQueryToken) {
        set({ report, loading: false, hasAutoSynced: true });
      }
    } catch (err) {
      console.warn('[UnifiedUsage] background sync refresh failed:', err);
    }
  },

  syncAndLoad: async (rebuild = false) => {
    if (get().syncing) return;
    const token = ++activeQueryToken;
    set({ syncing: true, error: null });
    try {
      const res = await syncAndQueryUnifiedUsage(get().buildQuery(), rebuild);
      set({ lastSync: res.sync, hasAutoSynced: true });
      if (token === activeQueryToken) {
        set({
          report: res.report,
          lastSync: res.sync,
          syncing: false,
          loading: false,
          hasAutoSynced: true,
        });
      } else {
        // Filters may have changed during the scan. Query the latest scope
        // after ingestion instead of showing the stale pre-sync result.
        await get().loadReport();
      }
    } catch (err) {
      if (token === activeQueryToken) {
        set({
          syncing: false,
          loading: false,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    } finally {
      // A newer query owns its report, but cannot finish this sync's lifecycle.
      set({ syncing: false });
    }
  },

  silentSyncAndLoad: async () => {
    const state = get();
    if (state.syncing || state.loading || inFlightSilentSync) return;
    inFlightSilentSync = true;
    const token = ++activeQueryToken;
    try {
      const res = await syncAndQueryUnifiedUsage(get().buildQuery(), false);
      if (token === activeQueryToken) {
        set({
          report: res.report,
          lastSync: res.sync,
          loading: false,
          hasAutoSynced: true,
        });
      } else {
        set({ lastSync: res.sync, hasAutoSynced: true });
        if (res.sync.imported > 0) {
          await get().loadReport();
        }
      }
    } catch (err) {
      // Silent background polling keeps the current data intact and retries on the next tick.
      console.warn('[UnifiedUsage] silent live sync failed:', err);
    } finally {
      inFlightSilentSync = false;
    }
  },

  ensureInitialSync: async () => {
    const s = get();
    if (s.hasAutoSynced) {
      // Startup preload already hydrated `report`; keep UI instant and refresh silently.
      if (!s.report) {
        await s.loadReport();
      }
      void s.silentSyncAndLoad();
      return;
    }
    // Cache-first: if `report` is not in memory yet, query SQLite WAL immediately
    // in parallel so cached data paints right away without waiting for disk scanning.
    const previewToken = activeQueryToken;
    if (!s.report) {
      void queryUnifiedUsage(s.buildQuery())
        .then((cached) => {
          const current = get();
          if (current.report == null && activeQueryToken <= previewToken + 1) {
            set({ report: cached, loading: false });
          }
        })
        .catch(() => {
          // Non-fatal preview error; syncAndLoad below handles reporting.
        });
    }
    await s.syncAndLoad(false);
  },

  openForScope: (rawPlatform = null, rawAccountId = null) => {
    const platform = normalizeUsagePlatformKey(rawPlatform);
    const accountId =
      rawAccountId && rawAccountId.trim() && rawAccountId !== 'all'
        ? rawAccountId.trim()
        : null;
    set({
      platform,
      accountId,
      model: null,
      logsPage: 1,
      activeTab: accountId ? 'logs' : 'accounts',
    });
    if (typeof window !== 'undefined') {
      window.dispatchEvent(new CustomEvent('app-request-navigate', { detail: 'usage-stats' }));
    }
    if (get().hasAutoSynced) {
      void get().loadReport();
    }
  },
}));
