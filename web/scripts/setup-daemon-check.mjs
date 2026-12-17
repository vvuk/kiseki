// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page in a browser against a real daemon (`ks-printer serve
// --sim` on an empty config, serving the built page): define a printer
// from a template, edit it through the form and the raw view, see a
// diagnostic, save, save and apply until the simulated printer is idle,
// open a shipped board read-only, and save a user board made as a copy.
// The daemon's config directory must start empty (an empty printer.kdl or
// none); CONFIG_DIR, when given, is checked for the written files.
// Needs a Chromium: CHROMIUM=/path/to/chrome (default: /snap/bin/chromium
// when present, else playwright's own). Screenshots go to SHOTS, if set.
//   CONFIG_DIR=/path/to/cfg node scripts/setup-daemon-check.mjs http://127.0.0.1:8780/setup/
import { chromium } from 'playwright-core';
import { existsSync, readFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const [base = 'http://127.0.0.1:8780/setup/'] = process.argv.slice(2);
const cfgDir = process.env.CONFIG_DIR;
const shots = process.env.SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
function check(cond, what) {
  console.log(`${cond ? 'ok  ' : 'FAIL'} ${what}`);
  if (!cond) failed++;
}
async function shot(name) {
  if (shots) await page.screenshot({ path: join(shots, `${name}.png`) });
}
/** Polls `f` until it is truthy or `ms` pass; its last value. */
async function until(f, ms = 10000) {
  const end = Date.now() + ms;
  let v;
  while (Date.now() < end) {
    v = await f();
    if (v) return v;
    await page.waitForTimeout(150);
  }
  return v;
}
const read = (p) => (cfgDir && existsSync(join(cfgDir, p)) ? readFileSync(join(cfgDir, p), 'utf8') : null);

const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 } })).newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(e.message));
page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
const pill = async () => (await page.getByTestId('state-pill').textContent()) ?? '';
const rawText = async () => (await page.getByTestId('raw-editor').innerText()).replace(/\u00a0/g, ' ');
const message = async () => ((await page.getByTestId('save-message').count()) ? ((await page.getByTestId('save-message').textContent()) ?? '') : '');

// 1. Home on an empty config.
await page.goto(`${base}#/`);
await page.getByTestId('home').waitFor();
check(await until(async () => (await pill()).includes('No printer defined')), `home: "${(await pill()).trim()}"`);
check(await page.getByTestId('state-banner').isVisible(), 'home: the banner offers a start');
await shot('1-home-empty');

// 2. A new printer from a template (copied).
await page.getByTestId('start-template').click();
const dlg = page.getByTestId('new-printer');
await dlg.waitFor();
const tplSelect = dlg.locator('select').first();
const tpls = await tplSelect.locator('option').evaluateAll((os) => os.map((o) => o.value));
check(tpls.includes('ender3-skr-mini-eddy'), `templates listed (${tpls.length})`);
await tplSelect.selectOption('ender3-skr-mini-eddy');
await page.getByTestId('new-printer-create').click();
await page.getByTestId('editor').waitFor();
check(await until(() => page.getByTestId('dirty').isVisible()), 'the template opens as an unsaved draft');
check(await until(() => page.getByTestId('valid').isVisible(), 15000), 'the daemon checks the draft: it loads');
await shot('2-template-draft');

// 3. Edit a value through the form.
await page.getByTestId('view-tree').click();
await page.locator('[data-testid=tree-row]', { hasText: 'kinematics' }).first().click();
const vel = page.locator('[data-field="value:max-velocity"]');
check((await vel.count()) > 0, 'the kinematics form has max-velocity');
await vel.fill('77');
await vel.press('Enter');
await page.getByTestId('view-raw').click();
check(await until(async () => (await rawText()).includes('max-velocity 77')), 'a form edit reaches the raw text');
check((await rawText()).includes('// mm/s, kept low for first runs'), 'the comment on the edited line stays');

// 4. Edit through the raw view; the form follows.
const cm = page.getByTestId('raw-editor');
await cm.click();
await page.keyboard.press('Control+End');
await page.keyboard.type('\n// written in the raw view');
await page.waitForTimeout(500);
await page.getByTestId('view-tree').click();
await page.locator('[data-testid=tree-row]', { hasText: 'kinematics' }).first().click();
check((await vel.inputValue()) === '77', 'the form shows the value after the raw edit');

// 5. An error the daemon finds: diagnostics appear, then go once removed.
await page.getByTestId('view-raw').click();
await cm.click();
await page.keyboard.press('Control+End');
await page.keyboard.type('\nfrobnicate 1');
check(await until(async () => (await page.getByTestId('error-count').count()) > 0), 'an unknown node is counted as an error');
check(await until(async () => (await page.getByTestId('diag-list').count()) > 0), 'the diagnostics are listed');
const diagText = (await page.getByTestId('diag-list').first().textContent()) ?? '';
check(diagText.includes('frobnicate'), `the daemon's message names it: "${diagText.trim().slice(0, 120)}"`);
await shot('3-diagnostic');
await page.keyboard.press('Shift+Home');
await page.keyboard.press('Backspace');
await page.keyboard.press('Backspace');
check(await until(() => page.getByTestId('valid').isVisible()), 'removed: the draft loads again');

// 6. Save (written, not applied).
await page.getByTestId('save').click();
check(await until(async () => (await message()).includes('Saved')), `save: "${(await message()).trim()}"`);
const saved = read('printer.kdl');
if (cfgDir) check(saved !== null && saved.includes('max-velocity 77') && saved.includes('// written in the raw view'), 'printer.kdl on disk has both edits');
check(await until(async () => (await pill()).includes('Config error') || (await pill()).includes('No printer')), `not applied yet: "${(await pill()).trim()}"`);

// 7. Save and apply: the simulated printer comes up.
await vel.isVisible();
await cm.click().catch(() => {});
await page.getByTestId('view-raw').click();
await cm.click();
await page.keyboard.press('Control+End');
await page.keyboard.type('\n// applied');
await page.waitForTimeout(500);
await page.getByTestId('save-apply').click();
// Applying from the config-error state does not ask; answer a question if one comes.
if (await until(() => page.getByTestId('ask').isVisible(), 1500)) await page.locator('[data-testid=ask] button.primary').first().click();
check(await until(async () => (await message()).toLowerCase().includes('applied'), 15000), `save and apply: "${(await message()).trim()}"`);
check(await until(async () => (await pill()).includes('Idle'), 60000), `the daemon comes up: "${(await pill()).trim()}"`);
await shot('4-applied');

// 8. A shipped board opens read-only.
await page.goto(`${base}#/boards`);
await page.getByTestId('boards').waitFor();
await page.locator('[data-testid=boards] a', { hasText: 'btt-skr-mini-e3-v3.0' }).first().click();
await page.getByTestId('editor').waitFor();
check((await page.getByTestId('editor').getAttribute('data-file')) === 'board:btt-skr-mini-e3-v3.0', 'the shipped board opens');
check((await page.getByTestId('save').count()) === 0 || (await page.getByTestId('save').isDisabled()), 'a shipped board cannot be saved');
await shot('5-shipped-board');

// 9. A user board as a copy of a shipped one, saved.
await page.goto(`${base}#/boards`);
await page.getByTestId('boards').waitFor();
await page.getByTestId('new-board').click();
await page.getByTestId('new-board-id').fill('my-skr-mini');
await page.locator('[data-testid=new-board] input[value=copy]').check();
await page.locator('[data-testid=new-board] select').first().selectOption('btt-skr-mini-e3-v3.0');
await page.getByTestId('new-board-create').click();
await page.getByTestId('editor').waitFor();
check((await page.getByTestId('editor').getAttribute('data-file')) === 'board:my-skr-mini', 'the new board opens in its editor');
check(await until(() => page.getByTestId('valid').isVisible(), 15000), 'the copy checks valid');
await page.getByTestId('save').click();
check(await until(async () => (await message()).includes('Saved')), `the new board is saved: "${(await message()).trim()}"`);
if (cfgDir) check((read('boards/my-skr-mini.board.kdl') ?? '').includes('format-version'), 'boards/my-skr-mini.board.kdl on disk');
await shot('6-user-board');

check(errors.length === 0, `no page errors${errors.length ? `: ${errors.join(' | ')}` : ''}`);
await browser.close();
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
