import type { CSSProperties } from 'react';
import openclawIcon from '../../assets/icons/openclaw.svg';

interface OpenClawIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function OpenClawIcon({ size = 20, className = 'nav-item-icon', style }: OpenClawIconProps) {
  return (
    <img
      src={openclawIcon}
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
