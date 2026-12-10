import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatAlertWhen, formatBytes, formatDuration, oneDate, oneWord, ramText, formatWhen } from '../src/format.ts';

test('formatBytes matches the engine sizes in English', () => {
  assert.equal(formatBytes(0), '0 B'); assert.equal(formatBytes(512), '512 B'); assert.equal(formatBytes(1023), '1023 B');
  assert.equal(formatBytes(2048), '2 KB'); assert.equal(formatBytes(3 * 2 ** 20), '3.0 MB'); assert.equal(formatBytes(10 * 2 ** 30), '10.00 GB');
});
test('formatDuration', () => {
  assert.equal(formatDuration(850), '850 ms'); assert.equal(formatDuration(12_300), '12 s');
  assert.equal(formatDuration(125_000), '2 min 05 s'); assert.equal(formatDuration(3_720_000), '1 h 02 min');
});
test('ramText rounds to whole GB', () => { assert.equal(ramText(33_930_000_000), 'RAM 32 GB'); });

test('a moment is written as the date and the time of this PC', () => {
  assert.equal(formatWhen(new Date(2026, 10, 29, 9, 5).getTime()), '2026-11-29 09:05');
});

test('recent alerts lead with their age and keep the exact local time', () => {
  const alert = new Date(2026, 10, 29, 9, 5).getTime();
  const date = '2026-11-29 09:05';
  const minute = 60_000;
  const hour = 60 * minute;
  const day = 24 * hour;
  assert.equal(formatAlertWhen(alert, alert + 2_000), `Just now (${date})`);
  assert.equal(formatAlertWhen(alert, alert + 2 * minute), `2 minutes ago (${date})`);
  assert.equal(formatAlertWhen(alert, alert + hour), `1 hour ago (${date})`);
  assert.equal(formatAlertWhen(alert, alert + 3 * day), `3 days ago (${date})`);
  assert.equal(formatAlertWhen(alert, alert + 7 * day), date);
  assert.equal(formatAlertWhen(alert, alert - minute), date);
});

test('a figure and its unit hold together as one word', () => {
  assert.equal(oneWord('32.76 GB'), '32.76\u00a0GB');
  assert.equal(oneWord('512'), '512');
});

test('a date of a cell stays on one line, and any other text is left free to wrap', () => {
  assert.equal(oneDate('2026-09-14'), '2026-\u206009-\u206014');
  assert.equal(oneDate('2026-11-29 09:05'), '2026-\u206011-\u206029\u00a009:05');
  for (const text of ['Merged into main', 'acme-api', '—', '']) assert.equal(oneDate(text), text);
});
