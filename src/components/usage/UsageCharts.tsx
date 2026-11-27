import React, { Fragment, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronDown, Loader2 } from 'lucide-react';
import {
  HEATMAP_WEEKS_PER_SPAN,
  buildHeatmapSpans,
  computeHitRateAxisFloor,
  computeNiceBarScale,
  createUsageTrendTokenTickFormatter,
  formatCacheHitRate,
  formatExactInt,
  formatTokensShort,
  formatUsd,
  formatUsdAxisTick,
  type HeatmapSpanCell,
} from '../../services/unifiedUsageService';
import type {
  UsageHeatmapDay,
  UsageMetricKey,
  UsageTrendPoint,
} from '../../types/unifiedUsage';

interface UsageTrendSvgChartProps {
  points: UsageTrendPoint[];
  metric: UsageMetricKey;
  isHourly: boolean;
  loading?: boolean;
}

const DEFAULT_CHART_WIDTH = 920;
const CHART_HEIGHT = 136;

/**
 * Estimates the rendered pixel width of an axis tick label at 11px tabular-nums font
 * so the Y-axis gutter auto-sizes cleanly for wide CJK ticks (e.g. "8.5千万", "1.7亿")
 * without clipping or wasting horizontal margin.
 */
function estimateAxisLabelWidth(label: string): number {
  let px = 0;
  for (const ch of label) {
    px += /[\u2e80-\u9fff\uf900-\ufaff\uff00-\uffef]/.test(ch) ? 11.5 : 6.6;
  }
  return Math.ceil(px);
}

/** Estimates compact X-axis label width (10.5px tabular-nums, e.g. "11/27" ≈ 26px). */
function estimateXAxisLabelWidth(label: string): number {
  let px = 0;
  for (const ch of label) {
    px += /[\u2e80-\u9fff\uf900-\ufaff\uff00-\uffef]/.test(ch) ? 10.5 : 5.2;
  }
  return Math.ceil(px);
}

/**
 * Builds an SVG path for a bar with rounded top corners and a flat baseline
 * (matching Recharts `radius={[3, 3, 0, 0]}`).
 */
export function buildTopRoundedBarPath(
  x: number,
  y: number,
  w: number,
  h: number,
  radius = 3,
): string {
  if (w <= 0 || h <= 0) return '';
  const r = Math.min(radius, w / 2, h);
  const x2 = x + w;
  const y2 = y + h;
  return (
    `M${x.toFixed(2)},${y2.toFixed(2)} ` +
    `L${x.toFixed(2)},${(y + r).toFixed(2)} ` +
    `Q${x.toFixed(2)},${y.toFixed(2)} ${(x + r).toFixed(2)},${y.toFixed(2)} ` +
    `L${(x2 - r).toFixed(2)},${y.toFixed(2)} ` +
    `Q${x2.toFixed(2)},${y.toFixed(2)} ${x2.toFixed(2)},${(y + r).toFixed(2)} ` +
    `L${x2.toFixed(2)},${y2.toFixed(2)} Z`
  );
}

export const UsageTrendSvgChart: React.FC<UsageTrendSvgChartProps> = ({
  points,
  metric,
  isHourly,
  loading = false,
}) => {
  const { t, i18n } = useTranslation();
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const [measuredWidth, setMeasuredWidth] = useState(0);
  const chartBoxRef = useRef<HTMLDivElement | null>(null);
  const hitRateGradId = useId();

  const hasActivity = points.some((p) => p.requests > 0 || p.realTotalTokens > 0);
  const hasChartData = points.length > 0 && hasActivity;

  useEffect(() => {
    setHoverIdx(null);
  }, [points, metric]);

  // Measure actual card width so the SVG renders 1:1 edge-to-edge without letterboxing.
  useLayoutEffect(() => {
    if (!hasChartData) return;
    const el = chartBoxRef.current;
    if (!el || typeof el.getBoundingClientRect !== 'function') return;
    const update = (next: number) => {
      const rounded = Math.round(next);
      if (rounded > 0) {
        setMeasuredWidth((prev) => (prev === rounded ? prev : rounded));
      }
    };
    update(el.getBoundingClientRect().width);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) update(entry.contentRect.width);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [hasChartData]);

  const locale = i18n?.resolvedLanguage || i18n?.language || 'zh-CN';
  const tokenTickFormatter = useMemo(
    () => createUsageTrendTokenTickFormatter(locale),
    [locale],
  );

  const { yMin, yMax, ticks } = useMemo(() => {
    if (metric === 'hitRate') {
      const floor = computeHitRateAxisFloor(points.map((p) => p.cacheHitRate));
      const minPct = floor * 100;
      const maxPct = 100;
      const midPct = (minPct + maxPct) / 2;
      return {
        yMin: minPct,
        yMax: maxPct,
        ticks: [minPct, midPct, maxPct],
      };
    }
    const vals = points.map((p) => {
      if (metric === 'requests') return p.requests;
      if (metric === 'cost') return p.costUsd;
      return p.realTotalTokens;
    });
    const maxVal = Math.max(0, ...vals);
    return computeNiceBarScale(maxVal, metric);
  }, [points, metric]);

  const formatYTick = (val: number): string => {
    if (metric === 'hitRate') return `${+val.toFixed(1)}%`;
    if (metric === 'cost') return formatUsdAxisTick(val);
    return tokenTickFormatter.format(val);
  };

  const formattedTicks = ticks.map(formatYTick);
  const widestTickPx = Math.max(12, ...formattedTicks.map(estimateAxisLabelWidth));

  const width = measuredWidth > 0 ? measuredWidth : DEFAULT_CHART_WIDTH;
  const height = CHART_HEIGHT;
  const padLeft = Math.max(24, widestTickPx + 10);
  const padRight = 4;
  const padTop = 8;
  const padBottom = 24;
  const plotW = Math.max(40, width - padLeft - padRight);
  const plotH = height - padTop - padBottom;

  const slotW = plotW / Math.max(1, points.length);
  const barW = Math.max(4, Math.min(36, slotW * 0.72));
  const yToPx = (val: number) => {
    const span = Math.max(1e-9, yMax - yMin);
    const ratio = Math.max(0, Math.min(1, (val - yMin) / span));
    return padTop + plotH - ratio * plotH;
  };

  // Hit-rate polyline segments (break across null gaps) — kept unconditionally
  // before any early return to uphold React's Rules of Hooks.
  const hitRatePaths = useMemo(() => {
    if (metric !== 'hitRate' || points.length === 0) {
      return {
        lines: [] as string[],
        areas: [] as string[],
        dots: [] as Array<{ idx: number; x: number; y: number }>,
      };
    }
    const lines: string[] = [];
    const areas: string[] = [];
    const dots: Array<{ idx: number; x: number; y: number }> = [];
    let current: Array<{ x: number; y: number }> = [];
    const span = Math.max(1e-9, yMax - yMin);
    const projectY = (val: number) => {
      const ratio = Math.max(0, Math.min(1, (val - yMin) / span));
      return padTop + plotH - ratio * plotH;
    };

    const flush = () => {
      if (current.length === 0) return;
      const lineD = current
        .map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`)
        .join(' ');
      lines.push(lineD);
      if (current.length >= 2) {
        const baseY = padTop + plotH;
        const first = current[0];
        const last = current[current.length - 1];
        areas.push(
          `${lineD} L${last.x.toFixed(1)},${baseY.toFixed(1)} L${first.x.toFixed(1)},${baseY.toFixed(1)} Z`,
        );
      }
      current = [];
    };

    points.forEach((p, idx) => {
      if (p.cacheHitRate == null) {
        flush();
        return;
      }
      const x = padLeft + idx * slotW + slotW / 2;
      const y = projectY(p.cacheHitRate * 100);
      current.push({ x, y });
      dots.push({ idx, x, y });
    });
    flush();
    return { lines, areas, dots };
  }, [metric, points, slotW, yMin, yMax, padLeft, padTop, plotH]);

  const xLabels = useMemo(() => {
    if (points.length === 0) return [] as string[];
    const spansMultipleYears =
      !isHourly &&
      points.length >= 2 &&
      points[0].bucketKey.slice(0, 4) !== points[points.length - 1].bucketKey.slice(0, 4);
    const spansMultipleDays =
      isHourly &&
      points.length >= 2 &&
      points[0].bucketKey.slice(0, 10) !== points[points.length - 1].bucketKey.slice(0, 10);

    return points.map((p) => {
      if (isHourly) {
        if (spansMultipleDays && p.label === '00:00' && p.bucketKey.length >= 10) {
          return p.bucketKey.slice(5, 10).replace('-', '/');
        }
        return p.label;
      }
      if (spansMultipleYears && p.bucketKey.length >= 10) {
        return p.bucketKey.slice(2, 10).replace(/-/g, '/');
      }
      return p.label.replace(/-/g, '/');
    });
  }, [points, isHourly]);

  if (!hasChartData) {
    if (loading) {
      return (
        <div className="usage-chart-loading" aria-busy="true">
          <Loader2 size={18} className="usage-spin" />
        </div>
      );
    }
    return (
      <div className="usage-chart-empty">
        {t('usageStats.emptyTrend', '所选时间范围内暂无用量记录')}
      </div>
    );
  }

  const maxXLabelPx = Math.max(24, ...xLabels.map(estimateXAxisLabelWidth));
  const xLabelStride = Math.max(1, Math.ceil((maxXLabelPx + 2) / Math.max(1, slotW)));

  const hovered = hoverIdx != null ? points[hoverIdx] ?? null : null;
  const hoveredCx = hoverIdx != null ? padLeft + hoverIdx * slotW + slotW / 2 : 0;
  const tooltipAlignRight = hoveredCx > width * 0.66;
  const tooltipLeftPct =
    width > 0 ? Math.max(2, Math.min(98, (hoveredCx / width) * 100)) : 50;

  const activeMetricName =
    metric === 'tokens'
      ? 'Tokens'
      : metric === 'cost'
        ? t('usageStats.estimatedCost', '估算花费')
        : metric === 'requests'
          ? t('usageStats.requests', '请求数')
          : t('usageStats.cacheHitRate', '缓存命中率');

  const formatHoveredPrimary = (point: UsageTrendPoint): string => {
    if (metric === 'cost') return formatUsd(point.costUsd);
    if (metric === 'hitRate') {
      return formatCacheHitRate(point.cacheHitRate, point.cacheableInputTokens > 0);
    }
    if (metric === 'requests') return formatExactInt(point.requests);
    return formatExactInt(point.realTotalTokens);
  };

  return (
    <div className="usage-chart-wrap" onMouseLeave={() => setHoverIdx(null)}>
      <div className="usage-chart-box" ref={chartBoxRef}>
        <svg
          width={width}
          height={height}
          viewBox={`0 0 ${width} ${height}`}
          className="usage-trend-svg"
          role="img"
          aria-label={t('usageStats.trendTitle', '用量趋势')}
        >
          <defs>
            <linearGradient id={hitRateGradId} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="var(--usage-chart-bar, #0891b2)" stopOpacity="0.24" />
              <stop offset="100%" stopColor="var(--usage-chart-bar, #0891b2)" stopOpacity="0.02" />
            </linearGradient>
          </defs>

          {/* Horizontal gridlines + auto-sized Y ticks */}
          {ticks.map((tickVal, idx) => {
            const y = yToPx(tickVal);
            return (
              <g key={idx}>
                <line
                  x1={padLeft}
                  x2={width - padRight}
                  y1={y}
                  y2={y}
                  className="usage-chart-gridline"
                />
                <text
                  x={padLeft - 8}
                  y={y + 3.5}
                  textAnchor="end"
                  className="usage-chart-axis-text"
                >
                  {formattedTicks[idx]}
                </text>
              </g>
            );
          })}

          {/* Hover band behind bars/line */}
          {hoverIdx != null && (
            <rect
              x={padLeft + hoverIdx * slotW}
              y={padTop}
              width={slotW}
              height={plotH}
              className="usage-chart-hover-band"
            />
          )}

          {/* Bars or Line/Area */}
          {metric === 'hitRate' ? (
            <g>
              {hitRatePaths.areas.map((d, idx) => (
                <path key={`a-${idx}`} d={d} fill={`url(#${hitRateGradId})`} />
              ))}
              {hitRatePaths.lines.map((d, idx) => (
                <path
                  key={`l-${idx}`}
                  d={d}
                  fill="none"
                  stroke="var(--usage-chart-bar, #0891b2)"
                  strokeWidth={2}
                  strokeLinejoin="round"
                  strokeLinecap="round"
                />
              ))}
              {hitRatePaths.dots.map((dot) => (
                <circle
                  key={`d-${dot.idx}`}
                  cx={dot.x}
                  cy={dot.y}
                  r={hoverIdx === dot.idx ? 4.5 : 2.5}
                  fill="var(--usage-chart-bar, #0891b2)"
                  stroke="var(--usage-surface-elevated, #ffffff)"
                  strokeWidth={1.5}
                />
              ))}
            </g>
          ) : (
            <g>
              {points.map((p, idx) => {
                const cx = padLeft + idx * slotW + slotW / 2;
                const x = cx - barW / 2;
                const val =
                  metric === 'requests'
                    ? p.requests
                    : metric === 'cost'
                      ? p.costUsd
                      : p.realTotalTokens;
                if (val <= 0) return null;
                const baseY = padTop + plotH;
                const yTop = yToPx(val);
                const h = Math.max(2, baseY - yTop);
                const y = Math.min(yTop, baseY - h);
                return (
                  <path
                    key={p.bucketKey}
                    d={buildTopRoundedBarPath(x, y, barW, h, 3)}
                    fill="var(--usage-chart-bar, #0891b2)"
                  />
                );
              })}
            </g>
          )}

          {/* Interactive hit columns + X-axis date labels */}
          {points.map((p, idx) => {
            const x = padLeft + idx * slotW;
            const cx = x + slotW / 2;
            const showTick =
              xLabelStride === 1 || (points.length - 1 - idx) % xLabelStride === 0;
            return (
              <g key={`hit-${p.bucketKey}`}>
                <rect
                  x={x}
                  y={padTop}
                  width={slotW}
                  height={plotH}
                  fill="transparent"
                  onMouseEnter={() => setHoverIdx(idx)}
                />
                {showTick && (
                  <text
                    x={cx}
                    y={height - 6}
                    textAnchor="middle"
                    className="usage-chart-axis-text usage-chart-x-axis-text"
                  >
                    {xLabels[idx]}
                  </text>
                )}
              </g>
            );
          })}
        </svg>

        {hovered && (
          <div
            className={`usage-chart-tooltip-floating${tooltipAlignRight ? ' align-right' : ''}`}
            style={{ left: `${tooltipLeftPct}%` }}
          >
            <div className="usage-chart-tooltip-heading">
              {hovered.bucketKey.replace(/-/g, '/')}
            </div>
            <div className="usage-chart-tooltip-row primary">
              <i className="usage-chart-tooltip-swatch" aria-hidden="true" />
              <span className="usage-chart-tooltip-label">{activeMetricName}</span>
              <strong className="usage-chart-tooltip-val">{formatHoveredPrimary(hovered)}</strong>
            </div>
            <div className="usage-chart-tooltip-meta">
              <span>
                {t('usageStats.cacheHitRate', '缓存命中率')}{' '}
                <b className="usage-text-emerald">
                  {formatCacheHitRate(hovered.cacheHitRate, hovered.cacheableInputTokens > 0)}
                </b>
              </span>
              <span>
                {t('usageStats.requests', '请求数')} <b>{formatExactInt(hovered.requests)}</b>
              </span>
              <span>
                {t('usageStats.estimatedCost', '估算花费')} <b>{formatUsd(hovered.costUsd)}</b>
              </span>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};

interface UsageAnnualHeatmapProps {
  days: UsageHeatmapDay[];
  metric: UsageMetricKey;
  loading?: boolean;
}

interface HeatmapHoverState {
  cell: HeatmapSpanCell;
  x: number;
  y: number;
}

const HEATMAP_LEGEND_LEVELS = [0, 1, 2, 3, 4] as const;

export const UsageAnnualHeatmap: React.FC<UsageAnnualHeatmapProps> = ({
  days,
  metric,
  loading = false,
}) => {
  const { t, i18n } = useTranslation();
  const sectionRef = useRef<HTMLDivElement | null>(null);
  const [hover, setHover] = useState<HeatmapHoverState | null>(null);
  const [showEarlier, setShowEarlier] = useState(false);

  const locale = i18n?.resolvedLanguage || i18n?.language || 'zh-CN';
  const spans = useMemo(() => buildHeatmapSpans(days, metric), [days, metric]);
  const earlierCount = Math.max(0, spans.length - 1);
  const visibleSpans = showEarlier ? spans : spans.slice(0, 1);

  const weekdayLabels = useMemo(
    () =>
      // 2024-01-01 is Monday
      Array.from({ length: 7 }, (_, d) =>
        new Date(2024, 0, 1 + d).toLocaleDateString(locale, { weekday: 'short' }),
      ),
    [locale],
  );

  const formatSpanDate = (date: Date): string =>
    date.toLocaleDateString(locale, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
    });

  const formatTooltipDate = (date: Date): string =>
    date.toLocaleDateString(locale, {
      year: 'numeric',
      month: 'long',
      day: 'numeric',
      weekday: 'short',
    });

  const formatMonthLabel = (month: number): string =>
    new Date(2024, month - 1, 1).toLocaleDateString(locale, { month: 'short' });

  const handleCellEnter = (cell: HeatmapSpanCell, target: HTMLElement) => {
    const section = sectionRef.current;
    if (!section || typeof section.getBoundingClientRect !== 'function') {
      setHover({ cell, x: 0, y: 0 });
      return;
    }
    const box = section.getBoundingClientRect();
    const rect = target.getBoundingClientRect();
    setHover({
      cell,
      x: rect.left + rect.width / 2 - box.left,
      y: rect.top - box.top,
    });
  };

  const sectionWidth = sectionRef.current?.clientWidth ?? 0;
  const tooltipAlignX =
    hover == null
      ? '-50%'
      : hover.x < 110
        ? '-15%'
        : sectionWidth > 0 && hover.x > sectionWidth - 110
          ? '-85%'
          : '-50%';

  return (
    <div
      ref={sectionRef}
      className="usage-cc-heatmap-body"
      onMouseLeave={() => setHover(null)}
    >
      <div className="usage-heatmap-heading">
        <h2 className="usage-heatmap-title">
          {t('usageStats.heatmap.title', '用量热力图')}
        </h2>
        <p className="usage-heatmap-subtitle">
          {t(
            'usageStats.heatmap.subtitle',
            '最近 53 周的每日用量；展开后每 53 周一段往前排，各段颜色深浅可以直接对比',
          )}
        </p>
      </div>

      {loading && days.length === 0 ? (
        <div className="usage-chart-loading usage-heatmap-loading" aria-busy="true">
          <Loader2 size={18} className="usage-spin" />
        </div>
      ) : (
        visibleSpans.map((span, spanIdx) => (
          <div
            key={span.start.toISOString()}
            className={`usage-heatmap-span${spanIdx > 0 ? ' subsequent' : ''}`}
          >
            <div className="usage-heatmap-span-header">
              <h3 className="usage-heatmap-span-range">
                {`${formatSpanDate(span.start)} – ${formatSpanDate(span.end)}`}
              </h3>
              <span className="usage-heatmap-span-summary">
                {t(
                  'usageStats.heatmap.spanSummary',
                  '{{tokens}} Token · {{requests}} 次请求 · {{cost}}',
                  {
                    tokens: formatTokensShort(span.totals.tokens, locale),
                    requests: formatTokensShort(span.totals.requests, locale),
                    cost: formatUsd(span.totals.costUsd),
                  },
                )}
              </span>
            </div>

            <div
              className="usage-heatmap-grid"
              style={{
                gridTemplateColumns: `max-content repeat(${HEATMAP_WEEKS_PER_SPAN}, minmax(0, 1fr))`,
              }}
              role="img"
              aria-label={t('usageStats.heatmap.title', '用量热力图')}
            >
              <span className="usage-heatmap-corner" />
              {span.weeks.map((_, w) => (
                <span key={`m-${w}`} className="usage-heatmap-month">
                  {span.monthLabels[w] != null ? formatMonthLabel(span.monthLabels[w]!) : ''}
                </span>
              ))}

              {weekdayLabels.map((label, d) => (
                <Fragment key={`r-${d}`}>
                  <span className="usage-heatmap-weekday">
                    {d % 2 === 0 ? label : ''}
                  </span>
                  {span.weeks.map((column) => {
                    const cell = column[d];
                    const isHovered = hover?.cell.dateKey === cell.dateKey;
                    return (
                      <div
                        key={cell.dateKey}
                        data-heatmap-date={cell.dateKey}
                        data-level={cell.future ? 'future' : String(cell.level)}
                        className={`usage-heatmap-sq${
                          cell.future ? ' is-future' : ` level-${cell.level}`
                        }${isHovered ? ' hovered' : ''}`}
                        onMouseEnter={
                          cell.future
                            ? undefined
                            : (event) => handleCellEnter(cell, event.currentTarget)
                        }
                        onMouseLeave={() => setHover(null)}
                      />
                    );
                  })}
                </Fragment>
              ))}
            </div>
          </div>
        ))
      )}

      {hover && (
        <div
          role="tooltip"
          className="usage-heatmap-tooltip"
          style={{
            left: `${hover.x}px`,
            top: `${Math.max(8, hover.y - 8)}px`,
            transform: `translate(${tooltipAlignX}, -100%)`,
          }}
        >
          <div className="usage-heatmap-tooltip-heading">
            {formatTooltipDate(hover.cell.date)}
          </div>
          <div className="usage-heatmap-tooltip-grid">
            <span className="usage-heatmap-tooltip-label">Tokens</span>
            <span className="usage-heatmap-tooltip-val">
              {formatTokensShort(hover.cell.tokens, locale)}
            </span>
            <span className="usage-heatmap-tooltip-label">
              {t('usageStats.requests', '请求数')}
            </span>
            <span className="usage-heatmap-tooltip-val">
              {formatTokensShort(hover.cell.requests, locale)}
            </span>
            <span className="usage-heatmap-tooltip-label">
              {t('usageStats.estimatedCost', '估算花费')}
            </span>
            <span className="usage-heatmap-tooltip-val">
              {formatUsd(hover.cell.costUsd)}
            </span>
            {(metric === 'hitRate' || hover.cell.hasCacheable) && (
              <>
                <span className="usage-heatmap-tooltip-label">
                  {t('usageStats.cacheHitRate', '缓存命中率')}
                </span>
                <span className="usage-heatmap-tooltip-val usage-text-emerald">
                  {formatCacheHitRate(hover.cell.cacheHitRate, hover.cell.hasCacheable)}
                </span>
              </>
            )}
          </div>
        </div>
      )}

      <div className="usage-heatmap-footer">
        {!loading && earlierCount > 0 ? (
          <button
            type="button"
            className="usage-heatmap-expand-btn"
            aria-expanded={showEarlier}
            onClick={() => setShowEarlier((open) => !open)}
          >
            <span>
              {showEarlier
                ? t('usageStats.heatmap.showLess', '收起')
                : t('usageStats.heatmap.showMore', '显示更多')}
            </span>
            <ChevronDown size={13} className={showEarlier ? 'rotated' : ''} />
          </button>
        ) : (
          <span />
        )}

        <div className="usage-heatmap-legend">
          <span>{t('usageStats.legendLess', '少')}</span>
          {HEATMAP_LEGEND_LEVELS.map((lvl) => (
            <i key={lvl} className={`usage-heatmap-legend-sq level-${lvl}`} />
          ))}
          <span>{t('usageStats.legendMore', '多')}</span>
        </div>
      </div>
    </div>
  );
};
