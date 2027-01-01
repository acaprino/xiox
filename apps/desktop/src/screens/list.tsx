// The list of the section: Sigrid's `DataTable` as a tree with a choice. The page draws the rows in the order of `state.ts` (`shownRows`: the
// order the user chose, children under their parent, nothing under a folded category) and sends what the user does as intents; it never
// flips a check itself. A category is a group row that stays in sight under the headings, a sub-heading with a box is a row of its own, a
// folder of the projects folds, and a project opens its folders to clean. The keys of the table are Sigrid's (arrows, Home, End, Left and
// Right to fold); the page takes only Space (tick) and Enter (the primary action).
import { useEffect, useMemo, useRef } from 'react';
import { DataTable, type DataColumn, type DataSelection, type DataSort } from '@acaprino/sigrid/table';
import { Avatar, Badge, Button, Cell, Cluster, Column, Icon, Spacer, Text } from '@acaprino/sigrid/primitives';
import { listKey } from '../commands.ts';
import type { Controller } from '../controller.ts';
import { formatBytes, oneDate, oneWord } from '../format.ts';
import { actionIntent, bulkIntent } from '../intents.ts';
import { keptColumns, nameLines, type ListRoom } from '../policy.ts';
import { activeSort, headerBytes, rowDepths, rowParents } from '../rows.ts';
import { bulkCheck, bulkLocked, currentFocus, foldedGroups } from '../state.ts';
import type { ColumnView, RowView, SectionView } from '../types.ts';
import { useListRoom } from './hooks.ts';

/** The least width of a column of words, in px: a short state («Merged into main») on one line, a sentence wraps inside it. */
const CELL_MIN_WIDTH = 144;

// Leave the rest to the path. Long reasons are also available in Details.
const FOUND_AS = 'Found as';
const LEFTOVER_WIDTHS = {
  mid: { [FOUND_AS]: 240, Size: 104 },
  wide: { [FOUND_AS]: 320, Size: 104 },
};

const sizeText = (row: RowView): string => (row.bytes !== null ? formatBytes(row.bytes) : (row.sizeText ?? '—'));

/** The level as a badge: recommended is a success, caution a warning, optional the plain badge. */
function Level({ level }: { level: NonNullable<RowView['level']> }) {
  const tone = level === 'recommended' ? 'success' : level === 'caution' ? 'warning' : level === 'danger' ? 'danger' : undefined;
  return <Badge tone={tone} variant={tone === undefined ? 'secondary' : undefined}>{level.charAt(0).toUpperCase() + level.slice(1)}</Badge>;
}

/** The name of a row, and under it what it is: the path or the reason, and, for a blocked row, first why it cannot be chosen. */
function Name({ c, row, withLevel, busy }: { c: Controller; row: RowView; withLevel: boolean; busy: boolean }) {
  return (
    <Column gap="xs">
      {row.storagePage ? (
        <Cluster wrap={false}>
          <Button variant="link" size="inline" disabled={busy}
            onAction={() => c.send('storage', { kind: 'turnPage', row: row.id })}>{row.name}</Button>
        </Cluster>
      ) : row.explorable ? (
        <Cluster wrap={false}>
          <Button
            variant="link" size="inline" aria-label={`Explore ${row.name}`} disabled={busy}
            onAction={() => c.send('storage', actionIntent('storage', 'explore', row.id))}
          ><Text truncate>{row.name}</Text></Button>
        </Cluster>
      ) : <Text variant={row.kind === 'header' ? 'strong' : 'body'} truncate>{row.name}</Text>}
      {nameLines(row).map((line) => (
        <Text key={line.warning ? 'why' : 'sub'} variant="muted" tone={line.warning ? 'warning' : undefined} truncate>{line.text}</Text>
      ))}
      {withLevel && row.level && row.kind !== 'group' ? <Cluster><Level level={row.level} /></Cluster> : null}
    </Column>
  );
}

/**
 * The category's line: its name and what is ticked in it, then how many files it holds and how much they add up to (one word: the
 * note beside it is what gives way in a narrow list, never the size onto two lines).
 */
function Group({ row, note, narrow }: { row: RowView; note: string; narrow: boolean }) {
  return (
    <Cell grow>
      <Cluster wrap={false} gap="md">
        <Text variant="strong">{row.name}</Text>
        {note && !narrow ? <Text variant="muted" truncate>{note}</Text> : null}
        <Spacer />
        {row.cells[0] && !narrow ? <Text variant="muted">{row.cells[0]}</Text> : null}
        {row.bytes !== null ? <Text>{oneWord(formatBytes(row.bytes))}</Text> : null}
      </Cluster>
    </Cell>
  );
}

/**
 * The columns the view says: a name, cells, a level, a size. A press on a heading asks for that order (the page puts the rows in it).
 * The list draws those its room keeps (`keptColumns`): narrow, the name with the level under it and the size, since a name needs room
 * to be read. A cell keeps its place in the row whether its column is drawn or not; a date in it stays on one line.
 */
function columnsOf(c: Controller, view: SectionView, room: ListRoom): DataColumn<RowView>[] {
  const narrow = room === 'narrow';
  const kept = new Set(keptColumns(view, room));
  let cell = 0;
  return view.columns.flatMap((column: ColumnView): DataColumn<RowView>[] => {
    const at = column.kind === 'cell' || column.kind === 'count' ? cell++ : -1;
    if (!kept.has(column)) return [];
    return [columnOf(c, view, column, at, narrow)];
  });
}

/** One column; `at` is the place of its text in a row's cells. */
function columnOf(c: Controller, view: SectionView, column: ColumnView, at: number, narrow: boolean): DataColumn<RowView> {
  const common = { id: column.title, header: column.title, label: column.title, sortValue: () => null };
  switch (column.kind) {
    case 'name': return { ...common, grow: true, cell: (row) => {
      const label = <Name c={c} row={row} withLevel={narrow} busy={view.job !== null} />;
      if (view.section !== 'programs' || !row.id.startsWith('p:')) return label;
      return (
        <Cluster wrap={false} gap="sm">
          <Avatar name={row.name} decorative size="sm" src={row.icon?.startsWith('data:image/png;base64,') ? row.icon : undefined}>
            <Icon name="package" />
          </Avatar>
          <Cell grow>{label}</Cell>
        </Cluster>
      );
    } };
    // A table laid out by its content gives a column of words the width of its longest one: «has own work» went onto three lines.
    case 'cell': return {
      ...common,
      minWidth: CELL_MIN_WIDTH,
      cell: (row) => <Text truncate={column.title === FOUND_AS}>{oneDate(row.cells[at] ?? '')}</Text>,
    };
    case 'count': return { ...common, align: 'end', cell: (row) => <Text>{row.cells[at] ?? ''}</Text> };
    case 'level': return { ...common, cell: (row) => (row.level && row.kind !== 'group' ? <Level level={row.level} /> : null) };
    case 'size': return {
      ...common,
      align: 'end',
      cell: (row) => <Text>{row.kind === 'header' ? bytesOfHeader(view, row) : ((view.section === 'storage' ? row.sizeText : null) ?? sizeText(row))}</Text>,
    };
  }
}

/** What the rows under a sub-heading add up to, in its own line. */
function bytesOfHeader(view: SectionView, row: RowView): string {
  const bytes = headerBytes(view.rows, row.id);
  return bytes === null ? '' : formatBytes(bytes);
}

/** The category the list is at: the last one whose line has reached the top, for the menu beside it. */
function categoryAt(box: HTMLElement): string | null {
  const head = box.querySelector('thead')?.getBoundingClientRect().bottom ?? box.getBoundingClientRect().top;
  let at: string | null = null;
  for (const group of box.querySelectorAll<HTMLElement>('tr[data-group]')) {
    if (group.getBoundingClientRect().top > head + 8) break;
    at = group.dataset['rowId'] ?? null;
  }
  return at;
}

/** Where a category really starts in the box, whatever a sticky line is doing: under the last row before it that does not stick. */
function categoryTop(box: HTMLElement, group: HTMLElement): number {
  let height = 0;
  let before: Element | null = group.previousElementSibling;
  while (before instanceof HTMLElement && before.hasAttribute('data-group')) {
    height += before.offsetHeight;
    before = before.previousElementSibling;
  }
  const edge = before instanceof HTMLElement ? before.getBoundingClientRect().bottom : (box.querySelector('thead')?.getBoundingClientRect().bottom ?? 0);
  return edge + height - box.getBoundingClientRect().top + box.scrollTop;
}

/** After a click on the menu the marked entry is the one clicked, however far the scroll gets (the last categories cannot reach the top). */
const PIN_MS = 900;

export function List({ c, view, rows }: { c: Controller; view: SectionView; rows: readonly RowView[] }) {
  const ui = c.ui;
  const parents = useMemo(() => rowParents(view.rows), [view]);
  const folded = foldedGroups(ui, view);
  const depths = useMemo(() => rowDepths(view.rows), [view]);
  const room = useListRoom(c, view);
  const narrow = room === 'narrow';
  const columns = useMemo(() => columnsOf(c, view, room), [c, view, room]);
  const focus = currentFocus(ui, view);
  const byId = useMemo(() => new Map(view.rows.map((r) => [r.id, r])), [view]);
  const busy = view.job !== null || c.drivePending(view.section);
  const check = bulkCheck(view);
  const active = activeSort(view.columns, ui.sort[view.section] ?? null);
  const sort: DataSort = active === null ? null : { column: active.column, descending: active.desc };
  const noteOf = (row: RowView): string => [view.nav.find((n) => n.id === row.id)?.note, row.why].filter(Boolean).join(' · ');

  const selection: DataSelection<RowView> = {
    isSelected: (row) => (row.check === 'none' ? null : row.check === 'on' ? true : row.check === 'mixed' ? 'mixed' : false),
    isDisabled: (row) => !row.enabled || busy,
    onSelectedChange: (row) => c.toggleRow(row.id, view),
    label: (row) => (row.kind === 'group' || row.kind === 'header' ? `${row.name}: tick or clear every item that can be ticked` : row.name),
    ...(view.bulk && bulkIntent(view.section, true) !== null
      ? {
        selectAll: check === 'on' ? true : check === 'mixed' ? ('mixed' as const) : false,
        onSelectAll: (checked: boolean) => { void c.send(view.section, bulkIntent(view.section, checked, view.drive)); },
        selectAllDisabled: check === 'none' || bulkLocked(view) || c.drivePending(view.section),
      }
      : {}),
  };

  const open = (row: RowView): boolean | undefined => {
    if (row.expanded !== undefined) return row.expanded;
    if (row.kind === 'group') return !folded.has(row.id);
    if (!parents.has(row.id)) return undefined;
    return row.kind === 'header' ? !folded.has(row.id) : ui.expanded.has(row.id);
  };

  // The details follow the row the focus is on, by keyboard too: the box tells which row took it.
  const element = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const here = element.current;
    if (here === null) return;
    const follow = (event: FocusEvent): void => {
      const id = event.target instanceof Element ? event.target.closest<HTMLElement>('tr[data-row-id]')?.dataset['rowId'] : undefined;
      const row = id === undefined ? undefined : byId.get(id);
      if (row !== undefined && row.kind !== 'group' && !(row.kind === 'header' && row.check === 'none' && !parents.has(row.id))) c.focusRow(row.id);
    };
    here.addEventListener('focusin', follow);
    return () => here.removeEventListener('focusin', follow);
  }, [c, byId, parents]);

  // The menu marks the category the list is at, and a click on it scrolls the list there.
  const pinned = useRef(0);
  useEffect(() => {
    const here = element.current;
    if (here === null) return;
    let frame = 0;
    const update = (): void => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (performance.now() < pinned.current) return;
        const id = categoryAt(here);
        if (id !== null) c.setSpy(id);
      });
    };
    const release = (): void => { pinned.current = 0; };
    here.addEventListener('scroll', update, { passive: true });
    here.addEventListener('wheel', release, { passive: true });
    here.addEventListener('touchmove', release, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      here.removeEventListener('scroll', update);
      here.removeEventListener('wheel', release);
      here.removeEventListener('touchmove', release);
    };
  }, [c, view.section]);
  useEffect(() => {
    const id = c.takeScroll();
    const here = element.current;
    const group = id === null ? null : here?.querySelector<HTMLElement>(`tr[data-group][data-row-id="${CSS.escape(id)}"]`);
    if (!here || !group) return;
    pinned.current = performance.now() + PIN_MS;
    const head = here.querySelector('thead')?.getBoundingClientRect().height ?? 0;
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    here.scrollTo({ top: Math.max(0, categoryTop(here, group) - head), behavior: reduced ? 'auto' : 'smooth' });
  });

  return (
    <DataTable
      fill
      virtual={view.section === 'storage' && rows.some((row) => row.expanded !== undefined)}
      aria-label={view.title}
      containerRef={element}
      columns={columns}
      columnWidths={room !== 'narrow' && columns.some((col) => col.id === FOUND_AS) ? LEFTOVER_WIDTHS[room] : undefined}
      rows={rows}
      rowId={(row) => row.id}
      sort={sort}
      onSortChange={(next) => c.sortBy(next?.column ?? active?.column ?? '')}
      current={focus}
      rowLevel={(row) => (depths.get(row.id) ?? 0) + 1}
      rowOpen={open}
      onRowOpenChange={(row, next) => c.setOpen(row, next)}
      isGroupRow={(row) => row.kind === 'group'}
      groupCell={(row) => <Group row={row} note={noteOf(row)} narrow={narrow} />}
      onRowPress={(row) => {
        const state = open(row);
        if (row.kind === 'group' || (row.kind === 'header' && state !== undefined)) c.setOpen(row, !state);
        else c.focusRow(row.id);
      }}
      selection={selection}
      onRowKeyDown={(row, event) => {
        if (row.explorable && event.target !== event.currentTarget) return;
        const act = listKey(event);
        if (act?.kind === 'primary') {
          event.preventDefault();
          if (row.storagePage && !busy) void c.send('storage', { kind: 'turnPage', row: row.id });
          else if (row.expanded !== undefined) c.setOpen(row, !row.expanded);
          else if (row.explorable && !busy) void c.send('storage', actionIntent('storage', 'explore', row.id));
          else c.primary(view);
        } else if (act?.kind === 'toggle') {
          event.preventDefault();
          if (row.check !== 'none' && row.enabled && !busy) c.toggleRow(row.id, view);
        }
      }}
    />
  );
}
