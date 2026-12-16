// The page's charts, composed of Sigrid's (`@acaprino/sigrid/chart`): the list as a map, in the inspector, and the ring of a report's
// categories. They are a module of their own so that entry, and Recharts under it, is loaded when a chart is first shown and not with
// the window (`lazy` in `inspector.tsx` and `report.tsx`). What they show is decided in `maps.ts`.
import { useMemo } from 'react';
import { useMedia } from '@acaprino/sigrid';
import { PieChart, Treemap } from '@acaprino/sigrid/chart';
import { Column, Text } from '@acaprino/sigrid/primitives';
import type { Controller } from '../controller.ts';
import { formatBytes } from '../format.ts';
import { actionIntent } from '../intents.ts';
import { mapParts, partPress, type Slice } from '../maps.ts';
import { currentFocus } from '../state.ts';
import type { SectionView } from '../types.ts';

/** The parts a map gives a tile of its own: the smaller ones are one tile, «Other», in their category. */
const MAP_TILES = 24;

/** What a press on a tile does, under the map; Storage's also says what its shares are of (the list's are of the whole drive). */
const MAP_HINT: Record<SectionView['section'], string> = {
  cleanup: 'A tile is an item, as large as what it would free. Press one to go to its row.',
  developers: 'A tile is a row of the list, as large as its size. Press one to go to its row.',
  storage: 'A tile is a folder or a file, as large as its size on disk; its share is of what the list shows. Press a folder to open it.',
  registry: '',
  programs: 'A tile is a row of the list, as large as its size. Press one to go to its row.',
};

/** The list as a map: a tile for each item with a size. A press enters a folder of Storage, and elsewhere takes the list to the row. */
export function ListMap({ c, view }: { c: Controller; view: SectionView }) {
  const parts = useMemo(() => mapParts(view), [view]);
  const tall = useMedia('(height >= 860px)');
  const busy = view.job !== null || c.drivePending(view.section);
  const focus = currentFocus(c.ui, view);
  return (
    <Column gap="md">
      <Treemap
        aria-label={`${view.title} by size`}
        items={parts}
        formatValue={formatBytes}
        maxItems={MAP_TILES}
        height={tall ? 360 : 240}
        // The levels are few and worth their totals; a legend of every part would only repeat the list.
        showLegend={parts.some((part) => part.kind !== undefined)}
        selected={parts.some((part) => part.id === focus) ? focus : null}
        onSelect={(id) => {
          if (busy) return;
          if (partPress(view, id) === 'explore') void c.send('storage', actionIntent('storage', 'explore', id));
          else c.showRow(id);
        }}
      />
      <Text variant="muted">{MAP_HINT[view.section]}</Text>
    </Column>
  );
}

/** Where the freed space was: a ring of the categories' shares, the total in its centre. */
export function CategoryRing({ slices }: { slices: Slice[] }) {
  const total = slices.reduce((sum, slice) => sum + slice.value, 0);
  return <PieChart aria-label="Total size by category" data={slices} formatValue={formatBytes} centerValue={formatBytes(total)} centerLabel="total" height={200} />;
}
