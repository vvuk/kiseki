// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The accessibility audit (stage 5): axe-core (a dev dependency, MPL-2.0,
// not shipped) run in Chromium over every shipped tab, idle and printing
// a file with labelled objects, in both schemes, at 1440 px and on a
// phone (390 px, touch); and over each box: the settings, the keyboard
// help, the new tab box, the machine and heater popovers (bottom sheets
// on the phone), the layout file box, and edit mode with the panel
// library. Prints the violations by rule (rule, impact, how many nodes,
// where) and exits 1 when there is any. WCAG 2.2 A and AA rules and
// axe's best practices.
//
// A daemon without --require-token on the simulator, its own data
// directory (it uploads data/test-data/orca-exclude-object.gcode and
// starts and cancels a job):
//   node scripts/a11y-check.mjs http://127.0.0.1:8795/
// Not part of check-web.sh (it needs Chromium and a daemon).
import { chromium } from 'playwright-core';
import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [url = 'http://127.0.0.1:8795/'] = process.argv.slice(2);
const here = dirname(fileURLToPath(import.meta.url));
const AXE = readFileSync(createRequire(import.meta.url).resolve('axe-core/axe.min.js'), 'utf8');
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
const T = (id) => `[data-testid="${id}"]`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- The daemon, from here.
const origin = new URL(url).origin;
const wsUrl = origin.replace(/^http/, 'ws') + '/api/ws';
let nextId = 1;
function call(method, params = {}) {
  return new Promise((resolve) => {
    const ws = new WebSocket(wsUrl, { headers: { Origin: origin } });
    const id = nextId++;
    ws.onopen = () => ws.send(JSON.stringify({ id, method, params }));
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id === id) {
        ws.close();
        resolve(m);
      }
    };
    setTimeout(() => resolve({ error: 'timeout' }), 30_000);
  });
}
const summary = async () => (await call('state.get'))?.result?.summary;
async function idle() {
  await call('job.cancel');
  for (let i = 0; i < 40 && ['printing', 'paused'].includes(await summary()); i++) await sleep(500);
  if ((await summary()) !== 'idle') await call('machine.recover');
  for (let i = 0; i < 40 && (await summary()) !== 'idle'; i++) await sleep(500);
}
async function printing() {
  await idle();
  await fetch(`${origin}/api/files/plate.gcode`, { method: 'PUT', body: readFileSync(join(here, '../../data/test-data/orca-exclude-object.gcode')), headers: { Origin: origin } });
  await call('job.start', { file: 'plate.gcode' });
  for (let i = 0; i < 60; i++) {
    if ((await call('job.objects'))?.result?.objects?.length) break;
    await sleep(500);
  }
}

// ---- The audit.
const found = new Map(); // rule -> { impact, nodes, where: Set, help }
let pages = 0;
async function audit(page, where) {
  await page.addScriptTag({ content: AXE });
  const r = await page.evaluate(async () => {
    // eslint-disable-next-line no-undef
    const res = await axe.run(document, { runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] }, resultTypes: ['violations'] });
    return res.violations.map((v) => ({ id: v.id, impact: v.impact, help: v.help, nodes: v.nodes.map((n) => n.target.join(' ')).slice(0, 4), count: v.nodes.length }));
  });
  pages++;
  for (const v of r) {
    const f = found.get(v.id) ?? { impact: v.impact, help: v.help, nodes: 0, where: new Set(), samples: new Set() };
    f.nodes += v.count;
    f.where.add(where);
    for (const n of v.nodes) f.samples.add(n);
    found.set(v.id, f);
  }
}
async function open(width, scheme, hash) {
  const phone = width < 600;
  const ctx = await browser.newContext({ viewport: { width, height: phone ? 844 : 900 }, isMobile: phone, hasTouch: phone, colorScheme: scheme });
  const page = await ctx.newPage();
  await page.goto(url + hash);
  await page.waitForSelector(T('tabs'));
  await page.waitForTimeout(2000);
  return { ctx, page };
}
const TABS = ['dashboard', 'monitor', 'calibrate'];
for (const state of ['idle', 'printing']) {
  if (state === 'idle') await idle();
  else await printing();
  for (const scheme of ['dark', 'light'])
    for (const width of [1440, 390]) {
      const { ctx, page } = await open(width, scheme, '#/dashboard');
      for (const t of TABS) {
        await page.goto(`${url}#/${t}`);
        await page.waitForTimeout(1500);
        await audit(page, `${t} ${state} ${scheme} ${width}`);
      }
      await ctx.close();
    }
}
// The boxes, idle, both schemes, both widths.
await idle();
for (const scheme of ['dark', 'light'])
  for (const width of [1440, 390]) {
    const tag = `${scheme} ${width}`;
    const { ctx, page } = await open(width, scheme, '#/dashboard');
    const close = async () => {
      await page.keyboard.press('Escape');
      await page.waitForTimeout(300);
    };
    await page.click(T('settings-menu'));
    await page.waitForTimeout(300);
    await audit(page, `settings menu ${tag}`);
    await page.click(T('open-settings'));
    await page.waitForSelector(T('settings'));
    await page.waitForTimeout(300);
    await audit(page, `settings ${tag}`);
    await close();
    await page.keyboard.press('?');
    await page.waitForTimeout(500);
    await audit(page, `keyboard help ${tag}`);
    await close();
    for (const [opener, what] of [
      [T('state-pill'), 'machine popover'],
      [T('heater-chip'), 'heater popover'],
    ]) {
      await page.locator(opener).first().click();
      await page.waitForTimeout(700);
      await audit(page, `${what} ${tag}`);
      await close();
    }
    if (await page.locator(T('tabs-more')).isVisible()) {
      await page.click(T('tabs-more'));
      await page.click(T('tabs-more-new'));
    } else await page.click(T('tab-new'));
    await page.waitForTimeout(500);
    await audit(page, `new tab box ${tag}`);
    if (await page.locator(T('tab-dialog-close')).count()) await page.click(T('tab-dialog-close'));
    await page.waitForTimeout(300);
    // Edit mode with the library, then the layout file box.
    if (await page.locator(T('edit-layout')).isVisible()) await page.click(T('edit-layout'));
    else {
      await page.click(T('settings-menu'));
      await page.click(T('open-settings'));
      await page.click(T('set-edit'));
    }
    await page.waitForSelector(T('edit-bar'));
    await page.waitForTimeout(800);
    await audit(page, `edit mode ${tag}`);
    const files = page.locator('[data-testid="edit-files"], [data-testid="layout-files-open"]').first();
    if (await files.count()) {
      await files.click();
      await page.waitForTimeout(500);
      await audit(page, `layout file box ${tag}`);
      await close();
    }
    await ctx.close();
  }

await browser.close();
const rows = [...found].sort((a, b) => b[1].nodes - a[1].nodes);
console.log(`a11y-check: ${pages} audits, ${rows.length} rules violated, ${rows.reduce((s, [, f]) => s + f.nodes, 0)} nodes`);
for (const [id, f] of rows) {
  console.log(`${id} (${f.impact}): ${f.nodes} nodes in ${f.where.size} audits; ${f.help}`);
  console.log(`   e.g. ${[...f.samples].slice(0, 4).join(' | ')}`);
  console.log(`   in ${[...f.where].slice(0, 4).join('; ')}`);
}
process.exit(rows.length ? 1 : 0);
