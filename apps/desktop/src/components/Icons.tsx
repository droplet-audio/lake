// Small inline icons, 14 px, currentColor. No icon font, no runtime dependency.

interface IconProps {
  className?: string;
}

const base = (className?: string) => ({
  className: className ?? "icon",
  viewBox: "0 0 16 16",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.5,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
  focusable: false,
});

export function SearchIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <circle cx="7" cy="7" r="4.5" />
      <path d="M10.5 10.5 14 14" />
    </svg>
  );
}

export function CloseIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M4 4l8 8M12 4l-8 8" />
    </svg>
  );
}

export function WarningIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M8 2.5 14 13H2L8 2.5Z" />
      <path d="M8 6.5v3M8 11.6v.2" />
    </svg>
  );
}

export function PlayIcon({ className }: IconProps) {
  return (
    <svg {...base(className)} fill="currentColor" stroke="none">
      <path d="M4.5 3.2v9.6c0 .5.5.8.9.5l7.2-4.8a.6.6 0 0 0 0-1L5.4 2.7a.6.6 0 0 0-.9.5Z" />
    </svg>
  );
}

export function PauseIcon({ className }: IconProps) {
  return (
    <svg {...base(className)} fill="currentColor" stroke="none">
      <rect x="3.5" y="3" width="3.2" height="10" rx="0.8" />
      <rect x="9.3" y="3" width="3.2" height="10" rx="0.8" />
    </svg>
  );
}

export function WaveIcon({ className }: IconProps) {
  return (
    <svg {...base(className)} viewBox="0 0 56 56" strokeWidth={2}>
      <path d="M6 28v0M14 20v16M22 12v32M30 18v20M38 8v40M46 22v12M54 28v0" />
    </svg>
  );
}

export function DotIcon({ className }: IconProps) {
  return (
    <svg {...base(className)} fill="currentColor" stroke="none">
      <circle cx="8" cy="8" r="3" />
    </svg>
  );
}

export function MicIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <rect x="5.75" y="1.75" width="4.5" height="8" rx="2.25" />
      <path d="M3.5 7.5a4.5 4.5 0 0 0 9 0M8 12v2.3M5.8 14.3h4.4" />
    </svg>
  );
}

export function StopIcon({ className }: IconProps) {
  return (
    <svg {...base(className)} fill="currentColor" stroke="none">
      <rect x="3.5" y="3.5" width="9" height="9" rx="1.5" />
    </svg>
  );
}

export function GearIcon({ className }: IconProps) {
  return (
    <svg {...base(className)} fill="currentColor" stroke="none" fillRule="evenodd">
      <path d="M13.52 7.04 L15.37 7.36 L15.37 8.64 L13.52 8.96 L12.58 11.22 L13.66 12.76 L12.76 13.66 L11.22 12.58 L8.96 13.52 L8.64 15.37 L7.36 15.37 L7.04 13.52 L4.78 12.58 L3.24 13.66 L2.34 12.76 L3.42 11.22 L2.48 8.96 L0.63 8.64 L0.63 7.36 L2.48 7.04 L3.42 4.78 L2.34 3.24 L3.24 2.34 L4.78 3.42 L7.04 2.48 L7.36 0.63 L8.64 0.63 L8.96 2.48 L11.22 3.42 L12.76 2.34 L13.66 3.24 L12.58 4.78 Z M8 5.6a2.4 2.4 0 1 0 0 4.8a2.4 2.4 0 1 0 0-4.8Z" />
    </svg>
  );
}

export function ImportIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M8 2v8M4.8 6.8 8 10l3.2-3.2M2.5 11.5v1.5a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1v-1.5" />
    </svg>
  );
}
