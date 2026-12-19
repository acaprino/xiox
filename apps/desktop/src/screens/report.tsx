// The report that replaces the list when a clean has finished (or was cancelled): what was freed, what was skipped or failed, and each
// item. It is drawn from the ReportView alone; the page adds the headings and the number formatting, and beside the categories' figures a
// ring of their shares (`charts.tsx`) where more than one freed something.
import { Fragment } from 'react';
import { useMedia } from '@acaprino/sigrid';
import { Disclosure, DescriptionList, Note } from '@acaprino/sigrid/components';
import { Button, Grid, Table, TableBody, TableCell, TableHead, TableHeader, TableRow, Text, TextList, Column, Section } from '@acaprino/sigrid/primitives';
import { Panel } from '@acaprino/sigrid/layout';
import type { Controller } from '../controller.ts';
import { formatBytes, formatDuration } from '../format.ts';
import { buttonIntent } from '../intents.ts';
import { categorySlices } from '../maps.ts';
import type { ReportLine, ReportView, SectionId } from '../types.ts';
import { Notice, noteTone } from './notices.tsx';

import { CategoryRing } from './charts.tsx';

const count = (n: number): string => n.toLocaleString('en-US');

/** Keep the item and reason visible at narrow widths, with the full path available in place. */
function Lines({ title, lines, compact }: { title: string; lines: ReportLine[]; compact: boolean }) {
  if (lines.length === 0) return null;
  return (
    <Section title={`${title} (${lines.length})`} level={3}>
      {compact ? (
        <Column gap="sm">
          {lines.map((line, at) => {
            const label = (
              <Text pre>
                <Text variant="strong">{line.item}</Text>
                {'\n'}
                <Text variant="muted">{line.why}</Text>
              </Text>
            );
            return line.path ? (
              <Disclosure key={at} label={label}>
                <DescriptionList items={[{ name: 'Path', value: line.path, code: true }]} />
              </Disclosure>
            ) : <Fragment key={at}>{label}</Fragment>;
          })}
        </Column>
      ) : (
        <Table aria-label={title}>
          <TableBody>
            {lines.map((line, at) => (
              <TableRow key={at}>
                <TableCell><Text truncate>{line.item}</Text></TableCell>
                <TableCell><Text truncate>{line.why}</Text></TableCell>
                <TableCell><Text mono truncate variant="muted">{line.path}</Text></TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </Section>
  );
}

export function Report({ c, section, report }: { c: Controller; section: SectionId; report: ReportView }) {
  const compact = !useMedia('(width >= 860px)');
  const slices = categorySlices(report.byCategory);
  const leftovers = section === 'programs';
  const removed = report.items.reduce((n, item) => n + item.removed, 0);
  const pending = report.items.reduce((n, item) => n + item.left, 0);
  return (
    <Panel
      title={report.title}
      actions={
        <>
          {report.canSave ? <Button variant="outline" size="sm" onClick={() => { void c.saveReport(section); }}>Save as text…</Button> : null}
          <Button size="sm" onClick={() => { void c.send(section, buttonIntent(section, 'cancel')); }}>Close</Button>
        </>
      }
    >
      <Column gap="lg" pad="lg">
        <DescriptionList
          aria-label="Result"
          items={[
            leftovers && { name: 'Removed from original location', value: count(removed) },
            leftovers && pending > 0 && { name: 'Pending restart', value: count(pending) },
            leftovers && { name: 'Skipped', value: count(report.skipped.length) },
            leftovers && { name: 'Failed', value: count(report.failed.length) },
            { name: leftovers ? 'Permanently deleted data' : 'Measured space freed', value: <Text variant="strong">{formatBytes(report.freedBytes)}</Text> },
            report.recycledBytes > 0 && {
              name: 'Sent to the Recycle Bin',
              value: <Text>{formatBytes(report.recycledBytes)} <Text variant="muted">· freed when the Recycle Bin is emptied</Text></Text>,
            },
            !leftovers && { name: 'Files deleted', value: count(report.files) },
            !leftovers && { name: 'Folders deleted', value: count(report.dirs) },
            { name: 'Duration', value: formatDuration(report.elapsedMs) },
          ]}
        />
        {report.cancelled ? <Note tone="warning" title="Cancelled">The clean stopped before the end.</Note> : null}
        {report.notes.map((note, at) => <Notice key={at} notice={note} />)}
        {report.saved === null ? null : <Note tone={noteTone(report.saved.ok ? 'ok' : 'warn')} title={report.saved.text} />}
        {/* What stayed comes right under the note that points to it, before the long list of categories. */}
        <Lines title="Failed" lines={report.failed} compact={compact || leftovers} />
        <Lines title="Skipped" lines={report.skipped} compact={compact || leftovers} />
        {report.byCategory.length === 0 ? null : (
          <Section title="By category" level={3}>
            <Grid>
              <Table aria-label="By category">
                <TableBody>
                  {report.byCategory.map(([name, bytes]) => (
                    <TableRow key={name}>
                      <TableCell><Text truncate>{name}</Text></TableCell>
                      <TableCell align="end">{formatBytes(bytes)}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
              {slices.length === 0 ? null : (
                <CategoryRing slices={slices} />
              )}
            </Grid>
          </Section>
        )}
        {leftovers && report.items.length > 0 ? (
          <Section title="Cleanup details" level={3}>
            <Column gap="md">
              {report.items.map((item, at) => (
                <Disclosure key={at} label={<Text pre>{item.name} ({count(item.lines.length)}){'\n'}<Text variant="muted">{item.note}</Text></Text>}>
                  <TextList items={item.lines.map((line, n) => <Text pre mono key={n}>{line}</Text>)} />
                </Disclosure>
              ))}
            </Column>
          </Section>
        ) : null}
        {leftovers || report.items.length === 0 ? null : (
          <Section title={`Items (${report.items.length})`} level={3}>
            <Table aria-label="Items">
              <TableHeader>
                <tr>
                  <TableHead>Item</TableHead>
                  <TableHead align="end">Freed</TableHead>
                  <TableHead align="end">Removed</TableHead>
                  <TableHead align="end">Left</TableHead>
                  <TableHead>Note</TableHead>
                </tr>
              </TableHeader>
              <TableBody>
                {report.items.map((item, at) => (
                  <TableRow key={at}>
                    <TableCell>
                      {item.lines.length === 0 ? <Text truncate>{item.name}</Text> : (
                        <Disclosure label={item.name}>
                          <TextList items={item.lines.map((line) => <Text mono key={line}>{line}</Text>)} />
                        </Disclosure>
                      )}
                    </TableCell>
                    <TableCell align="end">{formatBytes(item.freedBytes)}</TableCell>
                    <TableCell align="end">{count(item.removed)}</TableCell>
                    <TableCell align="end">{count(item.left)}</TableCell>
                    <TableCell><Text truncate variant="muted">{item.note ?? ''}</Text></TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </Section>
        )}
      </Column>
    </Panel>
  );
}
