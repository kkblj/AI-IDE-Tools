import type { CSSProperties } from 'react';
import piIcon from '../../assets/icons/pi.svg';

interface PiIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function PiIcon({ size = 20, className = 'nav-item-icon', style }: PiIconProps) {
  return (
    <img
      src={piIcon}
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
