// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page in a browser against a real daemon (`ks-printer serve
// --sim` on an empty config, serving the built page): build a printer
// from its main board through the Components view and its checklist (the
// link simulated: `sim=#true` on the shipped board), save, see it not
// applied, save and apply until the simulated printer is idle; a board
// that does not load refused in New printer; then a printer from a
// template: its components without errors, a stepper edited through the
// guided form with the comment on its line kept, edits through the tree
// form and the raw view, a diagnostic, save, save and apply until idle;
// open a shipped board read-only, and save a user board made as a copy.
// The daemon's config directory must start empty (an empty printer.kdl or
// none); CONFIG_DIR, when given, is checked for the written files. A
// daemon that asks for a login (`--require-token`) is logged in to with
// PASSWORD (default: the default password), and the page must then warn
// that the default password is in force (DEFAULT_PASSWORD=0: it must not).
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
const itemStates = () => page.locator('[data-testid=check-item]').evaluateAll((els) => Object.fromEntries(els.map((e) => [e.dataset.id, e.dataset.state])));
/** Answers the "replace the config in the editor?" question, if asked. */
async function confirmReplace() {
  if (await until(() => page.getByTestId('ask').isVisible(), 1500)) await page.locator('[data-testid=ask] button.primary').first().click();
}
const message = async () => ((await page.getByTestId('save-message').count()) ? ((await page.getByTestId('save-message').textContent()) ?? '') : '');

// 1. Home on an empty config, after a login if one is asked for.
await page.goto(`${base}#/`);
await until(async () => (await page.getByTestId('home').count()) > 0 || (await page.getByTestId('login').count()) > 0);
let loggedIn = false;
if (await page.getByTestId('login').count()) {
  await page.getByTestId('login-token').fill(process.env.PASSWORD ?? 'kiseki');
  await page.getByTestId('login-submit').click();
  loggedIn = true;
}
await page.getByTestId('home').waitFor();
// The connection refused before the login is expected.
if (loggedIn) errors.splice(0, errors.length, ...errors.filter((e) => !e.includes('Authentication failed')));
if (loggedIn) {
  const want = process.env.DEFAULT_PASSWORD !== '0';
  const warned = await until(async () => (await page.getByTestId('password-warning').count()) > 0 && (await page.getByTestId('password-notice').count()) > 0, 5000);
  check(!!warned === want, `home: the default-password warning ${want ? 'shows' : 'does not show'} (banner and header)`);
}
check(await until(async () => (await pill()).includes('No printer defined')), `home: "${(await pill()).trim()}"`);
check(await page.getByTestId('state-banner').isVisible(), 'home: the banner offers a start');
await shot('1-home-empty');

// B1. A new printer built from its board: device, simulated link,
// kinematics; then the checklist's own actions until nothing required is
// left. The real loader decides when it loads.
await page.getByTestId('start-new').click();
await page.getByTestId('new-printer').waitFor();
await page.getByTestId('np-build').check();
await page.getByTestId('np-board').selectOption('btt-skr-mini-e3-v3.0');
await until(async () => (await page.getByTestId('np-how-sim').count()) > 0);
await page.getByTestId('np-how-sim').check();
await page.getByTestId('np-kin-cartesian').check();
await until(() => page.getByTestId('new-printer-create').isEnabled());
await page.getByTestId('new-printer-create').click();
await page.getByTestId('components').waitFor();
let states = await until(async () => {
  const s = await itemStates();
  return s.roles ? s : null;
});
check(states?.device === 'ok' && states?.link === 'ok' && states?.kinematics === 'ok' && states?.roles === 'todo', `builder: device, link and kinematics done, roles open (${JSON.stringify(states)})`);
let clicks = 0;
const labels = [];
for (; clicks < 40; clicks++) {
  if (await page.getByTestId('component-page').count()) await page.getByTestId('comp-back').click();
  const act = page.locator('[data-testid=check-item][data-state=todo] [data-testid=check-action], [data-testid=check-item][data-state=error] [data-testid=check-action]');
  if (!(await until(async () => (await act.count()) > 0 || (await page.getByTestId('valid').isVisible()), 5000)) || !(await act.count())) break;
  const label = ((await act.first().textContent()) ?? '').trim();
  labels.push(label);
  await act.first().click();
  // The next state: the edit made and the daemon's check of it back.
  await until(async () => !(await act.first().count()) || ((await act.first().textContent()) ?? '').trim() !== label, 5000);
  await until(async () => (await page.getByTestId('checking').count()) === 0 && ((await page.getByTestId('valid').count()) > 0 || (await page.getByTestId('error-count').count()) > 0), 10000);
}
states = await itemStates();
check(
  Object.entries(states).every(([k, v]) => v === 'ok' || ['bed', 'part-fan'].includes(k)),
  `builder: the checklist completes in ${clicks} actions (${labels.join('; ')}): ${JSON.stringify(states)}`,
);
check(await until(() => page.getByTestId('valid').isVisible(), 15000), 'builder: the real loader accepts the built config');
check((await page.locator('[data-testid=comp][data-key="stepper:stepper-z"]').count()) === 1, 'builder: the steppers are cards');
await shot('b1-built');
await page.getByTestId('save').click();
check(await until(async () => (await message()).includes('Saved')), `builder: save: "${(await message()).trim()}"`);
check(await until(async () => (await pill()).includes('Saved, not applied')), `builder: saved, not applied: "${(await pill()).trim()}"`);
const built = read('printer.kdl');
if (cfgDir) check(!!built && built.includes('device "main" board="btt-skr-mini-e3-v3.0"') && built.includes('sim=#true') && built.includes('axis "z"'), 'builder: printer.kdl on disk is the built config');
await page.getByTestId('save-apply').click();
await confirmReplace();
check(await until(async () => (await message()).toLowerCase().includes('applied'), 15000), `builder: save and apply: "${(await message()).trim()}"`);
check(await until(async () => (await pill()).includes('Idle'), 60000), `builder: the built printer comes up: "${(await pill()).trim()}"`);
check((await page.getByTestId('not-up').count()) === 0, 'builder: no "not up" banner');
await shot('b1-applied');

// B2. A board file that does not load (an abstract base) cannot be built on.
await page.goto(`${base}#/`);
await page.getByTestId('home').waitFor();
await page.getByTestId('again-new').click();
await page.getByTestId('new-printer').waitFor();
await page.getByTestId('np-build').check();
await page.getByTestId('np-board').selectOption('btt-octopus-v1.1');
const boardErr = await until(async () => ((await page.getByTestId('np-board-error').count()) ? await page.getByTestId('np-board-error').textContent() : null), 5000);
check(!!boardErr && boardErr.includes('btt-octopus-v1.1-f446'), `builder: an abstract board is refused with its variants named: "${(boardErr ?? '').slice(0, 100)}"`);
check(await page.getByTestId('new-printer-create').isDisabled(), 'builder: Start building is disabled for it');
await page.locator('[data-testid=new-printer] button', { hasText: 'Cancel' }).click();

// 2. A new printer from a template (copied).
// The config is defined now: Home offers a new printer below its files.
await page.goto(`${base}#/`);
await page.getByTestId('home').waitFor();
await page.getByTestId('again-template').click();
const dlg = page.getByTestId('new-printer');
await dlg.waitFor();
await dlg.waitFor();
const tplSelect = dlg.locator('select').first();
const tpls = await tplSelect.locator('option').evaluateAll((os) => os.map((o) => o.value));
check(tpls.includes('ender3-skr-mini-eddy'), `templates listed (${tpls.length})`);
await tplSelect.selectOption('ender3-skr-mini-eddy');
await page.getByTestId('new-printer-create').click();
await confirmReplace();
await page.getByTestId('editor').waitFor();
check(await until(() => page.getByTestId('dirty').isVisible()), 'the template opens as an unsaved draft');
check(await until(() => page.getByTestId('valid').isVisible(), 15000), 'the daemon checks the draft: it loads');
await shot('2-template-draft');

// 2b. Its components, without errors; a stepper edited through its
// guided form keeps the comment on the edited line.
await page.getByTestId('components').waitFor();
await until(async () => (await page.locator('[data-testid=comp]').count()) > 5);
check((await page.locator('[data-testid=comp].err').count()) === 0, `template: no component marked with an error (${await page.locator('[data-testid=comp]').count()} cards)`);
states = await itemStates();
check(!Object.values(states).includes('error'), `template: no checklist item in error: ${JSON.stringify(states)}`);
await page.locator('[data-testid=comp][data-key="stepper:stepper-x"]').click();
await page.getByTestId('component-page').waitFor();
await page.locator('[data-testid=component-page] [data-field="value:invert-direction"]').first().selectOption('false');
check(await until(async () => ((await page.getByTestId('comp-kdl').textContent()) ?? '').includes('invert-direction #false')), 'template: the stepper form writes invert-direction #false');
const compKdl = (await page.getByTestId('comp-kdl').textContent()) ?? '';
check(compKdl.includes('invert-direction #false  // measured'), `template: the comment on the edited line stays: "${compKdl.split('\n').find((l) => l.includes('invert-direction'))?.trim()}"`);
await page.getByTestId('comp-back').click();
check(await until(() => page.getByTestId('valid').isVisible(), 15000), 'template: still loads after the edit');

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
check(await until(async () => (await pill()).includes('Saved, not applied')), `not applied yet: "${(await pill()).trim()}"`);
if (cfgDir) check((read('printer.kdl') ?? '').includes('invert-direction #false  // measured'), 'printer.kdl on disk has the stepper edit with its comment');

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
