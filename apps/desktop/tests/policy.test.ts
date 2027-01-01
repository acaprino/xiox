import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { accentedAction, analysed, barActions, disabledReason, emptyAction, flatToggle, inspectorKind, keptColumns, layoutChoice, listRoom, nameLines, noticeCount, panelOptions, storageAddDevAction, type Widths } from '../src/policy.ts';
import type { ActionView, DialogView, OptionView, RowView, SectionView } from '../src/types.ts';

const action = (id: string, enabled: boolean, label = id): ActionView => ({ id, label, key: null, enabled, primary: false });
const dialog = (extra: Partial<DialogView> = {}): DialogView => ({
  id: 'confirm', title: 'Start cleaning?', text: [], summary: [], permanent: false, rows: [], warningsTitle: null, warnings: [], cautionTitle: null, cautions: [],
  ack: null, remember: null, error: null, buttons: [{ id: 'continue', label: 'Continue', enabled: true, primary: true }, { id: 'cancel', label: 'Cancel', enabled: true, primary: false }], ...extra,
});
const view = (extra: Partial<SectionView> = {}): SectionView => ({
  section: 'cleanup', actions: [], dialog: null, job: null, report: null, status: { badge: 'Analysis done', text: '13.48 GB to delete (46,999 files)' }, ...extra,
}) as SectionView;
const states = JSON.parse(readFileSync(new URL('../fixtures/views.json', import.meta.url), 'utf8')).views as Record<string, Record<string, SectionView>>;

test('the views say what a confirmation is: its numbers and whether it deletes for good (from data, not from its words)', () => {
  const confirm = (section: string, state: string): DialogView => (states[section]?.[state]?.dialog ?? assert.fail(`${section}:${state} has no dialog`));
  const cleanup = confirm('cleanup', 'confirm');
  assert.equal(cleanup.permanent, true);
  assert.deepEqual(cleanup.summary, ['Clean 8 items', '13.48 GB to delete (46,999 files)']);
  assert.equal(confirm('registry', 'backup').permanent, false);
  assert.equal(confirm('developers', 'confirm').permanent, false);
  assert.equal(confirm('developers', 'shortfall').permanent, true);
});

test('a disabled action says why', () => {
  const analyze = action('analyze', true, 'Analyze');
  const clean = action('clean', false, 'Clean 8 items');
  assert.equal(disabledReason(view({ actions: [analyze, clean] }), analyze), null);
  assert.equal(disabledReason(view({ actions: [analyze, clean] }), clean), 'Run “Analyze” and tick at least one item first.');
  assert.equal(disabledReason(view({ actions: [clean] }), clean), 'Tick at least one item first.');
  assert.match(disabledReason(view({ actions: [clean], job: { label: 'Analyzing', fraction: 0.5, detail: null } }), clean) ?? '', /Analyzing/);
  assert.equal(disabledReason(view({ actions: [clean], dialog: dialog() }), clean), null);
  const open = action('open', false, 'Open in Explorer');
  assert.equal(disabledReason(view({ section: 'storage', actions: [analyze, open] }), open), 'Run “Analyze” first.');
  assert.equal(disabledReason(view({ section: 'storage', actions: [open] }), open), 'Select an item first.');
});

test('a disabled action of Programs says that there is nothing to act on, never to tick', () => {
  const find = action('analyze', true, 'Find programs');
  const uninstall = action('uninstall', false, 'Uninstall');
  assert.equal(disabledReason(view({ section: 'programs', actions: [find, uninstall], rows: [] }), uninstall), 'Run “Find programs” first.');
  assert.equal(disabledReason(view({ section: 'programs', actions: [uninstall], rows: [] }), uninstall), 'There is nothing in this list.');
  const remove = action('remove', false, 'Remove');
  assert.equal(disabledReason(view({ section: 'programs', actions: [remove], rows: [] }), remove), 'Tick at least one item first.');
  // The fixture: the review offers Remove, the lists offer Uninstall in the accent.
  assert.equal(accentedAction(states.programs!.review!), 'remove');
  assert.equal(accentedAction(states.programs!.desktop!), 'uninstall');
  assert.equal(accentedAction(states.programs!.idle!), 'analyze');
});

test('Storage moves Add to Developers from the window action bar to the panel toolbar', () => {
  const actions = [action('analyze', true, 'Analyze'), action('open', true, 'Open in Explorer'), action('addDev', true, 'Add to Developers')];
  const storage = view({ section: 'storage', actions });
  assert.deepEqual(barActions(storage).map((a) => a.id), ['analyze', 'open']);
  assert.equal(storageAddDevAction(storage)?.id, 'addDev');
  assert.equal(storageAddDevAction(view({ section: 'cleanup', actions })), null);
});

test('completed and cancelled reports offer Analyze in the window bar', () => {
  for (const section of ['cleanup', 'developers']) {
    for (const state of ['report', 'cancelled']) {
      const report = states[section]?.[state];
      assert.ok(report);
      assert.deepEqual(barActions(report).map((a) => a.id), ['analyze']);
    }
  }
});

test('an empty list offers the enabled action that starts the work', () => {
  assert.equal(emptyAction(view({ actions: [action('scan', true, 'Find issues'), action('fix', false)] }))?.label, 'Find issues');
  assert.equal(emptyAction(view({ actions: [action('analyze', false)] })), null);
});

test('the layout of the projects is a choice of the header, not of the Options panel', () => {
  const layout: OptionView = { kind: 'choice', id: 'layout', label: 'Layout', value: 'tree', enabled: true, choices: [{ id: 'tree', label: 'Tree' }, { id: 'flat', label: 'Flat' }] };
  const days: OptionView = { kind: 'number', id: 'inactiveDays', label: 'Days of inactivity', value: 14, min: 1, max: 365, enabled: true };
  const nav = (active: string) => ['projects', 'worktrees', 'sessions'].map((id) => ({ id, name: id, note: null, bytes: null, active: id === active }));
  const dev = (active: string): SectionView => view({ section: 'developers', nav: nav(active), options: [layout, days] });
  assert.deepEqual(layoutChoice(dev('projects')), layout);
  assert.equal(layoutChoice(dev('worktrees')), null, 'only the list of the projects has a layout');
  assert.deepEqual(panelOptions(dev('projects')), [days]);
  assert.deepEqual(panelOptions(dev('sessions')), [days]);
  // Registry keeps its rule: its kinds of issue are its sidebar, not options.
  const kind: OptionView = { kind: 'toggle', id: 'cat:0', label: 'Fonts', on: true, enabled: true, hint: null };
  assert.deepEqual(panelOptions(view({ section: 'registry', nav: [], options: [kind, days] })), [days]);
});

test('the layout is one small button, pressed for the flat list, that asks for the other one', () => {
  const layout = (value: string): Extract<OptionView, { kind: 'choice' }> => ({ kind: 'choice', id: 'layout', label: 'Layout', value, enabled: true, choices: [{ id: 'tree', label: 'Tree' }, { id: 'flat', label: 'Flat' }] });
  assert.deepEqual(flatToggle(layout('tree')), { label: 'Flat', pressed: false, next: 'flat' });
  assert.deepEqual(flatToggle(layout('flat')), { label: 'Flat', pressed: true, next: 'tree' });
});

test('the panel that was asked for opens only where it has something to show', () => {
  const state = (section: string, name: string): SectionView => states[section]?.[name] ?? assert.fail(`no ${section}:${name}`);
  const cases: [string, string, Parameters<typeof inspectorKind>[0], ReturnType<typeof inspectorKind>][] = [
    ['cleanup', 'analyzed', null, null], ['cleanup', 'analyzed', 'details', 'details'], ['cleanup', 'analyzed', 'options', 'options'],
    ['cleanup', 'analyzed', 'map', 'map'], ['storage', 'drive', 'map', 'map'],
    // A map that was open stays asked for, and closes where the list has nothing to weigh: it is back with the next list that has.
    ['cleanup', 'idle', 'map', null], ['registry', 'analyzed', 'map', null], ['cleanup', 'idle', 'details', 'details'],
    // A report takes the whole content: no panel beside it.
    ['cleanup', 'report', 'map', null], ['cleanup', 'report', 'details', null],
  ];
  for (const [section, name, asked, kind] of cases) assert.equal(inspectorKind(asked, state(section, name)), kind, `${section}:${name} asked ${asked}`);
  // The notices are a notice of the view, a warning of the analysis or the profile that is cleaned: any one opens the panel, none closes it.
  const quiet = { ...state('cleanup', 'analyzed'), notices: [], warnings: [] };
  assert.equal(noticeCount(quiet), 0);
  assert.equal(inspectorKind('notices', quiet), null);
  assert.equal(inspectorKind('notices', { ...quiet, warnings: ['A browser is open.'] }), 'notices');
  assert.equal(inspectorKind('notices', { ...quiet, notices: [{ tone: 'warn', text: '68 entries could not be read.', more: [] }] }), 'notices');
  assert.equal(inspectorKind('notices', quiet, 'Cleaning the profile of another user.'), 'notices');
  assert.equal(noticeCount({ ...quiet, warnings: ['A browser is open.'] }, 'Cleaning the profile of another user.'), 2);
});

test('the accent is on an action that can be pressed: the start of the work until something is found, then the primary one', () => {
  const state = (section: string, name: string): SectionView => states[section]?.[name] ?? assert.fail(`no ${section}:${name}`);
  const cases: [string, string, string | null][] = [
    // Before an analysis the primary action cannot be pressed: the one that starts the work has the accent.
    ['cleanup', 'idle', 'analyze'], ['registry', 'idle', 'scan'], ['developers', 'idle', 'analyze'], ['storage', 'idle', 'analyze'],
    ['cleanup', 'analyzed', 'clean'], ['registry', 'analyzed', 'fix'], ['developers', 'projects', 'clean'], ['storage', 'drive', 'open'],
    // While a job runs, under a dialog and beside a report, nothing in the bar has the accent.
    ['cleanup', 'analyzing', null], ['cleanup', 'confirm', null], ['cleanup', 'report', null], ['developers', 'cancelled', null],
    // Something found and nothing ticked: the primary action waits for a tick, and the accent does not go back to the analysis
    // (it does where the analysis found nothing: then a new one is the next thing to do).
    ['registry', 'fixed', null], ['developers', 'copies', null],
  ];
  for (const [section, name, id] of cases) assert.equal(accentedAction(state(section, name)), id, `${section}:${name}`);
  assert.equal(analysed(state('cleanup', 'idle')), false, 'Cleanup lists its categories before anything is measured');
  assert.equal(analysed(state('registry', 'fixed')), true);
});

test('the list keeps the columns its room has: the name and the size when narrow, no Registry key until it is wide', () => {
  const widths = (width: number): Widths => ({ roomy: width >= 620, docks: width >= 1000, roomyBeside: width >= 1200, widest: width >= 1440 });
  const rooms = [340, 620, 1000, 1200, 1440].map((width) => [listRoom(widths(width), false), listRoom(widths(width), true)]);
  // Under 1000px the inspector covers the list instead of docking beside it.
  assert.deepEqual(rooms, [['narrow', 'narrow'], ['mid', 'mid'], ['mid', 'narrow'], ['wide', 'mid'], ['wide', 'wide']]);
  const titles = (section: string, name: string, room: Parameters<typeof keptColumns>[1]): string[] =>
    keptColumns(states[section]?.[name] ?? assert.fail(`no ${section}:${name}`), room).map((column) => column.title);
  assert.deepEqual(titles('registry', 'analyzed', 'wide'), ['Issue', 'Registry key']);
  assert.deepEqual(titles('registry', 'analyzed', 'mid'), ['Issue']);
  assert.deepEqual(titles('developers', 'projects', 'mid'), ['Project · folder', 'Last use', 'Level', 'Size'], 'a date is short: it stays');
  assert.deepEqual(titles('developers', 'projects', 'narrow'), ['Project · folder', 'Size']);
});

const row = (extra: Partial<RowView>): RowView => ({
  id: 'c:x', kind: 'item', parent: null, check: 'none', enabled: true, name: 'daodan', sub: null, level: null, cells: [], bytes: null,
  sizeText: null, muted: false, why: null, detail: [], lines: [], ...extra,
});

test('a row says what it is under its name, and a blocked one says why too without losing where it is', () => {
  const path = 'D:\\Projects\\daodan-old';
  assert.deepEqual(nameLines(row({ sub: path })), [{ text: path, warning: false }]);
  const why = 'has commits or changes the project does not have';
  assert.deepEqual(nameLines(row({ sub: path, why, muted: true, enabled: false })), [{ text: why, warning: true }, { text: path, warning: false }]);
  // A reason the line under the name already holds is said once.
  const locked = 'The project is locked and is not cleaned: open in an editor';
  assert.deepEqual(nameLines(row({ sub: 'open in an editor', why: locked, muted: true, enabled: false })), [{ text: locked, warning: true }]);
  // A row that can be ticked keeps its line: its `why` is a note the details show, not a block.
  assert.deepEqual(nameLines(row({ sub: path, why: 'Partial size.' })), [{ text: path, warning: false }]);
  assert.deepEqual(nameLines(row({})), []);
});
