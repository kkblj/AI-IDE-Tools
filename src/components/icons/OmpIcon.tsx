import type { CSSProperties } from 'react';
import ompIcon from '../../assets/icons/omp.svg';

interface OmpIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function OmpIcon({ size = 20, className = 'nav-item-icon', style }: OmpIconProps) {
  return (
    <img
      src={ompIcon}
      alt=""
      aria-hidden="true"
      draggable={false}
      className={className}
      width={size}
      height={size}
      style={{
        width: size,
        height: size,
        display: 'inline-block',
        objectFit: 'contain',
        flexShrink: 0,
        ...style,
      }}
    />
  );
}
