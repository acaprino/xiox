// What the charts draw, from the views alone: the parts of a list's map (Sigrid's `Treemap`) and the slices of a report's
// ring (`PieChart`). Pure functions with no screen in them, so that tests/maps.test.ts can state them; the screens give
// what they return to Sigrid's charts, which choose every colour but the tint named here for a level.

import type { LevelView, RowView, SectionView } from './types.ts';

/** The tints a level takes, of Sigrid's eighteen: the tones of the level's badge in the list. */
export type LevelHue = 'green' | 'blue' | 'amber' | 'red' | 'slate';

/** One part of a map: a row with a size. `group` is its category, `kind` its level (the parts of one level share a tint). */
export interface MapPart {
  id: string;
  label: string;
  value: number;
  detail?: string;
  group?: string;
  kind?: string;
  hue?: LevelHue;
}

const LEVELS: Record<LevelView, { kind: string; hue: LevelHue }> = {
  recommended: { kind: 'Recommended', hue: 'green' },
  optional: { kind: 'Optional', hue: 'blue' },
  caution: { kind: 'Caution', hue: 'amber' },
  danger: { kind: 'Danger', hue: 'red' },
};

/** A row with a size and no level in a list that has levels: it is shown to be looked at, not to be removed. */
const UNLEVELED = { kind: 'Review only', hue: 'slate' } as const;

/** A map of one part says nothing a row does not. */
const FEWEST_PARTS = 2;

const sized = (row: RowView): boolean => row.kind === 'item' && !row.storagePage && row.bytes !== null && row.bytes > 0;

/**
 * The parts of the map of a list: its items that have a size, each under its category where the list has categories and
 * in the tint of its level where its items have one. What hangs under an item (a project's folders, the folders inside an
 * open folder) is part of that item, not a part of its own. Empty when fewer than two items have a size.
 */
export function mapParts(view: Pick<SectionView, 'rows'>): MapPart[] {
  const leveled = view.rows.some((row) => sized(row) && row.level !== null);
  const parts: MapPart[] = [];
  let group: string | undefined;
  for (const row of view.rows) {
    if (row.kind === 'group') group = row.name;
    if (!sized(row)) continue;
    const level = leveled ? (row.level === null ? UNLEVELED : LEVELS[row.level]) : undefined;
    parts.push({
      id: row.id, label: row.name, value: row.bytes!,
      ...(row.sub ? { detail: `${row.name} · ${row.sub}` } : {}),
      ...(group === undefined ? {} : { group }),
      ...level,
    });
  }
  return parts.length < FEWEST_PARTS ? [] : parts;
}

/** Whether the view has a map to offer: a list on screen (no report in its place) with at least two sized items. */
export const hasMap = (view: Pick<SectionView, 'rows' | 'report'>): boolean => view.report === null && mapParts(view).length > 0;

/** What a press on a part of the map asks for: a folder of Storage is entered, any other part is shown in the list. */
export function partPress(view: Pick<SectionView, 'section' | 'rows'>, id: string): 'explore' | 'show' | null {
  const row = view.rows.find((r) => r.id === id);
  if (row === undefined) return null;
  return view.section === 'storage' && row.explorable ? 'explore' : 'show';
}

/** What to open so that the row `id` is in sight: its category (the list scrolls to it) and every folder it hangs under. */
export function pathTo(rows: readonly RowView[], id: string): { group: string | null; folders: string[] } {
  const byId = new Map(rows.map((row) => [row.id, row]));
  let group: string | null = null;
  for (const row of rows) {
    if (row.kind === 'group') group = row.id;
    if (row.id === id) break;
  }
  const folders: string[] = [];
  const seen = new Set([id]);
  for (let at = byId.get(id)?.parent ?? null; at !== null && !seen.has(at); at = byId.get(at)?.parent ?? null) {
    seen.add(at);
    if (byId.get(at)?.kind === 'header') folders.push(at);
  }
  return { group, folders };
}

export interface Slice { name: string; value: number }

/** A ring reads a few slices: the largest keep their own, the rest are one. */
export const MOST_SLICES = 6;

/**
 * The slices of a report's «By category»: the categories that freed something, largest first; beyond `MOST_SLICES` the
 * smallest are one slice, «Other». Empty when fewer than two categories freed something: one slice is no chart.
 */
export function categorySlices(byCategory: readonly (readonly [string, number])[], most = MOST_SLICES): Slice[] {
  const freed = byCategory.filter(([, bytes]) => Number.isFinite(bytes) && bytes > 0).map(([name, value]) => ({ name, value })).sort((a, b) => b.value - a.value);
  if (freed.length < 2) return [];
  if (freed.length <= most) return freed;
  const kept = freed.slice(0, most - 1);
  return [...kept, { name: 'Other', value: freed.slice(most - 1).reduce((sum, slice) => sum + slice.value, 0) }];
}
