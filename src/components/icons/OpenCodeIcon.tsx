import type { CSSProperties } from 'react';

interface OpenCodeIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function OpenCodeIcon({ size = 20, className = 'nav-item-icon', style }: OpenCodeIconProps) {
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 240 300"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      style={{
        width: size,
        height: size,
        display: 'inline-block',
        flexShrink: 0,
        ...style,
      }}
    >
      <path d="M180 240H60V120H180V240Z" fill="currentColor" fillOpacity={0.35} />
      <path d="M180 60H60V240H180V60ZM240 300H0V0H240V300Z" fill="currentColor" />
    </svg>
  );
}
