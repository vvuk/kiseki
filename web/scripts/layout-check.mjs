// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Dashboard's layout in a real browser (jsdom has no layout, so no
// drag): outside edit mode a drag on a panel header moves nothing; in edit
// mode a panel is dragged by its header and resized by its corner with
// the mouse, Save writes the document (`localStorage` `kiseki.layout`) and
// a reload shows it; a "fit" rows tab fills the window; a panel is
// maximised. Then: a panel dragged in from the library with the mouse; a
// panel removed and Cancel (it comes back working); a column change: the
// screen in edit mode is the draft, Save stores it, a reload shows the
// same, and Cancel of a column change restores the screen exactly.
// Then the Monitor tab: edit mode (move, resize, remove, add, Save,
// reload), Reset restoring that tab only, and a version 2 document
// migrated to version 3. Stage 4: a tab made in the page (New tab, its
// panels, Save, reload, rename, move, delete, Undo; old addresses); the
// fix round: Copy to tab stores no overlap, a long name in the rail.
// Stage 5, the phone: reorder by the arrows kept after Save and a
// reload, a fold kept after a reload, no tab scrolling sideways.
// Screenshots of each step go to OUTDIR.
//
// The library drag uses the real (CDP) mouse. gridstack's drag-in sends a
// bubbling CustomEvent named `dragstart` from the library item when its
// own mouse drag starts; Playwright's Chromium mouse takes any such event
// for the start of a native HTML5 drag and waits for the browser's drag
// data, which never comes, so `mouse.move` hangs (a browser driven by a
// person has no such wait). The page here stops that CustomEvent at the
// window before Playwright's listener sees it; native drag events pass.
//   node scripts/layout-check.mjs URL OUTDIR
// Needs a Chromium (as scripts/shots.mjs). Exit status 1 when a check fails.
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync } from 'node:fs';

const [url = 'http://127.0.0.1:8795/', out = 'layout-shots'] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
const check = (ok, what) => {
  if (!ok) failed++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
};
const T = (id) => `[data-testid="${id}"]`;
/** Cancel edit mode; with unsaved changes it asks (stage 4): the
 *  question's Yes after its guard. */
async function cancelEdit(page) {
  await page.click(T('layout-cancel'));
  if (await page.locator(T('layout-cancel-ask')).count()) {
    await page.waitForTimeout(600);
    await page.click(T('layout-cancel-ask-yes'));
  }
  await page.waitForTimeout(200);
}
const stored = (page) => page.evaluate(() => localStorage.getItem('kiseki.layout'));
const placeOf = (page, id) =>
  page.evaluate((id) => {
    const d = JSON.parse(localStorage.getItem('kiseki.layout') ?? 'null');
    return d?.tabs?.[0]?.panels?.find((p) => p.id === id) ?? null;
  }, id);
const box = (page, id) => page.locator(`[data-panel="${id}"]`).boundingBox();
/** A panel's place in the page (not the viewport). */
const pagePos = (page, id) =>
  page.evaluate((id) => {
    const r = document.querySelector(`[data-panel="${id}"]`).getBoundingClientRect();
    return { x: Math.round(r.x + scrollX), y: Math.round(r.y + scrollY), w: Math.round(r.width), h: Math.round(r.height) };
  }, id);

/** The panels' places as drawn, in cells of the grid (from their boxes
 *  inside the grid element), and how far the boxes are off whole cells. */
const drawn = (page) =>
  page.evaluate(() => {
    const g = document.querySelector('[data-testid="grid"]');
    const gr = g.getBoundingClientRect();
    const cols = Number(g.dataset.columns);
    const row = Number(g.dataset.rowPx);
    const cw = gr.width / cols;
    let off = 0;
    const cells = {};
    for (const el of g.querySelectorAll('[data-panel]')) {
      const r = el.getBoundingClientRect();
      const v = [(r.left - gr.left) / cw, (r.top - gr.top) / row, r.width / cw, r.height / row];
      cells[el.dataset.panel] = v.map(Math.round);
      off = Math.max(off, ...v.map((x) => Math.abs(x - Math.round(x))));
    }
    return { cols, cells, off: Math.round(off * 100) / 100 };
  });
const docCells = (panels) => Object.fromEntries(panels.map((p) => [p.id, [p.x, p.y, p.w, p.h]]));
const same = (a, b) => JSON.stringify(Object.entries(a).sort()) === JSON.stringify(Object.entries(b).sort());

for (const scheme of ['dark', 'light']) {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: scheme });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => {
    failed++;
    console.log(`page error: ${e.message}`);
  });
  await page.goto(url + '#/dashboard');
  await page.waitForSelector(T('panel'));
  await page.waitForTimeout(2500);
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await page.reload();
  await page.waitForSelector('.grid-stack-static');
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${out}/dashboard-${scheme}.png`, fullPage: true });

  if (scheme === 'dark') {
    // Outside edit mode a drag on a header moves nothing.
    await page.locator(`[data-panel="toolhead"]`).scrollIntoViewIfNeeded();
    const before = await pagePos(page, 'toolhead');
    const h = await page.locator(`[data-panel="toolhead"] ${T('panel-head')}`).boundingBox();
    await page.mouse.move(h.x + 80, h.y + h.height / 2);
    await page.mouse.down();
    await page.mouse.move(h.x + 400, h.y + 200, { steps: 12 });
    await page.mouse.up();
    await page.waitForTimeout(300);
    const after = await pagePos(page, 'toolhead');
    check(before.x === after.x && before.y === after.y && (await stored(page)) === null, `outside edit mode a header drag moves nothing (${JSON.stringify(before)} -> ${JSON.stringify(after)})`);

    // Edit mode: drag Toolhead right and down, resize Console.
    await page.click(T('edit-layout'));
    await page.click(T('library-toggle'));
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${out}/edit-library-${scheme}.png`, fullPage: false });
    await page.click(T('library-toggle'));
    // Toolhead over to the right: hold it over there.
    await page.locator(`[data-panel="toolhead"]`).scrollIntoViewIfNeeded();
    const jog = await page.locator(`[data-panel="toolhead"] ${T('panel-head')}`).boundingBox();
    // Move Toolhead by its header: about seven columns right, three rows down.
    await page.mouse.move(jog.x + 60, jog.y + jog.height / 2);
    await page.mouse.down();
    await page.mouse.move(jog.x + 120, jog.y + 60, { steps: 6 });
    await page.mouse.move(jog.x + 60 + 700, jog.y + jog.height / 2 + 270, { steps: 20 });
    await page.waitForTimeout(200);
    await page.mouse.up();
    await page.waitForTimeout(400);
    await page.locator(`[data-panel="console"]`).scrollIntoViewIfNeeded();
    // Resize Console by its bottom-right corner: two columns narrower, taller.
    await page.hover(`[data-panel="console"]`);
    const ev = await box(page, 'console');
    const handle = page.locator('[data-panel="console"] > .ui-resizable-se');
    const hb = await handle.boundingBox();
    check(!!hb, `resize handle shown in edit mode (${JSON.stringify(hb)})`);
    if (hb) {
      const col = ev.width / 5;
      await page.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2);
      await page.mouse.down();
      await page.mouse.move(hb.x - col * 2, hb.y + 100, { steps: 6 });
      await page.mouse.move(hb.x - col * 2 + 4, hb.y + 2 * 88 + 4, { steps: 10 });
      await page.waitForTimeout(200);
      await page.mouse.up();
      await page.waitForTimeout(400);
    }
    await page.screenshot({ path: `${out}/edit-moved-${scheme}.png`, fullPage: true });
    check((await stored(page)) === null, 'nothing is stored before Save');
    await page.click(T('layout-save'));
    await page.waitForTimeout(300);
    const j = await placeOf(page, 'toolhead');
    const e = await placeOf(page, 'console');
    check(!!j && !(j.x === 0 && j.y === 5), `Save stored the moved Toolhead: ${JSON.stringify(j && { x: j.x, y: j.y, w: j.w, h: j.h })} (was 0,5 4x4)`);
    check(!!e && e.w === 3 && e.h > 4, `Save stored the resized Console: ${JSON.stringify(e && { x: e.x, y: e.y, w: e.w, h: e.h })} (was 7,5 5x4)`);
    await page.reload();
    await page.waitForSelector('.grid-stack-static');
    await page.waitForTimeout(1500);
    const eb = await box(page, 'console');
    const jb = await pagePos(page, 'toolhead');
    check(Math.abs(eb.height - e.h * 88) < 4 && jb.x > 500, `after a reload Console is ${e.h} rows high (${Math.round(eb.height)} px) and Toolhead is where it was put (x ${jb.x} px)`);
    await page.screenshot({ path: `${out}/after-reload-${scheme}.png`, fullPage: true });

    // Maximise the console, then Esc.
    await page.locator(`[data-panel="console"] ${T('panel-maximise')}`).click();
    await page.waitForTimeout(300);
    const m = await box(page, 'console');
    const bar = await page.locator(T('top-bar')).boundingBox();
    check(m.width > 1200 && m.y >= bar.y + bar.height, `maximised console fills the tab under the top bar (${Math.round(m.width)}x${Math.round(m.height)} at y ${Math.round(m.y)})`);
    await page.screenshot({ path: `${out}/maximised-${scheme}.png` });
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
    const r = await box(page, 'console');
    check(r.width < 1200, `Esc returns the console to its place (${Math.round(r.width)} px wide)`);

    // A "fit" tab: 6 columns, 5 rows fitted to the window.
    await page.click(T('edit-layout'));
    await page.locator(T('grid-columns')).fill('6');
    await page.locator(T('grid-columns')).dispatchEvent('change');
    await page.click(T('grid-rows-fit'));
    await page.locator(T('grid-rows-count')).fill('5');
    await page.locator(T('grid-rows-count')).dispatchEvent('change');
    await page.click(T('layout-save'));
    await page.waitForTimeout(800);
    const fit = await page.evaluate(() => {
      const g = document.querySelector('[data-testid="grid"]');
      return { row: Number(g.dataset.rowPx), top: g.getBoundingClientRect().top, h: window.innerHeight };
    });
    check(Math.abs(fit.row * 5 - (fit.h - fit.top - 16)) < 6, `fit rows: 5 x ${fit.row} px fill ${Math.round(fit.h - fit.top)} px under the bar`);
    await page.screenshot({ path: `${out}/fit-rows-${scheme}.png` });
    await page.setViewportSize({ width: 1440, height: 700 });
    await page.waitForTimeout(500);
    const fit2 = await page.evaluate(() => Number(document.querySelector('[data-testid="grid"]').dataset.rowPx));
    check(fit2 < fit.row, `fit rows follow the window: ${fit.row} -> ${fit2} px`);
    await page.screenshot({ path: `${out}/fit-rows-short-${scheme}.png` });
  } else {
    await page.click(T('edit-layout'));
    await page.click(T('library-toggle'));
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${out}/edit-library-${scheme}.png`, fullPage: false });
    await cancelEdit(page);
    await page.locator(`[data-panel="machine"] ${T('panel-maximise')}`).click();
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${out}/maximised-${scheme}.png` });
  }
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await ctx.close();
}

// The library drag, remove and Cancel, and the column count.
{
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: 'dark' });
  const page = await ctx.newPage();
  await page.addInitScript(() =>
    window.addEventListener(
      'dragstart',
      (e) => {
        if (e instanceof CustomEvent) e.stopImmediatePropagation();
      },
      true,
    ),
  );
  page.on('pageerror', (e) => {
    failed++;
    console.log(`page error: ${e.message}`);
  });
  await page.goto(url + '#/dashboard');
  await page.waitForSelector(T('panel'));
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await page.reload();
  await page.waitForSelector('.grid-stack-static');
  await page.waitForTimeout(1500);
  const reference = await drawn(page);

  // Drag Events in from the library and drop it on the grid.
  await page.click(T('edit-layout'));
  await page.click(T('library-toggle'));
  await page.waitForTimeout(400);
  const n0 = await page.locator(T('panel')).count();
  await page.locator('.lib-item[data-type="events"]').scrollIntoViewIfNeeded();
  const item = await page.locator('.lib-item[data-type="events"]').boundingBox();
  const grid = await page.locator(T('grid')).boundingBox();
  await page.mouse.move(item.x + 30, item.y + 10);
  await page.mouse.down();
  const moved = await Promise.race([
    page.mouse.move(grid.x + 300, grid.y + 200, { steps: 15 }).then(() => true),
    page.waitForTimeout(5000).then(() => false),
  ]);
  await page.mouse.move(grid.x + 310, grid.y + 210, { steps: 3 });
  await page.mouse.up();
  await page.waitForTimeout(600);
  const n1 = await page.locator(T('panel')).count();
  const added = await page.locator('[data-panel^="events"]').count();
  check(moved && n1 === n0 + 1 && added === 1, `library drag with the mouse adds a panel (${n0} -> ${n1}, Events ${added ? 'shown' : 'missing'})`);
  await page.screenshot({ path: `${out}/library-drag-dark.png` });
  await cancelEdit(page);
  await page.waitForTimeout(400);
  check((await page.locator(T('panel')).count()) === n0, 'Cancel takes the dragged-in panel away');

  // Remove Machine, Cancel: it comes back working (its own values).
  await page.click(T('edit-layout'));
  await page.locator(`[data-panel="machine"] ${T('panel-remove')}`).click();
  await page.waitForTimeout(1200);
  await cancelEdit(page);
  await page.waitForTimeout(1500);
  const errs = await page.locator(T('panel-error')).count();
  const recover = await page.locator('[data-panel="machine"] button', { hasText: 'Recover' }).count();
  const devices = await page.locator('[data-panel="machine"] [data-testid^="device-"]').count();
  check(errs === 0 && recover === 1 && devices > 0, `Machine after remove and Cancel: ${errs} panel error(s), Recover ${recover}, devices ${devices}`);
  await page.locator('[data-panel="machine"]').screenshot({ path: `${out}/machine-after-remove-cancel-dark.png` });

  // Columns 12 -> 5, Cancel: the screen is the reference again.
  const columns = async (n) => {
    await page.locator(T('grid-columns')).fill(String(n));
    await page.locator(T('grid-columns')).dispatchEvent('change');
    await page.waitForFunction((n) => document.querySelector('[data-testid="grid"]')?.dataset.columns === String(n), n);
    await page.waitForTimeout(800);
  };
  await page.click(T('edit-layout'));
  await columns(5);
  const five = await drawn(page);
  await cancelEdit(page);
  await page.waitForTimeout(800);
  const back = await drawn(page);
  check(same(back.cells, reference.cells) && back.off < 0.05, `columns 12 -> 5, Cancel: the screen is as before (${back.cols} columns, off whole cells ${back.off}); at 5 it was ${JSON.stringify(five.cells.machine)} for Machine`);

  // Columns 12 -> 6: what edit mode shows is what Save stores and what a
  // reload shows.
  await page.click(T('edit-layout'));
  await columns(6);
  const edit = await drawn(page);
  await page.screenshot({ path: `${out}/columns-6-edit-dark.png`, fullPage: true });
  await page.click(T('layout-save'));
  await page.waitForTimeout(500);
  const saved = await page.evaluate(() => JSON.parse(localStorage.getItem('kiseki.layout')).tabs[0].panels);
  const overlap = saved.some((a, i) => saved.some((b, k) => i !== k && a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h));
  check(same(edit.cells, docCells(saved)) && edit.off < 0.05 && !overlap, `columns 6: the edit screen is the stored document (no overlap ${!overlap}; off whole cells ${edit.off})`);
  await page.reload();
  await page.waitForSelector('.grid-stack-static');
  await page.waitForTimeout(1500);
  const reloaded = await drawn(page);
  await page.screenshot({ path: `${out}/columns-6-reload-dark.png`, fullPage: true });
  check(same(reloaded.cells, edit.cells) && reloaded.cols === 6, `columns 6: a reload shows the same places (${JSON.stringify(reloaded.cells)})`);
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await ctx.close();
}

// Stage 3: edit mode on the Monitor tab, Reset restores only that tab,
// and a stage 2 (version 2) document migrating to version 3.
{
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: 'dark' });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => {
    failed++;
    console.log(`page error: ${e.message}`);
  });
  page.on('dialog', (d) => void d.accept());
  const tabOf = (id) =>
    page.evaluate((id) => JSON.parse(localStorage.getItem('kiseki.layout') ?? 'null')?.tabs?.find((t) => t.id === id) ?? null, id);
  // A new document each time (a goto that changes only the hash would not
  // load the page again).
  const open = async (hash) => {
    await page.goto(url + hash);
    await page.reload();
    await page.waitForSelector('.grid-stack-static');
    await page.waitForTimeout(1500);
  };
  await page.goto(url + '#/monitor');
  await page.waitForSelector(T('panel'));
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await open('#/monitor');
  const reference = await drawn(page);
  check(Object.keys(reference.cells).length === 11 && reference.cols === 12, `the shipped Monitor tab: 11 panels on 12 columns (${Object.keys(reference.cells).join(', ')})`);

  // Move Events by its header, resize Host cost, remove Toolhead trace,
  // add Bed mesh from the library (a click adds it).
  await page.click(T('edit-layout'));
  await page.locator('[data-panel="events"]').scrollIntoViewIfNeeded();
  const eh = await page.locator(`[data-panel="events"] ${T('panel-head')}`).boundingBox();
  const cw = (await page.locator(T('grid')).boundingBox()).width / 12;
  await page.mouse.move(eh.x + 60, eh.y + eh.height / 2);
  await page.mouse.down();
  await page.mouse.move(eh.x + 100, eh.y + 40, { steps: 5 });
  await page.mouse.move(eh.x + 60 + cw * 6, eh.y + eh.height / 2 + 4 * 100, { steps: 20 });
  await page.waitForTimeout(200);
  await page.mouse.up();
  await page.waitForTimeout(400);
  await page.locator('[data-panel="hostcost"]').scrollIntoViewIfNeeded();
  await page.hover('[data-panel="hostcost"]');
  const hb = await page.locator('[data-panel="hostcost"] > .ui-resizable-se').boundingBox();
  if (hb) {
    await page.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2);
    await page.mouse.down();
    await page.mouse.move(hb.x - cw * 2, hb.y + 60, { steps: 6 });
    await page.mouse.move(hb.x - cw * 2 + 4, hb.y + 2 * 100 + 4, { steps: 10 });
    await page.waitForTimeout(200);
    await page.mouse.up();
    await page.waitForTimeout(400);
  }
  await page.locator(`[data-panel="trace"] ${T('panel-remove')}`).click();
  await page.click(T('library-toggle'));
  await page.waitForTimeout(300);
  await page.locator('.lib-item[data-type="bedmesh"]').click();
  await page.click(T('library-toggle'));
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${out}/monitor-edit-dark.png`, fullPage: true });
  check((await stored(page)) === null, 'Monitor tab: nothing is stored before Save');
  await page.click(T('layout-save'));
  await page.waitForTimeout(400);
  const mon = await tabOf('monitor');
  const pl = (id) => mon?.panels.find((p) => p.id === id);
  const ref = reference.cells;
  check(
    !!mon &&
      !pl('trace') &&
      mon.panels.some((p) => p.type === 'bedmesh') &&
      !!pl('events') &&
      (pl('events').x !== ref.events[0] || pl('events').y !== ref.events[1]) &&
      !!pl('hostcost') &&
      (pl('hostcost').w < ref.hostcost[2] || pl('hostcost').h > ref.hostcost[3]),
    `Monitor tab Save: trace removed, Bed mesh added, Events moved to ${JSON.stringify(pl('events') && [pl('events').x, pl('events').y])}, Host cost ${JSON.stringify(pl('hostcost') && [pl('hostcost').w, pl('hostcost').h])} (was ${JSON.stringify([ref.hostcost[2], ref.hostcost[3]])})`,
  );
  await open('#/monitor');
  const re = await drawn(page);
  check(same(re.cells, docCells(mon.panels)) && re.off < 0.05, `Monitor tab after a reload: the stored places (off whole cells ${re.off})`);
  await page.screenshot({ path: `${out}/monitor-after-reload-dark.png`, fullPage: true });

  // Change the Dashboard too, then Reset the Monitor tab: only that tab
  // goes back to its shipped layout.
  await open('#/dashboard');
  await page.click(T('edit-layout'));
  await page.locator(`[data-panel="machine"] ${T('panel-remove')}`).click();
  await page.click(T('layout-save'));
  await page.waitForTimeout(400);
  const dash = await tabOf('dashboard');
  await open('#/monitor');
  await page.click(T('edit-layout'));
  await page.click(T('tab-menu'));
  await page.click(T('layout-reset'));
  await page.waitForTimeout(600);
  await page.click(T('layout-save'));
  await page.waitForTimeout(400);
  const mon2 = await tabOf('monitor');
  const dash2 = await tabOf('dashboard');
  check(same(docCells(mon2.panels), ref), `Reset on the Monitor tab: the shipped Monitor layout again (${mon2.panels.length} panels)`);
  check(JSON.stringify(dash2) === JSON.stringify(dash) && !dash2.panels.some((p) => p.id === 'machine'), 'Reset on the Monitor tab leaves the Dashboard as saved (Machine still removed)');
  await open('#/monitor');
  check(same((await drawn(page)).cells, ref), 'Monitor tab after Reset and a reload: the shipped places');

  // A layout stored by stage 2 (version 2: the Dashboard only, the user's
  // own arrangement) gains the Monitor and Calibrate tabs; its Dashboard
  // is untouched.
  const v2 = {
    v: 2,
    tabs: [
      {
        id: 'dashboard',
        name: 'My printer',
        icon: 'layout-grid',
        grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 },
        panels: [
          { id: 'job', type: 'job', x: 0, y: 0, w: 6, h: 4, view: 'basic', options: {} },
          { id: 'machine', type: 'machine', x: 6, y: 0, w: 6, h: 4, view: 'basic', options: {} },
        ],
      },
    ],
  };
  await page.evaluate((d) => localStorage.setItem('kiseki.layout', d), JSON.stringify(v2));
  await open('#/dashboard');
  const tabs = await page.locator('nav a, nav button').allTextContents();
  const d3 = await drawn(page);
  check(
    tabs.some((t) => /My printer/.test(t)) && tabs.some((t) => /Monitor/.test(t)) && tabs.some((t) => /Calibrate/.test(t)),
    `a stage 2 layout shows its tab and the Monitor and Calibrate tabs (${tabs.map((t) => t.trim()).filter(Boolean).join(', ')})`,
  );
  check(same(d3.cells, { job: [0, 0, 6, 4], machine: [6, 0, 6, 4] }), `the stage 2 Dashboard is drawn as stored (${JSON.stringify(d3.cells)})`);
  await page.screenshot({ path: `${out}/migrated-v2-dark.png` });
  await open('#/monitor');
  check(same((await drawn(page)).cells, ref), 'the migrated document has the shipped Monitor tab');
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await ctx.close();
}

// ---- Stage 4: a tab made in the page, end to end: New tab (name, icon,
// a 2-column grid of 500 px rows), its empty state, three panels from the
// library, Save, a reload; then rename, move left, delete (the question),
// Undo brings it back, Save; and a reload shows it renamed and moved.
{
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: 'light' });
  const page = await ctx.newPage();
  const doc = () => page.evaluate(() => JSON.parse(localStorage.getItem('kiseki.layout') ?? 'null'));
  const strip = async () => (await page.locator(`${T('tabs')} a`).allTextContents()).map((t) => t.trim());
  await page.goto(url);
  await page.evaluate(() => {
    localStorage.removeItem('kiseki.layout');
    localStorage.setItem('kiseki.tabs', 'top');
  });
  await page.goto(url + '#/dashboard');
  await page.reload();
  await page.waitForSelector(T('grid'));
  await page.click(T('tab-new'));
  await page.fill(T('tab-name'), 'Tune');
  await page.click(`${T('tab-icon')}[aria-label="sliders horizontal"]`);
  await page.click(`${T('tab-preset')}[data-preset="2x500"]`);
  await page.click(T('tab-submit'));
  await page.waitForTimeout(500);
  check(new URL(page.url()).hash === '#/tune', `New tab: the page shows it (${new URL(page.url()).hash})`);
  check(await page.locator(T('tab-empty')).isVisible(), 'New tab: the empty tab says how to add panels');
  check(await page.locator(T('layout-save')).isVisible(), 'New tab: edit mode, so the new tab can be filled and saved');
  check((await doc()) === null, 'New tab: nothing stored before Save');
  await page.click(T('tab-empty-add'));
  await page.waitForTimeout(300);
  for (const type of ['bedmesh', 'shaper', 'temperatures']) {
    await page.fill(T('library-search'), '');
    await page.locator(`.lib-item[data-type="${type}"]`).click();
    await page.waitForTimeout(300);
  }
  await page.click(T('layout-save'));
  await page.waitForTimeout(400);
  let d = await doc();
  let tune = d?.tabs?.find((t) => t.id === 'tune');
  check(
    !!tune && tune.name === 'Tune' && tune.icon === 'sliders-horizontal' && tune.grid.columns === 2 && tune.grid.rows.px === 500 && tune.panels.map((p) => p.type).join() === 'bedmesh,shaper,temperatures',
    `Save: the tab is stored with its three panels (${JSON.stringify(tune && { name: tune.name, grid: tune.grid, panels: tune.panels.map((p) => [p.type, p.x, p.y, p.w, p.h]) })})`,
  );
  check(!!tune && tune.panels.every((p) => p.w <= 2 && p.h <= 3), 'Save: the panels are sized for 2 columns of 500 px rows (none wider than the grid, none taller than 3 rows)');
  await page.reload();
  await page.waitForSelector(T('grid'));
  const re = await drawn(page);
  check(!!tune && same(re.cells, docCells(tune.panels)), `Reload: the tab is drawn as stored (${JSON.stringify(re.cells)})`);
  await page.screenshot({ path: `${out}/stage4-tune-light.png` });

  // Rename and move left (in one edit session), Save.
  await page.click(T('edit-layout'));
  await page.fill(T('edit-tab-name'), 'Tuning');
  await page.press(T('edit-tab-name'), 'Enter');
  await page.click(T('tab-menu'));
  await page.click(T('tab-left'));
  await page.waitForTimeout(200);
  await page.click(T('layout-save'));
  await page.waitForTimeout(400);
  d = await doc();
  const ids = d.tabs.filter((t) => !t.hidden).map((t) => t.id);
  check(d.tabs.find((t) => t.id === 'tune')?.name === 'Tuning' && ids.indexOf('tune') === ids.length - 2, `Rename and move left: stored (${ids.join(', ')})`);
  check((await strip()).some((t) => /Tuning/.test(t)), `Rename: the strip says Tuning (${(await strip()).join(', ')})`);
  check(new URL(page.url()).hash === '#/tune', 'Rename: the address stays #/tune');

  // Delete through its question, then Undo.
  await page.click(T('edit-layout'));
  await page.click(T('tab-menu'));
  await page.click(T('tab-delete'));
  const q = await page.locator(T('tab-delete-ask')).textContent();
  check(/Tuning/.test(q ?? '') && /3 panels/.test(q ?? ''), `Delete asks, naming the tab and its panels (“${(q ?? '').trim()}”)`);
  await page.waitForTimeout(600);
  await page.click(T('tab-delete-ask-yes'));
  await page.waitForTimeout(500);
  check(!(await strip()).some((t) => /Tuning/.test(t)) && new URL(page.url()).hash === '#/calibrate', `Delete: the tab is gone, the page shows its right-hand neighbour (${new URL(page.url()).hash})`);
  await page.click(T('layout-undo'));
  await page.waitForTimeout(300);
  check((await strip()).some((t) => /Tuning/.test(t)), 'Undo: the tab is back');
  await page.click(T('layout-save'));
  await page.waitForTimeout(400);
  await page.reload();
  await page.waitForSelector(T('tabs'));
  d = await doc();
  tune = d.tabs.find((t) => t.id === 'tune');
  check(!!tune && tune.name === 'Tuning' && tune.panels.length === 3, 'Undo then Save and a reload: the tab is kept, renamed, with its panels');
  await page.goto(url + '#/t/tune');
  await page.waitForTimeout(400);
  check((await page.locator(`${T('tabs')} [aria-current="page"]`).textContent())?.includes('Tuning'), '#/t/tune shows the tab');
  await page.goto(url + '#/control');
  await page.waitForTimeout(400);
  check((await page.locator(`${T('tabs')} [aria-current="page"]`).textContent())?.includes('Dashboard'), 'the old #/control still shows the Dashboard');
  await page.evaluate(() => {
    localStorage.removeItem('kiseki.layout');
    localStorage.removeItem('kiseki.tabs');
  });
  await ctx.close();
}

// Stage 4 fix round. Review finding 4: a panel copied from a 2-column
// tab of 500 px rows into a hole of the Dashboard lands where the screen
// shows it, the stored document has no overlap and a reload repairs
// nothing. Finding 11: a 32-character tab name in the left rail takes at
// most two lines, the whole name in its title.
{
  console.log('-- stage 4 fix round: copy to a tab, long names in the rail');
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const g12 = { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 };
  const dash = { id: 'dashboard', name: 'Dashboard', icon: 'layout-grid', grid: g12, panels: [['job', 0, 0, 4, 5], ['temperatures', 4, 0, 5, 5], ['livetune', 9, 0, 3, 5], ['toolhead', 0, 5, 4, 4], ['objects', 4, 5, 3, 4], ['console', 7, 5, 5, 4], ['files', 0, 9, 5, 4], ['machine', 8, 9, 4, 4]].map(([t, x, y, w, h]) => ({ id: t, type: t, x, y, w, h, view: 'basic', options: {} })) };
  const tune = { id: 'tune', name: 'Tune', icon: 'gauge', grid: { columns: 2, rows: { mode: 'fixed', px: 500 }, gap: 12 }, panels: [{ id: 'shaper', type: 'shaper', x: 0, y: 0, w: 1, h: 2, view: 'basic', options: {} }] };
  const long = { id: 'long', name: 'W'.repeat(32), icon: 'box', grid: g12, panels: [] };
  await ctx.addInitScript((d) => {
    if (!sessionStorage.getItem('seeded')) {
      sessionStorage.setItem('seeded', '1');
      localStorage.setItem('kiseki.layout', JSON.stringify(d));
      localStorage.setItem('kiseki.tabs', 'left');
    }
  }, { v: 3, tabs: [dash, { id: 'monitor', name: 'Monitor', icon: 'activity', grid: g12, panels: [] }, { id: 'calibrate', name: 'Calibrate', icon: 'crosshair', grid: g12, panels: [] }, tune, long] });
  const page = await ctx.newPage();
  await page.goto(url + '#/tune');
  await page.waitForSelector(T('tabs'));
  await page.waitForTimeout(1500);
  await page.click(T('edit-layout'));
  await page.waitForTimeout(400);
  await page.click('[data-panel="shaper"] [data-testid="panel-edit-menu"]');
  await page.waitForTimeout(300);
  await page.click('[data-testid="panel-copy-to"][data-to="dashboard"]');
  await page.waitForTimeout(300);
  await page.evaluate(() => (location.hash = '#/dashboard'));
  await page.waitForTimeout(1500);
  const draft = await page.evaluate(() => [...document.querySelectorAll('.grid-stack-item[gs-id]')].map((e) => [e.getAttribute('gs-id'), ...['gs-x', 'gs-y', 'gs-w', 'gs-h'].map((a) => Number(e.getAttribute(a)))]));
  await page.click(T('layout-save'));
  await page.waitForTimeout(500);
  const stored = await page.evaluate(() => JSON.parse(localStorage.getItem('kiseki.layout')).tabs[0].panels.map((p) => [p.id, p.x, p.y, p.w, p.h]));
  const overlap = stored.some((a, i) => stored.some((b, k) => k > i && a[1] < b[1] + b[3] && b[1] < a[1] + a[3] && a[2] < b[2] + b[4] && b[2] < a[2] + a[4]));
  const same = JSON.stringify([...draft].sort()) === JSON.stringify([...stored].sort());
  check(!overlap && same && stored.some((p) => p[0] === 'shaper-1'), `Copy to tab: the copy stored without an overlap, as the screen showed it (${stored.filter((p) => /shaper|machine|files/.test(p[0])).map((p) => p.join(':')).join(' ')})`);
  await page.screenshot({ path: `${out}/s4fix-copy-to-tab.png`, fullPage: true });
  await page.reload();
  await page.waitForTimeout(1500);
  const notice = await page.locator('[data-testid="layout-notice"]').count();
  const kept = await page.evaluate(() => localStorage.getItem('kiseki.layout.before-repair'));
  check(notice === 0 && kept === null, `Copy to tab: a reload repairs nothing (notice ${notice}, before-repair ${kept === null ? 'none' : 'written'})`);
  const item = page.locator(`${T('tabs')} a[href$="/long"], ${T('tabs')} a[href$="/t/long"]`).first();
  const label = item.locator('.tlabel');
  const lh = await label.evaluate((e) => parseFloat(getComputedStyle(e).lineHeight) || parseFloat(getComputedStyle(e).fontSize) * 1.2);
  const lb = await label.boundingBox();
  const title = await item.getAttribute('title');
  check(!!lb && lb.height <= 2 * lh + 1 && title === 'W'.repeat(32), `a 32-character name in the left rail: ${lb ? Math.round(lb.height) : '?'} px of label (at most 2 lines of ${lh} px), the whole name in its title`);
  await page.screenshot({ path: `${out}/s4fix-rail-long-name.png`, clip: { x: 0, y: 0, width: 300, height: 900 } });
  await ctx.close();
}

// Stage 5: the phone (390 px, touch, one column). In edit mode a panel
// moved down by its arrow, Save: the stored order changes and a reload
// shows the panel lower; a panel folded by its title stays folded after a
// reload (`kiseki.collapsed`) and unfolds; at 320, 360, 390, 430 and
// 740x360 no tab scrolls sideways.
{
  console.log('-- phone');
  const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 3 });
  const page = await ctx.newPage();
  await page.goto(url + '#/dashboard');
  await page.evaluate(() => {
    localStorage.removeItem('kiseki.layout');
    localStorage.removeItem('kiseki.collapsed');
  });
  await page.reload();
  await page.waitForSelector(T('panel'));
  await page.waitForTimeout(800);
  const order = () => page.$$eval('.content [data-testid="panel"]', (ps) => ps.map((p) => p.dataset.id));
  const before = await order();
  const first = before[0];
  // Edit mode: the bar's button, or the settings dialog's Edit layout.
  if (await page.locator(T('edit-layout')).isVisible()) await page.locator(T('edit-layout')).tap();
  else {
    await page.locator(T('settings-menu')).tap();
    await page.locator(T('open-settings')).tap();
    await page.locator(T('set-edit')).tap();
  }
  await page.waitForSelector(T('edit-bar'));
  await page.locator(`[data-id="${first}"] ${T('panel-down')}`).tap();
  await page.waitForTimeout(300);
  const moved = await order();
  check(moved[1] === first && moved[0] === before[1], `phone: ${first} moved down by its arrow (${moved.slice(0, 3).join(', ')})`);
  await page.locator(T('layout-save')).tap();
  await page.waitForTimeout(400);
  await page.reload();
  await page.waitForSelector(T('panel'));
  await page.waitForTimeout(800);
  const after = await order();
  check(after[1] === first && after[0] === before[1], `phone: the order kept after Save and a reload (${after.slice(0, 3).join(', ')})`);
  await page.screenshot({ path: `${out}/s5-phone-reordered.png` });
  // Fold by the title; kept across a reload; unfold.
  const fold = page.locator(`[data-id="${first}"] ${T('panel-fold')}`);
  await fold.tap();
  await page.waitForTimeout(300);
  const folded = async () => (await page.locator(`[data-id="${first}"] ${T('panel-fold')}`).getAttribute('aria-expanded')) === 'false';
  check(await folded(), `phone: ${first} folded by a tap on its title`);
  await page.reload();
  await page.waitForSelector(T('panel'));
  await page.waitForTimeout(800);
  check(await folded(), `phone: ${first} still folded after a reload (${await page.evaluate(() => localStorage.getItem('kiseki.collapsed'))})`);
  await page.screenshot({ path: `${out}/s5-phone-folded.png` });
  await page.locator(`[data-id="${first}"] ${T('panel-fold')}`).tap();
  await page.waitForTimeout(300);
  check(!(await folded()), `phone: ${first} unfolded`);
  await page.evaluate(() => {
    localStorage.removeItem('kiseki.layout');
    localStorage.removeItem('kiseki.collapsed');
  });
  await ctx.close();
  for (const [w, h] of [
    [320, 640],
    [360, 740],
    [390, 844],
    [430, 932],
    [740, 360],
  ]) {
    const c = await browser.newContext({ viewport: { width: w, height: h }, isMobile: true, hasTouch: true });
    const pg = await c.newPage();
    await pg.goto(url + '#/dashboard');
    await pg.waitForSelector(T('tabs'));
    const tabs = await pg.$$eval('[data-testid="tabs"] a[data-tab]', (as) => as.map((a) => a.getAttribute('data-tab')));
    const wide = [];
    for (const t of tabs) {
      await pg.goto(`${url}#/${t}`);
      await pg.waitForTimeout(1200);
      const d = await pg.evaluate(() => document.scrollingElement.scrollWidth - innerWidth);
      if (d > 0) wide.push(`${t} by ${d}px`);
    }
    check(wide.length === 0, `phone ${w}x${h}: no tab scrolls sideways (${tabs.length} tabs${wide.length ? `; ${wide.join(', ')}` : ''})`);
    await c.close();
  }
}

await browser.close();
console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
process.exit(failed ? 1 : 0);
