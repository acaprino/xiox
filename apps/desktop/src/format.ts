// Number formatting for the page. Same thresholds as `xiox_model::fmt_size` / `fmt_duration`,
// with an English decimal point.

export function formatBytes(n: number): string {
  if (n >= 2 ** 30) return `${(n / 2 ** 30).toFixed(2)} GB`;
  if (n >= 2 ** 20) return `${(n / 2 ** 20).toFixed(1)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${n} B`;
}

/** A figure and its unit as one word («32.76 GB»): where the room runs out it is not broken onto two lines. */
export function oneWord(text: string): string {
  return text.replaceAll(' ', '\u00a0');
}

const DATE = /^\d{4}-\d{2}-\d{2}(?: \d{2}:\d{2})?$/;

/**
 * A date of a cell («2026-09-14», «2026-11-29 09:05») on one line: a browser may break after a hyphen, and a word joiner after
 * each one stops it. Any other text is left as it is, free to wrap.
 */
export function oneDate(text: string): string {
  return DATE.test(text) ? oneWord(text.replaceAll('-', '-\u2060')) : text;
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  const s = Math.floor(ms / 1000);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, '0')} s`;
  return `${Math.floor(s / 3600)} h ${String(Math.floor((s % 3600) / 60)).padStart(2, '0')} min`;
}

export function ramText(bytes: number): string {
  return `RAM ${Math.round(bytes / 2 ** 30)} GB`;
}

/** A moment as this PC writes it: `2026-11-29 09:05`. */
export function formatWhen(ms: number): string {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}`;
}

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const alertRelativeTime = new Intl.RelativeTimeFormat('en-US', { numeric: 'always' });

/** Lead with the age of an alert from the past week, followed by its exact local time. */
export function formatAlertWhen(ms: number, now: number): string {
  const date = formatWhen(ms);
  const elapsed = now - ms;
  if (elapsed < 0 || elapsed >= 7 * DAY_MS) return date;
  if (elapsed < MINUTE_MS) return `Just now (${date})`;
  if (elapsed < HOUR_MS) return `${alertRelativeTime.format(-Math.floor(elapsed / MINUTE_MS), 'minute')} (${date})`;
  if (elapsed < DAY_MS) return `${alertRelativeTime.format(-Math.floor(elapsed / HOUR_MS), 'hour')} (${date})`;
  return `${alertRelativeTime.format(-Math.floor(elapsed / DAY_MS), 'day')} (${date})`;
}
