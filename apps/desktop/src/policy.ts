// Small pure decisions of the views, apart from the screens so that tests/policy.test.ts can state them: why an action is
// disabled, which action an empty list offers. (Whether a confirmation deletes for good is the view's `permanent`, not a reading of its words.)

import { hasMap } from './maps.ts';
import type { UiState } from './state.ts';
import type { ActionView, ColumnView, DialogView, OptionView, RowView, SectionView } from './types.ts';

/** A line under a row's name: what the row is, or, in the warning tone, why it cannot be chosen. */
export interface NameLine { text: string; warning: boolean }

/**
 * The lines under a row's name. A blocked row (dimmed, off, with a reason) says why first, and then still what it is (its path, its
 * description): a copy with work of its own is the one whose folder must be found. A reason that already holds that line says it once.
 */
export function nameLines(row: Pick<RowView, 'sub' | 'why' | 'muted' | 'enabled'>): NameLine[] {
  const why = row.muted && !row.enabled ? row.why : null;
  const lines: NameLine[] = why ? [{ text: why, warning: true }] : [];
  if (row.sub && !(why?.includes(row.sub) ?? false)) lines.push({ text: row.sub, warning: false });
  return lines;
}

type ChoiceOption = Extract<OptionView, { kind: 'choice' }>;

/** The layout of the list (Tree / Flat), a choice of the panel's header: Developers sends it, and only its projects have one. */
export function layoutChoice(view: Pick<SectionView, 'nav' | 'options'>): ChoiceOption | null {
  if (view.nav.find((n) => n.active)?.id !== 'projects') return null;
  return view.options.find((o): o is ChoiceOption => o.kind === 'choice' && o.id === 'layout') ?? null;
}

/** The layout as one small button beside Options, pressed for the flat list: its label, whether it is pressed, what a press asks for. */
export function flatToggle(layout: ChoiceOption): { label: string; pressed: boolean; next: string } {
  const flat = layout.value === 'flat';
  return { label: layout.choices.find((c) => c.id === 'flat')?.label ?? 'Flat', pressed: flat, next: flat ? 'tree' : 'flat' };
}

/**
 * The options the inspector shows: all of the section's, but the layout of the list (in the panel's header) and Registry's kinds
 * of issue, which are its categories in the sidebar.
 */
export function panelOptions(view: Pick<SectionView, 'nav' | 'section' | 'options'>): OptionView[] {
  const kinds = view.nav.length === 0 && view.section === 'registry';
  return view.options.filter((o) => !(kinds && o.kind === 'toggle') && !(o.kind === 'choice' && o.id === 'layout'));
}

/**
 * How many notices the section has: what Rust says about the view, the warnings of its analysis and, where the cleaned profile is
 * not the signed-in one (`profile`), that warning. They are never over the list: the header counts them and the inspector shows them.
 */
export function noticeCount(view: Pick<SectionView, 'notices' | 'warnings'>, profile: string | null = null): number {
  return view.notices.length + view.warnings.length + (profile === null ? 0 : 1);
}

/**
 * What the inspector shows of this view: what the person asked for, unless there is nothing of it here (the notices of a
 * section that has none, the map of a list with no sizes, anything beside a report, which has the whole content).
 */
export function inspectorKind(asked: UiState['inspector'], view: Pick<SectionView, 'rows' | 'report' | 'notices' | 'warnings'>, profile: string | null = null): UiState['inspector'] {
  if (view.report !== null) return null;
  if ((asked === 'notices' && noticeCount(view, profile) === 0) || (asked === 'map' && !hasMap(view))) return null;
  return asked;
}

/** The actions that start the work of a section: an empty list offers the one that is enabled. */
const START_ACTIONS: ReadonlySet<string> = new Set(['analyze', 'scan']);

/**
 * Whether the list holds what an analysis found. Cleanup lists its categories before anything is measured, so it has found
 * something once a row has a size; every other list is empty until its analysis.
 */
export function analysed(view: Pick<SectionView, 'section' | 'rows'>): boolean {
  return view.section === 'cleanup' ? view.rows.some((row) => row.bytes !== null) : view.rows.length > 0;
}

/**
 * The action the bar draws in the accent, one at most and never one that cannot be pressed: the primary one Rust names when it
 * can be pressed, else, while nothing has been found, the one that starts the work. None while a job runs or beside a report.
 */
export function accentedAction(view: Pick<SectionView, 'section' | 'rows' | 'actions' | 'job' | 'report'>): string | null {
  if (view.report !== null || view.job !== null) return null;
  const primary = view.actions.find((a) => a.primary);
  if (primary?.enabled) return primary.id;
  const start = view.actions.find((a) => START_ACTIONS.has(a.id) && a.enabled);
  return start !== undefined && !analysed(view) ? start.id : null;
}

/**
 * How much room the list has. `narrow` (a narrow window, or the inspector docked beside the list under 1200px) keeps the name and
 * the size, and the tools of the header are their icons; `mid` leaves out the long cells a row's Details already show; `wide`
 * (from 1440px, or from 1200px with nothing docked beside the list) shows every column.
 */
export type ListRoom = 'narrow' | 'mid' | 'wide';

export interface Widths { roomy: boolean; docks: boolean; roomyBeside: boolean; widest: boolean }

export function listRoom(widths: Widths, inspectorOpen: boolean): ListRoom {
  const beside = inspectorOpen && widths.docks;
  if (!widths.roomy || (beside && !widths.roomyBeside)) return 'narrow';
  return widths.widest || (widths.roomyBeside && !beside) ? 'wide' : 'mid';
}

/**
 * Sections whose cells are long text: a Registry key is as long as a path, the same on many rows, and in each row's Details. Where
 * the list is not wide it would take the room of the name and of the path under it, which is what tells one row from another.
 */
const LONG_CELLS: ReadonlySet<SectionView['section']> = new Set(['registry']);

/** The columns the list draws in the room it has, in the view's order. */
export function keptColumns(view: Pick<SectionView, 'section' | 'columns'>, room: ListRoom): ColumnView[] {
  if (room === 'narrow') return view.columns.filter((column) => column.kind === 'name' || column.kind === 'size');
  if (room === 'mid' && LONG_CELLS.has(view.section)) return view.columns.filter((column) => column.kind !== 'cell');
  return view.columns;
}

/** Actions shown in the window bar. Reports keep actions that work there. Storage keeps folder navigation in its panel. */
export function barActions(view: Pick<SectionView, 'section' | 'actions' | 'report'>): ActionView[] {
  if (view.report !== null) return view.actions.filter((action) => action.enabled);
  return view.section === 'storage' ? view.actions.filter((a) => !['addDev', 'up', 'browseDrive'].includes(a.id)) : view.actions;
}

/** Secondary Storage action placed in the panel toolbar once results are on screen. */
export function storageAddDevAction(view: Pick<SectionView, 'section' | 'actions'>): ActionView | null {
  return view.section === 'storage' ? (view.actions.find((a) => a.id === 'addDev') ?? null) : null;
}

/** The actions of Programs on the program or install the selection is on. */
const PROGRAM_ACTIONS: ReadonlySet<string> = new Set(['uninstall', 'force', 'review', 'deleteLog']);

/** Why an action cannot be pressed now, in a sentence; null when it can (or when a dialog covers the window anyway). */
export function disabledReason(view: SectionView, action: ActionView): string | null {
  if (action.enabled || view.dialog !== null) return null;
  if (view.job !== null) return `Wait for “${view.job.label}” to finish, or cancel it.`;
  const start = view.actions.find((a) => START_ACTIONS.has(a.id) && a.enabled);
  if (action.id === 'analyzeAndClean') {
    return start ? 'Select at least one item and untick items that require review.' : 'Wait for cleanup rules to load.';
  }
  if (view.section === 'storage' && (action.id === 'open' || action.id === 'addDev')) {
    return start ? `Run “${start.label}” first.` : 'Select an item first.';
  }
  // Programs acts on the program or install the selection is on: there is nothing to tick in its lists.
  if (view.section === 'programs' && PROGRAM_ACTIONS.has(action.id)) {
    return start && !analysed(view) ? `Run “${start.label}” first.` : 'There is nothing in this list.';
  }
  return start ? `Run “${start.label}” and tick at least one item first.` : 'Tick at least one item first.';
}

/** The action an empty list offers as a button: the enabled one that starts the section's work, if any. */
export function emptyAction(view: SectionView): ActionView | null {
  return view.actions.find((a) => START_ACTIONS.has(a.id) && a.enabled) ?? null;
}
