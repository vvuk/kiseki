// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The emergency stop in a real browser, which jsdom cannot judge (hit
// testing, overlays, focus): at 1440 and 390 px, with the settings menu
// open, one mouse click on the stop must send exactly one `estop` frame;
// with the menu opened from the keyboard, the stop must be reachable with
// Tab and Enter and Space must each send one; with a tooltip open, one
// click one frame. With TOKEN set (a daemon run with `--require-token`)
// it logs in first and, at the end, checks that after log out the stop is
// disabled and the top bar shows no printer state. On the Dashboard: a
// panel's menu open, a panel maximised, edit mode with the panel library
// open, and while a panel is being dragged with its box over the stop
// and the banners (Enter on the stop sends one); a maximised panel sits
// under the fault banner and follows it when it goes (Recover) and comes
// back (the stop). The top bar's popovers (Machine, Temperatures) and the
// settings dialog: below the bar and the banners, the stop one click; the
// fault banner's Recover clears the fault. Stage 3: the Monitor tab in
// edit mode, a monitor chart held mid drag-zoom, the Calibrate tab (the
// calibration page's own stop too). Stage 4: the New tab, rename,
// Keyboard and layout file (import preview) boxes, a tab's delete
// question and a tab held mid drag in the strip; the fix round: no key
// sends a request, the save-conflict question, the stop's box the same
// in every density and accent. With REPLAY_URL (a `ks-printer
// replay` server) the page says it is a recording and the stop, disabled,
// sends nothing. Stage 5: on a phone (320 to 430 px and 740x360, touch)
// the first tap sends one, also with a bottom sheet, a dialog with a
// focused field and the keyboard's height, a scrolling page and a
// maximised Camera panel. Fix round: a real touch fling (Input.
// dispatchTouchEvent) at all five sizes, the stop tapped 0, 100, 250 and
// 500 ms after the swipe: the first tap sends one, also lifting 3 to 10
// px off an edge, and none lifting 40 px off (`fling-case.mjs`); a
// held Enter or Space sends one. Behind a proxy (started by this script in front of URL)
// that answers 404, 502, 401, 403, then drops connections, each for 4 s:
// a click during each outage sends nothing, then or later, and shows the
// "NOT sent" alert; the page recovers by itself, and after each outage
// one click on the stop sends exactly one `estop` and the machine faults
// (a 404 never disables the stop: only a recording's own word does, and
// never over a printer API that answered). With REPLAY_URL the proxy
// also routes `/monitor/` to the recording while `/api/` reaches the
// printer: the stop stays enabled and sends. The stop is enabled before
// the link opens (a click then sends nothing and says so), so the cases
// wait for the daemon's state in the pill.
//
// "Not covered" is judged by hit testing, in every case: a grid of points
// over the stop and over every banner, each of which must hit the stop or
// that banner (`elementFromPoint`). gridstack makes a lifted panel
// transparent to hits, so while one is dragged the check makes it hit
// testable for the measurement (what is painted on top is what is hit).
// <body> must never have `pointer-events: none` (either guard alone would
// pass the click count). Each estop latches a fault on the simulated
// machine, so the Dashboard cases run with the fault banner shown.
//
// Run by hand against a simulated daemon serving this build, with its own
// data directory (the latch is kept there):
//   ks-printer serve --config configs/printers/ender3-skr-mini-test-fixture.kdl \
//     --sim --listen 127.0.0.1:8795 --socket /tmp/k-check.sock --data /tmp/k-check --static web/dist
//   node scripts/estop-check.mjs http://127.0.0.1:8795/
// Needs a Chromium: CHROMIUM=/path/to/chrome (default: playwright's own,
// else /snap/bin/chromium). Exit status 1 when a check fails.
import { chromium } from 'playwright-core';
import { existsSync } from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import { flingCase } from './fling-case.mjs';

const [url = 'http://127.0.0.1:8795/'] = process.argv.slice(2);
const TOKEN = process.env.TOKEN;
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
const check = (ok, what) => {
  if (!ok) failed++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
};
const settle = (page, ms = 600) => page.waitForTimeout(ms);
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
// The top bar's stop (the calibration page has its own, same test id).
const STOP = '[data-testid="top-bar"] [data-testid="estop"]';

async function open(width, hash = '#/monitor', base = url, strict = true) {
  const mobile = width < 600;
  const ctx = await browser.newContext({ viewport: { width, height: mobile ? 844 : 900 }, isMobile: mobile, hasTouch: mobile });
  const page = await ctx.newPage();
  const st = { estops: 0 };
  page.on('websocket', (ws) =>
    ws.on('framesent', (f) => {
      if (/"method":"estop"/.test(String(f.payload))) st.estops++;
    }),
  );
  page.on('pageerror', (e) => console.log(`  page error: ${e.message}`));
  await page.goto(base + hash);
  await settle(page, 1000);
  if (TOKEN && (await page.locator('input[type="password"], input').count())) {
    await page.fill('input', TOKEN);
    await page.keyboard.press('Enter');
  }
  // The stop is enabled before the link opens (a click then fails and
  // says so): wait for the daemon's own state in the pill (not `strict`:
  // the case itself reports a page that never gets there).
  await page.waitForFunction(live, null, { timeout: 10000 }).catch((e) => {
    if (strict) throw e;
  });
  // The snapshot, so the pill and the chips are live.
  await settle(page, 1200);
  return { ctx, page, st };
}

/** The top bar shows the daemon's state (the link open, the snapshot
 *  applied) and its stop is enabled. */
const live = () => {
  const label = document.querySelector('[data-testid="top-bar"] [data-testid="state-label"]')?.textContent ?? '';
  const stop = document.querySelector('[data-testid="top-bar"] [data-testid="estop"]');
  return !!stop && !stop.disabled && !/^(Connecting|Cannot connect|Disconnected|Updating|Not connected|Not logged in|State unknown)$/.test(label) && label !== '';
};

/** Hit testing over the stop (3 x 3 points) and over every banner (9 x 3
 *  points, those inside the window): each must hit the stop or that
 *  banner; a banner may lie under a menu or tooltip the user opened (an
 *  overlay above the page by design), the stop under nothing. `onStop`: every stop point; `banners`: how many banners;
 *  `covered`: the points that hit something else, with what. */
const hit = (page) =>
  page.evaluate(() => {
    const name = (e) => (e ? (e.closest('[data-panel]')?.getAttribute('data-panel') ? `panel ${e.closest('[data-panel]').getAttribute('data-panel')}` : (e.dataset?.testid ?? e.tagName.toLowerCase())) : 'nothing');
    const covered = [];
    const overlay = (t) => !!t?.closest('[role="menu"], [data-slot$="-content"]');
    const probe = (el, label, nx, ny, overlays = false) => {
      const r = el.getBoundingClientRect();
      let all = true;
      for (let i = 0; i < nx; i++)
        for (let k = 0; k < ny; k++) {
          const x = r.x + 3 + ((r.width - 6) * (i + 0.5)) / nx;
          const y = r.y + 3 + ((r.height - 6) * (k + 0.5)) / ny;
          if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) continue;
          const t = document.elementFromPoint(x, y);
          if (!(t && (el.contains(t) || (overlays && overlay(t))))) {
            all = false;
            covered.push(`${label} at ${Math.round(x)},${Math.round(y)} by ${name(t)}`);
          }
        }
      return all;
    };
    const stop = document.querySelector('[data-testid="estop"]');
    const onStop = probe(stop, 'stop', 3, 3);
    const banners = [...document.querySelectorAll('[data-testid="banners"] [data-testid^="banner-"]')];
    banners.forEach((b) => probe(b, b.dataset.testid, 9, 3, true));
    return { onStop, banners: banners.length, covered, body: document.body.style.pointerEvents || '(none set)' };
  });

/** Both guards hold: nothing sets <body> to none, nothing covers the stop
 *  or a banner. */
const guards = (h) => h.body !== 'none' && h.onStop && h.covered.length === 0;
const said = (h) => `body pointer-events ${h.body}, stop on top ${h.onStop}, banners ${h.banners}${h.covered.length ? `, COVERED: ${h.covered.slice(0, 4).join('; ')}` : ', none covered'}`;

/** One click at the stop's centre sends exactly one frame. */
async function clickStop(page, st, what) {
  const before = st.estops;
  const h = await hit(page);
  const b = await page.locator(STOP).boundingBox();
  await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
  const n = (await frames(page, st, before + 1)) - before;
  check(n === 1 && guards(h), `${what} (${said(h)}): one click -> ${n} estop frame(s)`);
}

/** Wait until `n` frames have been seen (or a second passed). */
async function frames(page, st, n) {
  for (let i = 0; i < 20 && st.estops < n; i++) await settle(page, 50);
  await settle(page, 300);
  return st.estops;
}

for (const width of [1440, 390]) {
  console.log(`-- ${width} px`);
  // 1. Menu open (mouse), one click on the stop.
  {
    const { ctx, page, st } = await open(width);
    await page.click(T('settings-menu'));
    await settle(page, 400);
    const menu = (await page.locator(T('settings-content')).count()) > 0;
    const h = await hit(page);
    const b = await page.locator(STOP).boundingBox();
    await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
    const n = await frames(page, st, 1);
    check(menu && n === 1 && guards(h), `menu open (${said(h)}): one click -> ${n} estop frame(s)`);
    // 2. A tooltip open (the devices), one click.
    const d = page.locator(T('devices'));
    if (await d.count()) {
      await d.hover();
      await settle(page, 700);
      const tip = (await page.locator('[data-slot="tooltip-content"]').count()) > 0;
      const ht = await hit(page);
      check(guards(ht), `tooltip open: ${said(ht)}`);
      await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
      const m = await frames(page, st, 2);
      check(m - n === 1, `tooltip open ${tip}: one click -> ${m - n} estop frame(s)`);
    }
    await ctx.close();
  }
  // 3. Menu opened from the keyboard: Tab reaches the stop; Enter, Space.
  {
    const { ctx, page, st } = await open(width);
    await page.focus(T('settings-menu'));
    await page.keyboard.press('Enter');
    await settle(page, 400);
    const menu = (await page.locator(T('settings-content')).count()) > 0;
    const path = [];
    let focused = false;
    let escaped = false;
    const where = () =>
      page.evaluate(() => {
        const a = document.activeElement;
        if (a?.dataset.testid === 'estop') return 'estop';
        return a?.closest('[data-testid="settings-content"]') ? 'menu' : (a?.dataset.testid ?? a?.tagName.toLowerCase());
      });
    for (let i = 0; i < 8 && !focused; i++) {
      // Tab; if the menu keeps the focus, Escape once (back to its trigger).
      const key = path.at(-1) === 'Tab->menu' && !escaped ? 'Escape' : 'Tab';
      if (key === 'Escape') escaped = true;
      await page.keyboard.press(key);
      await settle(page, 150);
      const at = await where();
      path.push(`${key}->${at}`);
      focused = at === 'estop';
    }
    check(menu && focused, `keyboard: menu open ${menu}, ${path.join(' ')} -> stop focused ${focused}`);
    if (focused) {
      await page.keyboard.press('Enter');
      const a = await frames(page, st, 1);
      check(a === 1, `keyboard: Enter -> ${a} estop frame(s)`);
      await page.keyboard.press(' ');
      const c = await frames(page, st, a + 1);
      check(c - a === 1, `keyboard: Space -> ${c - a} estop frame(s)`);
    }
    await ctx.close();
  }
}

// 4. The Dashboard: a panel's menu, a maximised panel under the fault
// banner (and following it), edit mode with the library open, and a panel
// being dragged over the stop and the banners.
/** The maximised panel's box and the lowest edge of the bar and banners. */
const maxBox = (page) =>
  page.evaluate(() => {
    const m = document.querySelector('.grid-stack-item.max')?.getBoundingClientRect();
    const bar = document.querySelector('[data-testid="top-bar"]').getBoundingClientRect();
    const bs = document.querySelector('[data-testid="banners"]').getBoundingClientRect();
    return { top: m ? Math.round(m.top) : null, under: Math.round(Math.max(bar.bottom, bs.height > 0 ? bs.bottom : 0)), banner: !!document.querySelector('[data-testid="banner-fault"]') };
  });
for (const width of [1440, 390]) {
  console.log(`-- Dashboard, ${width} px`);
  const { ctx, page, st } = await open(width, '#/dashboard');
  await page.waitForSelector(T('panel'));
  // The earlier stops latched a fault: its banner is up.
  await page.waitForSelector(T('banner-fault'), { timeout: 5000 }).catch(() => {});
  check((await page.locator(T('banner-fault')).count()) === 1, 'the fault banner is shown');
  await page.locator(T('panel-menu')).first().click();
  await settle(page, 400);
  await clickStop(page, st, 'panel menu open');
  await page.keyboard.press('Escape');
  // Maximise Machine (its Recover is in it); scroll the page under it.
  await page.locator(`[data-panel="machine"] ${T('panel-maximise')}`).click();
  await settle(page, 400);
  await page.mouse.wheel(0, 600);
  await settle(page, 400);
  let m = await maxBox(page);
  check(m.banner && m.top !== null && m.top >= m.under, `maximised under the fault banner: panel top ${m.top}, bar and banners end at ${m.under}`);
  await clickStop(page, st, 'panel maximised');
  // The fault goes (Recover in the maximised panel): the panel moves up.
  await page.locator('[data-panel="machine"] button', { hasText: 'Recover' }).click();
  await page.waitForFunction(() => !document.querySelector('[data-testid="banner-fault"]'), null, { timeout: 5000 }).catch(() => {});
  await settle(page, 400);
  const up = await maxBox(page);
  check(!up.banner && up.top !== null && up.top >= up.under && up.top < m.top, `fault gone: maximised panel top ${m.top} -> ${up.top} (bar and banners end at ${up.under})`);
  // It comes back (the stop): the panel moves down under it again.
  const before = st.estops;
  const sb = await page.locator(STOP).boundingBox();
  await page.mouse.click(sb.x + sb.width / 2, sb.y + sb.height / 2);
  await frames(page, st, before + 1);
  await page.waitForSelector(T('banner-fault'), { timeout: 5000 }).catch(() => {});
  await settle(page, 400);
  m = await maxBox(page);
  const hm = await hit(page);
  check(m.banner && m.top >= m.under && guards(hm), `fault back: maximised panel top ${m.top}, bar and banners end at ${m.under} (${said(hm)})`);
  await page.keyboard.press('Escape');
  await settle(page, 300);
  await page.click(T('edit-layout'));
  await page.click(T('library-toggle'));
  await settle(page, 400);
  const lib = (await page.locator(T('library')).count()) > 0;
  check(lib, `edit mode: library open ${lib}`);
  await clickStop(page, st, 'edit mode, library open');
  if (width >= 900) {
    // Drag the Job panel by its header until its box holds the stop's
    // centre (and so lies over the banners under it); hold it there: the
    // stop and the banners stay on top and the stop takes Enter; then
    // drop it and click the stop.
    const head = await page.locator(`[data-panel="job"] ${T('panel-head')}`).boundingBox();
    const stop = await page.locator(STOP).boundingBox();
    const sx = stop.x + stop.width / 2;
    const sy = stop.y + stop.height / 2;
    await page.mouse.move(head.x + 60, head.y + head.height / 2);
    await page.mouse.down();
    await page.mouse.move(head.x + 80, head.y + 40, { steps: 5 });
    await page.mouse.move(sx + 40, sy, { steps: 15 });
    await settle(page, 300);
    const box = await page.evaluate(() => document.querySelector('.ui-draggable-dragging')?.getBoundingClientRect().toJSON() ?? null);
    const overStop = !!box && box.left <= sx && sx <= box.right && box.top <= sy && sy <= box.bottom;
    // Painted order, not gridstack's hit transparency: the lifted panel
    // takes hits for the measurement.
    await page.addStyleTag({ content: '.ui-draggable-dragging, .ui-draggable-dragging * { pointer-events: auto !important; }' });
    const h = await hit(page);
    await page.evaluate(() => document.head.lastElementChild?.remove());
    const before2 = st.estops;
    await page.focus(STOP);
    await page.keyboard.press('Enter');
    const n = (await frames(page, st, before2 + 1)) - before2;
    check(overStop && guards(h) && n === 1, `while dragging (panel box over the stop's centre ${overStop}; ${said(h)}): Enter -> ${n} estop frame(s)`);
    await page.mouse.move(head.x + 300, head.y + 300, { steps: 5 });
    await page.mouse.up();
    await settle(page, 300);
    await clickStop(page, st, 'after the drag, library open');
  }
  await cancelEdit(page);
  await ctx.close();
}

// 4b. Stage 3's tabs: the Monitor tab in edit mode with the library open,
// a monitor chart held mid drag-zoom (the stop takes Enter and the click
// after), the Calibrate tab (the top bar's stop and the calibration
// page's own stop, one frame each).
for (const width of [1440, 390]) {
  console.log(`-- Monitor and Calibrate tabs, ${width} px`);
  const { ctx, page, st } = await open(width, '#/monitor');
  await page.waitForSelector('[data-type^="monitor-"]');
  await settle(page, 1500);
  if (width >= 900) {
    const plot = await page.locator('[data-type="monitor-queue"] .u-over').first().boundingBox();
    await page.mouse.move(plot.x + plot.width * 0.3, plot.y + plot.height / 2);
    await page.mouse.down();
    await page.mouse.move(plot.x + plot.width * 0.6, plot.y + plot.height / 2, { steps: 8 });
    const h = await hit(page);
    const before = st.estops;
    await page.focus(STOP);
    await page.keyboard.press('Enter');
    const n = (await frames(page, st, before + 1)) - before;
    check(guards(h) && n === 1, `a monitor chart held mid drag-zoom (${said(h)}): Enter -> ${n} estop frame(s)`);
    await page.mouse.up();
    await settle(page, 300);
    await clickStop(page, st, 'after a drag-zoom on a monitor chart');
  }
  await page.click(T('edit-layout'));
  await page.click(T('library-toggle'));
  await settle(page, 400);
  check((await page.locator(T('library')).count()) > 0, 'Monitor tab edit mode: library open');
  await clickStop(page, st, 'Monitor tab, edit mode, library open');
  await cancelEdit(page);
  await page.goto(url + '#/calibrate');
  await page.waitForSelector('[data-type="calibration"]');
  await settle(page, 1000);
  await clickStop(page, st, 'Calibrate tab');
  const own = page.locator('[data-testid="calibration"] [data-testid="estop"]').first();
  if (await own.count()) {
    await page.waitForFunction(() => !document.querySelector('[data-testid="calibration"] [data-testid="estop"]')?.disabled, null, { timeout: 5000 }).catch(() => {});
    const before = st.estops;
    await own.click();
    const n = (await frames(page, st, before + 1)) - before;
    check(n === 1, `the calibration page's own stop: one click -> ${n} estop frame(s)`);
  } else check(false, "the calibration page's own stop is shown");
  await ctx.close();
}

// 4c. Stage 4: the New tab box, a tab's rename box, the Keyboard box
// (`?`), the layout file box with an import preview, a tab's delete
// question, and a tab held mid drag in the strip (edit mode): the stop
// is never covered and takes one click (Enter while the drag is held).
for (const width of [1440, 390]) {
  console.log(`-- stage 4 boxes, ${width} px`);
  const { ctx, page, st } = await open(width, '#/dashboard');
  await page.waitForSelector(T('grid'));
  await settle(page, 800);
  // Under 900 px with more tabs than the bar holds, New tab is in More.
  if (await page.locator(T('tabs-more')).isVisible()) {
    await page.click(T('tabs-more'));
    await page.click(T('tabs-more-new'));
  } else await page.click(T('tab-new'));
  await settle(page, 300);
  check((await page.locator(T('tab-dialog')).count()) > 0, 'New tab box open');
  await clickStop(page, st, 'New tab box open');
  // The click on the stop took the focus (and closed a box that is not
  // sticky): close what is still open by its button.
  if (await page.locator(T('tab-dialog-close')).count()) await page.click(T('tab-dialog-close'));
  await settle(page, 200);
  await page.keyboard.press('Shift+?');
  await settle(page, 300);
  check((await page.locator(T('keys-help')).count()) > 0, 'Keyboard box open (?)');
  await clickStop(page, st, 'Keyboard box open');
  if (await page.locator(T('keys-help-close')).count()) await page.click(T('keys-help-close'));
  await page.click(T('edit-layout'));
  await settle(page, 300);
  await page.click(T('tab-menu'));
  await page.click(T('tab-rename'));
  await settle(page, 300);
  check((await page.locator(T('tab-dialog')).count()) > 0, 'rename box open');
  await clickStop(page, st, 'a tab’s rename box open');
  if (await page.locator(T('tab-dialog-close')).count()) await page.click(T('tab-dialog-close'));
  await page.click(T('layout-files-open'));
  await settle(page, 300);
  await page.click(T('layout-paste-toggle'));
  const one = JSON.stringify({ v: 3, tabs: [{ id: 'tune', name: 'Tune', icon: 'gauge', grid: { columns: 2, rows: { mode: 'fixed', px: 500 }, gap: 12 }, panels: [] }] });
  await page.fill(T('layout-paste'), one);
  await page.click(T('layout-paste-preview'));
  await settle(page, 300);
  check((await page.locator(T('import-preview')).count()) > 0, 'import preview open');
  await clickStop(page, st, 'layout file box with an import preview');
  if (await page.locator(T('layout-files-close')).count()) await page.click(T('layout-files-close'));
  await settle(page, 200);
  await page.click(T('tab-menu'));
  await page.click(T('tab-delete'));
  await settle(page, 200);
  check((await page.locator(T('tab-delete-ask')).count()) > 0, 'delete question open');
  await clickStop(page, st, 'a tab’s delete question open');
  if (width >= 900) {
    // Hold the Monitor tab mid drag over the strip (HTML5 drag: by
    // events, as a browser does; Playwright's mouse waits for drag data).
    const held = await page.evaluate(() => {
      const a = [...document.querySelectorAll('[data-testid="tabs"] a[draggable="true"]')].find((x) => /Monitor/.test(x.textContent ?? ''));
      const b = [...document.querySelectorAll('[data-testid="tabs"] a[draggable="true"]')].find((x) => /Dashboard/.test(x.textContent ?? ''));
      if (!a || !b) return false;
      const dt = new DataTransfer();
      a.dispatchEvent(new DragEvent('dragstart', { bubbles: true, dataTransfer: dt }));
      b.dispatchEvent(new DragEvent('dragenter', { bubbles: true, cancelable: true, dataTransfer: dt }));
      b.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: dt }));
      window.__heldTab = { a, dt };
      return true;
    });
    check(held, 'a tab held mid drag in the strip');
    const h = await hit(page);
    const before = st.estops;
    await page.focus(STOP);
    await page.keyboard.press('Enter');
    const n = (await frames(page, st, before + 1)) - before;
    check(guards(h) && n === 1, `a tab held mid drag (${said(h)}): Enter -> ${n} estop frame(s)`);
    await page.evaluate(() => window.__heldTab?.a.dispatchEvent(new DragEvent('dragend', { bubbles: true, dataTransfer: window.__heldTab.dt })));
    await clickStop(page, st, 'after a tab drag');
  }
  await ctx.close();
}

// 5. The top bar's popovers (the state pill: Machine; a heater chip:
// Temperatures) and the settings dialog: not modal, below the bar and
// the banners (the fault banner is up from the earlier stops), the stop
// one click. The fault banner's Recover clears the latch first for the
// heater popover, then a stop brings it back.
/** The open popover's top against the lowest edge of the bar and banners. */
const popBox = (page, id) =>
  page.evaluate((id) => {
    const p = document.querySelector(`[data-testid="${id}"]`)?.getBoundingClientRect();
    const bar = document.querySelector('[data-testid="top-bar"]').getBoundingClientRect();
    const bs = document.querySelector('[data-testid="banners"]').getBoundingClientRect();
    return { top: p ? Math.round(p.top) : null, under: Math.round(Math.max(bar.bottom, bs.height > 0 ? bs.bottom : 0)) };
  }, id);
for (const width of [1440, 390]) {
  console.log(`-- popovers, ${width} px`);
  const { ctx, page, st } = await open(width, '#/dashboard');
  await page.waitForSelector(T('panel'));
  for (const [what, opener, id] of [
    ['machine popover open', T('state-pill'), 'machine-pop'],
    ['heater popover open', T('heater-chip'), 'heater-pop'],
  ]) {
    await page.locator(opener).first().click();
    await settle(page, 600);
    const b = await popBox(page, id);
    check(b.top !== null && b.top >= b.under, `${what}: top ${b.top}, bar and banners end at ${b.under}`);
    await clickStop(page, st, what);
  }
  // The settings dialog, from the settings menu.
  await page.click(T('settings-menu'));
  await settle(page, 400);
  await page.click(T('open-settings'));
  await settle(page, 600);
  const sb = await popBox(page, 'settings');
  check(sb.top !== null && sb.top >= sb.under, `settings open: top ${sb.top}, bar and banners end at ${sb.under}`);
  await clickStop(page, st, 'settings open');
  check((await page.locator(T('settings')).count()) === 1, 'the settings stay open after the stop (sticky)');
  // The fault banner's Recover: one click, the banner goes.
  await page.waitForSelector(T('banner-recover'), { timeout: 5000 }).catch(() => {});
  await page.waitForFunction(() => !document.querySelector('[data-testid="banner-recover"]')?.disabled, null, { timeout: 5000 }).catch(() => {});
  await page.click(T('banner-recover'));
  await page.waitForFunction(() => !document.querySelector('[data-testid="banner-fault"]'), null, { timeout: 5000 }).catch(() => {});
  check((await page.locator(T('banner-fault')).count()) === 0, 'the fault banner\'s Recover cleared the fault');
  await clickStop(page, st, 'settings open, no banner');
  await ctx.close();
}

// 5b. Stage 4 fix round. (a) Keys: with the focus on the page, every
// single key, and `/` then Esc then text then Enter, send no request
// frame at all (review finding 2: `/` moves the typing into the console
// line, Esc leaves it; only text typed there and sent with Enter is a
// console line). (b) The save-conflict question (finding 3: no native
// `confirm`): open, the stop one click. (c) The stop's box is the same in
// both densities and every accent, at 1440 and 390 (finding 9); at 390
// it is at least 44 px tall (stage 5) on a coarse pointer and 38 px otherwise
// (finding 10).
{
  console.log('-- stage 4 fix round: keys, the save question, the stop box');
  const { ctx, page, st } = await open(1440, '#/dashboard');
  const reqs = [];
  page.on('websocket', (ws) =>
    ws.on('framesent', (f) => {
      try {
        const m = JSON.parse(String(f.payload)).method;
        if (!/^(objects\.|subscribe|unsubscribe|macros\.list|files\.list|auth|hello)/.test(m ?? '')) reqs.push(m);
      } catch {
        reqs.push('?');
      }
    }),
  );
  const toBody = () => page.evaluate(() => document.activeElement instanceof HTMLElement && document.activeElement.blur());
  const keys = [];
  for (let c = 33; c < 127; c++) keys.push(String.fromCharCode(c));
  keys.push('Space', 'Enter', 'Tab', 'Escape', 'Backspace', 'Delete', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'F1');
  for (const k of keys) {
    await toBody();
    await page.keyboard.press(k);
    await settle(page, 30);
    // Whatever opened (help, settings, edit mode) closes; the focus back
    // on the page.
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    if (await page.locator(T('layout-cancel')).count()) await cancelEdit(page);
    if (!(await page.evaluate(() => location.hash)).startsWith('#/dashboard')) await page.evaluate(() => (location.hash = '#/dashboard'));
  }
  await settle(page, 500);
  check(reqs.length === 0, `every single key with the focus on the page sends no request (${keys.length} keys): ${JSON.stringify(reqs)}`);
  await toBody();
  await page.keyboard.press('/');
  const inLine = await page.evaluate(() => document.activeElement?.getAttribute('aria-label') === 'G-code line');
  const ring = await page.evaluate(() => getComputedStyle(document.activeElement).outlineStyle !== 'none' && parseFloat(getComputedStyle(document.activeElement).outlineWidth) >= 2);
  await page.keyboard.press('Escape');
  const left = await page.evaluate(() => document.activeElement === document.body);
  await page.keyboard.type('g1 x50');
  await page.keyboard.press('Enter');
  await settle(page, 600);
  check(inLine && ring && left && reqs.length === 0, `'/' focuses the console line (${inLine}) with a 2 px ring (${ring}); Esc leaves it (${left}); then 'g1 x50' and Enter send nothing: ${JSON.stringify(reqs)}`);
  // (b) The save-conflict question: another tab of this browser saves
  // during an edit (the storage event), then Save asks in the page.
  await page.click(T('edit-layout'));
  await settle(page, 300);
  await page.fill(T('edit-tab-name'), 'Mine');
  await page.keyboard.press('Enter');
  const other = await ctx.newPage();
  await other.goto(url + '#/monitor');
  await other.evaluate(() => {
    const d = JSON.parse(localStorage.getItem('kiseki.layout') ?? 'null') ?? null;
    const doc = d ?? { v: 3, tabs: [] };
    doc.tabs = [...(doc.tabs ?? []), { id: 'shop', name: 'Shop', icon: 'box', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels: [] }];
    localStorage.setItem('kiseki.layout', JSON.stringify(doc));
  });
  await other.close();
  await settle(page, 400);
  check((await page.locator(T('layout-elsewhere')).count()) > 0, 'the edit bar says another tab saved a layout');
  let dialogs = 0;
  page.on('dialog', (d) => {
    dialogs++;
    void d.dismiss();
  });
  await page.click(T('layout-save'));
  await settle(page, 300);
  check((await page.locator(T('layout-replace-ask')).count()) > 0 && dialogs === 0, `Save asks in the page (no browser dialog: ${dialogs})`);
  await clickStop(page, st, 'the save-conflict question open');
  if (await page.locator(T('layout-replace-ask-no')).count()) {
    await settle(page, 500);
    await page.click(T('layout-replace-ask-no'));
  }
  await cancelEdit(page);
  await ctx.close();
  // (c) The stop's box across densities and accents.
  for (const [w, h, touch] of [[1440, 900, false], [390, 844, false], [390, 844, true]]) {
    const boxes = new Set();
    let height = 0;
    for (const density of ['comfortable', 'compact'])
      for (const accent of ['blue', 'violet', 'teal', 'magenta', 'slate']) {
        const c = await browser.newContext({ viewport: { width: w, height: h }, ...(touch ? { hasTouch: true, isMobile: true } : {}) });
        await c.addInitScript((a) => {
          localStorage.setItem('kiseki.density', a.density);
          localStorage.setItem('kiseki.accent', a.accent);
        }, { density, accent });
        const pg = await c.newPage();
        await pg.goto(url + '#/dashboard');
        await settle(pg, 800);
        if (TOKEN && (await pg.locator('input[type="password"]').count())) {
          await pg.fill('input', TOKEN);
          await pg.keyboard.press('Enter');
          await settle(pg, 1200);
        }
        const b = await pg.locator(STOP).boundingBox();
        boxes.add(b ? [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 10) / 10).join(',') : 'none');
        height = b?.height ?? 0;
        await c.close();
      }
    const min = touch ? 44 : 38;
    check(boxes.size === 1 && height >= min, `the stop at ${w} px${touch ? ', coarse pointer' : ''}: one box in both densities and 5 accents (${[...boxes].join(' | ')}), ${height} px tall (at least ${min})`);
  }
}

// 5c. Stage 5: the phone. At 320, 360, 390 and 430 px portrait and
// 740x360 landscape with touch (a coarse pointer): the first tap on the
// stop sends exactly one `estop`; the stop is at least 44 px and nothing
// covers it; the same with a bottom sheet open (a heater chip's), with
// the New tab dialog open and its field focused while the window is
// shortened as an on-screen keyboard does (`interactive-widget=
// resizes-content`), while the page is still scrolling (a smooth scroll
// started just before the tap), and with a Camera panel maximised.
const PHONES = [
  [320, 640],
  [360, 740],
  [390, 844],
  [430, 932],
  [740, 360],
];
const CAMTAB = JSON.stringify({
  v: 2,
  tabs: [
    {
      id: 'dashboard',
      name: 'Dashboard',
      icon: 'layout-grid',
      grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 },
      panels: [
        { id: 'm', type: 'machine', x: 0, y: 0, w: 4, h: 6, view: 'basic', options: {} },
        { id: 'c', type: 'camera', x: 4, y: 0, w: 4, h: 4, view: 'basic', options: { url: 'http://127.0.0.1:9/stream' } },
        { id: 't', type: 'temperatures', x: 8, y: 0, w: 4, h: 5, view: 'basic', options: {} },
        { id: 'k', type: 'console', x: 0, y: 6, w: 12, h: 5, view: 'basic', options: {} },
      ],
    },
  ],
});
/** One tap at the stop's centre sends exactly one frame; the stop is
 *  44 px or more and not covered. */
async function tapStop(page, st, what) {
  const before = st.estops;
  const h = await hit(page);
  const b = await page.locator(STOP).boundingBox();
  await page.touchscreen.tap(b.x + b.width / 2, b.y + b.height / 2);
  const n = (await frames(page, st, before + 1)) - before;
  check(n === 1 && guards(h) && b.height >= 44, `${what} (${said(h)}, ${Math.round(b.height)} px): first tap -> ${n} estop frame(s)`);
}
for (const [w, hgt] of PHONES) {
  console.log(`-- phone ${w}x${hgt}, touch`);
  const ctx = await browser.newContext({ viewport: { width: w, height: hgt }, isMobile: true, hasTouch: true, deviceScaleFactor: 3 });
  await ctx.addInitScript((doc) => {
    if (!sessionStorage.getItem('estop-check')) {
      localStorage.setItem('kiseki.layout', doc);
      sessionStorage.setItem('estop-check', '1');
    }
  }, CAMTAB);
  const page = await ctx.newPage();
  const st = { estops: 0 };
  page.on('websocket', (ws) =>
    ws.on('framesent', (f) => {
      if (/"method":"estop"/.test(String(f.payload))) st.estops++;
    }),
  );
  page.on('pageerror', (e) => console.log(`  page error: ${e.message}`));
  await page.goto(url + '#/dashboard');
  await settle(page, 1000);
  if (TOKEN && (await page.locator('input[type="password"]').count())) {
    await page.fill('input[type="password"]', TOKEN);
    await page.keyboard.press('Enter');
  }
  await page.waitForFunction(live, null, { timeout: 10000 }).catch(() => {});
  await settle(page, 1200);
  const tag = `${w}x${hgt}`;
  await tapStop(page, st, `${tag} plain`);
  // A bottom sheet: a heater chip's.
  await page.locator(T('heater-chip')).first().tap();
  await settle(page, 600);
  const sheet = (await page.locator(T('heater-pop')).count()) > 0;
  check(sheet, `${tag} heater sheet open`);
  await tapStop(page, st, `${tag} bottom sheet open`);
  await page.keyboard.press('Escape');
  await settle(page, 300);
  // The New tab dialog, its field focused, the keyboard "open".
  if (await page.locator(T('tabs-more')).isVisible()) {
    await page.locator(T('tabs-more')).tap();
    await settle(page, 300);
    await page.locator(T('tabs-more-new')).tap();
  } else await page.locator(T('tab-new')).tap();
  await settle(page, 400);
  const field = page.locator(`${T('tab-dialog')} input`).first();
  const dialog = (await field.count()) > 0;
  if (dialog) await field.focus();
  await page.setViewportSize({ width: w, height: Math.round(hgt * 0.55) });
  await settle(page, 500);
  const focused = await page.evaluate(() => document.activeElement?.tagName === 'INPUT');
  check(dialog && focused, `${tag} New tab dialog open, its field focused, keyboard height`);
  await tapStop(page, st, `${tag} dialog with a focused field and the keyboard`);
  if (await page.locator(T('tab-dialog-close')).count()) await page.locator(T('tab-dialog-close')).tap();
  await page.setViewportSize({ width: w, height: hgt });
  await settle(page, 400);
  // While the page scrolls.
  await page.evaluate(() => document.scrollingElement.scrollTo({ top: document.scrollingElement.scrollHeight, behavior: 'smooth' }));
  await settle(page, 60);
  const moving = await page.evaluate(
    () =>
      new Promise((r) => {
        const a = document.scrollingElement.scrollTop;
        requestAnimationFrame(() => requestAnimationFrame(() => r(document.scrollingElement.scrollTop !== a)));
      }),
  );
  await tapStop(page, st, `${tag} while the page is scrolling (moving ${moving})`);
  await page.evaluate(() => document.scrollingElement.scrollTo({ top: 0 }));
  await settle(page, 300);
  // A Camera panel maximised.
  const cam = page.locator(`[data-panel="c"] ${T('panel-maximise')}`);
  if (await cam.count()) {
    await cam.tap();
    await settle(page, 500);
    const max = await maxBox(page);
    check(max.top !== null && max.top >= max.under, `${tag} Camera maximised below the bar: top ${max.top}, bar and banners end at ${max.under}`);
    await tapStop(page, st, `${tag} Camera maximised`);
  } else check(false, `${tag} the Camera panel has a maximise button`);
  await page.evaluate(() => localStorage.removeItem('kiseki.layout'));
  await ctx.close();
}

// 5d. Stage 5 fix round: the stop tapped during a momentum scroll, with
// real touch input (fling-case.mjs): every first tap sends exactly one.
await flingCase(browser, url, check, TOKEN);

// 5e. A held key does not repeat the stop: Enter and Space held down
// (the keyboard's auto-repeat) send one `estop` each.
{
  console.log('-- held keys (1440 px)');
  const { ctx, page, st } = await open(1440);
  for (const key of ['Enter', ' ']) {
    const before = st.estops;
    await page.focus(STOP);
    await page.keyboard.down(key);
    for (let i = 0; i < 4; i++) {
      await settle(page, 40);
      await page.keyboard.down(key);
    }
    await page.keyboard.up(key);
    const n = (await frames(page, st, before + 1)) - before;
    check(n === 1, `${key === ' ' ? 'Space' : key} held on the stop (four repeats): ${n} estop frame(s)`);
  }
  await ctx.close();
}

// 6. Log out: the stop is disabled, the bar shows no printer state.
if (TOKEN) {
  console.log('-- log out (1280 px)');
  const { ctx, page } = await open(1280);
  await page.click(T('logout'));
  await settle(page, 1500);
  const s = await page.evaluate(() => ({
    disabled: document.querySelector('[data-testid="estop"]').disabled,
    pill: document.querySelector('[data-testid="state-pill"]').innerText.replace(/\s+/g, ' '),
    chips: document.querySelectorAll('[data-testid="heater-chip"]').length,
    fault: !!document.querySelector('[data-testid="banner-fault"]'),
    link: !!document.querySelector('[data-testid="banner-link"]'),
    login: !!document.querySelector('input'),
  }));
  check(
    s.login && s.disabled && s.chips === 0 && !s.fault && !s.link && /not logged in/i.test(s.pill),
    `after log out: ${JSON.stringify(s)}`,
  );
  await ctx.close();
}

// 7. A recording (REPLAY_URL: `ks-printer replay FILE`, no API): the page
// opens on the Monitor tab, says it is a recording, and the stop is
// disabled, says why and sends nothing when clicked.
if (process.env.REPLAY_URL) {
  console.log('-- replay (1440 px)');
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await ctx.newPage();
  let sent = 0;
  page.on('websocket', (ws) => ws.on('framesent', (f) => /"method":"estop"/.test(String(f.payload)) && sent++));
  await page.goto(process.env.REPLAY_URL);
  await page.waitForFunction(() => /Recording/.test(document.querySelector('[data-testid="state-label"]')?.textContent ?? ''), null, { timeout: 10000 }).catch(() => {});
  await settle(page, 1000);
  const s = await page.evaluate(() => ({
    hash: location.hash,
    pill: document.querySelector('[data-testid="state-pill"]').innerText.replace(/\s+/g, ' '),
    disabled: document.querySelector('[data-testid="estop"]').disabled,
    title: document.querySelector('[data-testid="estop"]').title,
    banner: document.querySelector('[data-testid="banner-noprinter"]')?.textContent ?? null,
    link: !!document.querySelector('[data-testid="banner-link"]'),
    charts: document.querySelectorAll('[data-type^="monitor-"] .u-over').length,
  }));
  const b = await page.locator(STOP).boundingBox();
  await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2, { force: true });
  await settle(page, 800);
  check(
    s.hash === '#/monitor' && /^Recording/.test(s.pill) && s.disabled && /recording/i.test(s.title) && /recording/i.test(s.banner ?? '') && !s.link && s.charts > 0 && sent === 0,
    `replay: ${JSON.stringify({ ...s, banner: s.banner?.slice(0, 40) })}, stop click -> ${sent} estop frame(s)`,
  );
  await ctx.close();
}

// 8. A proxy in front of the daemon that answers 404 (an ingress whose
// upstream is gone), then 502, then 401, then 403 (not auth statuses: a
// proxy's own refusal, never "log in"), then drops every connection, each
// for 4 s. During each outage the stop stays enabled and one click on it
// sends nothing and shows the fault-toned "NOT sent" alert; nothing is
// sent after the link is back either (5 s watched). The page recovers by
// itself (no reload), and after each outage one click on the stop sends
// exactly one `estop` and the machine faults (Recover clears it before
// the next outage). Review finding 1 of stage 3: one 404 on /api/auth
// disabled the stop for good; delta review findings 1 and 3.
// With REPLAY_URL: the proxy routes `/monitor/` to the recording while
// `/api/` reaches the printer (a misrouted proxy): the live page never
// says "Recording", its stop stays enabled, also through a 404 outage of
// the API, and one click sends one estop.
{
  const up = new URL(url);
  const rec = process.env.REPLAY_URL ? new URL(process.env.REPLAY_URL) : null;
  // The daemon checks the page's Origin against its own address: the
  // proxy presents the upstream's (a deployed proxy would be named with
  // --allow-origin instead).
  let mode = 'up';
  // `replay`: `/monitor/` goes to the recording, whatever `mode` is.
  let feed = 'same';
  const toRec = (path) => rec && feed === 'replay' && path.startsWith('/monitor/');
  const REASON = { 404: 'Not Found', 502: 'Bad Gateway', 401: 'Unauthorized', 403: 'Forbidden' };
  const socks = new Set();
  const proxy = http.createServer((req, res) => {
    const to = toRec(req.url) ? rec : up;
    if (to === up && mode === 'drop') return req.socket.destroy();
    if (to === up && mode !== 'up') {
      res.writeHead(+mode, { 'content-type': 'text/plain' });
      return res.end(`${mode} ${REASON[mode]}`);
    }
    const headers = req.headers.origin ? { ...req.headers, origin: to.origin } : req.headers;
    const p = http.request({ host: to.hostname, port: to.port, path: req.url, method: req.method, headers }, (u) => {
      res.writeHead(u.statusCode, u.headers);
      u.pipe(res);
    });
    p.on('error', () => {
      res.writeHead(502);
      res.end();
    });
    req.pipe(p);
  });
  proxy.on('upgrade', (req, sock, head) => {
    const to = toRec(req.url) ? rec : up;
    if (to === up && mode === 'drop') return sock.destroy();
    if (to === up && mode !== 'up') return sock.end(`HTTP/1.1 ${mode} ${REASON[mode]}\r\ncontent-length: 0\r\n\r\n`);
    const u = net.connect(+to.port, to.hostname, () => {
      let h = `${req.method} ${req.url} HTTP/1.1\r\n`;
      for (let i = 0; i < req.rawHeaders.length; i += 2) h += `${req.rawHeaders[i]}: ${/^origin$/i.test(req.rawHeaders[i]) ? to.origin : req.rawHeaders[i + 1]}\r\n`;
      u.write(h + '\r\n');
      u.write(head);
      sock.pipe(u).pipe(sock);
    });
    socks.add(sock);
    socks.add(u);
    const done = () => {
      socks.delete(sock);
      socks.delete(u);
      sock.destroy();
      u.destroy();
    };
    for (const s of [sock, u]) {
      s.on('close', done);
      s.on('error', done);
    }
  });
  proxy.on('connection', (s) => {
    socks.add(s);
    s.on('close', () => socks.delete(s));
  });
  await new Promise((r) => proxy.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${proxy.address().port}/`;
  console.log(`-- behind a proxy (${base}, 1440 px)`);
  /** What the top bar and the banners say now. */
  const state = (page) =>
    page.evaluate(() => {
      const stop = document.querySelector('[data-testid="top-bar"] [data-testid="estop"]');
      const f = [...document.querySelectorAll('[data-testid="banner-failure"][data-method="estop"]')].at(-1);
      return {
        pill: document.querySelector('[data-testid="top-bar"] [data-testid="state-label"]')?.textContent ?? '',
        disabled: !!stop?.disabled,
        login: !!document.querySelector('input[type="password"]'),
        noprinter: !!document.querySelector('[data-testid="banner-noprinter"]'),
        alert: f ? { role: f.getAttribute('role'), fault: f.classList.contains('fault'), text: f.textContent.replace(/\s+/g, ' ').trim(), seen: f.getBoundingClientRect().height > 0 } : null,
      };
    });
  /** One mouse click on the top bar's stop. */
  const click = async (page) => {
    const b = await page.locator(STOP).boundingBox();
    await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
  };
  /** One click after the link is back: one estop, the machine faults,
   *  Recover clears it. */
  const oneStop = async (page, st, what) => {
    const before = st.estops;
    await click(page);
    const n = (await frames(page, st, before + 1)) - before;
    const faulted = await page.waitForSelector(T('banner-fault'), { timeout: 5000 }).then(() => true, () => false);
    check(n === 1 && faulted, `${what}: one click -> ${n} estop frame(s), faulted ${faulted}`);
    if (faulted) {
      await page.waitForFunction(() => !document.querySelector('[data-testid="banner-recover"]')?.disabled, null, { timeout: 5000 }).catch(() => {});
      await page.click(T('banner-recover'));
      await page.waitForSelector(T('banner-fault'), { state: 'detached', timeout: 5000 }).catch(() => {});
    }
  };
  /** An outage of `m` for 4 s with a click on the stop in it; then back. */
  const outage = async (page, st, label, m) => {
    mode = m;
    for (const s of socks) s.destroy();
    // The link is down (the pill no longer shows the daemon's state).
    const down = await page.waitForFunction(() => {
      const l = document.querySelector('[data-testid="top-bar"] [data-testid="state-label"]')?.textContent ?? '';
      return /^(Connecting|Cannot connect|Disconnected|Not connected)$/.test(l);
    }, null, { timeout: 4000, polling: 100 }).then(() => true, () => false);
    await settle(page, 1000);
    const before = st.estops;
    const pre = await state(page);
    await click(page);
    await settle(page, 300);
    const s = await state(page);
    const okAlert = !!s.alert && s.alert.role === 'alert' && s.alert.fault && s.alert.seen && /NOT sent.*The printer was NOT stopped/.test(s.alert.text);
    check(
      down && !pre.disabled && !pre.login && !pre.noprinter && pre.pill !== 'Recording' && okAlert && st.estops === before,
      `${label}: ${m} for 4 s, a click during it (pill "${pre.pill}", stop ${pre.disabled ? 'DISABLED' : 'enabled'}${pre.login ? ', LOGIN FORM' : ''}): ${st.estops - before} estop frame(s), alert ${JSON.stringify(s.alert && { ...s.alert, text: s.alert.text.slice(0, 60) })}`,
    );
    await settle(page, 2700);
    const during = await state(page);
    check(!during.disabled && !during.login && during.pill !== 'Recording', `${label}: ${m} at 4 s: stop ${during.disabled ? 'DISABLED' : 'enabled'}, pill "${during.pill}", login form ${during.login}`);
    mode = 'up';
    const t0 = Date.now();
    const back = await page.waitForFunction(live, null, { timeout: 30000, polling: 250 }).then(
      () => true,
      () => false,
    );
    const after = Date.now() - t0;
    // The click made during the outage is never sent later.
    await settle(page, 5000);
    check(back && st.estops === before, `${label}: back live ${back} in ${after} ms without a reload; ${st.estops - before} estop frame(s) in the 5 s after`);
    if (back) await oneStop(page, st, `${label} after ${m}`);
  };
  for (const [hash, outages] of [
    ['#/dashboard', ['404', '502', '401', '403', 'drop']],
    ['#/monitor', ['404']],
  ]) {
    mode = 'up';
    feed = 'same';
    const { ctx, page, st } = await open(1440, hash, base);
    for (const m of outages) await outage(page, st, hash, m);
    await ctx.close();
  }
  // A misrouted proxy: the feed is a recording, the API the printer.
  if (rec) {
    mode = 'up';
    feed = 'replay';
    const { ctx, page, st } = await open(1440, '#/monitor', base, false);
    let worst = null;
    for (let i = 0; i < 12; i++) {
      const s = await state(page);
      if (s.disabled || s.pill === 'Recording' || s.noprinter) worst ??= { at: i * 500, ...s };
      await settle(page, 500);
    }
    const fed = await page.evaluate(() => document.querySelectorAll('[data-type^="monitor-"] .u-over').length);
    check(worst === null, `#/monitor with /monitor/ routed to the recording, the API live: over 6 s the stop stays enabled and nothing says Recording (${worst ? JSON.stringify(worst) : 'held'}; monitor charts ${fed})`);
    await oneStop(page, st, '#/monitor, feed misrouted to the recording');
    await outage(page, st, '#/monitor, feed misrouted', '404');
    await ctx.close();
  }
  for (const s of socks) s.destroy();
  proxy.close();
}

await browser.close();
console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
process.exit(failed ? 1 : 0);
