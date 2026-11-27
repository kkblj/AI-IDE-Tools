export interface AnimatableCellLike {
  animate?: (
    keyframes: Keyframe[] | PropertyIndexedKeyframes | null,
    options?: number | KeyframeAnimationOptions,
  ) => unknown;
}

export interface AnimatableRowLike {
  cells: ArrayLike<AnimatableCellLike>;
  animate?: (
    keyframes: Keyframe[] | PropertyIndexedKeyframes | null,
    options?: number | KeyframeAnimationOptions,
  ) => unknown;
}

export interface AnimatableTbodyLike {
  rows: ArrayLike<AnimatableRowLike>;
  animate?: unknown;
}

export interface AnimateLogTableDiffOptions {
  tbody: AnimatableTbodyLike | null;
  prevIds: readonly string[];
  nextIds: readonly string[];
  highlightColor?: string;
  reduceMotion?: boolean;
  getBoxShadow?: (cell: AnimatableCellLike) => string;
}

/**
 * Animates real-time incoming request logs on page 1:
 * - Newly arrived rows fade in with an inset warm highlight shadow on every cell
 *   (`inset 0 0 0 100vmax <highlight>`) that smoothly fades back to transparent.
 * - Existing rows pushed downward glide cleanly from their prior slot (FLIP).
 *
 * Returns the number of newly arrived rows animated.
 */
export function animateLogTableDiff({
  tbody,
  prevIds,
  nextIds,
  highlightColor = '#fff1e6',
  reduceMotion = false,
  getBoxShadow,
}: AnimateLogTableDiffOptions): number {
  if (!tbody || typeof tbody.animate !== 'function') return 0;

  const before = new Map(prevIds.map((id, index) => [id, index]));
  const highlight = highlightColor.trim() || '#fff1e6';
  let newCount = 0;

  nextIds.forEach((id, index) => {
    const row = tbody.rows[index];
    if (!row) return;
    const from = before.get(id);

    if (from === undefined) {
      newCount += 1;
      for (const cell of Array.from(row.cells)) {
        if (typeof cell.animate !== 'function') continue;
        const own = getBoxShadow ? getBoxShadow(cell) : '';
        const keep = own && own !== 'none' ? `, ${own}` : '';
        cell.animate(
          [
            { boxShadow: `inset 0 0 0 100vmax ${highlight}${keep}` },
            { boxShadow: `inset 0 0 0 100vmax transparent${keep}` },
          ],
          {
            duration: 1800,
            delay: 350,
            easing: 'ease-in',
            fill: 'backwards',
          },
        );
      }
      if (!reduceMotion && typeof row.animate === 'function') {
        row.animate([{ opacity: 0 }, { opacity: 1 }], {
          duration: 240,
          delay: 160,
          easing: 'ease-out',
          fill: 'backwards',
        });
      }
    } else if (from !== index && !reduceMotion && typeof row.animate === 'function') {
      row.animate(
        [
          { transform: `translateY(${(from - index) * 100}%)` },
          { transform: 'none' },
        ],
        {
          duration: 320,
          easing: 'cubic-bezier(0.2, 0, 0, 1)',
        },
      );
    }
  });

  return newCount;
}
