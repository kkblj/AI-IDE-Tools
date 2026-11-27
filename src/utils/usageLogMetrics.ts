import type { UsageLogItem } from '../types/unifiedUsage';

/** Minimum output tokens to compute exact speed on routed gateway requests. */
export const SPEED_MIN_OUTPUT_TOKENS = 100;
/** Minimum generation window (ms) for routed speed (excludes buffered bursts). */
export const SPEED_MIN_GENERATION_MS = 100;
/** Minimum output tokens to estimate speed from local session-log timestamps. */
export const SPEED_ESTIMATE_MIN_OUTPUT_TOKENS = 200;
/** Minimum estimated total duration (ms) for session-log speed. */
export const SPEED_ESTIMATE_MIN_DURATION_MS = 1000;
/** Upper speed cap (tok/s) beyond which timing is treated as buffered burst. */
export const SPEED_MAX_TPS = 10_000;

export function isSessionLogItem(item: Pick<UsageLogItem, 'sourceKind'>): boolean {
  return item.sourceKind === 'local_session';
}

export function resolveLogStatusCode(item: Pick<UsageLogItem, 'statusCode' | 'success'>): number {
  if (typeof item.statusCode === 'number' && Number.isFinite(item.statusCode) && item.statusCode > 0) {
    return item.statusCode;
  }
  return item.success ? 200 : 500;
}

/**
 * Computes request output generation speed (tok/s):
 * - Routed API gateway (`api_gateway`): exact speed from first token to end
 *   (`output / ((latencyMs - firstTokenMs) / 1000)`), requiring 2xx, output >= 100,
 *   generationMs >= 100ms, and tps <= 10,000. Never falls back to `≈` estimation.
 * - Local session logs (`local_session`): estimated speed over total request duration
 *   (`output / (latencyMs / 1000)`, including TTFT wait), prefixed with `≈`,
 *   requiring 2xx, output >= 200, latencyMs >= 1000ms, and tps <= 10,000.
 */
export function computeLogSpeed(
  item: Pick<
    UsageLogItem,
    'sourceKind' | 'statusCode' | 'success' | 'outputTokens' | 'thinkingTokens' | 'latencyMs' | 'firstTokenMs'
  >,
): { value: string; estimated: boolean } | null {
  const code = resolveLogStatusCode(item);
  if (code < 200 || code >= 300) return null;

  const out = Math.max(0, item.outputTokens) + Math.max(0, item.thinkingTokens);
  const latencyMs = item.latencyMs;
  const firstTokenMs = item.firstTokenMs;

  if (item.sourceKind === 'api_gateway') {
    if (
      typeof firstTokenMs === 'number' &&
      Number.isFinite(firstTokenMs) &&
      firstTokenMs >= 0 &&
      Number.isFinite(latencyMs) &&
      latencyMs > firstTokenMs &&
      out >= SPEED_MIN_OUTPUT_TOKENS
    ) {
      const genMs = latencyMs - firstTokenMs;
      if (genMs >= SPEED_MIN_GENERATION_MS && out * 1000 <= SPEED_MAX_TPS * genMs) {
        const tps = out / (genMs / 1000);
        if (Number.isFinite(tps) && tps > 0) {
          return { value: tps >= 1 ? String(Math.round(tps)) : tps.toFixed(1), estimated: false };
        }
      }
    }
    return null;
  }

  if (isSessionLogItem(item)) {
    if (
      out >= SPEED_ESTIMATE_MIN_OUTPUT_TOKENS &&
      Number.isFinite(latencyMs) &&
      latencyMs >= SPEED_ESTIMATE_MIN_DURATION_MS &&
      out * 1000 <= SPEED_MAX_TPS * latencyMs
    ) {
      const tps = out / (latencyMs / 1000);
      if (Number.isFinite(tps) && tps > 0) {
        return { value: tps >= 1 ? String(Math.round(tps)) : tps.toFixed(1), estimated: true };
      }
    }
  }

  return null;
}

/**
 * Formats Time To First Token (TTFT) in seconds with 1 decimal place.
 * Session-log inferred TTFT carries the `≈` prefix.
 */
export function formatLogFirstToken(
  item: Pick<UsageLogItem, 'sourceKind' | 'firstTokenMs'>,
): { text: string; estimated: boolean } | null {
  if (typeof item.firstTokenMs === 'number' && Number.isFinite(item.firstTokenMs) && item.firstTokenMs >= 0) {
    const estimated = isSessionLogItem(item);
    return {
      text: `${estimated ? '≈' : ''}${(item.firstTokenMs / 1000).toFixed(1)}s`,
      estimated,
    };
  }
  return null;
}

/**
 * Formats request-log token counts matching the compact table style:
 * - Under 10,000: exact integer with thousand separators (`2,601`, `5,900`, `306`)
 * - 10,000 and above: up to 3 significant figures (`17.3K`, `348K`, `1.25M`)
 */
export function formatLogTokensCompact(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '0';
  const abs = Math.abs(value);
  if (abs < 10_000) {
    return Math.round(value).toLocaleString('en-US');
  }
  const units: Array<[number, string]> = [
    [1e9, 'B'],
    [1e6, 'M'],
    [1e3, 'K'],
  ];
  for (let i = 0; i < units.length; i += 1) {
    const [size, suffix] = units[i];
    if (abs >= size) {
      const scaled = Number((value / size).toPrecision(3));
      if (Math.abs(scaled) >= 1000 && i > 0) {
        const [biggerSize, biggerSuffix] = units[i - 1];
        return `${Number((value / biggerSize).toPrecision(3))}${biggerSuffix}`;
      }
      return `${scaled}${suffix}`;
    }
  }
  return Math.round(value).toLocaleString('en-US');
}

export interface LogTimingDetails {
  durationSec: string;
  ttftSec: string | null;
  isSession: boolean;
}

export function getLogTimingDetails(
  item: Pick<UsageLogItem, 'sourceKind' | 'latencyMs' | 'firstTokenMs'>,
): LogTimingDetails | null {
  if (!Number.isFinite(item.latencyMs) || item.latencyMs <= 0) return null;
  const ttft =
    typeof item.firstTokenMs === 'number' && Number.isFinite(item.firstTokenMs) && item.firstTokenMs >= 0
      ? (item.firstTokenMs / 1000).toFixed(1)
      : null;
  return {
    durationSec: (item.latencyMs / 1000).toFixed(1),
    ttftSec: ttft,
    isSession: isSessionLogItem(item),
  };
}
