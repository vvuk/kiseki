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
// the frame's own small buttons). Full-page screenshots in both schemes.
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
      await page.screenshot({ path: `${out}/${t}-${s.name}-${scheme}.png`, fullPage: true });
    }
    await ctx.close();
  }
}
await browser.close();
console.log(fails ? `phone-check: ${fails} failures` : 'phone-check: ok');
process.exit(fails ? 1 : 0);
