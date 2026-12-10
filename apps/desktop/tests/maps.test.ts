import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { categorySlices, hasMap, mapParts, partPress, pathTo } from '../src/maps.ts';
import type { RowView, SectionView } from '../src/types.ts';

const row = (id: string, extra: Partial<RowView> = {}): RowView => ({
  id, kind: 'item', parent: null, check: 'off', enabled: true, name: id, sub: null, level: null, cells: [], bytes: null, sizeText: null,
  muted: false, why: null, detail: [], lines: [], ...extra,
});
const states = JSON.parse(readFileSync(new URL('../fixtures/views.json', import.meta.url), 'utf8')).views as Record<string, Record<string, SectionView>>;
const state = (section: string, name: string): SectionView => states[section]?.[name] ?? assert.fail(`no ${section}:${name}`);

test('the parts of a map are the items with a size', () => {
  const cases: [string, RowView[], string[]][] = [
    ['fewer than two sized items are no map', [row('a', { bytes: 5 }), row('b')], []],
    ['no size and a size of nothing are left out', [row('a', { bytes: 5 }), row('b', { bytes: 0 }), row('c'), row('d', { bytes: 2 })], ['a', 'd']],
    ['what hangs under an item is part of it', [row('a', { bytes: 5 }), row('a1', { kind: 'child', parent: 'a', bytes: 4 }), row('b', { bytes: 2 })], ['a', 'b']],
    ['headings, categories and page links are not parts', [
      row('g', { kind: 'group', bytes: 9 }), row('h', { kind: 'header', bytes: 9 }), row('a', { bytes: 5 }), row('b', { bytes: 2 }), row('next', { storagePage: true, bytes: 1 }),
    ], ['a', 'b']],
  ];
  for (const [name, rows, ids] of cases) assert.deepEqual(mapParts({ rows }).map((part) => part.id), ids, name);
});

test('a part is under its category and in the tint of its level', () => {
  const rows = [
    row('group:Windows', { kind: 'group', name: 'Windows', bytes: 30 }),
    row('temp', { name: 'Temporary files', sub: 'The Temp folder', bytes: 10, level: 'recommended' }),
    row('old', { name: 'Windows.old', bytes: 20, level: 'caution' }),
    row('group:Drives', { kind: 'group', name: 'All drives', bytes: 7 }),
    row('logs', { bytes: 4, level: 'optional' }),
    row('risky', { bytes: 2, level: 'danger' }),
    row('backup', { bytes: 1, check: 'none', muted: true }),
  ];
  assert.deepEqual(mapParts({ rows }), [
    { id: 'temp', label: 'Temporary files', value: 10, detail: 'Temporary files · The Temp folder', group: 'Windows', kind: 'Recommended', hue: 'green' },
    { id: 'old', label: 'Windows.old', value: 20, group: 'Windows', kind: 'Caution', hue: 'amber' },
    { id: 'logs', label: 'logs', value: 4, group: 'All drives', kind: 'Optional', hue: 'blue' },
    { id: 'risky', label: 'risky', value: 2, group: 'All drives', kind: 'Danger', hue: 'red' },
    { id: 'backup', label: 'backup', value: 1, group: 'All drives', kind: 'Review only', hue: 'slate' },
  ]);
  // A list whose items have no level gives each part a tint of its own: no kind, no category.
  assert.deepEqual(mapParts({ rows: [row('a', { bytes: 2 }), row('b', { bytes: 1 })] }), [{ id: 'a', label: 'a', value: 2 }, { id: 'b', label: 'b', value: 1 }]);
});

test('the fixture: which views offer a map, and of what', () => {
  const cases: [string, string, number][] = [
    ['cleanup', 'idle', 0], ['cleanup', 'analyzed', 55], ['cleanup', 'report', 0], ['registry', 'analyzed', 0],
    ['developers', 'idle', 0], ['developers', 'projects', 3], ['storage', 'idle', 0], ['storage', 'highlights', 4], ['storage', 'drive', 3],
    ['storage', 'drive-d', 0],
  ];
  for (const [section, name, parts] of cases) {
    const view = state(section, name);
    assert.equal(view.report === null ? mapParts(view).length : 0, parts, `${section}:${name}`);
    assert.equal(hasMap(view), parts > 0, `${section}:${name} offers a map`);
  }
  const cleanup = mapParts(state('cleanup', 'analyzed'));
  assert.deepEqual([...new Set(cleanup.map((part) => part.group))], ['Windows', 'Browser', 'Development & AI', 'Community (Winapp2)']);
  assert.ok(cleanup.every((part) => part.kind !== undefined && part.hue !== undefined));
});

test('a press on a part enters a folder of Storage and shows any other row in its list', () => {
  const rows = [row('dir', { explorable: true, bytes: 2 }), row('file', { bytes: 1 })];
  const cases: [SectionView['section'], string, ReturnType<typeof partPress>][] = [
    ['storage', 'dir', 'explore'], ['storage', 'file', 'show'], ['cleanup', 'dir', 'show'], ['developers', 'file', 'show'], ['storage', 'gone', null],
  ];
  for (const [section, id, press] of cases) assert.equal(partPress({ section, rows }, id), press, `${section}:${id}`);
});

test('the way to a row: its category and the folders it hangs under', () => {
  const rows = [
    row('g1', { kind: 'group' }), row('a'),
    row('g2', { kind: 'group' }), row('b'),
    row('h1', { kind: 'header' }), row('h2', { kind: 'header', parent: 'h1' }), row('p', { parent: 'h2' }), row('q', { parent: 'p' }),
  ];
  const cases: [string, string | null, string[]][] = [
    ['a', 'g1', []], ['b', 'g2', []], ['p', 'g2', ['h2', 'h1']], ['q', 'g2', ['h2', 'h1']], ['gone', 'g2', []],
  ];
  for (const [id, group, folders] of cases) assert.deepEqual(pathTo(rows, id), { group, folders }, id);
  assert.deepEqual(pathTo([row('x', { parent: 'y' }), row('y', { kind: 'header', parent: 'x' })], 'x'), { group: null, folders: ['y'] }, 'a loop ends');
  const projects = state('developers', 'projects').rows;
  assert.deepEqual(pathTo(projects, 'p:1'), { group: null, folders: ['h:folder:D:\\Projects', 'h:folder:D:\\'] });
});

test('the slices of a report: what freed something, largest first, the smallest as one', () => {
  const cases: [string, [string, number][], [string, number][]][] = [
    ['nothing', [], []],
    ['one category is no chart', [['System', 5]], []],
    ['one that freed something among others that did not', [['System', 5], ['Browser', 0]], []],
    ['largest first', [['Browser', 2], ['System', 5], ['Apps', 0]], [['System', 5], ['Browser', 2]]],
    ['six keep their own', [['a', 6], ['b', 5], ['c', 4], ['d', 3], ['e', 2], ['f', 1]], [['a', 6], ['b', 5], ['c', 4], ['d', 3], ['e', 2], ['f', 1]]],
    ['beyond six the smallest are one', [['a', 7], ['b', 6], ['c', 5], ['d', 4], ['e', 3], ['f', 2], ['g', 1]], [['a', 7], ['b', 6], ['c', 5], ['d', 4], ['e', 3], ['Other', 3]]],
  ];
  for (const [name, input, slices] of cases) assert.deepEqual(categorySlices(input), slices.map(([n, value]) => ({ name: n, value })), name);
  assert.equal(categorySlices(state('cleanup', 'report').report!.byCategory).length, 3);
  assert.equal(categorySlices(state('developers', 'report').report!.byCategory).length, 0);
});
