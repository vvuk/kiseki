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
// disabled and the top bar shows no printer state.
//
// Run by hand against a simulated daemon serving this build (it faults
// the simulated machine with each stop):
//   ks-printer serve --config configs/printers/ender3-skr-mini-test-fixture.kdl \
//     --sim --listen 127.0.0.1:8795 --static web/dist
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

async function open(width) {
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
  await page.goto(url + '#/monitor');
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

/** What is at the stop's centre, and the body's pointer blocking. */
const hit = (page) =>
  page.evaluate(() => {
    const b = document.querySelector('[data-testid="estop"]');
    const r = b.getBoundingClientRect();
    const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return { onStop: top === b || b.contains(top), body: document.body.style.pointerEvents || '(none set)' };
  });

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
    check(menu && n === 1, `menu open (body pointer-events ${h.body}, stop on top ${h.onStop}): one click -> ${n} estop frame(s)`);
    // 2. A tooltip open (the devices), one click.
    const d = page.locator(T('devices'));
    if (await d.count()) {
      await d.hover();
      await settle(page, 700);
      const tip = (await page.locator('[data-slot="tooltip-content"]').count()) > 0;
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

// 4. Log out: the stop is disabled, the bar shows no printer state.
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
