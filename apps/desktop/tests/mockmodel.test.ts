import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { MockModel, type Fixture } from '../src/mockmodel.ts';
import type { SectionId, SectionView } from '../src/types.ts';

const raw = readFileSync(new URL('../fixtures/views.json', import.meta.url), 'utf8');
const fixture = JSON.parse(raw) as Fixture;
const fresh = (): MockModel => new MockModel(JSON.parse(raw) as Fixture);
const HOME: Record<SectionId, string> = { cleanup: 'analyzed', registry: 'analyzed', developers: 'projects', storage: 'highlights' };

const STATES: Record<SectionId, string[]> = {
  cleanup: ['idle', 'analyzing', 'analyzed', 'confirm', 'cleaning', 'report', 'cancelled'],
  registry: ['idle', 'scanning', 'analyzed', 'backup', 'fixing', 'fixed'],
  developers: ['idle', 'analyzing', 'projects', 'worktrees', 'copies', 'sessions', 'confirm', 'shortfall', 'cleaning', 'report', 'cancelled'],
  storage: ['idle', 'analyzing', 'highlights', 'drive', 'drive-d', 'highlight-folder'],
};

function checks(view: SectionView): Record<string, string> {
  return Object.fromEntries(view.rows.map((r) => [r.id, r.check]));
}

test('the fixture holds every state the table names', () => {
  for (const [section, names] of Object.entries(STATES)) {
    for (const name of names) {
      const view = fixture.views[section as SectionId][name];
      assert.ok(view, `${section}:${name} is missing`);
      assert.equal(view.section, section, `${section}:${name} names another section`);
    }
  }
  // Busy states carry a job; dialog states a dialog; the rest none.
  for (const [section, name] of [['cleanup', 'analyzing'], ['cleanup', 'cleaning'], ['registry', 'scanning'], ['registry', 'fixing'],
    ['developers', 'analyzing'], ['developers', 'cleaning'], ['storage', 'analyzing']] as const) {
    assert.ok(fixture.views[section][name]?.job, `${section}:${name} has no job`);
  }
  for (const [section, name] of [['cleanup', 'confirm'], ['registry', 'backup'], ['developers', 'confirm'], ['developers', 'shortfall']] as const) {
    assert.ok(fixture.views[section][name]?.dialog, `${section}:${name} has no dialog`);
  }
  for (const [section, name] of [['cleanup', 'report'], ['developers', 'report'], ['cleanup', 'cancelled'], ['developers', 'cancelled']] as const) {
    assert.ok(fixture.views[section][name]?.report, `${section}:${name} has no report`);
  }
  for (const section of ['cleanup', 'developers'] as const) {
    assert.equal(fixture.views[section].report?.report?.cancelled, false, `${section}:report is a finished clean`);
    const view = fixture.views[section].cancelled;
    assert.equal(view?.report?.cancelled, true, `${section}:cancelled is the report of a cancelled clean`);
    // The analysis is dropped: nothing to select, nothing to clean, only Analyze is on.
    assert.deepEqual(view?.rows, [], `${section}:cancelled keeps rows`);
    assert.deepEqual(view?.actions.map((a) => [a.id, a.enabled]), [['analyze', true], ['clean', false]], `${section}:cancelled actions`);
    assert.equal(view?.dialog, null);
    assert.equal(view?.job, null);
  }
  assert.ok(fixture.views.developers.analyzing?.actions.some((a) => a.id === 'cancel' && a.enabled && a.key === 'Esc'));
  assert.ok(fixture.views.developers.cleaning?.actions.some((a) => a.id === 'cancel' && a.enabled), 'developers:cleaning has no cancel');
  assert.equal(fixture.views.developers.confirm?.dialog?.ack, false);
  assert.equal(fixture.views.cleanup.confirm?.dialog?.ack, false);
  assert.equal(fixture.views.cleanup.confirm?.dialog?.remember, false);
  assert.equal(fixture.views.developers.confirm?.dialog?.remember, null);
  assert.equal(fixture.views.registry.backup?.dialog?.remember, null);
  assert.equal(fixture.views.developers.shortfall?.dialog?.remember, null);
});

test('the sections start where the table says and every returned view has a newer rev', () => {
  const model = fresh();
  assert.deepEqual(
    [model.stateOf('cleanup'), model.stateOf('registry'), model.stateOf('developers'), model.stateOf('storage')],
    ['idle', 'idle', 'idle', 'idle'],
  );
  const a = model.show('cleanup');
  const b = model.view('cleanup');
  const c = model.intent('cleanup', { kind: 'search', text: 'x' });
  assert.deepEqual([b.rev - a.rev, c.rev - b.rev], [1, 1]);
  assert.equal(c.status.text, a.status.text, 'an intent outside the table leaves the state as it was');
  assert.equal(model.stateOf('cleanup'), 'idle');
  // Revisions are per section.
  assert.equal(model.show('registry').rev, 1);
});

test('analyze passes three ticks and lands on analyzed', () => {
  const model = fresh();
  const first = model.intent('cleanup', { kind: 'analyze' });
  assert.equal(model.stateOf('cleanup'), 'analyzing');
  assert.equal(first.job?.fraction, 0);
  const fractions: number[] = [];
  let lastRev = first.rev;
  for (let i = 0; i < 3; i += 1) {
    const pushed = model.tick();
    assert.equal(pushed.length, 1);
    assert.equal(pushed[0]?.section, 'cleanup');
    assert.ok((pushed[0]?.rev ?? 0) > lastRev);
    lastRev = pushed[0]?.rev ?? 0;
    fractions.push(pushed[0]?.job?.fraction ?? -1);
    assert.equal(model.stateOf('cleanup'), 'analyzing');
  }
  assert.deepEqual(fractions, [1 / 3, 2 / 3, 1]);
  const landed = model.tick();
  assert.equal(landed.length, 1);
  assert.equal(landed[0]?.job, null);
  assert.equal(model.stateOf('cleanup'), 'analyzed');
  assert.equal(landed[0]?.status.badge, fixture.views.cleanup.analyzed?.status.badge);
  assert.deepEqual(model.tick(), [], 'nothing is pushed once the section is idle');
});

test('Analyze & clean runs both jobs once, with no review or confirmation in between', () => {
  const model = fresh();
  const direct = { kind: 'analyzeAndClean' } as const;
  model.intent('cleanup', direct);
  assert.equal(model.stateOf('cleanup'), 'idle', 'Cookies requires review');
  const ready = model.intent('cleanup', { kind: 'toggle', row: 'native:cookies' });
  const button = ready.actions.find((a) => a.id === direct.kind);
  assert.ok(button?.enabled && !button.primary && button.key === null);
  model.intent('cleanup', direct);
  assert.equal(model.stateOf('cleanup'), 'analyzing');
  for (const next of ['cleaning', 'report']) {
    for (let i = 0; i < 4; i += 1) assert.equal(model.tick()[0]?.dialog, null);
    assert.equal(model.stateOf('cleanup'), next);
  }
  assert.equal(model.view('cleanup').report?.cancelled, false);
});

test('cancelling direct analysis leaves the next Analyze read-only', () => {
  const model = fresh();
  model.intent('cleanup', { kind: 'toggle', row: 'native:cookies' });
  model.intent('cleanup', { kind: 'analyzeAndClean' });
  model.intent('cleanup', { kind: 'cancel' });
  assert.equal(model.stateOf('cleanup'), 'interrupted');
  model.intent('cleanup', { kind: 'analyze' });
  for (let i = 0; i < 4; i += 1) model.tick();
  assert.equal(model.stateOf('cleanup'), 'analyzed');
});

test('scan is the same job on its section and lands where the table says', () => {
  const model = fresh();
  model.intent('registry', { kind: 'scan' });
  assert.equal(model.stateOf('registry'), 'scanning');
  model.intent('developers', { kind: 'analyze' });
  assert.equal(model.stateOf('developers'), 'analyzing');
  for (let i = 0; i < 4; i += 1) model.tick();
  assert.deepEqual(
    [model.stateOf('registry'), model.stateOf('developers')],
    ['analyzed', 'projects'],
  );
  // An analyze while the job runs changes nothing.
  model.intent('cleanup', { kind: 'analyze' });
  model.tick();
  const during = model.intent('cleanup', { kind: 'analyze' });
  assert.equal(during.job?.fraction, 1 / 3);
});

test('toggle flips one row only', () => {
  const model = fresh();
  model.go('cleanup', 'analyzed');
  const before = model.view('cleanup');
  const first = before.rows.find((r) => r.kind === 'item');
  assert.ok(first);
  const after = model.intent('cleanup', { kind: 'toggle', row: first.id });
  const flipped = checks(after);
  // (The group row above it is recounted: see the group test below.)
  for (const row of before.rows.filter((r) => r.kind !== 'group')) {
    const want = row.id === first.id ? (row.check === 'on' ? 'off' : 'on') : row.check;
    assert.equal(flipped[row.id], want, row.id);
  }
  // Nothing else is recounted.
  assert.equal(after.actions.find((a) => a.primary)?.label, before.actions.find((a) => a.primary)?.label);
  assert.deepEqual(after.nav, before.nav);
  // And back.
  assert.deepEqual(checks(model.intent('cleanup', { kind: 'toggle', row: first.id })), checks(before));
  // The change belongs to the model, not to the one view returned.
  assert.deepEqual(checks(model.view('cleanup')), checks(before));
  // `mixed` turns on, a row that does not exist changes nothing.
  model.go('developers', 'projects');
  const dev = model.view('developers');
  const mixed = dev.rows.find((r) => r.check === 'mixed');
  assert.ok(mixed, 'the Developers fixture has a mixed row');
  assert.equal(checks(model.intent('developers', { kind: 'toggle', row: mixed.id }))[mixed.id], 'on');
  assert.deepEqual(checks(model.intent('developers', { kind: 'toggle', row: 'p:nope' })), checks(model.view('developers')));
});

test('select moves the Developers state (Cleanup has no select: its menu only scrolls)', () => {
  const model = fresh();
  model.go('developers', 'projects');
  assert.equal(model.intent('developers', { kind: 'select', category: 'worktrees' }).title, fixture.views.developers.worktrees?.title);
  assert.equal(model.stateOf('developers'), 'worktrees');
  model.intent('developers', { kind: 'select', category: 'sessions' });
  assert.equal(model.stateOf('developers'), 'sessions');
  model.go('developers', 'idle');
  model.intent('developers', { kind: 'select', category: 'sessions' });
  assert.equal(model.stateOf('developers'), 'idle', 'select needs an analysis to show');
  model.go('cleanup', 'analyzed');
  const before = model.view('cleanup');
  const after = model.intent('cleanup', { kind: 'select', category: 'rules:Browser' } as never);
  assert.equal(model.stateOf('cleanup'), 'analyzed');
  assert.deepEqual(after.nav, before.nav);
});

test('closeDialog returns to the state the dialog was opened from', () => {
  const model = fresh();
  model.go('developers', 'worktrees');
  model.intent('developers', { kind: 'openConfirm' });
  assert.equal(model.stateOf('developers'), 'confirm');
  model.intent('developers', { kind: 'closeDialog' });
  assert.equal(model.stateOf('developers'), 'worktrees');
  model.go('registry', 'analyzed');
  model.intent('registry', { kind: 'openFix' });
  assert.equal(model.stateOf('registry'), 'backup');
  model.intent('registry', { kind: 'closeDialog' });
  assert.equal(model.stateOf('registry'), 'analyzed');
  // closeDialog with no dialog open changes nothing.
  model.go('cleanup', 'analyzed');
  model.intent('cleanup', { kind: 'closeDialog' });
  assert.equal(model.stateOf('cleanup'), 'analyzed');
  // openConfirm needs an analysis.
  model.go('cleanup', 'idle');
  model.intent('cleanup', { kind: 'openConfirm' });
  assert.equal(model.stateOf('cleanup'), 'idle');
});

test('Cleanup keeps a partial list and Developers discards a cancelled scan', () => {
  const model = fresh();
  // A Cleanup analysis that is cancelled keeps what was analysed so far (Rust), wherever it started: the
  // `interrupted` state, with its error notice and Clean disabled.
  for (const from of ['idle', 'analyzed']) {
    model.go('cleanup', from);
    model.intent('cleanup', { kind: 'analyze' });
    const view = model.intent('cleanup', { kind: 'cancel' });
    assert.equal(model.stateOf('cleanup'), 'interrupted', `started from ${from}`);
    assert.deepEqual(view.notices.map((n) => n.tone), ['error']);
    assert.match(view.notices[0]?.text ?? '', /cancelled/);
    assert.equal(view.actions.find((a) => a.id === 'clean')?.enabled, false);
    assert.ok(view.rows.some((r) => r.bytes !== null) && view.rows.some((r) => r.bytes === null), 'some rows were analysed, some were not');
    assert.deepEqual(model.tick().filter((v) => v.section === 'cleanup'), [], 'a cancelled job stops ticking');
  }
  const refusedClean = model.intent('cleanup', { kind: 'openConfirm' });
  assert.equal(model.stateOf('cleanup'), 'interrupted');
  assert.equal(refusedClean.dialog, null);
  model.intent('cleanup', { kind: 'analyze' });
  for (let i = 0; i < 4; i += 1) model.tick();
  model.intent('cleanup', { kind: 'openConfirm' });
  assert.equal(model.stateOf('cleanup'), 'confirm');
  model.go('developers', 'sessions');
  model.intent('developers', { kind: 'analyze' });
  model.tick();
  assert.equal(model.stateOf('developers'), 'analyzing');
  const stopped = model.intent('developers', { kind: 'cancel' });
  assert.equal(model.stateOf('developers'), 'idle');
  assert.equal(stopped.job, null);
  assert.deepEqual(stopped.rows, []);
  assert.ok(!stopped.actions.some((a) => a.id === 'clean' && a.enabled));
  assert.deepEqual(model.tick().filter((v) => v.section === 'developers'), []);
});

test('cancel of a clean ends in the cancelled report with the analysis dropped, in Cleanup and in Developers', () => {
  const model = fresh();
  for (const section of ['cleanup', 'developers'] as const) {
    model.go(section, HOME[section]);
    model.intent(section, { kind: 'openConfirm' });
    model.intent(section, { kind: 'setAck', on: true });
    model.intent(section, { kind: 'confirm' });
    assert.equal(model.stateOf(section), 'cleaning');
    model.tick();
    const view = model.intent(section, { kind: 'cancel' });
    assert.equal(model.stateOf(section), 'cancelled', `${section}: neither the analysis nor the dialog`);
    assert.equal(view.report?.cancelled, true);
    assert.equal(view.job, null);
    assert.deepEqual(view.rows, [], 'nothing is selectable');
    assert.deepEqual(view.actions.map((a) => [a.id, a.enabled]), [['analyze', true], ['clean', false]]);
    assert.deepEqual(model.tick().filter((v) => v.section === section), [], 'a cancelled job stops ticking');
    // Nothing but Analyze works over it.
    for (const refusedIntent of [{ kind: 'openConfirm' }, { kind: 'confirm' }, { kind: 'toggle', row: 'x' }, { kind: 'cancel' }] as const) {
      model.intent(section, refusedIntent);
      assert.equal(model.stateOf(section), 'cancelled', `${section}: ${refusedIntent.kind}`);
    }
    // closeDialog releases the section: empty again, not the analysis.
    const closed = model.intent(section, { kind: 'closeDialog' });
    assert.equal(model.stateOf(section), 'idle');
    assert.equal(closed.report, null);
    // Analyze over the cancelled report is accepted and, cancelled, goes back to where it was.
    model.go(section, 'cancelled');
    const again = model.intent(section, { kind: 'analyze' });
    assert.equal(model.stateOf(section), 'analyzing');
    assert.equal(again.job?.fraction, 0);
    for (let i = 0; i < 4; i += 1) model.tick();
    assert.equal(model.stateOf(section), section === 'cleanup' ? 'analyzed' : 'projects');
  }
});

test('a confirmed clean runs three ticks and ends on the report', () => {
  const model = fresh();
  model.go('developers', 'projects');
  model.intent('developers', { kind: 'openConfirm' });
  const acked = model.intent('developers', { kind: 'setAck', on: true });
  assert.equal(acked.dialog?.ack, true);
  assert.equal(acked.dialog?.buttons.find((b) => b.primary)?.enabled, true);
  const unacked = model.intent('developers', { kind: 'setAck', on: false });
  assert.equal(unacked.dialog?.ack, false);
  assert.equal(unacked.dialog?.buttons.find((b) => b.primary)?.enabled, false);
  // The ack box is off: the confirmation is refused, whatever the page sends.
  model.intent('developers', { kind: 'confirm' });
  assert.equal(model.stateOf('developers'), 'confirm');
  model.intent('developers', { kind: 'setAck', on: true });
  model.intent('developers', { kind: 'confirm' });
  assert.equal(model.stateOf('developers'), 'cleaning');
  for (let i = 0; i < 3; i += 1) model.tick();
  assert.equal(model.stateOf('developers'), 'cleaning');
  const done = model.tick();
  assert.equal(model.stateOf('developers'), 'report');
  assert.ok(done[0]?.report);
  // The shortfall dialog is left with `permanent`.
  model.go('developers', 'shortfall');
  model.intent('developers', { kind: 'permanent' });
  assert.equal(model.stateOf('developers'), 'cleaning');
  // confirm outside a dialog does nothing.
  model.go('developers', 'projects');
  model.intent('developers', { kind: 'confirm' });
  assert.equal(model.stateOf('developers'), 'projects');
  // A report is closed by releasing the section (Rust's release()): its empty state, not the analysis.
  model.go('cleanup', 'analyzed');
  model.intent('cleanup', { kind: 'openConfirm' });
  model.intent('cleanup', { kind: 'confirm' });
  assert.equal(model.stateOf('cleanup'), 'confirm', 'Caution ack gates Cleanup confirmation too');
  model.intent('cleanup', { kind: 'setAck', on: true });
  model.intent('cleanup', { kind: 'confirm' });
  for (let i = 0; i < 4; i += 1) model.tick();
  assert.equal(model.stateOf('cleanup'), 'report');
  model.intent('cleanup', { kind: 'closeDialog' });
  assert.equal(model.stateOf('cleanup'), 'idle');
  model.go('developers', 'report');
  model.intent('developers', { kind: 'closeDialog' });
  assert.equal(model.stateOf('developers'), 'idle');
});

test('Storage analyzes into highlights, switches to a drive and cancels back', () => {
  const model = fresh();
  model.intent('storage', { kind: 'analyze' });
  assert.equal(model.stateOf('storage'), 'analyzing');
  for (let i = 0; i < 4; i += 1) model.tick();
  assert.equal(model.stateOf('storage'), 'highlights');
  const folder = model.intent('storage', { kind: 'explore', row: 'hl:downloads' });
  assert.equal(folder.title, 'Downloads');
  assert.ok(folder.actions.some((action) => action.id === 'up'));
  assert.equal(model.intent('storage', { kind: 'select', target: 'highlights' }).title, 'Highlights');

  const data = model.intent('storage', { kind: 'select', target: 'drive:D' });
  assert.equal(data.nav.find((n) => n.active)?.name, 'Projects (D:)');
  assert.deepEqual(data.rows.map((r) => r.name), ['Workspaces']);
  const drive = model.intent('storage', { kind: 'select', target: 'drive:C' });
  assert.equal(model.stateOf('storage'), 'drive');
  assert.equal(drive.nav.find((n) => n.active)?.id, 'drive:C');
  assert.ok(drive.rows.some((r) => r.name === 'Users'));
  model.intent('storage', { kind: 'analyze' });
  assert.equal(model.stateOf('storage'), 'analyzing');
  model.intent('storage', { kind: 'cancel' });
  assert.equal(model.stateOf('storage'), 'drive');
});

test('registry fixes through the backup dialog', () => {
  const model = fresh();
  model.go('registry', 'analyzed');
  model.intent('registry', { kind: 'openFix' });
  model.intent('registry', { kind: 'fix', backup: true });
  assert.equal(model.stateOf('registry'), 'fixing');
  for (let i = 0; i < 4; i += 1) model.tick();
  assert.equal(model.stateOf('registry'), 'fixed');
});

test('the Cleanup list holds every category one after another, each under its own group row', () => {
  const model = fresh();
  model.go('cleanup', 'analyzed');
  const view = model.view('cleanup');
  assert.deepEqual(view.rows.filter((r) => r.kind === 'group').map((r) => r.id), view.nav.map((n) => n.id), 'one group row per menu entry, in the menu order');
  assert.ok(view.nav.every((n) => !n.active), 'the menu only scrolls: no entry is the open one');
  assert.equal(view.title, 'Cleanup');
  assert.equal(view.bulk, true);
  assert.deepEqual(view.search, { placeholder: 'Search all categories', value: '' });
  assert.ok(view.options.some((o) => o.kind === 'button' && o.id === 'keepList'), 'the cookie keep list button is always there');
  assert.ok(view.options.some((o) => o.kind === 'text'), 'so is the Winapp2 status line');
  assert.ok(view.rows.some((r) => r.kind === 'header' && r.id.startsWith('section:')), 'Applications keeps its section headings');
  assert.ok(view.rows.some((r) => r.muted && !r.enabled && r.why), 'a blocked row says why');
  assert.ok(view.rows.some((r) => r.lines.length > 20), 'a native row with its own list of lines');
  const apps = view.rows.slice(view.rows.findIndex((r) => r.id === 'winapp2'));
  assert.ok(apps.filter((r) => r.kind === 'item').length > 40, 'Applications is long enough to start folded');
  // A group row carries the count and size of what it holds, and a note about the caution rows it leaves alone.
  const windows = view.rows.find((r) => r.id === 'group:Windows')!;
  assert.equal(windows.check, 'mixed');
  assert.equal(windows.bytes, view.nav.find((n) => n.id === 'group:Windows')?.bytes);
  assert.match(windows.why ?? '', /Caution items are not ticked/);
  assert.match(view.rows.find((r) => r.id === 'group:Browser')!.why ?? '', /Caution items are not ticked/);
  // A blocked row cannot be ticked, an ordinary one can.
  const blocked = view.rows.find((r) => !r.enabled)!;
  assert.equal(checks(model.intent('cleanup', { kind: 'toggle', row: blocked.id }))[blocked.id], 'off');
  const open = view.rows.find((r) => r.kind === 'item' && r.enabled && r.check === 'off' && r.level !== 'caution')!;
  assert.equal(checks(model.intent('cleanup', { kind: 'toggle', row: open.id }))[open.id], 'on');
  // The dialog opens from the list and goes back to it.
  model.intent('cleanup', { kind: 'openConfirm' });
  assert.equal(model.stateOf('cleanup'), 'confirm');
  model.intent('cleanup', { kind: 'closeDialog' });
  assert.equal(model.stateOf('cleanup'), 'analyzed');
});

test('a group box ticks what it may, and clears it again; select all skips caution and blocked rows while clear all clears caution too', () => {
  const model = fresh();
  model.go('cleanup', 'analyzed');
  const state = (id: string): string => checks(model.view('cleanup'))[id] ?? 'gone';
  // Mixed turns on, then off; the group row follows its rows and leaves caution items alone.
  assert.equal(state('group:Windows'), 'mixed');
  let after = checks(model.intent('cleanup', { kind: 'toggle', row: 'group:Windows' }));
  assert.deepEqual(['cat:0', 'cat:4', 'cat:5', 'native:clipboard', 'native:winold', 'group:Windows'].map((id) => after[id]), ['on', 'on', 'on', 'on', 'off', 'on']);
  after = checks(model.intent('cleanup', { kind: 'toggle', row: 'group:Windows' }));
  assert.deepEqual(['cat:0', 'cat:4', 'cat:5', 'native:clipboard', 'native:winold', 'group:Windows'].map((id) => after[id]), ['off', 'off', 'off', 'off', 'off', 'off']);
  // Ticking the eligible rows of a category one by one turns the group row on by itself.
  assert.equal(state('group:Development & AI'), 'off');
  for (const id of ['npm/cache', 'pip/cache']) model.intent('cleanup', { kind: 'toggle', row: id });
  assert.equal(state('group:Development & AI'), 'mixed');
  model.intent('cleanup', { kind: 'toggle', row: 'cargo/registry' });
  assert.equal(state('group:Development & AI'), 'on');
  // Select all: caution rows keep what they had (Cookies was ticked, Windows.old was not), a blocked row stays off.
  const all = checks(model.intent('cleanup', { kind: 'selectAll', on: true }));
  assert.equal(all['native:clipboard'], 'on');
  assert.equal(all['native:winold'], 'off');
  assert.equal(all['native:cookies'], 'on');
  assert.equal(all['chrome/cache'], 'off');
  assert.equal(all['group:Browser'], 'on');
  assert.equal(all['group:Windows'], 'on');
  // Clear all clears caution rows too so nothing stays silently selected.
  const none = checks(model.intent('cleanup', { kind: 'selectAll', on: false }));
  assert.equal(none['native:cookies'], 'off', 'clear all clears caution rows too');
  assert.equal(none['group:Browser'], 'off');
  assert.equal(none['group:Windows'], 'off');
  // A group row with nothing to tick does nothing; select all is refused where `bulk` is off.
  model.go('cleanup', 'cancelled');
  assert.equal(model.intent('cleanup', { kind: 'selectAll', on: true }).rows.length, 0);
});

test('select all works in the Registry list too (every issue is eligible)', () => {
  const model = fresh();
  model.go('registry', 'analyzed');
  const reg = checks(model.intent('registry', { kind: 'selectAll', on: true }));
  assert.ok(Object.values(reg).every((c) => c === 'on'));
  assert.ok(Object.values(checks(model.intent('registry', { kind: 'selectAll', on: false }))).every((c) => c === 'off'));
});

test('Analyze is on over a finished report and starts a new analysis (Rust enables it when nothing runs)', () => {
  const model = fresh();
  for (const section of ['cleanup', 'developers'] as const) {
    model.go(section, 'report');
    assert.ok(model.view(section).actions.find((a) => a.id === 'analyze')?.enabled, `${section}: Analyze is on over the report`);
    model.intent(section, { kind: 'analyze' });
    assert.equal(model.stateOf(section), 'analyzing');
  }
});

test('Save as text… marks the report saved, only a report that can be saved, and only until it is left', () => {
  const model = fresh();
  model.go('cleanup', 'report');
  assert.equal(model.view('cleanup').report?.saved, null);
  assert.deepEqual(model.saveReport('cleanup').report?.saved, { text: 'Report saved.', ok: true });
  model.go('cleanup', 'report');
  assert.equal(model.view('cleanup').report?.saved, null, 'a report arrived at again starts unsaved');
  model.go('cleanup', 'analyzed');
  assert.equal(model.saveReport('cleanup').report, null, 'nothing to save without a report');
});

test('the mock keeps the sentinel switches it is given', () => {
  const model = fresh();
  const first = model.sentinel();
  assert.deepEqual([first.available, first.inTray, first.startWithWindows, first.watch], [true, true, false, false]);
  assert.ok(first.alerts.length >= 2, 'the fixture has recent alerts');
  const changed = model.setSentinel({ inTray: true, startWithWindows: true, watch: true, recordInstalls: false });
  assert.deepEqual([changed.startWithWindows, changed.watch], [true, true]);
  assert.deepEqual(changed.alerts, first.alerts, 'the switches do not touch the alerts');
});

test('automatic cleaning settings hold the schedule alone', () => {
  const model = fresh();
  const first = model.sentinel().auto;
  assert.deepEqual(first, { enabled: false, everyDays: 7 });
  const changed = model.setAutoClean({ enabled: true, everyDays: 1 }).auto;
  assert.deepEqual(changed, { enabled: true, everyDays: 1 });
});

test('remembering a confirmation counts remembered items and resets cleanly', () => {
  const model = fresh();
  assert.deepEqual(model.confirmations(), { remembered: 0 });
  model.go('cleanup', 'analyzed');
  const opened = model.intent('cleanup', { kind: 'openConfirm' });
  assert.equal(opened.dialog?.remember, false);
  const ticked = model.intent('cleanup', { kind: 'setRemember', on: true });
  assert.equal(ticked.dialog?.remember, true);
  model.intent('cleanup', { kind: 'setAck', on: true });
  model.intent('cleanup', { kind: 'confirm' });
  assert.equal(model.stateOf('cleanup'), 'cleaning');
  assert.ok(model.confirmations().remembered > 0);
  assert.deepEqual(model.resetConfirmations(), { remembered: 0 });
  assert.deepEqual(model.confirmations(), { remembered: 0 });
  model.go('cleanup', 'analyzed');
  assert.equal(model.intent('cleanup', { kind: 'openConfirm' }).dialog?.remember, false);
  model.go('developers', 'shortfall');
  assert.equal(model.intent('developers', { kind: 'setRemember', on: true }).dialog?.remember, null);
});
