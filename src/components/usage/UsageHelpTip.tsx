import React, { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { HelpCircle } from 'lucide-react';

const OPEN_DELAY_MS = 220;
const CLOSE_DELAY_MS = 180;
const CARD_MAX_WIDTH = 310;
const VIEWPORT_PADDING = 10;

export interface UsageHelpTipProps {
  title: string;
  body: string;
  align?: 'start' | 'end';
}

function isKeyboardFocus(el: HTMLElement): boolean {
  try {
    return el.matches(':focus-visible');
  } catch {
    return true;
  }
}

export const UsageHelpTip: React.FC<UsageHelpTipProps> = ({
  title,
  body,
  align = 'end',
}) => {
  const cardId = useId();
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const timerRef = useRef<number | undefined>(undefined);

  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number; placement: 'bottom' | 'top' } | null>(
    null,
  );

  const open = hovered || pinned;

  const clearTimer = useCallback(() => {
    if (timerRef.current !== undefined && typeof window !== 'undefined') {
      window.clearTimeout(timerRef.current);
      timerRef.current = undefined;
    }
  }, []);

  useEffect(() => clearTimer, [clearTimer]);

  const schedule = useCallback(
    (next: boolean, delayMs: number) => {
      clearTimer();
      if (typeof window === 'undefined') {
        setHovered(next);
        return;
      }
      timerRef.current = window.setTimeout(() => setHovered(next), delayMs);
    },
    [clearTimer],
  );

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger || typeof window === 'undefined') return;
    const rect = trigger.getBoundingClientRect();
    const cardWidth = cardRef.current?.offsetWidth || Math.min(CARD_MAX_WIDTH, window.innerWidth - VIEWPORT_PADDING * 2);
    const cardHeight = cardRef.current?.offsetHeight || 140;

    let left = align === 'end' ? rect.right - cardWidth + 8 : rect.left - 8;
    left = Math.max(
      VIEWPORT_PADDING,
      Math.min(left, window.innerWidth - cardWidth - VIEWPORT_PADDING),
    );

    const spaceBelow = window.innerHeight - rect.bottom - VIEWPORT_PADDING;
    const spaceAbove = rect.top - VIEWPORT_PADDING;
    const showAbove = spaceBelow < cardHeight + 8 && spaceAbove > spaceBelow;
    const top = showAbove
      ? Math.max(VIEWPORT_PADDING, rect.top - cardHeight - 8)
      : rect.bottom + 8;

    setCoords({ top, left, placement: showAbove ? 'top' : 'bottom' });
  }, [align]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open || typeof document === 'undefined' || typeof window === 'undefined') return;
    const handlePointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (triggerRef.current?.contains(target)) return;
      if (cardRef.current?.contains(target)) return;
      clearTimer();
      setPinned(false);
      setHovered(false);
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        clearTimer();
        setPinned(false);
        setHovered(false);
      }
    };
    const handleRelayout = () => updatePosition();
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    window.addEventListener('resize', handleRelayout);
    window.addEventListener('scroll', handleRelayout, true);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('resize', handleRelayout);
      window.removeEventListener('scroll', handleRelayout, true);
    };
  }, [open, clearTimer, updatePosition]);

  const cardNode = open ? (
    <div
      ref={cardRef}
      id={cardId}
      role="tooltip"
      className="usage-help-card"
      data-placement={coords?.placement ?? 'bottom'}
      style={
        coords
          ? { top: `${coords.top}px`, left: `${coords.left}px` }
          : { visibility: 'hidden', top: 0, left: 0 }
      }
      onPointerEnter={() => {
        if (!pinned) clearTimer();
      }}
      onPointerLeave={() => {
        if (!pinned) schedule(false, CLOSE_DELAY_MS);
      }}
    >
      <div className="usage-help-card-title">{title}</div>
      <div className="usage-help-card-body">{body}</div>
    </div>
  ) : null;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`usage-th-help-btn${open ? ' open' : ''}`}
        aria-label={title}
        aria-expanded={open}
        aria-describedby={open ? cardId : undefined}
        onPointerEnter={() => {
          if (!pinned) schedule(true, OPEN_DELAY_MS);
        }}
        onPointerLeave={() => {
          if (!pinned) schedule(false, CLOSE_DELAY_MS);
        }}
        onFocus={(event) => {
          if (!isKeyboardFocus(event.currentTarget)) return;
          clearTimer();
          setHovered(true);
        }}
        onBlur={() => {
          if (!pinned) {
            clearTimer();
            setHovered(false);
          }
        }}
        onClick={(event) => {
          event.stopPropagation();
          clearTimer();
          setPinned((prev) => {
            const next = !prev;
            setHovered(next);
            return next;
          });
        }}
      >
        <HelpCircle size={12.5} strokeWidth={1.75} />
      </button>
      {cardNode && typeof document !== 'undefined' && document.body
        ? createPortal(cardNode, document.body)
        : cardNode}
    </>
  );
};
