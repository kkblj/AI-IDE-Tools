import type { CSSProperties } from 'react';
import geminiIcon from '../../assets/icons/gemini.svg';

interface GeminiIconProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
}

export function GeminiIcon({ size = 20, className = 'nav-item-icon', style }: GeminiIconProps) {
  return (
    <img
      src={geminiIcon}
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
