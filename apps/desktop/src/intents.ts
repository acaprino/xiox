// Which intent a click sends: exactly the id tables of the view contract (plan, «The view contract»).
// A null means the id is not one the section sends; the page then sends nothing. Whether the intent
// is allowed right now is Rust's decision, never decided here.

import type { AnyIntent, DriveScanKind, OptionView, SectionId } from './types.ts';

const DRIVE_OPTION_TYPES: Readonly<Record<string, DriveScanKind>> = {
  driveTemp: 'temporary',
  driveLogs: 'logs',
  driveCaches: 'caches',
  driveReviewOnly: 'reviewOnly',
  driveDiskSage: 'diskSage',
};

/** Top bar action ids. `focus` is the focused row id, used by Storage's read-only row actions and by the program or install Programs acts on. */
export function actionIntent(s: SectionId, id: string, focus?: string | null, drive?: string): AnyIntent | null {
  switch (id) {
    case 'analyze': return s === 'cleanup' || s === 'developers' || s === 'storage' || s === 'programs' ? { kind: 'analyze' } : null;
    case 'analyzeAndClean': return s === 'cleanup' ? { kind: 'analyzeAndClean' } : null;
    case 'scan': return s === 'registry' ? { kind: 'scan' } : null;
    case 'clean':
      if (s === 'developers' && drive !== undefined) return { kind: 'openConfirm', drive };
      return s === 'cleanup' || s === 'developers' ? { kind: 'openConfirm' } : null;
    case 'fix': return s === 'registry' ? { kind: 'openFix' } : null;
    case 'cancel': return s === 'cleanup' || s === 'developers' || s === 'storage' ? { kind: 'cancel' } : null;
    case 'explore': return s === 'storage' && focus ? { kind: 'explore', row: focus } : null;
    case 'browseDrive': return s === 'storage' ? { kind: 'browseDrive' } : null;
    case 'up': return s === 'storage' ? { kind: 'up' } : null;
    case 'open': return s === 'storage' && focus ? { kind: 'openFolder', row: focus } : null;
    case 'addDev': return s === 'storage' && focus ? { kind: 'addToDevelopers', row: focus } : null;
    case 'uninstall': return s === 'programs' && focus ? { kind: 'openConfirm', row: focus, force: false } : null;
    case 'force': return s === 'programs' && focus ? { kind: 'openConfirm', row: focus, force: true } : null;
    case 'review': return s === 'programs' && focus ? { kind: 'review', row: focus } : null;
    case 'deleteLog': return s === 'programs' && focus ? { kind: 'deleteLog', row: focus } : null;
    case 'remove': return s === 'programs' ? { kind: 'openRemove' } : null;
    case 'close': return s === 'programs' ? { kind: 'closeDialog' } : null;
    default: return null;
  }
}

/** Dialog button ids. */
export function buttonIntent(s: SectionId, id: string): AnyIntent | null {
  switch (id) {
    case 'cancel': return { kind: 'closeDialog' };
    case 'previousFiles': return s === 'cleanup' ? { kind: 'reviewPage', next: false } : null;
    case 'nextFiles': return s === 'cleanup' ? { kind: 'reviewPage', next: true } : null;
    case 'continue': return s === 'cleanup' ? { kind: 'confirm' } : null;
    case 'clean': return s === 'developers' ? { kind: 'confirm' } : null;
    case 'permanent': return s === 'developers' ? { kind: 'permanent' } : null;
    case 'backup': return s === 'registry' ? { kind: 'fix', backup: true } : null;
    case 'nobackup': return s === 'registry' ? { kind: 'fix', backup: false } : null;
    case 'uninstall': return s === 'programs' ? { kind: 'confirm' } : null;
    case 'remove': return s === 'programs' ? { kind: 'confirm' } : null;
    default: return null;
  }
}

/**
 * Bar 2 option ids. `value` is what the control now holds: a boolean for a toggle, a number for a
 * number box or the selected index of a list, the chosen id for a choice. A list also takes the word
 * `remove` (its remove button); adding a folder is the `developers_add_root` command, not an intent.
 */
export function optionIntent(s: SectionId, o: OptionView, value: boolean | number | string | null): AnyIntent | null {
  if (o.kind === 'text') return null;
  if (s === 'cleanup') {
    if (o.id === 'onlyOld' && o.kind === 'toggle' && typeof value === 'boolean') return { kind: 'setOnlyOld', on: value };
    if (o.id === 'hideEmpty' && o.kind === 'toggle' && typeof value === 'boolean') return { kind: 'setHideEmpty', on: value };
    if (o.id === 'driveScan' && o.kind === 'toggle' && typeof value === 'boolean') return { kind: 'setDriveScan', on: value };
    const target = DRIVE_OPTION_TYPES[o.id];
    if (target !== undefined && o.kind === 'toggle' && typeof value === 'boolean') return { kind: 'setDriveType', target, on: value };
    if (o.id === 'keepList' && o.kind === 'button') return { kind: 'openKeepList' };
  } else if (s === 'registry') {
    const m = /^cat:(\d+)$/.exec(o.id);
    if (m && o.kind === 'toggle') return { kind: 'toggleCategory', index: Number(m[1]) };
  } else if (s === 'developers') {
    if (o.id === 'inactiveDays' && o.kind === 'number' && typeof value === 'number' && Number.isFinite(value)) return { kind: 'setInactiveDays', days: value };
    if (o.id === 'copyShare' && o.kind === 'number' && typeof value === 'number' && Number.isFinite(value)) return { kind: 'setCopyShare', percent: value };
    if (o.id === 'removeMode' && o.kind === 'choice' && (value === 'recycle' || value === 'permanent')) return { kind: 'setRemoveMode', mode: value };
    if (o.id === 'layout' && o.kind === 'choice' && (value === 'tree' || value === 'flat')) return { kind: 'setLayout', layout: value };
    if (o.id === 'scanRoots' && o.kind === 'toggle' && typeof value === 'boolean') return { kind: 'setScanRoots', on: value };
    if (o.id === 'embeddingGemma' && o.kind === 'toggle' && typeof value === 'boolean') return { kind: 'setEmbeddingGemma', on: value };
    if (o.id === 'roots' && o.kind === 'list') {
      if (value === 'remove') return { kind: 'removeRoot' };
      if (value === null || typeof value === 'number') return { kind: 'selectRoot', index: value };
    }
  } else if (s === 'programs' && o.kind === 'toggle' && typeof value === 'boolean') {
    if (o.id === 'showSystem') return { kind: 'setShowSystem', on: value };
    if (o.id === 'quiet') return { kind: 'setQuiet', on: value };
    if (o.id === 'backup') return { kind: 'setBackup', on: value };
    if (o.id === 'recycle') return { kind: 'setRecycle', on: value };
  }
  return null;
}

export function toggleIntent(s: SectionId, row: string, drive?: string): AnyIntent | null {
  if (s === 'developers' && drive !== undefined) return { kind: 'toggle', row, drive };
  return s === 'storage' ? null : { kind: 'toggle', row };
}

/**
 * A category of bar 2 that is a list of its own: Developers projects / worktrees / sessions. Cleanup shows all its categories in
 * one list and its bar 2 only scrolls to one (the page's own business, no intent).
 */
export function selectIntent(s: SectionId, nav: string): AnyIntent | null {
  if (s === 'developers' && (nav === 'projects' || nav === 'worktrees' || nav === 'copies' || nav === 'sessions')) return { kind: 'select', category: nav };
  if (s === 'storage' && (nav === 'highlights' || nav.startsWith('drive:'))) return { kind: 'select', target: nav };
  if (s === 'programs' && (nav === 'desktop' || nav === 'store' || nav === 'installs')) return { kind: 'select', category: nav };
  return null;
}

export function searchIntent(s: SectionId, text: string): AnyIntent | null {
  return s === 'cleanup' || s === 'programs' ? { kind: 'search', text } : null;
}

/** The check box at the top of the list: every section with ticks has one (Rust ticks what can be ticked, and never a «caution» item). */
export function bulkIntent(s: SectionId, on: boolean, drive?: string): AnyIntent | null {
  if (s === 'developers' && drive !== undefined) return { kind: 'selectAll', on, drive };
  return s === 'storage' ? null : { kind: 'selectAll', on };
}
