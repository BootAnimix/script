import type { PartDeclaration, PlaybackMode, RgbColor } from './types';

/** Part colours follow the logo's gradient, so order reads at a glance. */
const PART_COLORS = ['#ff4d5e', '#d457d0', '#8f7bff', '#8fb9f2', '#5fc9c0', '#e8a04c'];

export const partColor = (index: number): string => PART_COLORS[index % PART_COLORS.length];

export const count = (n: number, noun: string): string =>
  `${n.toLocaleString()} ${noun}${n === 1 ? '' : 's'}`;

/** 1.5 → "1.5 s", 2 → "2 s" */
export const seconds = (value: number): string => `${Number(value.toFixed(2))} s`;

export function bytes(value: number): string {
  if (value < 1024) return `${value} B`;
  const units = ['KB', 'MB', 'GB'];
  let size = value;
  let unit = -1;
  do {
    size /= 1024;
    unit += 1;
  } while (size >= 1024 && unit < units.length - 1);
  return `${size < 10 ? size.toFixed(1) : Math.round(size).toLocaleString()} ${units[unit]}`;
}

export const baseName = (path: string): string => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

export const toHex = ({ r, g, b }: RgbColor): string =>
  `#${[r, g, b].map((c) => c.toString(16).padStart(2, '0')).join('')}`;

export const fromHex = (hex: string): RgbColor => ({
  r: Number.parseInt(hex.slice(1, 3), 16),
  g: Number.parseInt(hex.slice(3, 5), 16),
  b: Number.parseInt(hex.slice(5, 7), 16),
});

type Mode = PlaybackMode['mode'];

export const MODES: { mode: Mode; letter: string; title: string; detail: string }[] = [
  {
    mode: 'play_interruptible',
    letter: 'p',
    title: 'Stop when boot finishes',
    detail: 'Cut short as soon as the phone is ready. Best for intros and loops.',
  },
  {
    mode: 'play_to_completion',
    letter: 'c',
    title: 'Always play to the end',
    detail: 'The phone waits for it. Best for a short outro.',
  },
  {
    mode: 'fade_out',
    letter: 'f',
    title: 'Fade out when boot finishes',
    detail: 'Fades to the background colour. Recent Android versions only.',
  },
];

export const modeLetter = (mode: PlaybackMode): string =>
  MODES.find((m) => m.mode === mode.mode)?.letter ?? '$';

/** "Plays twice, then holds for 0.5 s" */
export function describePart(part: PartDeclaration, fps: number): string {
  if (part.mode.mode === 'system_fallback') return "The device's own animation";
  const plays =
    part.repeat.kind === 'infinite'
      ? 'Loops until boot finishes'
      : part.repeat.count === 1
        ? 'Plays once'
        : `Plays ${part.repeat.count} times`;
  return part.pause_frames > 0 ? `${plays}, holds ${seconds(part.pause_frames / fps)}` : plays;
}

export const isImage = (path: string): boolean => /\.(png|jpe?g)$/i.test(path);

/** Tauri rejects with plain strings; everything else is a bug worth showing as is. */
export const errorText = (err: unknown): string => {
  const text = err instanceof Error ? err.message : String(err);
  return text.charAt(0).toUpperCase() + text.slice(1);
};
