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

/** Points right; turned around by CSS where it means "close". */
export function ChevronIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M6 3.5 10.5 8 6 12.5" />
    </svg>
  );
}

export function PlusIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M8 3.5v9M3.5 8h9" />
    </svg>
  );
}

export function TrashIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M2.5 4.5h11M6.5 4.5V3h3v1.5M4 4.5l.6 8.5h6.8l.6-8.5M6.6 7v3.5M9.4 7v3.5" />
    </svg>
  );
}

export function CheckIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M3.5 8.5 6.5 11.5 12.5 4.5" />
    </svg>
  );
}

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

export function ClockIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 5v3.2l2 1.3" />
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

export function TodayIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" />
      <rect x="9" y="2.5" width="4.5" height="4.5" rx="1" />
      <rect x="2.5" y="9" width="4.5" height="4.5" rx="1" />
      <rect x="9" y="9" width="4.5" height="4.5" rx="1" />
    </svg>
  );
}

export function TimelineIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M6 4h7.5M6 8h7.5M6 12h7.5M2.6 4h.2M2.6 8h.2M2.6 12h.2" />
    </svg>
  );
}

export function RulesIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M9 1.8 3.6 9h4l-.6 5.2L12.4 7h-4L9 1.8Z" />
    </svg>
  );
}

export function DropletIcon({ className }: IconProps) {
  return (
    <svg {...base(className)}>
      <path d="M8 2.2c2.2 2.7 3.8 4.7 3.8 6.8a3.8 3.8 0 0 1-7.6 0c0-2.1 1.6-4.1 3.8-6.8Z" />
    </svg>
  );
}

/** Lake's mark: the moon over its reflection, from the app icon. */
export function LakeMark({ className }: IconProps) {
  return (
    <svg className={className ?? "mark"} viewBox="0 0 24 24" fill="none" aria-hidden="true" focusable="false">
      <circle cx="12" cy="8" r="5" fill="currentColor" />
      <path d="M7 16.5h10M9 19.5h6M10.5 22.5h3" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" opacity="0.55" />
    </svg>
  );
}
