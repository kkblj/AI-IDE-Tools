import { invoke } from '@tauri-apps/api/core';
import type {
  UnifiedUsageQuery,
  UnifiedUsageReport,
  UnifiedUsageSyncAndQueryResponse,
  UnifiedUsageSyncResult,
  UsageHeatmapDay,
  UsageMetricKey,
} from '../types/unifiedUsage';

const PLATFORM_DISPLAY_NAMES: Record<string, string> = {
  codex: 'Codex',
  antigravity: 'Antigravity',
  claude: 'Claude',
  github_copilot: 'GitHub Copilot',
  grok: 'Grok CLI',
  workbuddy: 'WorkBuddy',
  workbuddy_ai: 'WorkBuddy AI',
  codebuddy: 'CodeBuddy',
  codebuddy_cn: 'CodeBuddy CN',
  cursor: 'Cursor',
  windsurf: 'Windsurf',
  kiro: 'Kiro',
  qoder: 'Qoder',
  trae: 'Trae',
  trae_solo: 'Trae SOLO',
  trae_cn: 'Trae CN',
  trae_solo_cn: 'Trae SOLO CN',
  zed: 'Zed',
  zcode: 'ZCode',
  t3code: 'T3 Code',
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

export function getPlatformDisplayName(platform: string): string {
  const normalized = platform.trim().toLowerCase().replace(/-/g, '_');
  return PLATFORM_DISPLAY_NAMES[normalized] ?? platform;
}

export function normalizeUsagePlatformKey(platform: string | null | undefined): string | null {
  if (!platform) return null;
  const normalized = platform.trim().toLowerCase().replace(/-/g, '_');
  if (!normalized || normalized === 'all') return null;
  if (normalized === 'claude_manager') {
    return 'claude';
  }
  if (normalized === 'trae_solo' || normalized === 'trae_cn' || normalized === 'trae_solo_cn') {
    return 'trae';
  }
  if (normalized === 'ghcp') {
    return 'github_copilot';
  }
  return normalized;
}

export function getLocalTzOffsetMinutes(): number {
  // JS getTimezoneOffset() is west-positive (UTC+8 => -480); backend expects east-positive (+480).
  return -new Date().getTimezoneOffset();
}

export async function syncUnifiedUsage(rebuild = false): Promise<UnifiedUsageSyncResult> {
  return invoke<UnifiedUsageSyncResult>('unified_usage_sync', { rebuild });
}

export async function queryUnifiedUsage(query: UnifiedUsageQuery): Promise<UnifiedUsageReport> {
  return invoke<UnifiedUsageReport>('unified_usage_query', {
    query: {
      ...query,
      tzOffsetMinutes: query.tzOffsetMinutes ?? getLocalTzOffsetMinutes(),
    },
  });
}

export async function syncAndQueryUnifiedUsage(
  query: UnifiedUsageQuery,
  rebuild = false,
): Promise<UnifiedUsageSyncAndQueryResponse> {
  return invoke<UnifiedUsageSyncAndQueryResponse>('unified_usage_sync_and_query', {
    rebuild,
    query: {
      ...query,
      tzOffsetMinutes: query.tzOffsetMinutes ?? getLocalTzOffsetMinutes(),
    },
  });
}

/** Standard cache hit rate = cacheRead / (freshInput + cacheCreation + cacheRead). */
export function computeCacheHitRate(
  freshInput: number,
  cacheCreation: number,
  cacheRead: number,
): number | null {
  const cacheable = Math.max(0, freshInput) + Math.max(0, cacheCreation) + Math.max(0, cacheRead);
  if (cacheable <= 0) return null;
  return Math.max(0, Math.min(1, Math.max(0, cacheRead) / cacheable));
}

export function formatCompactTokens(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '0';
  if (value >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(2)}B`;
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M`;
  if (value >= 10_000) return `${(value / 1_000).toFixed(1)}K`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(2)}K`;
  return Math.round(value).toLocaleString();
}

export interface UsageTrendTokenTickFormatter {
  format(value: number): string;
}

/**
 * CJK compact notation groups by 10^4 (万 / 亿), so 50_000_000 formats as "5000万"
 * which widens the Y-axis unnecessarily. Rewrite 10^7 and 10^11 bands as 千万 / 千亿
 * (matching CC-Switch's `1.7亿`, `8.5千万`, `0` Y-axis style).
 */
function cjkThousandUnits(locale: string): Array<[number, string]> | null {
  const lower = locale.toLowerCase();
  if (lower === 'zh-tw' || lower === 'zh-hk' || lower === 'zh-mo' || lower.startsWith('zh-hant')) {
    return [
      [1e11, '千億'],
      [1e7, '千萬'],
    ];
  }
  if (lower === 'zh' || lower.startsWith('zh-')) {
    return [
      [1e11, '千亿'],
      [1e7, '千万'],
    ];
  }
  if (lower === 'ja' || lower.startsWith('ja-')) {
    return [
      [1e11, '千億'],
      [1e7, '千万'],
    ];
  }
  return null;
}

export function createUsageTrendTokenTickFormatter(
  locale: string,
): UsageTrendTokenTickFormatter {
  const normalized = locale.replace(/_/g, '-');
  const resolved = Intl.NumberFormat.supportedLocalesOf(normalized)[0] ?? 'en-US';
  const compact = new Intl.NumberFormat(resolved, {
    notation: 'compact',
    compactDisplay: 'short',
    maximumFractionDigits: 1,
  });
  const units = cjkThousandUnits(resolved);
  if (!units) {
    return {
      format(value: number) {
        if (!Number.isFinite(value)) return '--';
        if (value === 0) return '0';
        return compact.format(value);
      },
    };
  }
  const plain = new Intl.NumberFormat(resolved, { maximumFractionDigits: 1 });
  return {
    format(value: number) {
      if (!Number.isFinite(value)) return '--';
      if (value === 0) return '0';
      const abs = Math.abs(value);
      for (const [size, unit] of units) {
        if (abs < size || abs >= size * 10) continue;
        const scaled = Number((value / size).toFixed(1));
        if (Math.abs(scaled) < 10) return `${plain.format(scaled)}${unit}`;
      }
      return compact.format(value);
    },
  };
}

function pickNiceCeilingHalf(rawHalf: number): number {
  if (!Number.isFinite(rawHalf) || rawHalf <= 0) return 1;
  const exp = Math.floor(Math.log10(rawHalf));
  const base = Math.pow(10, exp);
  const norm = rawHalf / base;
  const candidates = [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 7.5, 8, 10];
  for (const factor of candidates) {
    if (norm <= factor + 1e-9) {
      return Number((factor * base).toPrecision(12));
    }
  }
  return Number((10 * base).toPrecision(12));
}

export function computeNiceBarScale(
  maxVal: number,
  metric: 'tokens' | 'requests' | 'cost',
): { yMin: number; yMax: number; ticks: [number, number, number] } {
  if (metric === 'requests') {
    if (!Number.isFinite(maxVal) || maxVal <= 0) {
      return { yMin: 0, yMax: 2, ticks: [0, 1, 2] };
    }
    if (maxVal <= 10) {
      const half = Math.max(1, Math.ceil((maxVal * 1.1) / 2));
      const niceMax = half * 2;
      return { yMin: 0, yMax: niceMax, ticks: [0, half, niceMax] };
    }
    const half = Math.max(1, Math.round(pickNiceCeilingHalf(maxVal / 2)));
    const niceMax = half * 2;
    return { yMin: 0, yMax: niceMax, ticks: [0, half, niceMax] };
  }
  if (!Number.isFinite(maxVal) || maxVal <= 0) {
    return metric === 'cost'
      ? { yMin: 0, yMax: 1, ticks: [0, 0.5, 1] }
      : { yMin: 0, yMax: 2, ticks: [0, 1, 2] };
  }
  if (metric === 'cost') {
    const half = pickNiceCeilingHalf(maxVal / 2);
    const niceMax = Number((half * 2).toPrecision(12));
    return { yMin: 0, yMax: niceMax, ticks: [0, half, niceMax] };
  }
  const exp = Math.floor(Math.log10(maxVal));
  const step = Math.pow(10, Math.max(0, exp - 1));
  const niceMax = Math.ceil(maxVal / step) * step;
  return { yMin: 0, yMax: niceMax, ticks: [0, niceMax / 2, niceMax] };
}

export function formatExactInt(value: number): string {
  if (!Number.isFinite(value)) return '0';
  return Math.round(value).toLocaleString();
}

export function formatCacheHitRate(rate: number | null | undefined, hasCacheable = true): string {
  if (rate == null || !Number.isFinite(rate) || !hasCacheable) return '—';
  const pct = Math.max(0, Math.min(1, rate)) * 100;
  return `${pct.toFixed(pct >= 99.95 ? 0 : 1)}%`;
}

export function formatUsd(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '$0.00';
  if (value >= 1) {
    const [whole, frac] = value.toFixed(2).split('.');
    const grouped = whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
    return `$${grouped}.${frac}`;
  }
  if (value >= 0.01) return `$${value.toFixed(3)}`;
  return `$${value.toFixed(4)}`;
}

export function formatUsdAxisTick(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '$0';
  if (Number.isInteger(value)) {
    return `$${value.toLocaleString('en-US')}`;
  }
  return `$${Number(value.toFixed(4))}`;
}

export function formatTokensShort(value: number, lang = 'zh-CN'): string {
  if (!Number.isFinite(value) || value <= 0) return '0';
  const lower = lang.replace(/_/g, '-').toLowerCase();
  if (
    lower === 'zh-tw' ||
    lower === 'zh-hk' ||
    lower === 'zh-mo' ||
    lower.startsWith('zh-hant')
  ) {
    if (value >= 1e8) return `${(value / 1e8).toFixed(2)} 億`;
    if (value >= 1e4) return `${(value / 1e4).toFixed(1)} 萬`;
    return Math.round(value).toLocaleString('zh-TW');
  }
  if (lower === 'zh' || lower.startsWith('zh-') || lower === 'ja' || lower.startsWith('ja-')) {
    if (value >= 1e8) return `${(value / 1e8).toFixed(2)} 亿`;
    if (value >= 1e4) return `${(value / 1e4).toFixed(1)} 万`;
    return Math.round(value).toLocaleString();
  }
  if (lower === 'ko' || lower.startsWith('ko-')) {
    if (value >= 1e8) return `${(value / 1e8).toFixed(2)}억`;
    if (value >= 1e4) return `${(value / 1e4).toFixed(1)}만`;
    return Math.round(value).toLocaleString('ko-KR');
  }
  if (value >= 1e9) return `${(value / 1e9).toFixed(2)}B`;
  if (value >= 1e6) return `${(value / 1e6).toFixed(2)}M`;
  if (value >= 1e3) return `${(value / 1e3).toFixed(1)}K`;
  return Math.round(value).toLocaleString();
}

export function formatLatencyMs(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  if (ms >= 1000) return `${(ms / 1000).toFixed(2)}s`;
  return `${Math.round(ms)}ms`;
}

export function formatTimestampLocal(tsSec: number | null | undefined): string {
  if (!tsSec || !Number.isFinite(tsSec)) return '—';
  const d = new Date(tsSec * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/**
 * Smart Y-axis floor for cache hit rate charts (matching CC Switch's UX):
 * when hit rates cluster tightly near 80–99%, zooms the Y-axis floor down to a clean
 * 5% notch below the minimum so fluctuations are immediately legible.
 */
export function computeHitRateAxisFloor(rates: Array<number | null>): number {
  const known = rates.filter((r): r is number => r != null && Number.isFinite(r));
  if (known.length === 0) return 0;
  const min = Math.min(...known);
  const padded = min - Math.max((1 - min) / 2, 0.02);
  const floor = Math.floor(padded * 20 + 1e-9) / 20;
  return floor < 0.5 ? 0 : Math.min(0.95, floor);
}

export interface HeatmapCell {
  date: string;
  weekIndex: number;
  dayOfWeek: number;
  value: number;
  level: 0 | 1 | 2 | 3 | 4;
  day: UsageHeatmapDay | null;
}

export interface HeatmapGrid {
  weeks: number;
  cells: HeatmapCell[];
  monthLabels: Array<{ weekIndex: number; label: string }>;
}

function toLocalDateKey(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

export function extractHeatmapMetricValue(day: UsageHeatmapDay, metric: UsageMetricKey): number {
  switch (metric) {
    case 'hitRate':
      return day.cacheHitRate != null ? day.cacheHitRate * 100 : 0;
    case 'requests':
      return day.requests;
    case 'cost':
      return day.costUsd;
    case 'tokens':
    default:
      return day.realTotalTokens;
  }
}

/** Build a 53-week GitHub-style calendar heatmap ending on `today`. */
export function buildHeatmapGrid(
  days: UsageHeatmapDay[],
  metric: UsageMetricKey,
  today: Date = new Date(),
): HeatmapGrid {
  const byDate = new Map<string, UsageHeatmapDay>();
  for (const item of days) {
    byDate.set(item.date, item);
  }

  const end = new Date(today.getFullYear(), today.getMonth(), today.getDate());
  // Align start to Sunday 52 weeks before the week containing `end`.
  const start = new Date(end);
  start.setDate(end.getDate() - 52 * 7 - end.getDay());

  const rawCells: Array<{
    date: string;
    weekIndex: number;
    dayOfWeek: number;
    value: number;
    day: UsageHeatmapDay | null;
    month: number;
  }> = [];

  const cursor = new Date(start);
  let weekIndex = 0;
  while (cursor <= end) {
    const dow = cursor.getDay();
    const dateKey = toLocalDateKey(cursor);
    const day = byDate.get(dateKey) ?? null;
    const value = day ? extractHeatmapMetricValue(day, metric) : 0;
    rawCells.push({
      date: dateKey,
      weekIndex,
      dayOfWeek: dow,
      value,
      day,
      month: cursor.getMonth(),
    });
    if (dow === 6) {
      weekIndex += 1;
    }
    cursor.setDate(cursor.getDate() + 1);
  }

  // Compute quartile thresholds over active days (or fixed buckets for hitRate).
  const positiveValues = rawCells
    .map((c) => c.value)
    .filter((v) => v > 0)
    .sort((a, b) => a - b);

  const pickLevel = (value: number, day: UsageHeatmapDay | null): 0 | 1 | 2 | 3 | 4 => {
    if (!day || value <= 0) return 0;
    if (metric === 'hitRate') {
      if (value >= 85) return 4;
      if (value >= 65) return 3;
      if (value >= 40) return 2;
      return 1;
    }
    if (positiveValues.length === 0) return 0;
    const q1 = positiveValues[Math.floor(positiveValues.length * 0.25)] ?? 0;
    const q2 = positiveValues[Math.floor(positiveValues.length * 0.5)] ?? 0;
    const q3 = positiveValues[Math.floor(positiveValues.length * 0.75)] ?? 0;
    if (value >= q3 && q3 > 0) return 4;
    if (value >= q2 && q2 > 0) return 3;
    if (value >= q1 && q1 > 0) return 2;
    return 1;
  };

  const monthLabels: Array<{ weekIndex: number; label: string }> = [];
  let lastMonth = -1;
  for (const cell of rawCells) {
    if (cell.dayOfWeek === 0 && cell.month !== lastMonth) {
      monthLabels.push({
        weekIndex: cell.weekIndex,
        label: `${cell.month + 1}月`,
      });
      lastMonth = cell.month;
    }
  }

  const totalWeeks = rawCells.length > 0 ? rawCells[rawCells.length - 1].weekIndex + 1 : 53;
  return {
    weeks: totalWeeks,
    cells: rawCells.map((c) => ({
      date: c.date,
      weekIndex: c.weekIndex,
      dayOfWeek: c.dayOfWeek,
      value: c.value,
      level: pickLevel(c.value, c.day),
      day: c.day,
    })),
    monthLabels,
  };
}

export const HEATMAP_WEEKS_PER_SPAN = 53;
const HEATMAP_DAY_MS = 24 * 60 * 60 * 1000;
const HEATMAP_FIRST_LABEL_MIN_COLUMNS = 3;
const HEATMAP_MAX_SPANS = 10;

export interface HeatmapSpanCell {
  dateKey: string;
  date: Date;
  value: number | null;
  level: 0 | 1 | 2 | 3 | 4;
  future: boolean;
  tokens: number;
  requests: number;
  costUsd: number;
  cacheHitRate: number | null;
  hasCacheable: boolean;
  day: UsageHeatmapDay | null;
}

export interface HeatmapSpan {
  start: Date;
  end: Date;
  weeks: HeatmapSpanCell[][];
  monthLabels: Array<number | null>;
  totals: {
    tokens: number;
    requests: number;
    costUsd: number;
  };
}

function addLocalDays(date: Date, days: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + days);
}

/** Monday-first weekday index: 0 = Monday .. 6 = Sunday (matching CC-Switch heatmap). */
function mondayFirstIndex(date: Date): number {
  return (date.getDay() + 6) % 7;
}

function utcDaysBetween(from: Date, to: Date): number {
  return Math.round(
    (Date.UTC(to.getFullYear(), to.getMonth(), to.getDate()) -
      Date.UTC(from.getFullYear(), from.getMonth(), from.getDate())) /
      HEATMAP_DAY_MS,
  );
}

function heatmapSpanStart(today: Date, spanIndex: number): Date {
  const thisMonday = addLocalDays(today, -mondayFirstIndex(today));
  return addLocalDays(
    thisMonday,
    -((HEATMAP_WEEKS_PER_SPAN - 1) * 7 + spanIndex * HEATMAP_WEEKS_PER_SPAN * 7),
  );
}

export function computeHeatmapMonthLabels(weeks: Array<Array<{ date: Date }>>): Array<number | null> {
  const labels = weeks.map((column) => {
    const first = column.find((cell) => cell.date.getDate() === 1);
    return first ? first.date.getMonth() + 1 : null;
  });
  if (labels.length > 0 && labels[0] == null) {
    const next = labels.findIndex((label) => label != null);
    if (next === -1 || next >= HEATMAP_FIRST_LABEL_MIN_COLUMNS) {
      labels[0] = weeks[0][0].date.getMonth() + 1;
    }
  }
  return labels;
}

/**
 * Build one or more contiguous 53-week Monday-first heatmap spans ending today,
 * sharing global quartile intensity thresholds across spans for direct comparison.
 */
export function buildHeatmapSpans(
  days: UsageHeatmapDay[],
  metric: UsageMetricKey,
  todayInput: Date = new Date(),
): HeatmapSpan[] {
  const today = new Date(
    todayInput.getFullYear(),
    todayInput.getMonth(),
    todayInput.getDate(),
  );
  const byDate = new Map<string, UsageHeatmapDay>();
  let earliestDate: Date | null = null;
  for (const item of days) {
    byDate.set(item.date, item);
    const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(item.date);
    if (m) {
      const parsed = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
      if (!earliestDate || parsed < earliestDate) {
        earliestDate = parsed;
      }
    }
  }

  let spanCount = 1;
  if (earliestDate) {
    const before = utcDaysBetween(earliestDate, heatmapSpanStart(today, 0));
    if (before > 0) {
      spanCount = Math.min(
        HEATMAP_MAX_SPANS,
        1 + Math.ceil(before / (HEATMAP_WEEKS_PER_SPAN * 7)),
      );
    }
  }

  const rawSpans: Array<{
    start: Date;
    end: Date;
    weeks: HeatmapSpanCell[][];
    monthLabels: Array<number | null>;
    totals: { tokens: number; requests: number; costUsd: number };
  }> = [];

  for (let index = 0; index < spanCount; index += 1) {
    const start = heatmapSpanStart(today, index);
    const end = index === 0 ? today : addLocalDays(heatmapSpanStart(today, index - 1), -1);
    const weeks: HeatmapSpanCell[][] = [];
    const totals = { tokens: 0, requests: 0, costUsd: 0 };

    for (let w = 0; w < HEATMAP_WEEKS_PER_SPAN; w += 1) {
      const column: HeatmapSpanCell[] = [];
      for (let d = 0; d < 7; d += 1) {
        const date = addLocalDays(start, w * 7 + d);
        const dateKey = toLocalDateKey(date);
        const future = date.getTime() > today.getTime();
        const day = future ? null : (byDate.get(dateKey) ?? null);
        let value: number | null = null;
        if (day) {
          if (metric === 'hitRate') {
            value = day.cacheableInputTokens > 0 && day.cacheHitRate != null ? day.cacheHitRate : null;
          } else {
            const raw = extractHeatmapMetricValue(day, metric);
            value = raw > 0 ? raw : null;
          }
        }
        const tokens = day?.realTotalTokens ?? 0;
        const requests = day?.requests ?? 0;
        const costUsd = day?.costUsd ?? 0;
        if (!future) {
          totals.tokens += tokens;
          totals.requests += requests;
          totals.costUsd += costUsd;
        }
        column.push({
          dateKey,
          date,
          value,
          level: 0,
          future,
          tokens,
          requests,
          costUsd,
          cacheHitRate: day?.cacheHitRate ?? null,
          hasCacheable: (day?.cacheableInputTokens ?? 0) > 0,
          day,
        });
      }
      weeks.push(column);
    }

    rawSpans.push({
      start,
      end,
      weeks,
      monthLabels: computeHeatmapMonthLabels(weeks),
      totals,
    });
  }

  // Compute global quartile thresholds across all spans so color depth compares directly.
  const allValues = rawSpans
    .flatMap((span) => span.weeks.flat())
    .filter((cell) => !cell.future && cell.value != null)
    .map((cell) => cell.value as number)
    .sort((a, b) => a - b);

  const at = (q: number) =>
    allValues[Math.min(allValues.length - 1, Math.floor(allValues.length * q))];
  const t1 = allValues.length > 0 ? at(0.25) : Infinity;
  const t2 = allValues.length > 0 ? at(0.5) : Infinity;
  const t3 = allValues.length > 0 ? at(0.75) : Infinity;

  const pickLevel = (value: number | null): 0 | 1 | 2 | 3 | 4 => {
    if (value == null) return 0;
    if (value <= t1) return 1;
    if (value <= t2) return 2;
    if (value <= t3) return 3;
    return 4;
  };

  for (const span of rawSpans) {
    for (const column of span.weeks) {
      for (const cell of column) {
        cell.level = cell.future ? 0 : pickLevel(cell.value);
      }
    }
  }

  return rawSpans;
}
