import type { CSSProperties } from 'react';
import hermesIcon from '../../assets/icons/hermes.png';

interface HermesIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function HermesIcon({ size = 20, className = 'nav-item-icon', style }: HermesIconProps) {
  return (
    <img
      src={hermesIcon}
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
