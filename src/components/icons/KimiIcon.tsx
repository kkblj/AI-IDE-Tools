import type { CSSProperties } from 'react';
import kimiIcon from '../../assets/icons/kimi.svg';

interface KimiIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function KimiIcon({ size = 20, className = 'nav-item-icon', style }: KimiIconProps) {
  return (
    <img
      src={kimiIcon}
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
