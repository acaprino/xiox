// The content of a section: its panel (the title, what is chosen, Notices, Details and Options; under them the search and the layout of the list) and in it the
// list, the report that replaces it, or what stands in its place: nothing to show (with the action that starts the work), a wait, an error.
import { useEffect, useMemo, useRef, useState, type Ref } from 'react';
import { useFocusKept } from '@acaprino/sigrid/shell';
import { useMedia } from '@acaprino/sigrid';
import { Combobox, Empty, SearchField } from '@acaprino/sigrid/components';
import { Panel } from '@acaprino/sigrid/layout';
import { Button, Cell, Count, Icon, Progress, Tooltip, type IconName } from '@acaprino/sigrid/primitives';
import type { Controller } from '../controller.ts';
import { actionIntent, optionIntent, searchIntent } from '../intents.ts';
import { hasMap } from '../maps.ts';
import { disabledReason, emptyAction, flatToggle, layoutChoice, noticeCount, panelOptions, storageAddDevAction } from '../policy.ts';
import { foldedGroups, searching, shownRows } from '../state.ts';
import type { AppInfo, SectionView } from '../types.ts';
import { useAfter, useListRoom } from './hooks.ts';
import { List } from './list.tsx';
import { Report } from './report.tsx';

const SEARCH_DELAY_MS = 150;

/** The search box: the text being typed is the person's until the view agrees with it; the intent goes after a short pause. */
function Search({ c, view, field }: { c: Controller; view: SectionView; field: Ref<HTMLInputElement> }) {
  const search = view.search!;
  const [text, setText] = useState(search.value);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  // What Rust says wins when it changed and the box is not being typed in.
  useEffect(() => {
    if (document.activeElement !== (field as { current: HTMLInputElement | null }).current) setText(search.value);
  }, [search.value, field]);
  return (
    <SearchField
      ref={field}
      aria-label={search.placeholder}
      placeholder={search.placeholder}
      value={text}
      onValueChange={(next) => {
        setText(next);
        clearTimeout(timer.current);
        timer.current = setTimeout(() => { void c.send(view.section, searchIntent(view.section, next)); }, SEARCH_DELAY_MS);
      }}
    />
  );
}

/** The drive the list is of: Storage's drives, the drives of Developers' results, and in Cleanup the drives of the «All drives» folders. */
function DrivePicker({ c, view, insideFolder }: { c: Controller; view: SectionView; insideFolder: boolean }) {
  const storage = view.section === 'storage';
  if (!storage && view.section !== 'developers' && view.section !== 'cleanup') return null;

  const options = storage
    ? view.nav.filter((item) => item.id.startsWith('drive:')).map((item) => ({ value: item.id, label: item.name }))
    : (view.drives ?? []).map((drive) => ({ value: drive.id, label: drive.label }));
  if (options.length === 0) return null;

  const all = storage ? 'highlights' : 'all';
  const active = storage ? view.nav.find((item) => item.active)?.id : view.drive;
  const chosen = insideFolder ? null : active ?? all;
  return (
    <Cell grow>
      <Combobox
        aria-label="Filter by drive"
        placeholder={insideFolder ? 'Choose a drive' : 'All drives'}
        options={[{ value: all, label: 'All drives' }, ...options]}
        value={chosen}
        disabled={view.job !== null || view.dialog !== null || c.drivePending(view.section)}
        onValueChange={(next) => {
          const value = next ?? all;
          if (value === chosen) return;
          if (storage) void c.send('storage', { kind: 'select', target: value });
          else void c.send(view.section, { kind: 'setDrive', letter: value === all ? null : value });
        }}
      />
    </Cell>
  );
}

/**
 * A tool of the header that opens or switches something, named in words with its hint on hover; where the list is narrow it is its
 * icon alone, named by its label and its key (Sigrid's `Tooltip`, which a disabled button does not show), so that four tools do not
 * run onto two lines beside the title.
 */
function HeaderTool({ label, hint, icon, keys, count, pressed, compact, disabled = false, onClick }: {
  label: string; hint: string; icon: IconName; keys?: string; count?: number; pressed: boolean; compact: boolean; disabled?: boolean; onClick: () => void;
}) {
  if (!compact) {
    return <Button variant="ghost" size="sm" aria-pressed={pressed} disabled={disabled} title={keys ? `${hint} (${keys})` : hint} onClick={onClick}><Icon name={icon} />{label}{count === undefined ? null : <Count value={count} />}</Button>;
  }
  return (
    <Tooltip label={count === undefined ? label : `${label}: ${count}`} {...(keys ? { shortcut: keys } : {})}>
      <Button variant="ghost" size="icon-sm" aria-label={count === undefined ? label : `${label}: ${count}`} aria-pressed={pressed} disabled={disabled} onClick={onClick}><Icon name={icon} /></Button>
    </Tooltip>
  );
}

export function SectionScreen({ c, app, view, field }: { c: Controller; app: AppInfo | null; view: SectionView; field: Ref<HTMLInputElement> }) {
  const ui = c.ui;
  const { rows, folded } = useMemo(() => {
    const folded = foldedGroups(ui, view);
    return { rows: shownRows(ui, view, folded), folded };
  }, [ui, view, c.layout]);
  const blank = view.rows.length === 0 || view.empty !== null;
  const waiting = useAfter(blank && view.job !== null);
  const start = emptyAction(view);
  const groups = view.rows.filter((r) => r.kind === 'group');
  const anyOpen = groups.some((g) => !folded.has(g.id));
  const hasOptions = panelOptions(view).length > 0;
  const notices = noticeCount(view, app?.profileMismatch ?? null);
  const addDev = blank ? null : storageAddDevAction(view);
  const up = view.section === 'storage' ? view.actions.find((a) => a.id === 'up') : undefined;
  const browse = view.section === 'storage' ? view.actions.find((a) => a.id === 'browseDrive') : undefined;
  const location = view.section === 'storage' ? `${view.title} ${view.subtitle}` : view.section;
  useFocusKept(location);
  const layout = layoutChoice(view);
  // Beside Options in a wide window; under the header in a narrow one, whose row wraps (the header's does not, and would run off the page).
  const wide = useMedia('(width >= 860px)');
  const toggle = layout ? flatToggle(layout) : null;
  // Where the list is narrow (the inspector docked beside it) the tools of the header are their icons; in the row of tools under it
  // the layout keeps its word.
  const compact = useListRoom(c, view) === 'narrow';
  const flatTool = (inHeader: boolean) => (layout && toggle ? (
    <HeaderTool
      label={toggle.label} icon="bulletList" pressed={toggle.pressed} disabled={!layout.enabled} compact={inHeader && compact}
      hint="Every project in one list, with its full path: the order by size runs over the whole list"
      onClick={() => { void c.send(view.section, optionIntent(view.section, layout, toggle.next)); }}
    />
  ) : null);

  if (view.report !== null) return <Report c={c} section={view.section} report={view.report} />;

  const tools = (
    <>
      <DrivePicker c={c} view={view} insideFolder={up !== undefined} />
      {browse ? (
        <Button variant="outline" size="sm" disabled={!browse.enabled || c.drivePending(view.section)}
          onAction={() => c.send('storage', actionIntent('storage', browse.id))}>{browse.label}</Button>
      ) : null}
      {up ? (
        <>
          <Button variant="outline" size="sm" disabled={!up.enabled || c.drivePending(view.section)} onAction={() => c.send('storage', actionIntent('storage', up.id))}>{up.label}</Button>
          <Button variant="ghost" size="sm" onAction={() => c.show('cleanup')}>Open Cleanup for all locations</Button>
        </>
      ) : null}
      {view.search ? <Cell grow><Search c={c} view={view} field={field} /></Cell> : null}
      {groups.length >= 2 ? (
        <Button variant="outline" size="sm" disabled={searching(view)} onClick={() => c.foldAll(anyOpen)}>{anyOpen ? 'Fold all' : 'Open all'}</Button>
      ) : null}
      {addDev ? (
        <Button
          variant="outline" size="sm" disabled={!addDev.enabled || c.drivePending(view.section)}
          title={disabledReason(view, addDev) ?? 'Add the selected folder to Developers search roots'}
          onClick={() => { c.runAction(view, addDev.id); }}
        >{addDev.label}</Button>
      ) : null}
      {wide ? null : flatTool(false)}
    </>
  );
  return (
    <Panel
      title={view.title}
      subtitle={view.subtitle}
      actions={
        <>
          {wide ? flatTool(true) : null}
          {notices > 0 ? (
            <HeaderTool label="Notices" icon="alert" keys="n" count={notices} hint="What this section says about its list: warnings, limits, timings" compact={compact}
              pressed={ui.inspector === 'notices'} onClick={() => c.toggleInspector('notices')} />
          ) : null}
          <HeaderTool label="Details" icon="info" keys="i" hint="The details of the selected row" compact={compact}
            pressed={ui.inspector === 'details'} onClick={() => c.toggleInspector('details')} />
          {hasMap(view) ? (
            <HeaderTool label="Map" icon="stats" keys="m" hint="The list as a map: each item as large as its size" compact={compact}
              pressed={ui.inspector === 'map'} onClick={() => c.toggleInspector('map')} />
          ) : null}
          {hasOptions ? (
            <HeaderTool label="Options" icon="settings" keys="o" hint="The options of this section" compact={compact}
              pressed={ui.inspector === 'options'} onClick={() => c.toggleInspector('options')} />
          ) : null}
        </>
      }
      tools={tools}
    >
      {blank ? (
        <Empty
          fill
          title={waiting ? view.job?.label : (view.empty?.title ?? 'Nothing to show')}
          description={waiting ? (view.job?.detail ?? undefined) : (view.empty?.text ?? 'Nothing to show.')}
          action={waiting
            ? <Progress inline aria-label={view.job?.label ?? 'Working'} value={view.job ? Math.round(view.job.fraction * 100) : null} />
            : start === null || up !== undefined ? undefined : <Button variant="outline" onClick={() => { void c.send(view.section, actionIntent(view.section, start.id)); }}>{start.label}</Button>}
        />
      ) : <List key={location} c={c} view={view} rows={rows} />}
    </Panel>
  );
}
