// Which intent a click sends: exactly the id tables of the view contract (plan, «The view contract»).
// A null means the id is not one the section sends; the page then sends nothing. Whether the intent
// is allowed right now is Rust's decision, never decided here.

import type { AnyIntent, CleanupIntent, DriveSearchIntent, OptionView, SectionId, SectionView } from './types.ts';

export function driveSearch(action: DriveSearchIntent): CleanupIntent {
  return { kind: 'driveSearch', action };
}

export function isDriveSearch(view: SectionView): boolean {
  return view.section === 'cleanup' && view.actions.some((action) => action.id === 'backGlobal');
}

/** Top bar action ids. `focus` is the focused row id, used by Storage's read-only row actions. */
export function actionIntent(s: SectionId, id: string, focus?: string | null, drive?: string): AnyIntent | null {
  switch (id) {
    case 'analyze': return s === 'cleanup' || s === 'developers' || s === 'storage' ? { kind: 'analyze' } : null;
    case 'openGlobal': return s === 'cleanup' ? driveSearch({ kind: 'open' }) : null;
    case 'backGlobal': return s === 'cleanup' ? driveSearch({ kind: 'back' }) : null;
    case 'moreGlobal': return s === 'cleanup' ? driveSearch({ kind: 'more' }) : null;
    case 'rescanGlobal': return s === 'cleanup' ? driveSearch({ kind: 'analyze' }) : null;
    case 'cleanGlobal': return s === 'cleanup' ? driveSearch({ kind: 'review' }) : null;
    case 'cancelGlobal': return s === 'cleanup' ? driveSearch({ kind: 'cancel' }) : null;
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
    default: return null;
  }
}

/** Dialog button ids. */
export function buttonIntent(s: SectionId, id: string, global = false): AnyIntent | null {
  switch (id) {
    case 'cancel': return global ? driveSearch({ kind: 'dismiss' }) : { kind: 'closeDialog' };
    case 'confirmGlobal': return s === 'cleanup' ? driveSearch({ kind: 'confirm' }) : null;
    case 'previousGlobalFiles': return s === 'cleanup' ? driveSearch({ kind: 'reviewPage', next: false }) : null;
    case 'nextGlobalFiles': return s === 'cleanup' ? driveSearch({ kind: 'reviewPage', next: true }) : null;
    case 'continue': return s === 'cleanup' ? { kind: 'confirm' } : null;
    case 'clean': return s === 'developers' ? { kind: 'confirm' } : null;
    case 'permanent': return s === 'developers' ? { kind: 'permanent' } : null;
    case 'backup': return s === 'registry' ? { kind: 'fix', backup: true } : null;
    case 'nobackup': return s === 'registry' ? { kind: 'fix', backup: false } : null;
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
    if (o.id === 'roots' && o.kind === 'list') {
      if (value === 'remove') return { kind: 'removeRoot' };
      if (value === null || typeof value === 'number') return { kind: 'selectRoot', index: value };
    }
  }
  return null;
}

export function toggleIntent(s: SectionId, row: string, drive?: string): AnyIntent | null {
  if (s === 'cleanup' && row.startsWith('global:')) return driveSearch({ kind: 'toggle', row });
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
  return null;
}

export function searchIntent(s: SectionId, text: string, global = false): AnyIntent | null {
  if (s !== 'cleanup') return null;
  return global ? driveSearch({ kind: 'search', text }) : { kind: 'search', text };
}

/** The check box at the top of the list: every section with ticks has one (Rust ticks what can be ticked, and never a «caution» item). */
export function bulkIntent(s: SectionId, on: boolean, drive?: string): AnyIntent | null {
  if (s === 'developers' && drive !== undefined) return { kind: 'selectAll', on, drive };
  return s === 'storage' ? null : { kind: 'selectAll', on };
}
