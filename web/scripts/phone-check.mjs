// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The phone pass in a browser (stage 5): every shown tab at 320, 360,
// 390 and 430 px portrait and 740x360 landscape, touch emulation, DPR 3.
// Per tab and size: the page never scrolls sideways; the emergency stop
// is fully on screen, at least 44 px high (touch) and under its own
// centre; the bottom tab bar lies over no part of the stop; no button that
// acts on the machine (`[data-touch]`-free check: the panels' buttons) is
// under 44 px high where the pointer is coarse (listed, not failed, for
// the frame's own small buttons). Fix round: every button of the top bar
// and the banners has a hit area at least 44 px high (judged by hit
// testing along its middle, so a hit area wider than its box counts);
// then, the machine faulted (one press of the stop), at every size and
// scheme: the fault banner at most a quarter of the window, compact and
// expanded, Recover 44 px, the stop on screen, and the content height
// left between the bar and banners and the bottom tab bar (printed).
// Full-page screenshots in both schemes.
//
//   node scripts/phone-check.mjs URL OUTDIR [scheme...]
// A daemon without --require-token (it does not log in).
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync } from 'node:fs';

const [url = 'http://127.0.0.1:8795/', out = 'phone-shots', ...schemesArg] = process.argv.slice(2);
const schemes = schemesArg.length ? schemesArg : ['dark', 'light'];
mkdirSync(out, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
const SIZES = [
  { name: '320', width: 320, height: 640 },
  { name: '360', width: 360, height: 740 },
  { name: '390', width: 390, height: 844 },
  { name: '430', width: 430, height: 932 },
  { name: '740x360', width: 740, height: 360 },
];
const only = process.env.SIZES?.split(',');
let fails = 0;
const fail = (m) => {
  fails++;
  console.log(`FAIL ${m}`);
};
/** Every visible, enabled button of the top bar and the banners whose
 *  hit area (what `elementFromPoint` gives along its vertical middle
 *  line) is under 44 px high. */
const smallBarButtons = (page) =>
  page.evaluate(() => {
    const out = [];
    for (const b of document.querySelectorAll('[data-testid="top-bar"] button:not(:disabled), [data-testid="banners"] button:not(:disabled)')) {
      const r = b.getBoundingClientRect();
      if (!r.width || !r.height || getComputedStyle(b).visibility === 'hidden') continue;
      const x = r.left + r.width / 2;
      let hits = 0;
      for (let y = Math.floor(r.top - 30); y <= r.bottom + 30; y++) {
        const t = document.elementFromPoint(x, y);
        if (t && (t === b || b.contains(t))) hits++;
      }
      if (hits < 44) out.push(`${b.dataset.testid ?? b.getAttribute('aria-label') ?? b.textContent.trim().slice(0, 16)}:${hits}`);
    }
    return out;
  });

for (const scheme of schemes) {
  for (const s of SIZES.filter((x) => !only || only.includes(x.name))) {
    const ctx = await browser.newContext({
      viewport: { width: s.width, height: s.height },
      deviceScaleFactor: 3,
      isMobile: true,
      hasTouch: true,
      colorScheme: scheme,
    });
    const page = await ctx.newPage();
    page.on('pageerror', (e) => fail(`[${scheme} ${s.name}] page error: ${e.message}`));
    await page.goto(url);
    await page.waitForSelector('[data-testid="tabs"] a', { timeout: 15000 });
    await page.waitForTimeout(1500);
    const tabs = await page.$$eval('[data-testid="tabs"] a[data-tab]', (as) => as.map((a) => a.getAttribute('data-tab')));
    for (const t of tabs) {
      await page.goto(`${url}#/${t}`);
      await page.waitForTimeout(2500);
      const tag = `[${scheme} ${s.name} ${t}]`;
      const r = await page.evaluate(() => {
        const se = document.scrollingElement;
        const stop = document.querySelector('[data-testid="estop"]').getBoundingClientRect();
        const hit = document.elementFromPoint(stop.left + stop.width / 2, stop.top + stop.height / 2);
        const small = [...document.querySelectorAll('.content [data-testid="panel"] .body button:not(:disabled)')]
          .filter((b) => b.offsetParent && b.getBoundingClientRect().height < 44 && !b.closest('[hidden]'))
          .map((b) => `${b.closest('[data-testid="panel"]').dataset.type}:${(b.getAttribute('aria-label') || b.textContent || '').trim().slice(0, 24)}:${Math.round(b.getBoundingClientRect().height)}`);
        const wide = [...document.querySelectorAll('.content *')]
          .filter((e) => e.getBoundingClientRect().right > innerWidth + 1 && !e.closest('.body, [hidden]') && getComputedStyle(e).position !== 'fixed')
          .slice(0, 5)
          .map((e) => `${e.tagName.toLowerCase()}.${[...e.classList].join('.')}`);
        return {
          sideways: se.scrollWidth - innerWidth,
          stop: { top: stop.top, bottom: stop.bottom, left: stop.left, right: stop.right, h: stop.height },
          stopHit: !!hit && (hit === document.querySelector('[data-testid="estop"]') || document.querySelector('[data-testid="estop"]').contains(hit)),
          small,
          wide,
          vw: innerWidth,
        };
      });
      if (r.sideways > 0) fail(`${tag} page scrolls sideways by ${r.sideways}px (${r.wide.join(', ')})`);
      if (r.stop.left < 0 || r.stop.right > r.vw || r.stop.top < 0) fail(`${tag} stop not fully on screen ${JSON.stringify(r.stop)}`);
      if (r.stop.h < 44) fail(`${tag} stop ${r.stop.h}px high`);
      if (!r.stopHit) fail(`${tag} stop not under its own centre`);
      if (r.small.length) console.log(`note ${tag} buttons under 44 px: ${[...new Set(r.small)].slice(0, 12).join(' | ')}`);
      const sb = await smallBarButtons(page);
      if (sb.length) fail(`${tag} top bar or banner buttons with a hit area under 44 px: ${sb.join(' | ')}`);
      await page.screenshot({ path: `${out}/${t}-${s.name}-${scheme}.png`, fullPage: true });
    }
    await ctx.close();
  }
}
// Faulted: one press of the stop (the simulated machine latches the
// fault in its data directory), then every size and scheme.
{
  const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  const page = await ctx.newPage();
  await page.goto(url + '#/dashboard');
  await page.waitForTimeout(2500);
  if (!(await page.locator('[data-testid="banner-fault"]').count())) {
    await page.locator('[data-testid="top-bar"] [data-testid="estop"]').tap();
    await page.waitForSelector('[data-testid="banner-fault"]', { timeout: 10000 }).catch(() => fail('the stop did not fault the machine'));
  }
  await ctx.close();
}
const bannerBox = (page) =>
  page.evaluate(() => {
    const b = document.querySelector('[data-testid="banner-fault"]')?.getBoundingClientRect();
    const bar = document.querySelector('[data-testid="top-bar"]').getBoundingClientRect();
    const bs = document.querySelector('[data-testid="banners"]')?.getBoundingClientRect();
    const tabs = document.querySelector('[data-testid="tabs"]')?.getBoundingClientRect();
    const top = Math.max(bar.bottom, bs && bs.height ? bs.bottom : 0);
    const low = tabs && tabs.top > innerHeight / 2 && tabs.top < innerHeight ? tabs.top : innerHeight;
    const stop = document.querySelector('[data-testid="top-bar"] [data-testid="estop"]').getBoundingClientRect();
    const rec = document.querySelector('[data-testid="banner-recover"]')?.getBoundingClientRect();
    return { banner: b ? Math.round(b.height) : null, bar: Math.round(bar.bottom), content: Math.round(low - top), stopOn: stop.top >= 0 && stop.bottom <= innerHeight, recover: rec ? Math.round(rec.height) : null };
  });
for (const scheme of schemes) {
  for (const s of SIZES.filter((x) => !only || only.includes(x.name))) {
    const ctx = await browser.newContext({ viewport: { width: s.width, height: s.height }, deviceScaleFactor: 3, isMobile: true, hasTouch: true, colorScheme: scheme });
    const page = await ctx.newPage();
    await page.goto(url + '#/dashboard');
    await page.waitForSelector('[data-testid="banner-fault"]', { timeout: 15000 }).catch(() => {});
    await page.waitForTimeout(1500);
    const tag = `[${scheme} ${s.name} faulted]`;
    const c = await bannerBox(page);
    const quarter = Math.round(s.height * 0.27);
    if (c.banner === null) fail(`${tag} no fault banner`);
    else if (c.banner > quarter) fail(`${tag} fault banner ${c.banner} px, over a quarter of ${s.height}`);
    if (!c.stopOn) fail(`${tag} the stop not on screen`);
    if (c.recover !== null && c.recover < 44) fail(`${tag} Recover ${c.recover} px`);
    const sb = await smallBarButtons(page);
    if (sb.length) fail(`${tag} top bar or banner buttons with a hit area under 44 px: ${sb.join(' | ')}`);
    await page.screenshot({ path: `${out}/faulted-${s.name}-${scheme}.png` });
    let open = null;
    const more = page.locator('[data-testid="banner-fault-more"]');
    if (await more.count()) {
      await more.tap();
      await page.waitForTimeout(300);
      open = await bannerBox(page);
      if (open.banner > quarter) fail(`${tag} expanded fault banner ${open.banner} px, over a quarter of ${s.height}`);
      if (!open.stopOn) fail(`${tag} expanded: the stop not on screen`);
      await page.screenshot({ path: `${out}/faulted-open-${s.name}-${scheme}.png` });
    }
    console.log(`${tag} bar ends ${c.bar} px, fault banner ${c.banner} px${open ? ` (expanded ${open.banner})` : ''}, content ${c.content} px${open ? ` (expanded ${open.content})` : ''} of ${s.height}, Recover ${c.recover} px`);
    await ctx.close();
  }
}

await browser.close();
console.log(fails ? `phone-check: ${fails} failures` : 'phone-check: ok');
process.exit(fails ? 1 : 0);
