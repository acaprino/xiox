import { test } from 'node:test';
import assert from 'node:assert/strict';
import { actionIntent, bulkIntent, buttonIntent, optionIntent, searchIntent, selectIntent, toggleIntent } from '../src/intents.ts';
import type { OptionView } from '../src/types.ts';

const toggle = (id: string): OptionView => ({ kind: 'toggle', id, label: id, on: false, enabled: true, hint: null });
const choice = (id: string): OptionView => ({ kind: 'choice', id, label: id, value: '', choices: [], enabled: true });
const number = (id: string): OptionView => ({ kind: 'number', id, label: id, value: 30, min: 1, max: 365, enabled: true });
const list = (id: string): OptionView => ({
  kind: 'list', id, label: id, items: [], selected: null, enabled: true, addLabel: 'Add', removeLabel: 'Remove', empty: '',
});
const buttonOption = (id: string): OptionView => ({ kind: 'button', id, label: id, enabled: true, hint: null });

test('full-disk options and file review pages map to unified Cleanup intents', () => {
  assert.deepEqual(optionIntent('cleanup', toggle('driveScan'), true), { kind: 'setDriveScan', on: true });
  assert.deepEqual(optionIntent('cleanup', toggle('driveScan'), false), { kind: 'setDriveScan', on: false });
  assert.deepEqual(optionIntent('cleanup', toggle('driveTemp'), true), { kind: 'setDriveType', target: 'temporary', on: true });
  assert.deepEqual(optionIntent('cleanup', toggle('driveLogs'), false), { kind: 'setDriveType', target: 'logs', on: false });
  assert.deepEqual(optionIntent('cleanup', toggle('driveCaches'), true), { kind: 'setDriveType', target: 'caches', on: true });
  assert.deepEqual(optionIntent('cleanup', toggle('driveReviewOnly'), true), { kind: 'setDriveType', target: 'reviewOnly', on: true });
  assert.deepEqual(optionIntent('cleanup', toggle('driveDiskSage'), true), { kind: 'setDriveType', target: 'diskSage', on: true });
  assert.equal(optionIntent('developers', toggle('driveDiskSage'), true), null);
  assert.deepEqual(toggleIntent('cleanup', 'drive:1:0'), { kind: 'toggle', row: 'drive:1:0' });
  assert.deepEqual(buttonIntent('cleanup', 'previousFiles'), { kind: 'reviewPage', next: false });
  assert.deepEqual(buttonIntent('cleanup', 'nextFiles'), { kind: 'reviewPage', next: true });
  assert.equal(optionIntent('storage', toggle('driveScan'), true), null);
  assert.equal(actionIntent('cleanup', 'openGlobal'), null);
  assert.equal(buttonIntent('cleanup', 'confirmGlobal'), null);
});

test('actions, buttons and options map to their section\'s intent', () => {
  // Top bar actions.
  assert.deepEqual(actionIntent('cleanup', 'analyze'), { kind: 'analyze' });
  assert.deepEqual(actionIntent('cleanup', 'analyzeAndClean'), { kind: 'analyzeAndClean' });
  for (const other of ['developers', 'programs', 'storage', 'registry'] as const) {
    assert.equal(actionIntent(other, 'analyzeAndClean'), null);
  }
  assert.deepEqual(actionIntent('developers', 'analyze'), { kind: 'analyze' });
  assert.deepEqual(actionIntent('storage', 'analyze'), { kind: 'analyze' });
  assert.deepEqual(actionIntent('registry', 'scan'), { kind: 'scan' });
  assert.deepEqual(actionIntent('cleanup', 'clean'), { kind: 'openConfirm' });
  assert.deepEqual(actionIntent('developers', 'clean'), { kind: 'openConfirm' });
  assert.deepEqual(actionIntent('registry', 'fix'), { kind: 'openFix' });
  assert.deepEqual(actionIntent('cleanup', 'cancel'), { kind: 'cancel' });
  assert.deepEqual(actionIntent('developers', 'cancel'), { kind: 'cancel' });
  assert.deepEqual(actionIntent('storage', 'cancel'), { kind: 'cancel' });
  assert.deepEqual(actionIntent('storage', 'open', 'hl:downloads'), { kind: 'openFolder', row: 'hl:downloads' });
  assert.equal(actionIntent('storage', 'open', null), null);
  assert.deepEqual(actionIntent('storage', 'explore', 'dir:C:2'), { kind: 'explore', row: 'dir:C:2' });
  assert.equal(actionIntent('storage', 'explore', null), null);
  assert.deepEqual(actionIntent('storage', 'up'), { kind: 'up' });
  assert.deepEqual(actionIntent('storage', 'addDev', 'dir:C:0'), { kind: 'addToDevelopers', row: 'dir:C:0' });
  assert.equal(actionIntent('storage', 'addDev', null), null);
  // An id that belongs to another section, or to none, sends nothing.
  assert.equal(actionIntent('registry', 'analyze'), null);
  assert.equal(actionIntent('cleanup', 'scan'), null);
  assert.equal(actionIntent('cleanup', 'fix'), null);
  assert.equal(actionIntent('registry', 'clean'), null);
  assert.equal(actionIntent('storage', 'clean'), null);
  assert.equal(actionIntent('developers', 'nothing'), null);

  // Dialog buttons.
  for (const s of ['cleanup', 'registry', 'developers'] as const) assert.deepEqual(buttonIntent(s, 'cancel'), { kind: 'closeDialog' });
  assert.deepEqual(buttonIntent('cleanup', 'continue'), { kind: 'confirm' });
  assert.deepEqual(buttonIntent('developers', 'clean'), { kind: 'confirm' });
  assert.deepEqual(buttonIntent('developers', 'permanent'), { kind: 'permanent' });
  assert.deepEqual(buttonIntent('registry', 'backup'), { kind: 'fix', backup: true });
  assert.deepEqual(buttonIntent('registry', 'nobackup'), { kind: 'fix', backup: false });
  assert.equal(buttonIntent('developers', 'continue'), null);
  assert.equal(buttonIntent('cleanup', 'clean'), null);
  assert.equal(buttonIntent('registry', 'continue'), null);
  assert.equal(buttonIntent('cleanup', 'permanent'), null);
  assert.equal(buttonIntent('cleanup', 'nothing'), null);

  // Options.
  assert.deepEqual(optionIntent('cleanup', toggle('onlyOld'), true), { kind: 'setOnlyOld', on: true });
  assert.deepEqual(optionIntent('cleanup', toggle('onlyOld'), false), { kind: 'setOnlyOld', on: false });
  assert.deepEqual(optionIntent('cleanup', toggle('hideEmpty'), true), { kind: 'setHideEmpty', on: true });
  assert.deepEqual(optionIntent('cleanup', toggle('hideEmpty'), false), { kind: 'setHideEmpty', on: false });
  assert.deepEqual(optionIntent('cleanup', buttonOption('keepList'), null), { kind: 'openKeepList' });
  assert.deepEqual(optionIntent('registry', toggle('cat:2'), true), { kind: 'toggleCategory', index: 2 });
  assert.deepEqual(optionIntent('registry', toggle('cat:12'), false), { kind: 'toggleCategory', index: 12 });
  assert.equal(optionIntent('registry', toggle('cat:x'), true), null);
  assert.equal(optionIntent('registry', toggle('cat:'), true), null);
  assert.deepEqual(optionIntent('developers', number('inactiveDays'), 45), { kind: 'setInactiveDays', days: 45 });
  assert.deepEqual(optionIntent('developers', number('copyShare'), 60), { kind: 'setCopyShare', percent: 60 });
  assert.equal(optionIntent('developers', number('copyShare'), 'x'), null);
  assert.equal(optionIntent('developers', number('inactiveDays'), Number.NaN), null);
  assert.equal(optionIntent('developers', number('inactiveDays'), 'x'), null);
  const removeMode = choice('removeMode');
  assert.deepEqual(optionIntent('developers', removeMode, 'permanent'), { kind: 'setRemoveMode', mode: 'permanent' });
  assert.deepEqual(optionIntent('developers', removeMode, 'recycle'), { kind: 'setRemoveMode', mode: 'recycle' });
  assert.equal(optionIntent('developers', removeMode, 'delete'), null);
  const layout = choice('layout');
  assert.deepEqual(optionIntent('developers', layout, 'flat'), { kind: 'setLayout', layout: 'flat' });
  assert.deepEqual(optionIntent('developers', layout, 'tree'), { kind: 'setLayout', layout: 'tree' });
  assert.equal(optionIntent('developers', layout, 'grid'), null);
  assert.deepEqual(optionIntent('developers', toggle('scanRoots'), true), { kind: 'setScanRoots', on: true });
  assert.deepEqual(optionIntent('developers', toggle('embeddingGemma'), true), { kind: 'setEmbeddingGemma', on: true });
  assert.equal(optionIntent('developers', toggle('embeddingGemma'), 'true'), null);
  assert.equal(optionIntent('cleanup', toggle('embeddingGemma'), true), null);
  assert.deepEqual(optionIntent('developers', list('roots'), 1), { kind: 'selectRoot', index: 1 });
  assert.deepEqual(optionIntent('developers', list('roots'), null), { kind: 'selectRoot', index: null });
  assert.deepEqual(optionIntent('developers', list('roots'), 'remove'), { kind: 'removeRoot' });
  assert.equal(optionIntent('developers', list('roots'), 'add'), null);
  // Unknown ids, ids of another section and text options send nothing.
  assert.equal(optionIntent('cleanup', toggle('nothing'), true), null);
  assert.equal(optionIntent('cleanup', toggle('scanRoots'), true), null);
  assert.equal(optionIntent('registry', toggle('onlyOld'), true), null);
  assert.equal(optionIntent('developers', toggle('onlyOld'), true), null);
  assert.equal(optionIntent('storage', toggle('onlyOld'), true), null);
  assert.equal(optionIntent('cleanup', { kind: 'text', text: 'x', tone: 'info', hint: null }, null), null);
});

test('rows, categories, search and bulk selection map to their section\'s intent', () => {
  for (const s of ['cleanup', 'registry', 'developers'] as const) {
    assert.deepEqual(toggleIntent(s, 'row:1'), { kind: 'toggle', row: 'row:1' });
  }
  assert.equal(toggleIntent('storage', 'hl:pagefile'), null, 'Storage is read-only');
  assert.equal(selectIntent('cleanup', 'cat:browser'), null, 'Cleanup lists every category: its menu only scrolls');
  assert.deepEqual(selectIntent('developers', 'worktrees'), { kind: 'select', category: 'worktrees' });
  assert.deepEqual(selectIntent('developers', 'projects'), { kind: 'select', category: 'projects' });
  assert.deepEqual(selectIntent('developers', 'sessions'), { kind: 'select', category: 'sessions' });
  assert.deepEqual(selectIntent('developers', 'copies'), { kind: 'select', category: 'copies' });
  assert.equal(selectIntent('developers', 'cat:browser'), null);
  assert.deepEqual(selectIntent('storage', 'highlights'), { kind: 'select', target: 'highlights' });
  assert.deepEqual(selectIntent('storage', 'drive:C'), { kind: 'select', target: 'drive:C' });
  assert.equal(selectIntent('storage', ''), null);
  assert.equal(selectIntent('registry', 'x'), null);

  assert.deepEqual(searchIntent('cleanup', 'temp'), { kind: 'search', text: 'temp' });
  assert.equal(searchIntent('registry', 'x'), null);
  assert.equal(searchIntent('developers', 'x'), null);
  assert.equal(searchIntent('storage', 'x'), null);

  assert.deepEqual(bulkIntent('registry', true), { kind: 'selectAll', on: true });
  assert.deepEqual(bulkIntent('developers', false), { kind: 'selectAll', on: false });
  assert.deepEqual(bulkIntent('cleanup', true), { kind: 'selectAll', on: true });
  assert.equal(bulkIntent('storage', true), null);
});

test('developer actions carry the drive shown when the action was chosen', () => {
  assert.deepEqual(actionIntent('developers', 'clean', null, 'D'), { kind: 'openConfirm', drive: 'D' });
  assert.deepEqual(bulkIntent('developers', false, 'D'), { kind: 'selectAll', on: false, drive: 'D' });
  assert.deepEqual(toggleIntent('developers', 'p:1', 'D'), { kind: 'toggle', row: 'p:1', drive: 'D' });
});

test('Programs acts on the program or install the selection is on, and asks its questions with its own buttons', () => {
  const row = 'p:HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Zapper';
  const cases: [string, string | null, unknown][] = [
    ['analyze', null, { kind: 'analyze' }],
    ['uninstall', row, { kind: 'openConfirm', row, force: false }],
    ['force', row, { kind: 'openConfirm', row, force: true }],
    ['review', 'l:1', { kind: 'review', row: 'l:1' }],
    ['deleteLog', 'l:1', { kind: 'deleteLog', row: 'l:1' }],
    ['remove', null, { kind: 'openRemove' }],
    ['close', null, { kind: 'closeDialog' }],
    // Without a row under the selection there is nothing to act on.
    ['uninstall', null, null],
    ['review', null, null],
  ];
  for (const [id, focus, want] of cases) assert.deepEqual(actionIntent('programs', id, focus), want, `${id} on ${focus}`);
  assert.equal(actionIntent('cleanup', 'uninstall', row), null, 'only Programs uninstalls');
  assert.deepEqual(buttonIntent('programs', 'uninstall'), { kind: 'confirm' });
  assert.deepEqual(buttonIntent('programs', 'remove'), { kind: 'confirm' });
  assert.deepEqual(buttonIntent('programs', 'cancel'), { kind: 'closeDialog' });
  assert.equal(buttonIntent('developers', 'remove'), null);
  assert.deepEqual(optionIntent('programs', toggle('showSystem'), true), { kind: 'setShowSystem', on: true });
  assert.deepEqual(optionIntent('programs', toggle('quiet'), false), { kind: 'setQuiet', on: false });
  assert.deepEqual(optionIntent('programs', toggle('backup'), false), { kind: 'setBackup', on: false });
  assert.deepEqual(optionIntent('programs', toggle('recycle'), true), { kind: 'setRecycle', on: true });
  assert.equal(optionIntent('programs', toggle('driveScan'), true), null);
  assert.deepEqual(selectIntent('programs', 'store'), { kind: 'select', category: 'store' });
  assert.deepEqual(selectIntent('programs', 'installs'), { kind: 'select', category: 'installs' });
  assert.equal(selectIntent('programs', 'projects'), null);
  assert.deepEqual(searchIntent('programs', 'zap'), { kind: 'search', text: 'zap' });
  assert.deepEqual(toggleIntent('programs', 'x:0'), { kind: 'toggle', row: 'x:0' });
  assert.deepEqual(bulkIntent('programs', true), { kind: 'selectAll', on: true });
});
