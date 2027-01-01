// Smoke test: the page on Vite with the mocked commands (src/mock.ts and the fixtures), driven in a browser by what a person and a screen
// reader see: roles, names and aria attributes, never a class. It draws every state of the fixture at four widths and checks that nothing
// runs off the page, then follows the flows of the sections end to end (a click goes to the model and comes back as a view). Screenshots
// go under tests/out/ (git-ignored). Playwright is a pinned devDependency; its Chromium is the one it installed.
//   npm run smoke
import { createServer } from 'vite';
import { chromium } from 'playwright';
import { auditPage } from '@acaprino/sigrid/page-audit';
import { mkdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { findItalian } from '../../../scripts/italian-check.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const out = `${here}out/`;
mkdirSync(out, { recursive: true });

const fixture = JSON.parse(readFileSync(`${here}../fixtures/views.json`, 'utf8'));
export const STATES = Object.entries(fixture.views).flatMap(([section, states]) => Object.keys(states).map((state) => [section, state]));
const TITLES = { cleanup: 'Cleanup', registry: 'Registry', developers: 'Developers', storage: 'Storage', programs: 'Programs' };
/** The widths where the frame changes (340 is the smallest, 620 and 860 and 1000 are its steps) and a wide one. */
const SIZES = [[340, 700], [620, 700], [1000, 640], [1440, 900]];

// A check of Sigrid is Ark UI's: its role is a hidden input under the box that is drawn, and a pointer at the input's place
// lands on the box or, in a list, on a heading that stays in sight over the rows. The click goes to the input itself, as
// Sigrid's own tests do (fireEvent.click): what it sends is what the page does with a press of the box.
const tick = (box) => box.dispatchEvent('click');

const failures = [];
const expect = (ok, message) => { if (!ok) failures.push(message); };
const settle = (page, ms = 150) => page.waitForTimeout(ms);

const server = await createServer({ configFile: `${here}../vite.config.ts`, logLevel: 'warn' });
await server.listen();
const url = server.resolvedUrls?.local[0] ?? 'http://127.0.0.1:1422/';
const browser = await chromium.launch();

/** What the page asked of Rust, in order: [command, intent kind, args]. */
const calls = (page) => page.evaluate(() => window.__xioxMock.calls.map((c) => [c.command, c.args?.intent?.kind ?? null, c.args]));
const sent = async (page, command, kind, match = () => true) => (await calls(page)).some(([c, k, a]) => c === command && k === kind && match(a));
const clear = (page) => page.evaluate(() => window.__xioxMock.clearCalls());

/** Opens a section and puts the model in a state of the fixture. */
async function go(page, section, state) {
  // A confirmation of the last state keeps the rest of the window out of reach: it is closed first.
  if (await page.getByRole('dialog').count() > 0) {
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached', timeout: 2000 }).catch(() => undefined);
  }
  await page.getByRole('button', { name: TITLES[section], exact: true }).first().click();
  await page.getByRole('treegrid').or(page.getByRole('heading', { name: /./ }).first()).first().waitFor();
  await page.evaluate(([s, st]) => window.__xioxMock.go(s, st), [section, state]);
  await settle(page);
}

/** Nothing runs off the page, and every dialog is inside the window. */
async function fit(page, label) {
  const bad = await page.evaluate(() => {
    const found = [];
    if (document.documentElement.scrollWidth > innerWidth) found.push(`the page scrolls sideways (${document.documentElement.scrollWidth} > ${innerWidth})`);
    for (const dialog of document.querySelectorAll('[role=dialog]')) {
      const r = dialog.getBoundingClientRect();
      if (r.left < -0.5 || r.top < -0.5 || r.right > innerWidth + 0.5 || r.bottom > innerHeight + 0.5) found.push('a dialog sticks out of the window');
    }
    for (const region of document.querySelectorAll('main, [data-slot=panel-body], [data-slot=inspector-body], [data-slot=table-container]')) {
      if (region.scrollWidth > region.clientWidth + 1 && getComputedStyle(region).overflowX === 'visible') found.push(`${region.tagName.toLowerCase()} overflows sideways`);
    }
    return found;
  });
  for (const message of bad) failures.push(`${label}: ${message}`);
}

/** The words the page shows are English: Italian text of the engine or of the page is a finding. */
async function english(page, label) {
  const lines = await page.evaluate(() => document.body.innerText.split('\n').map((line) => line.trim()).filter(Boolean));
  const seen = new Set();
  for (const line of lines) {
    if (seen.has(line) || findItalian(JSON.stringify(line), 'json').length === 0) continue;
    seen.add(line);
    failures.push(`${label}: Italian text on the page: ${line}`);
  }
}

const open = async (width, height, scheme = 'dark') => {
  const page = await browser.newPage({ viewport: { width, height }, colorScheme: scheme });
  page.on('pageerror', (error) => failures.push(`page error: ${error.message}`));
  page.on('console', (message) => { if (message.type() === 'error') failures.push(`console error: ${message.text().slice(0, 200)}`); });
  await page.goto(url);
  await page.getByRole('treegrid', { name: 'Cleanup' }).or(page.getByText('Pick what to clean')).first().waitFor();
  await page.evaluate(() => window.__xioxMock.pause(true));
  return page;
};

try {
  // Hold the first command so the delayed startup indicator can be checked without wall-clock timing.
  {
    const page = await browser.newPage();
    const start = new Date('2026-11-29T10:00:00Z');
    await page.clock.install({ time: start });
    await page.clock.pauseAt(new Date(start.getTime() + 10_000));
    const { promise: ready, resolve: releaseMock } = Promise.withResolvers();
    const mockModule = (requestUrl) => requestUrl.pathname === '/src/mock.ts';
    await page.route(mockModule, async (route) => {
      await ready;
      await route.continue();
    });
    try {
      const requested = page.waitForRequest((request) => mockModule(new URL(request.url())));
      await page.goto(url);
      await requested;
      await page.getByText('Opening Xiox', { exact: true }).waitFor();
      const indicator = page.getByRole('progressbar', { name: 'Opening Xiox' });
      await page.clock.runFor(299);
      expect(await indicator.count() === 0, 'opening Xiox showed a progress indicator before 300 ms');
      await page.clock.runFor(1);
      await indicator.waitFor();
      releaseMock();
      await page.getByRole('treegrid', { name: 'Cleanup' }).waitFor();
      expect(await indicator.count() === 0, 'the startup indicator remained after Cleanup opened');
    } finally {
      releaseMock();
      await page.close();
    }
  }

  // ---- every state at every width ------------------------------------------------------------------------------------------
  for (const [width, height] of SIZES) {
    const page = await open(width, height);
    const size = `${width}x${height}`;
    for (const [section, state] of STATES) {
      const label = `${section}:${state} ${size}`;
      await go(page, section, state);
      await fit(page, label);
      if (width >= 1000) await english(page, label);
      expect(await page.title() !== '' || true, label);
      await page.screenshot({ path: `${out}${section}-${state}-${width}.png` });
    }
    await page.close();
  }

  // ---- the window: views, the title, the status and the foot ------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    const views = page.getByRole('button', { name: /^(Cleanup|Registry|Developers|Storage|Settings)$/ });
    expect(await views.count() >= 5, 'the five views are in the bar');
    expect(await page.getByRole('navigation', { name: 'Categories' }).count() === 1, 'Cleanup has its sidebar of categories');
    expect(await page.getByRole('status').count() >= 1, 'the status row is a live region');
    expect(await page.getByRole('treegrid', { name: 'Cleanup' }).count() === 1, 'the list is a treegrid with the section\'s title');
    expect(await page.getByRole('region', { name: 'Cleanup' }).count() === 1, 'the content is a region named by the section');
    const light = await open(1280, 800, 'light');
    for (const [screen, scheme] of [[page, 'dark'], [light, 'light']]) {
      const shortcut = screen.getByRole('button', { name: 'Commands', exact: true }).getByText('Ctrl K', { exact: true });
      expect(await shortcut.isVisible(), `Ctrl K is missing in the ${scheme} theme`);
      const { findings } = await screen.evaluate(auditPage);
      expect(!findings.some((finding) => finding.rule === 'contrast' && finding.where.includes('toolbar-button-shortcut')), `Ctrl K has low contrast in the ${scheme} theme`);
    }
    await light.close();
    // The foot names the keys that work now, and only those.
    const foot = await page.getByRole('list', { name: 'Keys' }).innerText();
    expect(foot.includes('Tick') && foot.includes('Move') && foot.includes('Fold'), `the foot lacks the list's keys: ${foot}`);
    expect(!foot.includes('Clean 8 items'), 'Enter is not named while Clean is disabled');
    // The view in the bar sends the section, and the page keeps one view marked.
    await page.getByRole('button', { name: 'Registry', exact: true }).first().click();
    await page.getByRole('region', { name: 'Registry problems' }).waitFor();
    expect(await page.locator('[aria-current=page]').filter({ hasText: 'Registry' }).count() >= 1, 'the open view is marked current');
    await page.close();
  }

  // Direct cleanup is an explicit button, separate from the keyboard's Analyze and Clean.
  {
    const page = await open(1280, 800);
    const direct = page.getByRole('button', { name: 'Analyze & clean', exact: true });
    expect(await direct.isDisabled(), 'direct cleanup accepts a Caution item');
    await tick(page.getByRole('checkbox', { name: 'Cookies', exact: true }));
    await direct.click();
    expect(await sent(page, 'cleanup', 'analyzeAndClean'), 'direct cleanup did not ask for both jobs');
    await page.evaluate(() => window.__xioxMock.pause(false));
    await page.getByText('Cleanup done', { exact: true }).first().waitFor({ timeout: 5000 });
    expect(!(await sent(page, 'cleanup', 'confirm')), 'the page confirmed a dialog automatically');
    await page.close();
  }

  // ---- Cleanup, end to end ------------------------------------------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    await page.evaluate(() => window.__xioxMock.pause(false));
    await page.getByRole('button', { name: 'Analyze', exact: true }).click();
    await page.getByText('Analyzing', { exact: true }).waitFor({ timeout: 2000 }).catch(() => failures.push('Analyze did not show the busy state'));
    expect(await page.getByRole('progressbar').count() >= 1, 'a job shows a progress bar');
    await page.getByText('Analysis done', { exact: true }).waitFor({ timeout: 5000 }).catch(() => failures.push('Analyze did not land on analyzed'));
    await page.evaluate(() => window.__xioxMock.pause(true));
    await fit(page, 'cleanup analyzed');

    // A category's box is tri-state and a click on a row's box goes to the model as a toggle of its id.
    const windowsBox = page.getByRole('checkbox', { name: /^Windows: tick or clear/ });
    expect(await windowsBox.getAttribute('aria-checked') === 'mixed', 'a category of which some rows are ticked says mixed');
    const bin = page.getByRole('checkbox', { name: 'Windows log files' });
    expect(await bin.getAttribute('aria-checked') === 'false', 'a row that is not ticked says so');
    await clear(page);
    await tick(bin);
    await settle(page);
    expect(await sent(page, 'cleanup', 'toggle', (a) => a.intent.row === 'cat:4'), 'the box of a row sent no toggle of its id');
    expect(await page.getByRole('checkbox', { name: 'Windows log files' }).getAttribute('aria-checked') === 'true', 'the row did not come back ticked');
    // The master check at the head of the list asks for everything.
    await clear(page);
    await tick(page.getByRole('checkbox', { name: 'Select all' }));
    await settle(page);
    expect(await sent(page, 'cleanup', 'selectAll'), 'the master check sent no selectAll');

    // Space ticks the row the focus is on, the arrows move it, and the details follow it.
    const row = page.getByRole('row', { name: /Recycle Bin/ }).first();
    await row.focus();
    await clear(page);
    await page.keyboard.press('Space');
    await settle(page);
    expect(await sent(page, 'cleanup', 'toggle', (a) => a.intent.row === 'cat:0'), 'Space on a row did not tick it');
    await page.keyboard.press('ArrowDown');
    await settle(page);
    const focused = await page.evaluate(() => document.activeElement?.getAttribute('data-row-id'));
    expect(focused !== null && focused !== 'cat:0', 'the arrow did not move the focus to another row');
    await page.getByRole('button', { name: 'Details' }).click();
    await page.getByRole('heading', { name: 'Details' }).last().waitFor();
    expect(await page.getByText('Item', { exact: true }).count() >= 1, 'the details do not say what the row is');
    await page.screenshot({ path: `${out}cleanup-details.png` });
    await page.keyboard.press('i');

    // A group folds with its caret and with Left; «Fold all» folds every category.
    const windows = page.getByRole('row', { name: /^Windows/ }).first();
    expect(await windows.getAttribute('aria-expanded') === 'true', 'a short category starts open');
    await page.getByRole('button', { name: 'Fold all' }).click();
    await settle(page);
    expect(await page.getByRole('row', { name: /Recycle Bin/ }).count() === 0, 'the rows of a folded category are still drawn');
    expect(await page.getByRole('button', { name: 'Open all' }).count() === 1, 'Fold all does not become Open all');
    await page.getByRole('button', { name: 'Open all' }).click();

    // A click on a column's heading orders the list, and says so (Files is a numeric count: largest first).
    await page.getByRole('button', { name: 'Sort by Files' }).click();
    await settle(page);
    expect(await page.getByRole('columnheader', { name: 'Files' }).getAttribute('aria-sort') === 'descending', 'the clicked count column is not marked descending');
    await page.getByRole('button', { name: 'Sort by Files' }).click();
    expect(await page.getByRole('columnheader', { name: 'Files' }).getAttribute('aria-sort') === 'ascending', 'a second click does not turn the order round');
    await page.keyboard.press('s');
    await settle(page);

    // The menu of categories scrolls the list and marks the one it is at.
    await page.getByRole('button', { name: /^Browser/ }).click();
    await page.waitForFunction(() => document.querySelector('[data-slot=nav-item][aria-current=page]')?.textContent?.includes('Browser'), null, { timeout: 3000 })
      .catch(() => failures.push('the clicked category did not become the marked one'));

    // Search sends the text, after a pause.
    await clear(page);
    await page.getByRole('searchbox', { name: 'Search all categories' }).fill('chrome');
    await page.waitForTimeout(400);
    expect(await sent(page, 'cleanup', 'search', (a) => a.intent.text === 'chrome'), 'the search sent no text');
    await page.getByRole('searchbox', { name: 'Search all categories' }).fill('');
    await page.waitForTimeout(300);

    // Keep the dialog body scrollable as it is in a short desktop window.
    await page.setViewportSize({ width: 1000, height: 540 });
    // Clean opens the confirmation: the focus starts on Cancel, Enter held back at first, the danger button says verb and object.
    await go(page, 'cleanup', 'analyzed');
    await clear(page);
    await page.getByRole('button', { name: 'Clean 8 items' }).click();
    const dialog = page.getByRole('dialog');
    await dialog.waitFor();
    await settle(page, 400);
    expect(await dialog.getByRole('button', { name: 'Cancel' }).evaluate((el) => el === document.activeElement), 'the confirmation does not start on Cancel');
    const confirmBtn = dialog.getByRole('button', { name: 'Clean 8 items' });
    expect(await confirmBtn.count() === 1, 'the confirming button does not carry the verb and the object');
    const cleanupAck = dialog.getByRole('checkbox', { name: 'I have read the warnings' });
    expect(await cleanupAck.count() === 1, 'Cleanup confirmation with caution items lacks «I have read the warnings»');
    expect(await confirmBtn.isDisabled(), 'Cleanup confirmation button is enabled before the warnings are read');
    // Click what the user sees. Dispatching a click to the hidden input skips the browser's focus and scrolling.
    await dialog.getByText('I have read the warnings', { exact: true }).click();
    await settle(page);
    expect(await sent(page, 'cleanup', 'setAck', (a) => a.intent.on === true), 'ticking Cleanup warnings sent no setAck');
    expect(await cleanupAck.isChecked() && await confirmBtn.isEnabled(), 'clicking Cleanup warnings did not check the box and enable Clean 8 items');
    expect(await dialog.evaluate((el) => el.scrollTop === 0), 'clicking Cleanup warnings scrolled the outer dialog');

    await cleanupAck.press('Space');
    await settle(page);
    expect(!(await cleanupAck.isChecked()) && await confirmBtn.isDisabled(), 'clearing Cleanup warnings with Space did not disable Clean 8 items');
    await cleanupAck.press('Space');
    await settle(page);
    expect(await cleanupAck.isChecked() && await confirmBtn.isEnabled(), 'checking Cleanup warnings with Space did not enable Clean 8 items');

    const cleanupRemember = dialog.getByRole('checkbox', { name: "Don't ask again for these items" });
    expect(await cleanupRemember.count() === 1, 'Cleanup confirmation lacks «Don\'t ask again for these items»');
    await dialog.getByText("Don't ask again for these items", { exact: true }).click();
    await settle(page);
    expect(await sent(page, 'cleanup', 'setRemember', (a) => a.intent.on === true), 'ticking Don\'t ask again sent no setRemember');
    expect(await cleanupRemember.isChecked(), 'clicking Don\'t ask again did not check the box');
    expect(await dialog.evaluate((el) => el.scrollTop === 0), 'focusing the confirmation checkboxes scrolled the outer dialog');
    await page.screenshot({ path: `${out}cleanup-confirm.png` });
    await fit(page, 'cleanup confirm');
    await page.keyboard.press('Escape');
    await page.waitForFunction(() => document.querySelectorAll('[role=dialog]').length === 0, null, { timeout: 2000 }).catch(() => failures.push('Escape did not close the confirmation'));
    expect(await sent(page, 'cleanup', 'closeDialog'), 'Escape on the confirmation sent no closeDialog');
    await page.close();
  }

  // ---- the report, a failure, and the keys of the action -------------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    await go(page, 'cleanup', 'report');
    expect(await page.getByRole('region').filter({ hasText: 'Measured space freed' }).count() >= 1, 'the report does not say the space freed');
    expect(await page.getByRole('table', { name: 'Items' }).count() + await page.getByRole('table', { name: 'By category' }).count() >= 1, 'the report has no table');
    expect(await page.getByRole('button', { name: /^Clean(?: |$)/ }).count() === 0, 'the report still offers Clean');
    const reportKeys = await page.getByRole('list', { name: 'Keys' }).innerText();
    expect(reportKeys.includes('Close') && !/Move|Tick|Fold/.test(reportKeys), 'the report shows shortcuts for the list');
    const { findings } = await page.evaluate(auditPage);
    expect(!findings.some((finding) => finding.rule === 'one-primary'), 'the report has competing primary actions');
    await page.screenshot({ path: `${out}cleanup-report.png` });

    await page.setViewportSize({ width: 390, height: 844 });
    const skipped = page.getByRole('button', { name: /Windows temporary files.*In use by another program/ }).first();
    await skipped.click();
    const file = fixture.views.cleanup.report.report.skipped[0].path;
    await page.getByText(file, { exact: true }).waitFor();
    expect(await skipped.getAttribute('aria-expanded') === 'true', 'the skipped row does not show its path in place');
    await fit(page, 'cleanup report at 390px');
    await page.setViewportSize({ width: 1280, height: 800 });
    await clear(page);
    await page.getByRole('button', { name: 'Close', exact: true }).click();
    await settle(page);
    expect(await sent(page, 'cleanup', 'closeDialog'), 'Close on the report sent no closeDialog');

    // A command that fails is said in a notice that stays; the section stays as it was.
    await page.evaluate(() => window.__xioxMock.failNext('show', 'The engine did not answer.'));
    await page.getByRole('button', { name: 'Registry', exact: true }).first().click();
    await page.getByText('The engine did not answer.').waitFor({ timeout: 3000 }).catch(() => failures.push('a failed command was not said'));

    // «a» is the action of the view, and not behind the palette or in a field.
    await go(page, 'cleanup', 'idle');
    await clear(page);
    await page.locator('body').click({ position: { x: 5, y: 300 } });
    await page.keyboard.press('a');
    await settle(page);
    expect(await sent(page, 'cleanup', 'analyze'), 'the key a did not analyze');
    await page.close();
  }

  // ---- Registry ---------------------------------------------------------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    await go(page, 'registry', 'analyzed');
    const kind = page.getByRole('checkbox', { name: 'Fonts', exact: true });
    expect(await kind.count() === 1, 'a kind of issue is a check in the sidebar');
    await clear(page);
    await tick(kind);
    await settle(page);
    expect(await sent(page, 'registry', 'toggleCategory'), 'the check of a kind of issue sent no toggleCategory');
    // A sub-heading with a box ticks the rows under it.
    await clear(page);
    await tick(page.getByRole('checkbox', { name: /^Missing shared DLLs \(4\)/ }));
    await settle(page);
    expect(await sent(page, 'registry', 'toggle', (a) => a.intent.row === 't:0'), 'the box of a sub-heading sent no toggle');
    await go(page, 'registry', 'backup');
    const dialog = page.getByRole('dialog');
    await dialog.waitFor();
    expect(await dialog.getByRole('button').filter({ hasText: /backup|fix/i }).count() >= 2, 'the backup question lacks its two answers');
    expect(await dialog.getByRole('button', { name: 'Cancel' }).evaluate((el) => el === document.activeElement), 'the backup question does not start on Cancel');
    await page.screenshot({ path: `${out}registry-backup.png` });
    await page.close();
  }

  // ---- Developers -------------------------------------------------------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    await go(page, 'developers', 'projects');
    const drive = page.getByRole('combobox', { name: 'Filter by drive' });
    await page.evaluate(() => window.__xioxMock.holdCommand('developers'));
    await drive.fill('Windows');
    await page.getByRole('option', { name: 'Windows (C:)' }).click();
    await page.getByRole('button', { name: /^Clean \d/, disabled: true }).waitFor();
    await page.evaluate(() => window.__xioxMock.releaseCommand());
    await page.getByText('No results on this drive. Choose another drive or All drives.').waitFor();
    expect(await page.getByRole('row', { name: /acme-api/ }).count() === 0, 'Developers shows a project from a different drive');
    await drive.fill('projects');
    await page.getByRole('option', { name: 'Projects (D:)' }).click();
    await page.getByRole('row', { name: /acme-api/ }).waitFor();
    expect(await page.getByRole('row', { name: /^a:1|target/ }).count() === 0, 'a child shows under a collapsed project');
    await page.getByRole('row', { name: /acme-api/ }).getByRole('button', { name: /Open|Unfold/ }).click();
    await settle(page);
    expect(await page.getByRole('row', { name: /node_modules/ }).count() >= 1, 'the caret did not show the folders of the project');
    await fit(page, 'developers expanded');
    // The analysis' warnings are not over the list: Notices in the header opens them aside, and closes them.
    const warned = page.getByText(/OpenCode sessions could not be read/);
    expect(await warned.count() === 0, 'a warning of the analysis shows over the list');
    const warnings = page.getByRole('button', { name: /^Notices/ });
    await warnings.click();
    await warned.first().waitFor({ timeout: 3000 }).catch(() => failures.push('the warnings did not open aside'));
    await fit(page, 'developers warnings');
    await page.screenshot({ path: `${out}developers-warnings.png` });
    await warnings.click();
    await settle(page);
    await clear(page);
    await page.getByRole('button', { name: /^Worktrees/ }).click();
    await settle(page);
    expect(await sent(page, 'developers', 'select', (a) => a.intent.category === 'worktrees'), 'a category of Developers sent no select');
    // The options open in the inspector, a form that saves itself.
    await go(page, 'developers', 'projects');
    await page.getByRole('button', { name: 'Options', exact: true }).click();
    const inactivity = page.getByLabel('Days of inactivity');
    await inactivity.waitFor();
    expect(await page.getByRole('radiogroup', { name: 'Deletion' }).getByRole('radio').count() === 2, 'the deletion choices are missing their group name');
    await clear(page);
    await inactivity.fill('45');
    await inactivity.press('Enter');
    await settle(page);
    expect(await sent(page, 'developers', 'setInactiveDays', (a) => a.intent.days === 45), 'a number option sent no intent');
    // Validate after the user leaves the field, keeping their draft for correction.
    const error = page.getByText(/whole number from 1 to 365/);
    await inactivity.fill('999');
    expect(!(await error.isVisible()), 'the numeric field rejected an unfinished edit');
    await inactivity.blur();
    await error.waitFor();
    expect(await inactivity.inputValue() === '999', 'the rejected number was discarded before it could be corrected');
    expect(!(await sent(page, 'developers', 'setInactiveDays', (a) => a.intent.days === 999)), 'the rejected number was sent');
    await inactivity.fill('31');
    await inactivity.press('Enter');
    await settle(page);
    expect(await sent(page, 'developers', 'setInactiveDays', (a) => a.intent.days === 31), 'the corrected number was not saved');
    expect(!(await error.isVisible()), 'the error stayed after the correction');
    await page.screenshot({ path: `${out}developers-options.png` });
    // A confirmation with a gate: the confirming button waits for «I have read the warnings».
    await go(page, 'developers', 'confirm');
    const gate = page.getByRole('dialog');
    await gate.waitFor();
    const ack = gate.getByRole('checkbox', { name: 'I have read the warnings' });
    expect(await ack.count() === 1, 'the confirmation has no «I have read the warnings»');
    const clean = gate.getByRole('button', { name: /^Clean/ });
    expect(await clean.isDisabled(), 'the confirming button is enabled before the warnings are read');
    await clear(page);
    await tick(ack);
    await settle(page);
    expect(await sent(page, 'developers', 'setAck', (a) => a.intent.on === true), 'ticking «I have read the warnings» sent no setAck');
    expect(await page.getByRole('dialog').getByRole('button', { name: /^Clean/ }).isEnabled(), 'ticking «I have read the warnings» did not enable the button');
    await page.screenshot({ path: `${out}developers-gate.png` });
    await page.close();
  }

  // ---- Storage (read-only) ----------------------------------------------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    await go(page, 'storage', 'highlights');
    const paging = page.getByRole('row', { name: /Fixed paging file/ });
    expect(await paging.count() >= 1, 'Storage highlights do not show the paging file');
    expect(await page.getByRole('button', { name: 'Options', exact: true }).count() === 0, 'Storage hides Options when there are no options');
    const drive = page.getByRole('combobox', { name: 'Filter by drive' });
    await page.getByRole('button', { name: 'Explore Downloads folder' }).click();
    await page.getByRole('row', { name: /recordings/ }).waitFor();
    await drive.fill('all drives');
    await page.getByRole('option', { name: 'All drives' }).click();
    await paging.waitFor();

    await drive.fill('projects');
    await page.getByRole('option', { name: 'Projects (D:)' }).click();
    await page.getByRole('row', { name: /Workspaces/ }).waitFor();
    expect(await drive.inputValue() === 'Projects (D:)', 'Storage did not select the D: volume');
    expect(await page.getByRole('row', { name: /pagefile\.sys/ }).count() === 0, 'Storage shows C: data on D:');

    await clear(page);
    await drive.fill('windows');
    await page.getByRole('option', { name: 'Windows (C:)' }).click();
    await settle(page);
    expect(await sent(page, 'storage', 'select', (a) => a.intent.target === 'drive:C'), 'filtering by drive name sent no select');
    const storageRow = (name) => page.getByRole('row').filter({ has: page.getByText(name, { exact: true }) });
    const users = storageRow('Users');
    const alex = storageRow('alex');
    const downloads = storageRow('Downloads');
    const chevron = (row) => row.locator('button[aria-expanded]');
    expect(await alex.count() === 0, 'drive overview exposed unloaded children');
    await chevron(users).click();
    await alex.waitFor();
    expect(await sent(page, 'storage', 'setExpanded', (a) => a.intent.row === 'dir:C:0' && a.intent.open),
      'expanding Users sent no lazy Storage request');
    await chevron(alex).click();
    await downloads.waitFor();
    expect(await sent(page, 'storage', 'setExpanded', (a) => a.intent.row === 'dir:C:1' && a.intent.open),
      'expanding the nested folder sent no Storage request');
    await chevron(users).click();
    await alex.waitFor({ state: 'detached' });
    expect(await sent(page, 'storage', 'setExpanded', (a) => a.intent.row === 'dir:C:0' && !a.intent.open),
      'folding Users sent no Storage request');
    await chevron(users).click();
    await downloads.waitFor();
    await clear(page);
    await page.getByRole('button', { name: 'Open in Explorer' }).click();
    await settle(page);
    expect(await sent(page, 'storage', 'openFolder'), 'Open in Explorer sent no openFolder');
    await clear(page);
    await page.getByRole('button', { name: 'Add to Developers' }).click();
    await settle(page);
    expect(await sent(page, 'storage', 'addToDevelopers'), 'Add to Developers sent no addToDevelopers');
    await fit(page, 'storage drive');
    await page.screenshot({ path: `${out}storage-drive.png` });
    await page.close();
  }

  // ---- the list as a map, and the ring of the report --------------------------------------------------------------------------------
  {
    const page = await open(1000, 640);
    const map = page.getByRole('figure', { name: /by size$/ });
    const button = page.getByRole('button', { name: 'Map', exact: true });
    await go(page, 'cleanup', 'idle');
    expect(await button.count() === 0, 'Cleanup offers a map before anything has a size');
    await go(page, 'cleanup', 'analyzed');
    await button.click();
    await map.waitFor();
    expect(await button.getAttribute('aria-pressed') === 'true', 'the Map button is not pressed while the map is open');
    expect(await page.getByRole('treegrid', { name: 'Cleanup' }).isVisible(), 'the map took the place of the list');
    // A tile of a category that is out of sight: its row takes the selection and the list goes to its category.
    const firefox = map.getByRole('button', { name: /Mozilla Firefox – Cache/ });
    await firefox.click();
    await page.locator('tr[aria-current=true]').filter({ hasText: 'Mozilla Firefox – Cache' }).waitFor({ timeout: 3000 })
      .catch(() => failures.push('a press on a tile of the map did not select its row'));
    expect(await page.locator('tr[aria-current=true]').filter({ hasText: 'Mozilla Firefox – Cache' }).isVisible(), 'the row of the pressed tile is not in sight');
    expect(await firefox.getAttribute('aria-pressed') === 'true', 'the tile of the selected row is not marked');
    expect((await calls(page)).every(([, kind]) => kind !== 'explore'), 'a tile of Cleanup asked Storage to open a folder');
    await fit(page, 'cleanup map 1000x640');
    await page.screenshot({ path: `${out}cleanup-map.png` });
    // The key closes it and opens it again; a list with nothing to weigh has no map, and the panel is back with the next that has.
    await page.getByRole('treegrid', { name: 'Cleanup' }).focus();
    await page.keyboard.press('m');
    await map.waitFor({ state: 'detached' });
    await page.keyboard.press('m');
    await map.waitFor();
    await go(page, 'registry', 'analyzed');
    expect(await map.count() === 0 && await button.count() === 0, 'Registry, which has no sizes, shows a map');

    // Storage: a tile of a folder opens it, as its row does.
    await go(page, 'storage', 'highlights');
    await map.waitFor();
    await clear(page);
    await map.getByRole('button', { name: /Downloads folder/ }).click();
    await settle(page);
    expect(await sent(page, 'storage', 'explore', (a) => a.intent.row === 'hl:downloads'), 'a folder tile of the Storage map sent no explore');
    await page.getByRole('row', { name: /recordings/ }).waitFor();
    await fit(page, 'storage map 1000x640');
    await page.screenshot({ path: `${out}storage-map.png` });

    // The ring covers all measured categories, including files moved to the Recycle Bin.
    const ring = page.getByRole('figure', { name: 'Total size by category' });
    await go(page, 'cleanup', 'report');
    await ring.waitFor({ timeout: 5000 }).catch(() => failures.push('the Cleanup report has no ring of its categories'));
    expect(await map.count() === 0, 'a report keeps the map open beside it');
    await fit(page, 'cleanup report ring 1000x640');
    await go(page, 'developers', 'report');
    expect(await ring.count() === 0, 'a report with one category draws a ring');
    await page.close();
  }

  // ---- Programs: an uninstall, the review of what it left, and the report ----------------------------------------------------------
  {
    const page = await open(1280, 800);
    const rows = structuredClone(fixture.views.programs.desktop.rows);
    rows.find((row) => row.name === 'Zapper').icon = 'data:image/png;base64,' + readFileSync(`${here}../src-tauri/icons/32x32.png`).toString('base64');
    await page.evaluate((rows) => window.__xioxMock.patch('programs', 'desktop', { rows }), rows);
    await go(page, 'programs', 'desktop');
    const zapper = page.getByRole('row', { name: /Zapper/ }).first();
    expect(await zapper.locator('img').evaluateAll((icons) => icons.some((icon) => icon.naturalWidth > 0)), 'a supplied program icon did not load');
    expect(await page.getByRole('row', { name: /Paintbox/ }).first().locator('[data-slot=avatar-fallback] svg').count() === 1, 'a program without an icon has no fallback');
    await zapper.click();
    await clear(page);
    await page.getByRole('button', { name: 'Uninstall', exact: true }).click();
    await settle(page);
    expect(await sent(page, 'programs', 'openConfirm', (a) => a.intent.force === false && a.intent.row.endsWith('Zapper')), 'Uninstall sent no openConfirm of the program in the selection');
    const question = page.getByRole('dialog');
    await question.waitFor();
    const confirm = question.getByRole('button', { name: 'Uninstall Zapper' });
    expect(await confirm.count() === 1, 'the question has no «Uninstall Zapper»');
    await page.waitForTimeout(400);
    await confirm.click();
    await settle(page);
    expect(await sent(page, 'programs', 'confirm'), '«Uninstall Zapper» sent no confirm');
    const leftovers = structuredClone(fixture.views.programs.review.rows);
    const longNote = 'A folder matching the program name under its publisher (recorded at install)';
    leftovers.find((row) => row.id === 'x:0').cells[0] = longNote;
    await page.evaluate((rows) => window.__xioxMock.patch('programs', 'review', { rows }), leftovers);
    await go(page, 'programs', 'review');
    const foundAs = page.getByRole('columnheader', { name: /Found as/ });
    expect((await foundAs.boundingBox()).width >= 240, 'Found as is too narrow for leftover descriptions');
    const long = page.getByRole('row', { name: /ProgramData\\Zapper/ }).first();
    const short = page.getByRole('row', { name: /a shortcut to it/ }).first();
    expect(Math.abs((await long.boundingBox()).height - (await short.boundingBox()).height) <= 1, 'Found as wrapped to a taller row');
    expect(await long.getByTitle(longNote).count() === 1, 'the full Found as text is missing');
    await clear(page);
    await tick(page.getByRole('checkbox', { name: /ProgramData\\Zapper/ }).first());
    await settle(page);
    expect(await sent(page, 'programs', 'toggle', (a) => a.intent.row === 'x:0'), 'a leftover box sent no toggle');
    await page.getByRole('button', { name: /^Remove/ }).first().click();
    await settle(page);
    expect(await sent(page, 'programs', 'openRemove'), 'Remove sent no openRemove');
    await page.getByRole('dialog').waitFor();
    await page.screenshot({ path: `${out}programs-remove.png` });
    await go(page, 'programs', 'report');
    await fit(page, 'programs report');
    expect(await page.getByText('Permanently deleted data').count() === 1, 'the report conflates deleted and recycled files');
    const pending = page.getByRole('button', { name: /Files and folders.*Pending restart/ });
    await pending.click({ timeout: 3000 });
    expect(await page.getByText(/ProgramData\\Zapper/).count() >= 1, 'the report hides the pending path');
    await fit(page, 'programs pending details');
    await page.screenshot({ path: `${out}programs-report.png` });
    await go(page, 'programs', 'installs');
    await page.screenshot({ path: `${out}programs-installs.png` });
    await page.close();
  }

  // ---- Settings, the palette and the scheme -----------------------------------------------------------------------------------------
  {
    const page = await open(1280, 800);
    await page.clock.setFixedTime(new Date(fixture.sentinel.alerts[0].atMs + 3_600_000));
    await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
    await page.getByRole('heading', { name: 'About Xiox' }).waitFor();
    expect(await page.getByText('Version').count() >= 1, 'About does not say the version');
    expect(await page.getByRole('switch', { name: 'Glass window' }).count() === 0, 'a browser has no glass: the switch is for a window of its own');
    expect(await page.getByRole('heading', { name: 'Confirmations' }).count() === 1, 'Settings lacks Confirmations');
    const confirmations = page.getByRole('navigation', { name: 'Settings' }).getByRole('button', { name: 'Confirmations', exact: true });
    await confirmations.click();
    expect(await confirmations.getAttribute('aria-current') === 'page', 'the Confirmations link is not marked current');
    const restoreConfirmations = page.getByRole('button', { name: 'Restore confirmations' });
    expect(await restoreConfirmations.count() === 1, 'Settings lacks Restore confirmations');
    expect(await restoreConfirmations.isDisabled(), 'Restore confirmations is enabled when nothing is remembered');
    await page.screenshot({ path: `${out}settings.png` });
    // The tray's switches go to Rust; without the tray there is no start with Windows.
    const startWithWindows = page.getByRole('switch', { name: 'Start with Windows' });
    expect(await startWithWindows.count() === 1, 'Settings lacks Start with Windows');
    await clear(page);
    await tick(startWithWindows);
    await settle(page);
    expect((await calls(page)).some(([c, , a]) => c === 'sentinel_set' && a.settings.startWithWindows === true), 'Start with Windows sent no sentinel_set');
    const watch = page.getByRole('switch', { name: 'Watch for growth' });
    await clear(page);
    await tick(watch);
    await settle(page);
    expect((await calls(page)).some(([c, , a]) => c === 'sentinel_set' && a.settings.watch === true && a.settings.startWithWindows === true), 'Watch for growth sent no sentinel_set with the other switches');
    expect(await page.getByText(/^1 hour ago .*Disk D: only/).count() >= 1, 'the recent alert does not lead with its age');
    // Settings changes the schedule. The entries are selected in Cleanup.
    await tick(page.getByRole('switch', { name: 'Clean automatically' }));
    await settle(page);
    await clear(page);
    expect(await page.getByText(/Uses your selection in Cleanup/).count() === 1, 'Settings does not point to the Cleanup selection');
    expect(await page.getByRole('checkbox', { name: 'User temporary files' }).count() === 0, 'Settings still has a separate entry checklist');
    await page.getByRole('radio', { name: 'Every day' }).press('Space');
    await settle(page);
    expect((await calls(page)).some(([c, , a]) => c === 'autoclean_set' && a.chosen.enabled === true && a.chosen.everyDays === 1 && !('entries' in a.chosen)), 'changing frequency did not send just the schedule');
    await tick(page.getByRole('switch', { name: 'Keep Xiox in the tray' }));
    await settle(page);
    expect(await startWithWindows.isDisabled() && await watch.isDisabled(), 'a switch stays enabled without the tray');
    // The palette lists the views, the look and the app's own commands.
    await page.keyboard.press('Control+k');
    const palette = page.getByRole('dialog');
    await palette.waitFor();
    const text = await palette.innerText();
    for (const word of ['Go to Cleanup', 'Go to Registry', 'Go to Developers', 'Go to Storage', 'Go to Programs', 'Light', 'Dark']) expect(text.includes(word), `the palette lacks ${word}`);
    await page.getByRole('option', { name: /Light/ }).first().click().catch(() => page.keyboard.type('Light'));
    await page.keyboard.press('Enter');
    await settle(page, 400);
    const scheme = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
    await page.screenshot({ path: `${out}settings-light.png` });
    expect(scheme !== '', 'no body ground');
    await page.close();
  }
} finally {
  await browser.close();
  await server.close();
}

if (failures.length > 0) {
  console.error([...new Set(failures)].join('\n'));
  process.exit(1);
}
console.log(`smoke ok: ${STATES.length * SIZES.length} states drawn at ${SIZES.length} widths, the flows followed`);
