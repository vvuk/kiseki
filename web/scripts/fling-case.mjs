// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The emergency stop tapped during a momentum scroll (a fling), with real
// touch input: a fast swipe through CDP `Input.dispatchTouchEvent`
// (Chromium then flings the page on), then a tap on the stop's centre 0,
// 100, 250 and 500 ms after the finger left, and taps 30 to 120 ms after
// it that lift 3 to 10 px off an edge (one each) or 40 px away (none). A
// browser spends such a tap on stopping the fling: the stop gets
// pointerdown and pointerup but no click. Every first tap must send
// exactly one `estop` frame, the one lifted far away none
// (web/README.md, "The emergency stop and overlays";
// `src/lib/shell/stop-press.ts`). Part of
// `estop-check.mjs`; also runs alone, e.g. against an older build:
//   node scripts/fling-case.mjs http://127.0.0.1:8795/
// (TOKEN for a daemon run with `--require-token`; CHROMIUM as in
// estop-check). Exit status 1 when a check fails.
import { chromium } from 'playwright-core';
import { existsSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export const FLING_SIZES = [
  [320, 640],
  [360, 740],
  [390, 844],
  [430, 932],
  [740, 360],
];
export const FLING_DELAYS = [0, 100, 250, 500];

const mid = (b) => [b.x + b.width / 2, b.y + b.height / 2];
const TAP_CENTRE = { down: mid, up: mid };
/** Taps during the fling that go down 2 px inside an edge of the stop and
 *  lift outside it (a finger rolling as it lifts): within the stop's
 *  16 px slop they send one; 40 px away the press is taken back. */
export const FLING_EDGE_TAPS = [
  { delay: 30, what: 'lifting 3 px off the left edge', down: (b) => [b.x + 2, mid(b)[1]], up: (b) => [b.x - 3, mid(b)[1]], want: 1 },
  { delay: 120, what: 'lifting 10 px off the right edge', down: (b) => [b.x + b.width - 2, mid(b)[1]], up: (b) => [b.x + b.width + 10, mid(b)[1]], want: 1 },
  { delay: 60, what: 'lifting 6 px off the bottom edge', down: (b) => [mid(b)[0], b.y + b.height - 2], up: (b) => [mid(b)[0], b.y + b.height + 6], want: 1 },
  { delay: 30, what: 'lifting 40 px off the left edge', down: (b) => [b.x + 2, mid(b)[1]], up: (b) => [b.x - 40, mid(b)[1]], want: 0 },
];

/** A layout long enough to fling at every size: one column of panels on
 *  a phone. */
const LONG = JSON.stringify({
  v: 2,
  tabs: [
    {
      id: 'dashboard',
      name: 'Dashboard',
      icon: 'layout-grid',
      grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 },
      panels: [
        { id: 'm', type: 'machine', x: 0, y: 0, w: 4, h: 6, view: 'basic', options: {} },
        { id: 't', type: 'temperatures', x: 4, y: 0, w: 4, h: 5, view: 'basic', options: {} },
        { id: 'f', type: 'fans', x: 8, y: 0, w: 4, h: 4, view: 'basic', options: {} },
        { id: 'k', type: 'console', x: 0, y: 6, w: 12, h: 8, view: 'basic', options: {} },
        { id: 'j', type: 'toolhead', x: 0, y: 14, w: 6, h: 6, view: 'basic', options: {} },
      ],
    },
  ],
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Run the fling case on `browser` against `url`; `check(ok, what)`
 *  records each result. */
export async function flingCase(browser, url, check, token = process.env.TOKEN) {
  for (const [w, h] of FLING_SIZES) {
    console.log(`-- fling ${w}x${h}, touch`);
    const ctx = await browser.newContext({ viewport: { width: w, height: h }, isMobile: true, hasTouch: true, deviceScaleFactor: 3 });
    await ctx.addInitScript((doc) => {
      if (!sessionStorage.getItem('fling-case')) {
        localStorage.setItem('kiseki.layout', doc);
        sessionStorage.setItem('fling-case', '1');
      }
    }, LONG);
    const page = await ctx.newPage();
    let estops = 0;
    page.on('websocket', (ws) =>
      ws.on('framesent', (f) => {
        if (/"method":"estop"/.test(String(f.payload))) estops++;
      }),
    );
    await page.goto(url + '#/dashboard');
    await page.waitForTimeout(1000);
    if (token && (await page.locator('input[type="password"]').count())) {
      await page.fill('input[type="password"]', token);
      await page.keyboard.press('Enter');
    }
    await page
      .waitForFunction(() => {
        const s = document.querySelector('[data-testid="top-bar"] [data-testid="estop"]');
        const l = document.querySelector('[data-testid="state-label"]')?.textContent ?? '';
        return !!s && !s.disabled && !/^(Connecting|Disconnected|Updating|Not connected|Not logged in|State unknown|)$/.test(l);
      }, null, { timeout: 10000 })
      .catch(() => {});
    await page.waitForTimeout(1200);
    const cdp = await ctx.newCDPSession(page);
    const touch = (type, pts) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: pts });
    const taps = [...FLING_DELAYS.map((delay) => ({ delay, what: 'at the centre', ...TAP_CENTRE, want: 1 })), ...FLING_EDGE_TAPS];
    for (const t of taps) {
      await page.evaluate(() => scrollTo({ top: 0 }));
      await page.waitForTimeout(400);
      const room = await page.evaluate(() => document.scrollingElement.scrollHeight - innerHeight);
      const before = estops;
      // The swipe: up the screen fast (six moves of 7 % of the height,
      // at least 45 px, 8 ms apart), then the finger leaves.
      const y0 = Math.round(h * 0.85);
      const step = Math.max(45, Math.round(h * 0.07));
      await touch('touchStart', [{ x: w / 2, y: y0 }]);
      for (let i = 1; i <= 6; i++) {
        await touch('touchMove', [{ x: w / 2, y: y0 - i * step }]);
        await sleep(8);
      }
      await touch('touchEnd', []);
      if (t.delay) await sleep(t.delay);
      const b = await page.locator('[data-testid="top-bar"] [data-testid="estop"]').boundingBox();
      const [dx, dy] = t.down(b);
      const [ux, uy] = t.up(b);
      const a = await page.evaluate(() => scrollY);
      await sleep(20);
      const a2 = await page.evaluate(() => scrollY);
      const moving = a !== a2;
      // The tap: down, 20 ms, a move to where it lifts (if elsewhere),
      // 20 ms, up.
      await touch('touchStart', [{ x: dx, y: dy }]);
      await sleep(20);
      if (ux !== dx || uy !== dy) await touch('touchMove', [{ x: ux, y: uy }]);
      await sleep(20);
      await touch('touchEnd', []);
      for (let i = 0; i < 20 && estops === before; i++) await sleep(50);
      await sleep(400);
      const n = estops - before;
      // The fling must be under way at the early taps, or the case proves
      // nothing (500 ms: it may have ended).
      const real = moving || t.delay >= 500;
      check(n === t.want && real && room > h, `fling ${w}x${h}: tap ${t.what} ${t.delay} ms after the swipe (page ${room} px taller than the window, scrollY ${a} -> ${a2}, moving ${moving}): first tap -> ${n} estop frame(s), want ${t.want}`);
    }
    await ctx.close();
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [url = 'http://127.0.0.1:8795/'] = process.argv.slice(2);
  const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
  const browser = await chromium.launch({ executablePath: exe, headless: true });
  let failed = 0;
  await flingCase(browser, url, (ok, what) => {
    if (!ok) failed++;
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  });
  await browser.close();
  console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
  process.exit(failed ? 1 : 0);
}
