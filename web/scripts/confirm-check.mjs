// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The asking actions, the touch slider lock and the panel titles in a
// real browser (jsdom has no layout, no hit testing, no touch):
// - confirmations: at 1440 and 390 px, every asking button of the panels
//   (Machine's Reconnect, Reload config, Abort, Clear queue; Files'
//   Delete; Temperatures' All off; Job's Cancel; Objects' exclusion from
//   the list and from the plate; Bed mesh's Measure and Level Z) and of
//   the Machine popover is double clicked: it turns into Confirm in
//   place, whole and in sight, no other button moves up or down and no
//   request frame of its method is sent; its X backs out; Enter held on
//   it sends nothing, and Esc backs out;
// - the slider lock, with touch (390 px, `hasTouch`): locked, a tap and a
//   drag on the slider and a drag from the lock button send nothing; a
//   tap on the lock unlocks; a tap on the thumb that changes nothing,
//   then 6 s: locked again, and a drag then sends nothing;
// - titles: no panel title is cut on the default Dashboard while a job
//   prints at 1440 and 1280 px in both schemes, nor for any panel type
//   alone at its minimum size (basic and advanced); screenshots;
// - stage 4: a tab's Delete (a menu item that confirms in place)
//   double clicked, and Enter held on it: the tab
//   stays and no frame is sent;
// - stage 5: on a phone (390 px, touch) the asking buttons inside bottom
//   sheets (Machine's Reconnect, the heater sheet's All off,
//   the layout file box's Restore of the tab and of every tab) get a
//   double tap and Enter held: no frame, no
//   restore; "Leave edit mode" with unsaved changes (the edit bar's
//   Cancel at 1440 and 390 px, and the edit-bar-failed box with the
//   chunk blocked) the same: edit mode is not left; the camera's
//   plain-load choice (a one-step checkbox: on the page's own origin
//   while the daemon asks for logins, and offered after a failed
//   anonymous load from another host) double clicked and double tapped:
//   chosen once, not taken back by the second press, which acts on
//   nothing else;
// - header lines: on the shipped Dashboard and Monitor tabs while a job
//   prints, at 1440, 1280 and 390 px, every header aside shown is whole
//   (items that do not fit are dropped whole, none is cut).
//   node scripts/confirm-check.mjs URL OUTDIR   (ONLY=confirm: part 1 only)
// Against a `--sim` daemon without `--require-token`, its own socket and
// data directory: it uploads `data/test-data/orca-exclude-object.gcode`,
// starts and cancels jobs and queues dwells. Needs a Chromium (as
// scripts/shots.mjs). Exit status 1 when a check fails.
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [url = 'http://127.0.0.1:8795/', out = 'confirm-shots'] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
const here = dirname(fileURLToPath(import.meta.url));
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const T = (id) => `[data-testid="${id}"]`;
let failed = 0;
const check = (ok, what) => {
  if (!ok) failed++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
};

// ---- The daemon, from here (not through the page).
const origin = new URL(url).origin;
const wsUrl = origin.replace(/^http/, 'ws') + '/api/ws';
let nextId = 1;
function call(method, params = {}, wait = true) {
  return new Promise((resolve) => {
    const ws = new WebSocket(wsUrl, { headers: { Origin: origin } });
    const id = nextId++;
    ws.onopen = () => {
      ws.send(JSON.stringify({ id, method, params }));
      if (!wait) setTimeout(() => (ws.close(), resolve(null)), 300);
    };
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id === id) {
        ws.close();
        resolve(m);
      }
    };
    setTimeout(() => resolve({ error: 'timeout' }), 60_000);
  });
}
const summary = async () => (await call('state.get'))?.result?.summary;
async function idle() {
  await call('job.cancel').catch(() => {});
  for (let i = 0; i < 40 && (await summary()) === 'printing'; i++) await sleep(500);
  await call('queue.clear');
  await call('machine.abort');
  if ((await summary()) !== 'idle') await call('machine.recover');
  for (let i = 0; i < 40 && (await summary()) !== 'idle'; i++) await sleep(500);
}
const PLATE = readFileSync(join(here, '../../data/test-data/orca-exclude-object.gcode'));
async function print() {
  await idle();
  await fetch(`${origin}/api/files/plate.gcode`, { method: 'PUT', body: PLATE, headers: { Origin: origin } });
  const r = await call('job.start', { file: 'plate.gcode' });
  check(!r.error, `job.start plate.gcode${r.error ? `: ${JSON.stringify(r.error)}` : ''}`);
  for (let i = 0; i < 40; i++) {
    const j = (await call('job.objects'))?.result;
    if (j?.objects?.length) break;
    await sleep(500);
  }
}

// ---- A page with the panels under test on one tab.
const tab = (panels) => JSON.stringify({ v: 2, tabs: [{ id: 'dashboard', name: 'Dashboard', icon: 'layout-grid', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels }] });
const P = (id, type, x, y, w, h, view = 'basic') => ({ id, type, x, y, w, h, view, options: {} });
const ASKING = tab([
  P('m', 'machine', 0, 0, 4, 7),
  P('f', 'files', 4, 0, 4, 5),
  P('t', 'temperatures', 8, 0, 4, 5),
  P('j', 'job', 0, 7, 4, 5),
  P('o', 'objects', 4, 7, 8, 6, 'advanced'),
  P('fa', 'fans', 8, 5, 4, 2),
]);
async function open(width, opts = {}) {
  const mobile = width < 600;
  const ctx = await browser.newContext({ viewport: { width, height: mobile ? 844 : 1000 }, isMobile: mobile, hasTouch: mobile || !!opts.touch, colorScheme: opts.scheme ?? 'dark' });
  const page = await ctx.newPage();
  const frames = [];
  page.on('websocket', (ws) =>
    ws.on('framesent', (f) => {
      try {
        frames.push(JSON.parse(f.payload).method);
      } catch {
        /* not JSON */
      }
    }),
  );
  await page.addInitScript(([layout, lock, onBed]) => {
    if (onBed) sessionStorage.setItem('kiseki.on-bed', JSON.stringify({ instance: null, t: -1, text: 'The nozzle may be resting on the bed.' }));
    if (!sessionStorage.getItem('seeded')) {
      if (layout) localStorage.setItem('kiseki.layout', layout);
      if (lock) localStorage.setItem('kiseki.sliderlock', lock);
      sessionStorage.setItem('seeded', '1');
    }
  }, [opts.layout ?? null, opts.lock ?? null, !!opts.onBed]);
  await page.goto(url + '#/dashboard');
  await page.waitForSelector(T('panel'));
  await sleep(2500);
  return { ctx, page, frames };
}

/** Double click `loc` (an asking button): it must turn into Confirm in
 *  place, in sight, moving no other button up or down, with no frame of
 *  `method` sent; its X backs out; Enter held on it sends nothing. */
async function asking(s, loc, ask, method, what, how = {}) {
  const { page, frames } = s;
  // `how.touch`: two taps 100 ms apart (a touch screen's double tap), not
  // the mouse. `how.acted`: what the act would have done when it sends no
  // frame (a layout change): a description of it, or null.
  const acted = how.acted ?? (async () => null);
  if (!(await loc.count())) return check(false, `${what}: no arming control`);
  // In the middle of the window: clear of the bottom tab bar at 390 px.
  await loc.evaluate((e) => e.scrollIntoView({ block: 'center' }));
  await sleep(200);
  if (await loc.isDisabled()) return check(false, `${what}: the arming control is disabled`);
  const b = await loc.boundingBox();
  const x = b.x + b.width / 2;
  const y = b.y + b.height / 2;
  const hit = await loc.evaluate((e, [x, y]) => e.contains(document.elementFromPoint(x, y)), [x, y]);
  if (!hit) return check(false, `${what}: something else is over the arming control`);
  const before = frames.filter((m) => m === method).length;
  const sentNow = () => (method ? frames.filter((m) => m === method).length - before : 0);
  // Every other button in sight, and its height on the page.
  await page.evaluate(() => (window.__tops = [...document.querySelectorAll('button')].map((e) => [e, e.getBoundingClientRect().top])));
  if (how.touch) {
    await page.touchscreen.tap(x, y);
    await sleep(100);
    await page.touchscreen.tap(x, y);
  } else await page.mouse.dblclick(x, y);
  await sleep(150);
  const moved = await page.evaluate(() => window.__tops.filter(([e, t]) => e.isConnected && e.getClientRects().length && Math.abs(e.getBoundingClientRect().top - t) > 1).map(([e]) => (e.dataset.testid ?? e.textContent).trim().slice(0, 20)));
  await sleep(600);
  // What confirms: the button, or `how.on` (a shape on the plate).
  const at = how.on ?? page.locator(T(`${ask}-yes`)).first();
  const inSight = (await at.count()) > 0 && (await at.evaluate((e) => {
    const r = e.getBoundingClientRect();
    return e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)) && e.scrollWidth <= e.clientWidth + 1;
  }).catch(() => true));
  const did = await acted();
  const under = await at.evaluate((e, [x, y]) => e.contains(document.elementFromPoint(x, y)), [x, y]).catch(() => false);
  check(under, `${what}: Confirm is under the pointer that armed it`);
  check(inSight && sentNow() === 0 && did === null && (how.grows || moved.length === 0), `${what}: ${how.touch ? 'double tap' : 'double click'}: Confirm ${inSight ? 'whole and in sight' : 'MISSING, cut or hidden'}, ${method ?? 'any'} frames ${sentNow()}, moved: ${moved.join(', ') || 'none'}${did ? `, ACTED: ${did}` : ''}`);
  await page.screenshot({ path: `${out}/${what.replace(/[^a-z0-9]+/gi, '-')}.png` });
  const no = page.locator(T(how.no ?? `${ask}-no`)).first();
  if (how.touch) await no.tap();
  else {
    // Double clicked at both ends in turn: no neighbour moving back under
    // the pointer may be pressed.
    const all = frames.length;
    for (const side of [0.1, 0.9]) {
      if (side > 0.5) {
        await sleep(600);
        await page.mouse.click(x, y);
        await sleep(650);
      }
      const r = await no.boundingBox();
      if (r) await page.mouse.dblclick(r.x + r.width * side, r.y + r.height / 2);
      await sleep(150);
    }
    const extra = frames.slice(all).filter((m) => !/subscribe|get|list|log|ping/.test(m ?? ''));
    check(extra.length === 0, `${what}: a double click on the X presses nothing else: ${extra.join(', ') || 'none'}`);
    await sleep(500);
  }
  await sleep(200);
  check((await page.locator(T(ask)).count()) === 0 && (await loc.count()) > 0 && sentNow() === 0, `${what}: the X backs out`);
  if (!(await loc.count())) return;
  await loc.focus();
  await page.keyboard.down('Enter');
  await sleep(700);
  for (let i = 0; i < 15; i++) {
    await page.keyboard.down('Enter');
    await sleep(30);
  }
  await page.keyboard.up('Enter');
  await sleep(300);
  const didH = await acted();
  check(sentNow() === 0 && didH === null, `${what}: Enter held on it: ${method ?? 'any'} frames ${sentNow()}${didH ? `, ACTED: ${didH}` : ''}`);
  await page.keyboard.press('Escape');
  await sleep(200);
  check((await page.locator(T(ask)).count()) === 0 && (await loc.count()) > 0, `${what}: Esc backs out, and closes nothing else`);
  // The next button may be scrolled to this very point.
  await sleep(500);
}

// ---- 1. Confirmations.
// A fresh daemon has no file and its motors released (a dwell would not
// queue, Delete would have nothing to act on): set both up first.
await fetch(`${origin}/api/files/plate.gcode`, { method: 'PUT', body: PLATE, headers: { Origin: origin } });
await call('machine.enable');
// The Toolhead's homes, the nozzle said to rest on the bed, in a row
// that grows and wraps. Before anything homes Z: that clears it.
for (const [width, columns] of [[1440, 5], [1440, 3], [390, 5]]) {
  const t = await open(width, { layout: tab([P('h', 'toolhead', 0, 0, columns, 8, 'advanced')]), onBed: true });
  for (const id of ['home-all', 'home-z', 'pad-home']) await asking(t, t.page.locator(T(id)), 'th-ask-home', 'machine.home', `${width} Toolhead (${columns} columns) ${id}`, { grows: true });
  await t.ctx.close();
}
for (const width of [1440, 390]) {
  await idle();
  let s = await open(width, { layout: ASKING });
  const m = s.page.locator('[data-type="machine"]');
  await asking(s, m.locator(T('machine-reconnect')), 'ask-reconnect', 'session.reconnect', `${width} Machine Reconnect`);
  await asking(s, m.locator(T('machine-reload')), 'ask-reload', 'config.reload', `${width} Machine Reload`);
  await asking(s, s.page.locator('[data-type="files"] [data-testid="file-row"][data-name="plate.gcode"] [data-testid="file-delete"]').or(s.page.locator(`[data-type="files"] ${T('file-delete')}`)).first(), 'files-delete-ask', 'files.delete', `${width} Files Delete`);
  await asking(s, s.page.locator(`[data-type="temperatures"] ${T('all-off')}`), 'alloff-ask', 'heater.off_all', `${width} Temperatures All off`);
  // The popover's copy.
  await s.page.click(T('state-pill'));
  await sleep(800);
  await asking(s, s.page.locator(`${T('machine-pop')} ${T('machine-reconnect')}`), 'ask-reconnect', 'session.reconnect', `${width} Machine popover Reconnect`);
  await s.page.keyboard.press('Escape');
  await sleep(300);
  // Abort and Clear queue: a dwell running, another waiting.
  void call('gcode.run', { line: 'G4 P60000' }, false);
  await sleep(500);
  void call('gcode.run', { line: 'G4 P60000' }, false);
  for (let i = 0; i < 40; i++) {
    const q = (await call('state.get'))?.result?.queue;
    if (q?.running && q?.pending > 0) break;
    await sleep(250);
  }
  await sleep(1000);
  await m.locator('details.more summary').click();
  await sleep(300);
  await asking(s, m.locator(T('machine-abort')), 'ask-abort', 'machine.abort', `${width} Machine Abort`);
  await asking(s, m.locator(T('machine-clear')), 'ask-clear', 'queue.clear', `${width} Machine Clear queue`);
  await s.ctx.close();
  await idle();
  // Bed mesh's Measure and Level Z (idle, every axis homed: they are
  // enabled then; the panel sends `gcode.run`).
  await call('machine.enable');
  await call('machine.home', { axes: [] });
  s = await open(width, { layout: tab([P('b', 'bedmesh', 0, 0, 6, 6)]) });
  const bm = s.page.locator('[data-type="bedmesh"]');
  await asking(s, bm.locator(T('mesh-measure')), 'mesh-ask-measure', 'gcode.run', `${width} Bed mesh Measure`);
  // The test fixture config has no z-tilt or quad-gantry-level: Level Z is then disabled, with
  // the daemon's reason as its tooltip. With either it asks and sends.
  if (await bm.locator(T('mesh-tilt')).isDisabled()) {
    const why = await bm.locator(T('mesh-tilt')).getAttribute('title');
    check(/z-tilt/.test(why ?? ''), `${width} Bed mesh Level Z: disabled with its reason as tooltip`);
  } else {
    await asking(s, bm.locator(T('mesh-tilt')), 'mesh-ask-tilt', 'gcode.run', `${width} Bed mesh Level Z`);
  }
  await s.ctx.close();
  await idle();
  // Printing: Job's Cancel, Objects' exclusion.
  await print();
  s = await open(width, { layout: ASKING });
  await asking(s, s.page.locator(`[data-type="job"] ${T('job-cancel')}`), 'job-cancel-ask', 'job.cancel', `${width} Job Cancel`);
  const o = s.page.locator('[data-type="objects"]');
  await asking(s, o.locator('.list .pick:not(:disabled)').first(), 'confirm', 'job.exclude_object', `${width} Objects exclude from the list`);
  await asking(s, o.locator('g.obj:not(.excluded)').first(), 'confirm', 'job.exclude_object', `${width} Objects exclude from the plate`, { on: o.locator('g.obj:not(.excluded)').first(), no: 'plate-cancel' });
  await s.ctx.close();
}
await idle();

// ONLY=confirm: the confirmations alone (to show them failing on an older build).
if (process.env.ONLY === 'confirm') {
  await browser.close();
  console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
  process.exit(failed ? 1 : 0);
}

// ---- 1b. Stage 4: a tab's Delete (a menu item that confirms in place). A
// double click on it, its X, and Enter held on it: the tab stays (in the strip and
// in the stored document) and no frame at all is sent.
for (const width of [1440, 390]) {
  const doc = JSON.stringify({
    v: 3,
    tabs: [
      ...JSON.parse(tab([P('j', 'job', 0, 0, 4, 5)])).tabs,
      { id: 'tune', name: 'Tune', icon: 'gauge', grid: { columns: 2, rows: { mode: 'fixed', px: 500 }, gap: 12 }, panels: [P('b', 'bedmesh', 0, 0, 1, 1)] },
    ],
  });
  const s = await open(width, { layout: doc });
  const { page, frames } = s;
  await page.goto(url + '#/tune');
  await sleep(800);
  const strip = async () => (await page.locator(`${T('tabs')} a`).allTextContents()).join('|');
  const kept = async () => /Tune/.test(await strip()) && (await page.evaluate(() => JSON.parse(localStorage.getItem('kiseki.layout')).tabs.some((t) => t.id === 'tune')));
  await page.click(T('edit-layout'));
  await sleep(300);
  await page.click(T('tab-menu'));
  await sleep(300);
  const item = page.locator(T('tab-delete'));
  const b = await item.boundingBox();
  const x = b.x + b.width / 2;
  const y = b.y + b.height / 2;
  const before = frames.length;
  await page.mouse.dblclick(x, y);
  await sleep(750);
  const word = await page.locator(T('tab-delete-ask-yes')).textContent().catch(() => null);
  check(word === 'Confirm' && (await kept()) && frames.length === before, `${width} Delete tab: double click: the item says “${word}”, tab kept ${await kept()}, frames ${frames.slice(before).join(', ') || 'none'}`);
  await page.screenshot({ path: `${out}/${width}-delete-tab.png` });
  await page.locator(T('tab-delete-ask-no')).click();
  await sleep(200);
  check((await item.count()) === 1, `${width} Delete tab: the X backs out, the menu stays open`);
  await page.keyboard.press('Escape');
  await sleep(200);
  // Enter held on the menu item.
  await page.click(T('tab-menu'));
  await sleep(300);
  await page.locator(T('tab-delete')).focus();
  await page.keyboard.down('Enter');
  await sleep(700);
  for (let i = 0; i < 15; i++) {
    await page.keyboard.down('Enter');
    await sleep(30);
  }
  await page.keyboard.up('Enter');
  await sleep(300);
  await page.keyboard.press('Escape');
  await sleep(200);
  const stillIn = /Tune/.test(await strip());
  check(stillIn && (await kept()) && frames.length === before, `${width} Delete tab: Enter held on it: tab kept ${stillIn}, frames ${frames.slice(before).join(', ') || 'none'}`);
  await s.ctx.close();
}

// ---- 1c. Stage 5's asking surface.
// (a) Asking buttons inside the bottom sheets on a phone (390 px, touch): the
// Machine sheet's Reconnect (its only question), the heater sheet's All off, the
// layout file box's Restore questions (no frame: the draft must not
// change). A double tap, then Enter held.
{
  await idle();
  const s = await open(390, { layout: ASKING });
  const { page } = s;
  const isSheet = async (id) => page.locator(T(id)).evaluate((e) => e.classList.contains('sheet')).catch(() => false);
  const machine = async () => {
    if (!(await page.locator(T('machine-pop')).count())) await page.locator(T('state-pill')).tap();
    await sleep(800);
    check(await isSheet('machine-pop'), '390 touch: the Machine popover is a bottom sheet');
  };
  await machine();
  await asking(s, page.locator(`${T('machine-pop')} ${T('machine-reconnect')}`), 'ask-reconnect', 'session.reconnect', '390 touch sheet Machine Reconnect', { touch: true });
  if (await page.locator(T('machine-pop')).count()) await page.keyboard.press('Escape');
  await sleep(300);
  await page.locator(T('heater-chip')).first().tap();
  await sleep(800);
  check(await isSheet('heater-pop'), '390 touch: the heater popover is a bottom sheet');
  await asking(s, page.locator(`${T('heater-pop')} ${T('all-off')}`), 'alloff-ask', 'heater.off_all', '390 touch sheet heater All off', { touch: true });
  if (await page.locator(T('heater-pop')).count()) await page.keyboard.press('Escape');
  await sleep(300);
  // The layout file box (edit mode), a sheet too: Restore asks; what it
  // would do is a change of the draft (Save is not pressed).
  await page.locator(T('edit-layout')).tap();
  await page.waitForSelector(T('edit-bar'));
  const files = async () => {
    if (!(await page.locator(T('layout-files')).count())) await page.locator(T('layout-files-open')).tap();
    await page.waitForSelector(T('layout-files'));
    await sleep(500);
  };
  const order = () => page.evaluate(() => [...document.querySelectorAll('[data-testid="panel"]')].map((p) => p.dataset.id).join(','));
  const base = await order();
  const changed = async () => ((await page.locator(T('import-message')).count()) ? `restored (${await order()})` : null);
  await files();
  check(await isSheet('layout-files'), '390 touch: the layout file box is a bottom sheet');
  await asking(s, page.locator(`${T('layout-files')} ${T('restore-tab')}`), 'restore-tab-ask', null, '390 touch sheet Restore the tab', { touch: true, acted: changed });
  await files();
  await asking(s, page.locator(`${T('layout-files')} ${T('restore-all')}`), 'restore-all-ask', null, '390 touch sheet Restore every tab', { touch: true, acted: changed });
  check((await order()) === base, `390 touch sheet Restore: the panels as before (${await order()})`);
  await s.ctx.close();
}

// (b) Leave edit mode with unsaved changes: the edit bar's Cancel (1440,
// mouse; 390, touch), and the edit-bar-failed box's "Leave edit mode"
// (its chunk blocked; the session made dirty by dragging a tab in the
// strip, which is in the main chunk). The act would leave edit mode.
const leftEdit = (page) => async () => ((await page.locator('[data-testid="edit-bar"], [data-testid="lazy-failed"]').count()) ? null : 'left edit mode, the changes dropped');
for (const width of [1440, 390]) {
  const touch = width < 600;
  const s = await open(width, { layout: ASKING });
  const { page } = s;
  if (touch) await page.locator(T('edit-layout')).tap();
  else await page.click(T('edit-layout'));
  await page.waitForSelector(T('edit-bar'));
  await sleep(500);
  // One change: the first panel removed (on a phone, moved down).
  const first = page.locator(`${T('panel')} ${touch ? T('panel-down') : T('panel-remove')}`).first();
  if (touch) await first.tap();
  else await first.click();
  await sleep(300);
  check(!!(await page.locator(T('layout-undo')).isEnabled()), `${width} edit bar Cancel: a change made (Undo enabled)`);
  await asking(s, page.locator(T('layout-cancel')), 'layout-cancel-ask', null, `${width} edit bar Cancel with a change`, { touch, acted: leftEdit(page) });
  await s.ctx.close();
}
{
  const s = await open(1440, { layout: tab([P('j', 'job', 0, 0, 4, 5)]) });
  const { page } = s;
  await page.route('**/assets/EditBar-*.js', (r) => r.abort());
  await page.click(T('edit-layout'));
  await page.waitForSelector(T('lazy-failed'));
  const strip = async () => (await page.locator(`${T('tabs')} a`).allTextContents()).join('|');
  const was = await strip();
  const tabs = page.locator(`${T('tabs')} a`);
  await tabs.nth(1).dragTo(tabs.nth(0));
  await sleep(400);
  const now = await strip();
  check(now !== was, `edit bar failed: a tab dragged in the strip makes the session dirty (${was} -> ${now})`);
  await page.screenshot({ path: `${out}/1440-editbar-failed.png` });
  await asking(s, page.locator(T('lazy-close')), 'leave-ask', null, '1440 edit bar failed Leave edit mode with a change', { acted: leftEdit(page) });
  await s.ctx.close();
}

// (c) The camera's plain-load choice: one step (a checkbox, no question
// after it). A double click (1440) or a double tap (390) on it chooses
// once: the choice stays on (the second press does not take it back),
// and the second press acts on nothing that replaced it. The page is told
// that the daemon asks for logins (`/api/auth` answered here), so an
// address on the page's own origin waits for the choice; another host
// that sends no CORS header offers it after its anonymous load failed.
for (const width of [1440, 390]) {
  const touch = width < 600;
  const other = origin.replace('127.0.0.1', 'localhost');
  for (const [name, href, box] of [
    ['own origin', `${origin}/favicon.svg`, 'camera-ask'],
    ['other host, no CORS', `${other}/favicon.svg`, 'camera-failed'],
  ]) {
    if (href === `${other}/favicon.svg` && other === origin) continue;
    const s = await open(width, { layout: tab([{ ...P('c', 'camera', 0, 0, 6, 5), options: { url: href, kind: 'snapshot' } }]) });
    const { page } = s;
    await page.route('**/api/auth', (r) => r.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ required: true, ok: true, name: 'check' }) }));
    await page.reload();
    await page.waitForSelector(T('panel'));
    const allow = page.locator(`${T(box)} ${T('camera-allow')}`);
    await allow.waitFor({ timeout: 15000 }).catch(() => {});
    if (!(await allow.count())) {
      check(false, `${width} camera ${name}: no plain-load offer`);
      await s.ctx.close();
      continue;
    }
    await page.screenshot({ path: `${out}/${width}-camera-offer-${name.replace(/[^a-z]+/g, '-')}.png` });
    const b = await allow.boundingBox();
    const x = b.x + b.width / 2;
    const y = b.y + b.height / 2;
    // Every click that lands on a control of the panel, counted in the page.
    await page.evaluate(() => {
      window.__acts = [];
      document.addEventListener('click', (e) => {
        const c = e.target.closest?.('button, input, a, select, label');
        if (c) window.__acts.push(c.dataset.testid ?? c.tagName.toLowerCase());
      }, true);
    });
    if (touch) {
      await page.touchscreen.tap(x, y);
      await sleep(100);
      await page.touchscreen.tap(x, y);
    } else await page.mouse.dblclick(x, y);
    await sleep(1500);
    const chosen = await page.evaluate((h) => JSON.parse(localStorage.getItem('kiseki.camera-plain') ?? '[]').includes(h), href);
    const acts = await page.evaluate(() => window.__acts);
    const live = await page.locator(T('camera-img')).evaluate((e) => e.complete && e.naturalWidth > 0).catch(() => false);
    const extra = acts.filter((a) => a !== 'camera-allow' && a !== 'label');
    check(chosen && extra.length === 0 && acts.filter((a) => a === 'camera-allow').length <= 2, `${width} camera ${name}: ${touch ? 'double tap' : 'double click'} on the plain-load choice: chosen ${chosen}, picture ${live ? 'live' : 'not live'}, clicks on ${acts.join(', ') || 'nothing'}`);
    await page.screenshot({ path: `${out}/${width}-camera-chosen-${name.replace(/[^a-z]+/g, '-')}.png` });
    await page.evaluate(() => localStorage.removeItem('kiseki.camera-plain'));
    await s.ctx.close();
  }
}

// ---- 2. The touch slider lock (390 px, touch).
{
  const s = await open(390, { layout: tab([P('fa', 'fans', 0, 0, 12, 3)]), lock: 'on' });
  const { page, frames } = s;
  const cdp = await s.ctx.newCDPSession(page);
  const touch = async (type, x, y) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y }] });
  const slider = page.locator('input[type="range"][data-testid$="-slider"]').first();
  const lock = page.locator('button[data-testid$="-slider-lock"]').first();
  await slider.evaluate((e) => e.scrollIntoView({ block: 'center' }));
  const fans = () => frames.filter((m) => m === 'fan.set').length;
  const drag = async (x0, x1, y) => {
    await touch('touchStart', x0, y);
    for (let i = 1; i <= 8; i++) await touch('touchMove', x0 + ((x1 - x0) * i) / 8, y);
    await touch('touchEnd');
    await sleep(400);
  };
  const b = await slider.boundingBox();
  const y = b.y + b.height / 2;
  const v0 = await slider.inputValue();
  check(await slider.isDisabled(), 'slider lock: locked at first (input disabled)');
  await page.touchscreen.tap(b.x + b.width * 0.8, y);
  await drag(b.x + 4, b.x + b.width - 4, y);
  const lb = await lock.boundingBox();
  await drag(lb.x + lb.width / 2, b.x + b.width - 4, lb.y + lb.height / 2);
  check(fans() === 0 && (await slider.inputValue()) === v0 && (await slider.isDisabled()), `slider lock: a tap, a drag and a drag from the lock button send nothing (fan.set frames ${fans()})`);
  await page.screenshot({ path: `${out}/slider-locked-390.png` });
  await page.touchscreen.tap(lb.x + lb.width / 2, lb.y + lb.height / 2);
  await sleep(300);
  check(!(await slider.isDisabled()), 'slider lock: a tap on the lock unlocks');
  await page.screenshot({ path: `${out}/slider-unlocked-390.png` });
  // A tap on the thumb where it is: no change, no `change` event.
  const v = Number(await slider.inputValue());
  const [mn, mx] = await slider.evaluate((e) => [Number(e.min), Number(e.max)]);
  const tx = b.x + 8 + ((b.width - 16) * (v - mn)) / (mx - mn);
  await page.touchscreen.tap(tx, y);
  const sentAtTap = fans();
  await sleep(6000);
  check(await slider.isDisabled(), `slider lock: locked again 6 s after a tap on the thumb (fan.set frames from the tap ${sentAtTap})`);
  await drag(b.x + 4, b.x + b.width - 4, y);
  check(fans() === sentAtTap, `slider lock: relocked, a drag sends nothing (fan.set frames ${fans() - sentAtTap})`);
  await s.ctx.close();
}

// ---- 3. Titles while printing.
await print();
const measure = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="panel"]')].map((p) => {
      const h = p.querySelector('h2');
      if (!h) return { type: p.dataset.type, title: null, cut: true, w: 0 };
      // The uncut width: a hidden copy laid out alone (Chromium's
      // scrollWidth does not show an ellipsis' cut).
      const c = h.cloneNode(true);
      c.removeAttribute('id');
      c.style.cssText = 'position:absolute;visibility:hidden;width:auto;max-width:none;min-width:0;flex:none;left:0;top:0';
      h.parentElement.appendChild(c);
      const full = c.getBoundingClientRect().width;
      c.remove();
      const w = h.getBoundingClientRect().width;
      return { type: p.dataset.type, title: h.textContent, cut: full > w + 0.01, w: Math.round(w), full: Math.round(full) };
    }),
  );
for (const scheme of ['dark', 'light']) {
  for (const width of [1440, 1280]) {
    const s = await open(width, { scheme });
    const m = await measure(s.page);
    const cut = m.filter((x) => x.cut);
    check(m.length > 0 && cut.length === 0, `titles: default Dashboard printing ${width} px ${scheme}: ${m.length} panels, cut: ${cut.map((x) => `${x.title} (${x.w} of ${x.full} px)`).join(', ') || 'none'}`);
    await s.page.screenshot({ path: `${out}/printing-dash-${width}-${scheme}.png` });
    await s.ctx.close();
  }
}
// Header lines (asides) while printing, on the shipped Dashboard and
// Monitor tabs: whole items or none, never a cut one (stage 3 fix round,
// finding 5: "below 100 ms for (" was cut mid-figure).
const asides = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll('[data-testid="panel-head"] > .aside')]
      .filter((a) => getComputedStyle(a).display !== 'none')
      .map((a) => {
        const r = a.getBoundingClientRect();
        const items = [...a.querySelectorAll('.pair, .stat, [data-aside-item], :scope > *')].filter((e) => getComputedStyle(e).display !== 'none' && e.getClientRects().length);
        const partly = items.filter((e) => e.getBoundingClientRect().right > r.right + 0.5).map((e) => e.textContent.replace(/\s+/g, ' ').trim().slice(0, 30));
        return { type: a.closest('[data-type]')?.dataset.type, cut: a.scrollWidth > a.clientWidth + 0.5 || partly.length > 0, partly };
      }),
  );
for (const width of [1440, 1280, 390]) {
  for (const hash of ['#/dashboard', '#/monitor']) {
    const s = await open(width);
    await s.page.evaluate((h) => (location.hash = h), hash);
    await sleep(3000);
    const a = await asides(s.page);
    const cut = a.filter((x) => x.cut);
    check(a.length > 0 && cut.length === 0, `header lines: ${hash} printing ${width} px: ${a.length} shown, cut: ${cut.map((x) => `${x.type} (${x.partly.join('; ')})`).join(', ') || 'none'}`);
    await s.ctx.close();
  }
}

// Every panel type at its minimum size (from the registry's source).
const reg = readFileSync(join(here, '../src/lib/panels/registry.ts'), 'utf8');
// Each entry of PANELS: `def(` (sizes basic, min), `def2(`/`lazy2(`
// (basic, advanced, min), `mon(` (basic, min, then an advanced size when
// it has one), an object spreading a `def(`, or an object with
// `min: s(..)`; the type is its first quoted string outside `import(...)`.
const mins = [];
const list = reg.slice(reg.indexOf('export const PANELS'));
for (const part of list.split(/\n {2}(?=def2?\(|lazy2?\(|mon\(|\{)/).slice(1)) {
  const kind = /^(?:\{\s*\.\.\.)?(def2?|lazy2?|mon)\(/.exec(part)?.[1] ?? 'object';
  const type = /(?:^|[^(])["']([\w-]+)["']/.exec(part.replace(/import\([^)]*\)/g, ''))?.[1];
  const sizes = [...part.matchAll(/s\((\d+),\s*(\d+)\)/g)].map((m) => [+m[1], +m[2]]);
  const adv = kind.endsWith('2') || (kind === 'mon' && sizes.length > 2);
  const min = kind === 'object' ? /min:\s*s\((\d+),\s*(\d+)\)/.exec(part)?.slice(1).map(Number) : sizes[kind.endsWith('2') ? 2 : 1];
  if (type && min) mins.push([type, min[0], min[1], adv]);
}
check(mins.length >= 20, `titles: ${mins.length} panel types read from the registry (${mins.map((m) => m[0]).join(' ')})`);
for (const scheme of ['dark', 'light']) {
  for (const [type, w, h, adv] of mins) {
    for (const view of adv ? ['basic', 'advanced'] : ['basic']) {
      const s = await open(1280, { scheme, layout: tab([P('p', type, 0, 0, w, h, view)]) });
      const m = (await measure(s.page))[0];
      check(m && !m.cut, `titles: ${type} at its minimum ${w}x${h} ${view} ${scheme}: "${m?.title}" ${m?.cut ? 'CUT' : 'whole'} (${m?.w} px)`);
      if (scheme === 'light' || view === 'advanced') await s.page.locator(T('panel')).first().screenshot({ path: `${out}/min-${type}-${view}-${scheme}.png` });
      await s.ctx.close();
    }
  }
}
await idle();
await browser.close();
console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
process.exit(failed ? 1 : 0);
