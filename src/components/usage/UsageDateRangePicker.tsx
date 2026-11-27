import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  CalendarDays,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
} from 'lucide-react';
import type { UsageRangePreset } from '../../types/unifiedUsage';

type DraftField = 'start' | 'end';

const PRESETS: UsageRangePreset[] = ['today', '24h', '7d', '14d', '30d', 'all'];
const DAY_SECONDS = 24 * 60 * 60;

export interface UsageDateRangePickerProps {
  preset: UsageRangePreset;
  customStartTs: number | null;
  customEndTs: number | null;
  customLiveEnd: boolean;
  /** Optional earliest recorded usage date (`YYYY-MM-DD`) to clamp the calendar lower bound. */
  earliestDate?: string | null;
  onSelectPreset: (preset: UsageRangePreset) => void;
  onApplyCustomRange: (startTs: number, endTs: number | null, liveEnd: boolean) => void;
}

function startOfDay(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

function isSameDay(a: Date, b: Date): boolean {
  return (
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

function toTs(d: Date): number {
  return Math.floor(d.getTime() / 1000);
}

function fromTs(ts: number): Date {
  return new Date(ts * 1000);
}

function fmtDate(ts: number): string {
  const d = fromTs(ts);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

function fmtShortDate(ts: number): string {
  const d = fromTs(ts);
  return `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')}`;
}

function fmtTime(ts: number): string {
  const d = fromTs(ts);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

function parseDateInput(ts: number, value: string): number | null {
  const match = /^(\d{4,})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) return null;
  const y = Number(match[1]);
  const m = Number(match[2]);
  const d = Number(match[3]);
  if (y < 1000) return null;
  const base = fromTs(ts);
  const date = new Date(y, m - 1, d, base.getHours(), base.getMinutes());
  if (date.getMonth() !== m - 1 || date.getDate() !== d) return null;
  return toTs(date);
}

function parseTimeInput(ts: number, value: string): number {
  const [h, min] = value.split(':').map(Number);
  if (!Number.isFinite(h) || !Number.isFinite(min)) return ts;
  const base = fromTs(ts);
  return toTs(new Date(base.getFullYear(), base.getMonth(), base.getDate(), h, min));
}

function setDateKeepTime(ts: number, day: Date): number {
  const base = fromTs(ts);
  return toTs(
    new Date(
      day.getFullYear(),
      day.getMonth(),
      day.getDate(),
      base.getHours(),
      base.getMinutes(),
    ),
  );
}

function parseLocalDayStart(value: string | null | undefined): number | null {
  const match = value ? /^(\d{4})-(\d{2})-(\d{2})$/.exec(value) : null;
  if (!match) return null;
  return toTs(new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3])));
}

function endOfTodayTs(): number {
  const now = new Date();
  return toTs(new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59));
}

function getCalendarDays(month: Date): Date[] {
  const first = new Date(month.getFullYear(), month.getMonth(), 1);
  const gridStart = new Date(first);
  gridStart.setDate(first.getDate() - first.getDay());
  return Array.from({ length: 42 }, (_, i) => {
    const d = new Date(gridStart);
    d.setDate(gridStart.getDate() + i);
    return d;
  });
}

function resolveCalendarRange(
  preset: UsageRangePreset,
  customStartTs: number | null,
  customEndTs: number | null,
  customLiveEnd: boolean,
  nowMs: number = Date.now(),
): { startDate: number; endDate: number } {
  const endDate = Math.floor(nowMs / 1000);
  const now = new Date(nowMs);

  switch (preset) {
    case 'today':
      return {
        startDate: toTs(new Date(now.getFullYear(), now.getMonth(), now.getDate())),
        endDate,
      };
    case '24h':
      return {
        startDate: endDate - DAY_SECONDS,
        endDate,
      };
    case '7d':
    case '14d':
    case '30d': {
      const days = preset === '7d' ? 7 : preset === '14d' ? 14 : 30;
      const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() - (days - 1));
      return { startDate: toTs(start), endDate };
    }
    case 'custom': {
      const startDate = customStartTs ?? endDate - 6 * DAY_SECONDS;
      const resolvedEnd = customLiveEnd ? endDate : (customEndTs ?? endDate);
      return { startDate, endDate: resolvedEnd };
    }
    case 'all':
    default: {
      const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 29);
      return { startDate: toTs(start), endDate };
    }
  }
}

export const UsageDateRangePicker: React.FC<UsageDateRangePickerProps> = ({
  preset,
  customStartTs,
  customEndTs,
  customLiveEnd,
  earliestDate,
  onSelectPreset,
  onApplyCustomRange,
}) => {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const anchorRef = useRef<HTMLDivElement | null>(null);
  const [activeField, setActiveField] = useState<DraftField>('start');

  const initialRange = useMemo(
    () => resolveCalendarRange(preset, customStartTs, customEndTs, customLiveEnd),
    [preset, customStartTs, customEndTs, customLiveEnd],
  );
  const [draftStart, setDraftStart] = useState(initialRange.startDate);
  const [draftEnd, setDraftEnd] = useState(initialRange.endDate);
  const [draftLiveEnd, setDraftLiveEnd] = useState(
    preset === 'custom' ? customLiveEnd : false,
  );
  const [displayMonth, setDisplayMonth] = useState(() => {
    const start = fromTs(initialRange.startDate);
    return new Date(start.getFullYear(), start.getMonth(), 1);
  });
  const [error, setError] = useState<string | null>(null);
  const [dateText, setDateText] = useState<Record<DraftField, string | null>>({
    start: null,
    end: null,
  });

  const locale = i18n?.resolvedLanguage || i18n?.language || 'zh-CN';
  const minTs = useMemo(() => parseLocalDayStart(earliestDate), [earliestDate]);
  const maxTs = endOfTodayTs();
  const clampTs = (ts: number) =>
    Math.min(Math.max(ts, minTs ?? Number.NEGATIVE_INFINITY), maxTs);

  // Close popover on outside pointer down or Escape
  useEffect(() => {
    if (typeof document === 'undefined' || !open) return;
    const handlePointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (target && anchorRef.current?.contains(target)) return;
      setOpen(false);
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setOpen(false);
      }
    };
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [open]);

  // Reset draft whenever popover opens
  useEffect(() => {
    if (!open) return;
    const resolved = resolveCalendarRange(preset, customStartTs, customEndTs, customLiveEnd);
    setDraftStart(resolved.startDate);
    setDraftEnd(resolved.endDate);
    setDraftLiveEnd(preset === 'custom' ? customLiveEnd : false);
    const start = fromTs(resolved.startDate);
    setDisplayMonth(new Date(start.getFullYear(), start.getMonth(), 1));
    setActiveField('start');
    setError(null);
    setDateText({ start: null, end: null });
  }, [open, preset, customStartTs, customEndTs, customLiveEnd]);

  // Keep end timestamp ticking when liveEnd is checked while open
  useEffect(() => {
    if (!open || !draftLiveEnd) return;
    const tick = () => setDraftEnd(Math.floor(Date.now() / 1000));
    tick();
    if (typeof setInterval !== 'function') return;
    const timer = setInterval(tick, 1000);
    return () => clearInterval(timer);
  }, [open, draftLiveEnd]);

  const presetLabel = (p: UsageRangePreset): string => {
    switch (p) {
      case 'today':
        return t('usageStats.range.today', '当天');
      case '24h':
        return t('usageStats.range.24h', '近 24 小时');
      case '7d':
        return t('usageStats.range.7d', '近 7 天');
      case '14d':
        return t('usageStats.range.14d', '近 14 天');
      case '30d':
        return t('usageStats.range.30d', '近 30 天');
      case 'all':
        return t('usageStats.range.all', '全部');
      case 'custom':
        return t('usageStats.range.custom', '自定义');
    }
  };

  const triggerLabel = useMemo(() => {
    if (preset !== 'custom') return presetLabel(preset);
    if (customStartTs == null) return presetLabel('custom');
    const startDateStr = fmtShortDate(customStartTs);
    const startTimeStr = fmtTime(customStartTs);
    const includeTime =
      startTimeStr !== '00:00' ||
      customLiveEnd ||
      (customEndTs != null && fmtTime(customEndTs) !== '23:59');
    const startPart = includeTime ? `${startDateStr} ${startTimeStr}` : startDateStr;
    if (customLiveEnd) {
      return `${startPart} → ${t('usageStats.datePicker.now', '现在')}`;
    }
    if (customEndTs != null) {
      const endDateStr = fmtShortDate(customEndTs);
      const endTimeStr = fmtTime(customEndTs);
      const endPart = includeTime ? `${endDateStr} ${endTimeStr}` : endDateStr;
      return `${startPart} - ${endPart}`;
    }
    return startPart;
  }, [preset, customStartTs, customEndTs, customLiveEnd, t]);

  const calendarDays = useMemo(() => getCalendarDays(displayMonth), [displayMonth]);

  const weekdayLabels = useMemo(
    () =>
      Array.from({ length: 7 }, (_, i) =>
        new Intl.DateTimeFormat(locale, { weekday: 'narrow' }).format(new Date(2024, 0, 7 + i)),
      ),
    [locale],
  );

  const startDay = fromTs(draftStart);
  const endDay = fromTs(draftEnd);
  const today = new Date();

  const handleDatePick = (day: Date) => {
    setError(null);
    setDateText({ start: null, end: null });

    if (draftLiveEnd) {
      const nextTs = clampTs(setDateKeepTime(draftStart, day));
      setDraftStart(nextTs);
      if (
        day.getMonth() !== displayMonth.getMonth() ||
        day.getFullYear() !== displayMonth.getFullYear()
      ) {
        setDisplayMonth(new Date(day.getFullYear(), day.getMonth(), 1));
      }
      return;
    }

    const nextTs = clampTs(
      setDateKeepTime(activeField === 'start' ? draftStart : draftEnd, day),
    );

    if (activeField === 'start') {
      setDraftStart(nextTs);
      if (nextTs > draftEnd) {
        setDraftEnd(nextTs);
      }
      setActiveField('end');
    } else if (nextTs < draftStart) {
      setDraftStart(nextTs);
      setActiveField('end');
    } else {
      setDraftEnd(nextTs);
    }

    if (
      day.getMonth() !== displayMonth.getMonth() ||
      day.getFullYear() !== displayMonth.getFullYear()
    ) {
      setDisplayMonth(new Date(day.getFullYear(), day.getMonth(), 1));
    }
  };

  const handleApply = () => {
    setError(null);
    const start = clampTs(draftStart);
    const end = draftLiveEnd ? Math.floor(Date.now() / 1000) : clampTs(draftEnd);
    if (start > end) {
      setError(t('usageStats.datePicker.invalidOrder', '开始时间不能晚于结束时间'));
      return;
    }
    onApplyCustomRange(start, draftLiveEnd ? null : end, draftLiveEnd);
    setOpen(false);
  };

  const goToToday = () => {
    setDisplayMonth(new Date(today.getFullYear(), today.getMonth(), 1));
  };

  const renderField = (field: DraftField) => {
    const isActive = activeField === field;
    const isEndLive = field === 'end' && draftLiveEnd;
    const ts = field === 'start' ? draftStart : draftEnd;
    const setTs = field === 'start' ? setDraftStart : setDraftEnd;
    const label =
      field === 'start'
        ? t('usageStats.datePicker.startTime', '开始时间')
        : t('usageStats.datePicker.endTime', '结束时间');

    return (
      <div
        className={`usage-range-field-card${isEndLive ? ' disabled' : isActive ? ' active' : ''}`}
        onClick={() => {
          if (!isEndLive) {
            setActiveField(field);
          }
        }}
      >
        <div className="usage-range-field-label">{label}</div>
        <div className="usage-range-field-inputs">
          <input
            type="date"
            aria-label={label}
            className="usage-range-date-input"
            value={dateText[field] ?? fmtDate(ts)}
            min={minTs != null ? fmtDate(minTs) : undefined}
            max={fmtDate(maxTs)}
            readOnly={isEndLive}
            onChange={(e) => {
              if (isEndLive) return;
              const raw = e.target.value;
              const next = parseDateInput(ts, raw);
              setDateText((prev) => ({
                ...prev,
                [field]: next == null ? raw : null,
              }));
              if (next == null) return;
              setTs(next);
              const d = fromTs(next);
              setDisplayMonth(new Date(d.getFullYear(), d.getMonth(), 1));
              setError(null);
            }}
            onFocus={() => {
              if (!isEndLive) setActiveField(field);
            }}
            onBlur={() => setDateText((prev) => ({ ...prev, [field]: null }))}
          />
          <input
            type="time"
            step={60}
            aria-label={`${label} HH:mm`}
            className="usage-range-time-input"
            value={fmtTime(ts)}
            readOnly={isEndLive}
            onChange={(e) => {
              if (isEndLive) return;
              setTs(parseTimeInput(ts, e.target.value));
              setError(null);
            }}
            onFocus={() => {
              if (!isEndLive) setActiveField(field);
            }}
          />
        </div>
      </div>
    );
  };

  const prevMonthLabel = t('usageStats.datePicker.prevMonth', '上个月');
  const nextMonthLabel = t('usageStats.datePicker.nextMonth', '下个月');

  return (
    <div className="usage-cc-popover-anchor" ref={anchorRef}>
      <button
        type="button"
        data-date-range-trigger="true"
        className={`usage-cc-trigger usage-range-trigger${open ? ' open' : ''}`}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={triggerLabel}
        onClick={() => setOpen((cur) => !cur)}
      >
        <CalendarDays size={16} className="usage-cc-trigger-icon" />
        <span className="usage-range-trigger-label">{triggerLabel}</span>
        <ChevronDown size={14} className="usage-cc-trigger-chevron" />
      </button>

      {open && (
        <div className="usage-cc-popover usage-range-popover" role="dialog">
          {/* Top Preset Shortcuts */}
          <div className="usage-range-presets">
            {PRESETS.map((p) => (
              <button
                key={p}
                type="button"
                data-preset={p}
                aria-pressed={preset === p}
                className={`usage-range-preset-btn${preset === p ? ' active' : ''}`}
                onClick={() => {
                  onSelectPreset(p);
                  setOpen(false);
                }}
              >
                {presetLabel(p)}
              </button>
            ))}
          </div>

          <div className="usage-range-layout">
            {/* Left: Start/End Cards + Live Checkbox + Actions */}
            <div className="usage-range-fields">
              <p className="usage-range-hint">
                {t('usageStats.datePicker.hint', '支持日期与时间')}
              </p>

              {renderField('start')}
              {renderField('end')}

              <label className="usage-range-live-check">
                <input
                  type="checkbox"
                  checked={draftLiveEnd}
                  onChange={(e) => {
                    const live = e.target.checked;
                    setDraftLiveEnd(live);
                    if (live) {
                      setDraftEnd(Math.floor(Date.now() / 1000));
                      setActiveField('start');
                    }
                  }}
                />
                <span>{t('usageStats.datePicker.liveEndTime', '结束时间跟随当前时刻')}</span>
              </label>

              {error && <p className="usage-range-error">{error}</p>}

              <div className="usage-range-actions">
                <button
                  type="button"
                  className="usage-range-btn-cancel"
                  onClick={() => setOpen(false)}
                >
                  {t('common.cancel', '取消')}
                </button>
                <button
                  type="button"
                  className="usage-range-btn-confirm"
                  onClick={handleApply}
                >
                  {t('common.confirm', '确认')}
                </button>
              </div>
            </div>

            {/* Right: Monthly Calendar Grid */}
            <div className="usage-range-calendar">
              <div className="usage-range-cal-header">
                <button
                  type="button"
                  className="usage-range-cal-nav"
                  aria-label={prevMonthLabel}
                  title={prevMonthLabel}
                  onClick={() =>
                    setDisplayMonth(
                      new Date(displayMonth.getFullYear(), displayMonth.getMonth() - 1, 1),
                    )
                  }
                >
                  <ChevronLeft size={14} />
                </button>
                <button
                  type="button"
                  className="usage-range-cal-month"
                  title={t('usageStats.range.today', '今日')}
                  onClick={goToToday}
                >
                  {displayMonth.toLocaleDateString(locale, {
                    year: 'numeric',
                    month: 'long',
                  })}
                </button>
                <button
                  type="button"
                  className="usage-range-cal-nav"
                  aria-label={nextMonthLabel}
                  title={nextMonthLabel}
                  onClick={() =>
                    setDisplayMonth(
                      new Date(displayMonth.getFullYear(), displayMonth.getMonth() + 1, 1),
                    )
                  }
                >
                  <ChevronRight size={14} />
                </button>
              </div>

              <div className="usage-range-cal-weekdays">
                {weekdayLabels.map((label, idx) => (
                  <div key={idx} className="usage-range-cal-weekday">
                    {label}
                  </div>
                ))}
              </div>

              <div className="usage-range-cal-grid">
                {calendarDays.map((day) => {
                  const isCurrentMonth = day.getMonth() === displayMonth.getMonth();
                  const isToday = isSameDay(day, today);
                  const isStart = isSameDay(day, startDay);
                  const isEnd = isSameDay(day, endDay);
                  const dayStart = startOfDay(day);
                  const inRange =
                    dayStart >= startOfDay(startDay) && dayStart <= startOfDay(endDay);
                  const isEndpoint = isStart || isEnd;
                  const isOutOfBounds =
                    (minTs != null && dayStart < startOfDay(fromTs(minTs))) ||
                    dayStart > fromTs(maxTs);
                  const cls = [
                    'usage-range-cal-day',
                    !isCurrentMonth ? 'outside' : '',
                    isOutOfBounds ? 'disabled' : '',
                    inRange && !isEndpoint ? 'in-range' : '',
                    isEndpoint ? 'endpoint' : '',
                    isToday && !isEndpoint ? 'today' : '',
                  ]
                    .filter(Boolean)
                    .join(' ');

                  return (
                    <button
                      key={day.toISOString()}
                      type="button"
                      aria-label={day.toLocaleDateString(locale)}
                      aria-current={isToday ? 'date' : undefined}
                      aria-pressed={isEndpoint}
                      disabled={isOutOfBounds}
                      className={cls}
                      onClick={() => handleDatePick(day)}
                    >
                      {day.getDate()}
                    </button>
                  );
                })}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
