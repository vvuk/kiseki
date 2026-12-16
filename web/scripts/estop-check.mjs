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
// fault banner's Recover clears the fault.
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

async function open(width, hash = '#/monitor') {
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
  await page.goto(url + hash);
  await settle(page, 1000);
  if (TOKEN && (await page.locator('input[type="password"], input').count())) {
    await page.fill('input', TOKEN);
    await page.keyboard.press('Enter');
  }
  await page.waitForFunction(() => !document.querySelector('[data-testid="estop"]')?.disabled, null, { timeout: 10000 });
  // The snapshot, so the pill and the chips are live.
  await settle(page, 1200);
  return { ctx, page, st };
}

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
  const b = await page.locator(T('estop')).boundingBox();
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
    const b = await page.locator(T('estop')).boundingBox();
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
  const sb = await page.locator(T('estop')).boundingBox();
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
    const stop = await page.locator(T('estop')).boundingBox();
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
    await page.focus(T('estop'));
    await page.keyboard.press('Enter');
    const n = (await frames(page, st, before2 + 1)) - before2;
    check(overStop && guards(h) && n === 1, `while dragging (panel box over the stop's centre ${overStop}; ${said(h)}): Enter -> ${n} estop frame(s)`);
    await page.mouse.move(head.x + 300, head.y + 300, { steps: 5 });
    await page.mouse.up();
    await settle(page, 300);
    await clickStop(page, st, 'after the drag, library open');
  }
  await page.click(T('layout-cancel'));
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

await browser.close();
console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
process.exit(failed ? 1 : 0);
