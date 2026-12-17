// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page in a browser, end to end: define a printer from an empty
// daemon (blank, then the tree, form and raw view), save and apply; the
// unsaved-draft guard; a conflict; a new board; the printer builder (a
// new printer from its board to a config that loads, through the
// Components view only). Runs against the mock
// daemon of a dev server (`npm run dev`), or a real daemon with MOCK=0
// (then BASE_URL is the daemon's `/setup/`, whose config must be empty).
// Needs a Chromium: CHROMIUM=/path/to/chrome (default: playwright's own,
// else /snap/bin/chromium).
//   node scripts/setup-check.mjs [BASE_URL]
import { chromium } from 'playwright-core';
import { existsSync } from 'node:fs';

const [base = 'http://localhost:5173/setup/'] = process.argv.slice(2);
const mock = process.env.MOCK !== '0';
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
function check(cond, what) {
  console.log(`${cond ? 'ok  ' : 'FAIL'} ${what}`);
  if (!cond) failed++;
}

const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 } })).newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(e.message));
page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
const url = (hash, q = 'mock=missing&fast') => `${base}${mock ? `?${q}` : ''}${hash}`;

// 1. An empty daemon: the home page says so and offers a new printer.
await page.goto(url('#/'));
await page.getByTestId('home').waitFor();
check((await page.getByTestId('state-pill').textContent()).includes('No printer defined'), 'home: no printer defined');
check(await page.getByTestId('writes-notice').isVisible(), 'the "writes your config files" notice');
// The mock says the default password is in force while no config loads.
check(await page.getByTestId('password-notice').isVisible(), 'the default-password notice in the header');
check(await page.getByTestId('password-warning').isVisible(), 'the default-password warning on Home');
await page.getByTestId('start-new').click();
await page.getByTestId('np-kin-none').check();
await page.getByTestId('new-printer-create').click();
await page.getByTestId('editor').waitFor();
await page.waitForTimeout(800);
check(await page.getByTestId('components').isVisible(), 'a printer config opens in the Components view');
await page.getByTestId('view-tree').click();
check(await page.getByTestId('dirty').isVisible(), 'new printer opens as an unsaved draft');
const rows = () => page.getByTestId('tree-row').allTextContents();
check((await rows()).some((t) => t.includes('device') && t.includes('"main"')), 'the tree shows the device');

// 2. Add kinematics from the top-level list; it appears in the tree and the form.
await page.getByTestId('add-top').click();
await page.locator('[data-testid=add-item][data-name=kinematics]').click();
await page.waitForTimeout(600);
check((await rows()).some((t) => t.startsWith('kinematics') || t.includes('kinematics')), 'kinematics added from the schema list');
check(await page.getByTestId('node-form').isVisible(), 'the new node is selected with its form');

// 3. Edit a field: the raw text follows, comments kept.
const vel = page.locator('[data-field="value:max-velocity"]');
if (await vel.count()) {
  await vel.fill('123');
  await vel.press('Enter');
  await page.waitForTimeout(600);
  const raw = await page.getByTestId('raw-editor').textContent();
  check(raw.includes('max-velocity 123'), 'a form edit reaches the raw text');
} else check(false, 'kinematics form has max-velocity');

// 4. The daemon's check marks errors (a stepper the kinematics names is missing).
await page.waitForTimeout(800);
check((await page.getByTestId('error-count').count()) > 0, 'diagnostics counted in the toolbar');
check((await page.getByTestId('diag-list').count()) > 0, 'diagnostics listed');

// 5. A draft that does not parse turns the tree off; fixing it brings it back.
await page.getByTestId('view-raw').click();
const cm = page.getByTestId('raw-editor');
await cm.click();
await page.keyboard.press('Control+End');
await page.keyboard.type('\nbroken {');
await page.waitForTimeout(700);
await page.getByTestId('view-tree').click();
check(await page.getByTestId('parse-error').isVisible(), 'unparseable draft: tree and form off, with the reason');
await page.getByTestId('view-raw').click();
await cm.click();
await page.keyboard.press('Control+End');
await page.keyboard.type('}');
await page.waitForTimeout(700);
await page.getByTestId('view-tree').click();
check((await page.getByTestId('parse-error').count()) === 0, 'the tree comes back once it parses');

// 6. Leaving with a draft asks; Stay keeps the page.
await page.locator('a.tab', { hasText: 'Home' }).click();
await page.getByTestId('ask').waitFor();
await page.getByTestId('ask-stay').click();
await page.waitForTimeout(200);
check(await page.getByTestId('editor').isVisible(), 'leave guard: Stay keeps the editor');

// 7. Replace the draft by a template's text through the raw view and save and apply.
if (mock) {
  const tpl = await page.evaluate(async () => (await globalThis.kisekiSetupMock.read('template:ender3-skr-mini-eddy')).text);
  await page.getByTestId('view-raw').click();
  await cm.click();
  await page.keyboard.press('Control+A');
  await page.keyboard.insertText(tpl);
  await page.waitForTimeout(900);
  await page.getByTestId('save-apply').click();
  await page.waitForTimeout(800);
  const msg = (await page.getByTestId('save-message').textContent()) ?? '';
  check(msg.includes('applied'), `save and apply from an empty daemon: "${msg.trim()}"`);
  check((await page.getByTestId('state-pill').textContent()).includes('Idle'), 'the daemon comes up');

  // 8. A conflict: the file changed behind the page.
  await page.getByTestId('view-tree').click();
  await page.locator('[data-testid=tree-row]', { hasText: 'machine' }).first().click();
  await page.evaluate(() => globalThis.kisekiSetupMock.touch('printer'));
  await page.getByTestId('view-raw').click();
  await cm.click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type('\n// mine\n');
  await page.waitForTimeout(700);
  await page.getByTestId('save').click();
  await page.getByTestId('conflict').waitFor();
  check(true, 'a changed file shows the conflict view');
  await page.getByTestId('conflict-mine').click();
  await page.waitForTimeout(600);
  check(((await page.getByTestId('save-message').textContent()) ?? '').includes('Saved'), 'write mine over it');

  // 9. Backups list the saves.
  await page.getByTestId('backups').click();
  await page.getByTestId('backups-dialog').waitFor();
  await page.waitForTimeout(300);
  check((await page.locator('[data-testid=backups-dialog] .pick').count()) >= 1, 'backups listed (the text the forced write replaced)');
  await page.keyboard.press('Escape');
}

// 10. A new board as a copy of a shipped one.
await page.goto(url('#/boards', 'mock=ok&fast'));
await page.getByTestId('new-board').click();
await page.getByTestId('new-board-id').fill('my-ebb36');
await page.locator('[data-testid=new-board] input[value=copy]').check();
await page.getByTestId('new-board-create').click();
await page.getByTestId('editor').waitFor();
await page.waitForTimeout(900);
check((await page.getByTestId('editor').getAttribute('data-file')) === 'board:my-ebb36', 'the new board opens in its editor');
check(await page.getByTestId('valid').isVisible(), 'a copied board checks valid');
await page.getByTestId('save').click();
await page.waitForTimeout(600);
check(((await page.getByTestId('save-message').textContent()) ?? '').includes('Saved'), 'the new board is saved');

// 11. Keyboard: the tree moves with the arrows.
await page.locator('[data-testid=tree-row]').first().focus();
await page.keyboard.press('ArrowDown');
await page.keyboard.press('Enter');
check((await page.getByTestId('node-form').count()) > 0, 'tree: arrows and Enter select a node');

// 12. The printer builder: a new printer from its board, to a config
// that loads, through the Components view only.
if (mock) {
  await page.goto(url('#/'));
  await page.getByTestId('home').waitFor();
  await page.getByTestId('start-new').click();
  await page.waitForTimeout(300);
  await page.getByTestId('np-how-sim').check();
  await page.getByTestId('np-kin-cartesian').check();
  await page.getByTestId('new-printer-create').click();
  await page.getByTestId('components').waitFor();
  await page.waitForTimeout(900);
  const itemStates = () => page.locator('[data-testid=check-item]').evaluateAll((els) => Object.fromEntries(els.map((e) => [e.dataset.id, e.dataset.state])));
  let s = await itemStates();
  check(s.device === 'ok' && s.link === 'ok' && s.kinematics === 'ok' && s.roles === 'todo', `builder: the new draft has its device, link and kinematics; roles open (${JSON.stringify(s)})`);
  let clicks = 0;
  for (; clicks < 15; clicks++) {
    if (await page.getByTestId('component-page').count()) await page.getByTestId('comp-back').click();
    const act = page.locator('[data-testid=check-item][data-state=todo] [data-testid=check-action], [data-testid=check-item][data-state=error] [data-testid=check-action]');
    if (!(await act.count())) break;
    await act.first().click();
    await page.waitForTimeout(900);
  }
  s = await itemStates();
  check(Object.entries(s).every(([k, v]) => v === 'ok' || ['bed', 'part-fan'].includes(k)), `builder: the checklist's actions complete it (${clicks} clicks): ${JSON.stringify(s)}`);
  check((await page.locator('[data-testid=comp][data-key="stepper:stepper-z"]').count()) === 1, 'builder: the steppers the roles need are cards');

  // The catalogue: search, add a bed heater; its page opens.
  await page.getByTestId('cat-search').fill('bed heat');
  await page.locator('[data-testid=cat-item][data-id="heater:bed"]').click();
  await page.getByTestId('component-page').waitFor();
  check((await page.getByTestId('component-page').getAttribute('data-key')) === 'heater:bed', 'catalogue: a bed heater added and opened');
  check(((await page.getByTestId('comp-kdl').textContent()) ?? '').includes('output="main:HB"'), 'catalogue: placed on the free bed output of the board');

  // Pickers: the stepper page picks a socket from the board; used ones marked.
  await page.getByTestId('comp-back').click();
  await page.locator('[data-testid=comp][data-key="stepper:stepper-x"]').click();
  await page.getByTestId('component-page').waitFor();
  check((await page.locator('[data-testid=pick][data-value="main:Y"]').textContent()).includes('used'), 'picker: a socket used by another stepper is marked');
  check((await page.getByTestId('facts').count()) > 0 && (await page.getByTestId('facts').first().textContent()).includes('tmc2209'), 'the board’s driver facts are shown');
  await page.locator('[data-testid=pick][data-value="main:E"]').click();
  await page.waitForTimeout(900);
  check(((await page.getByTestId('comp-kdl').textContent()) ?? '').includes('motor="main:E"'), 'picker: picking a socket writes it');
  await page.locator('[data-testid=pick][data-value="main:X"]').click();
  await page.waitForTimeout(900);

  // Doc references open the bundled docs.
  await page.getByTestId('doc-link').click();
  await page.getByTestId('doc-dialog').waitFor();
  await page.waitForTimeout(300);
  check(((await page.getByTestId('doc-dialog').textContent()) ?? '').includes('Kinematics and steppers'), 'a doc reference opens its section');
  await page.keyboard.press('Escape');

  // Keyboard: a card opens with Enter.
  await page.getByTestId('comp-back').click();
  await page.locator('[data-testid=comp][data-key="axis:x"]').focus();
  await page.keyboard.press('Enter');
  await page.getByTestId('component-page').waitFor();
  check((await page.getByTestId('part').count()) >= 2, 'keyboard: a card opens its page, with its parts (endstop, homing)');
  await page.getByTestId('comp-back').click();

  // Save and apply: the mock daemon loads it.
  await page.waitForTimeout(600);
  check(await page.getByTestId('valid').isVisible(), 'the built config loads (no errors from the check)');
  await page.getByTestId('save-apply').click();
  await page.waitForTimeout(900);
  const msg2 = (await page.getByTestId('save-message').textContent()) ?? '';
  check(msg2.includes('applied'), `builder: save and apply: "${msg2.trim()}"`);
}

check(errors.length === 0, `no page errors${errors.length ? `: ${errors.join(' | ')}` : ''}`);
await browser.close();
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
