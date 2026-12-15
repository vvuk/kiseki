// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Screenshots of the running web app at desktop and phone sizes in both
// colour schemes, with console errors reported. Needs a Chromium:
// CHROMIUM=/path/to/chrome (default: playwright's own, else /snap/bin/chromium).
//   node scripts/shots.mjs URL OUTDIR [WAIT_MS]
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync } from 'node:fs';

const [url = 'http://127.0.0.1:8780/', out = 'shots', wait = '4000'] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
const sizes = [
  { name: 'desktop', width: 1440, height: 900 },
  { name: 'laptop', width: 1180, height: 760 },
  { name: 'phone', width: 390, height: 844, mobile: true },
];
let errors = 0;
for (const scheme of ['dark', 'light']) {
  for (const s of sizes) {
    const ctx = await browser.newContext({
      viewport: { width: s.width, height: s.height },
      deviceScaleFactor: s.mobile ? 2 : 1,
      isMobile: !!s.mobile,
      colorScheme: scheme,
    });
    const page = await ctx.newPage();
    page.on('console', (m) => {
      if (m.type() === 'error' || m.type() === 'warning') {
        errors++;
        console.log(`[${scheme} ${s.name}] console ${m.type()}: ${m.text()}`);
      }
    });
    page.on('pageerror', (e) => {
      errors++;
      console.log(`[${scheme} ${s.name}] page error: ${e.message}`);
    });
    await page.goto(url);
    await page.waitForTimeout(+wait);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    if (overflow > 0) console.log(`[${scheme} ${s.name}] horizontal overflow ${overflow}px`);
    await page.screenshot({ path: `${out}/${s.name}-${scheme}.png`, fullPage: true });
    if (s.name === 'desktop') {
      // Hover a chart: synchronised crosshair and values.
      const plot = page.locator('.u-over:visible').first();
      await plot.waitFor({ timeout: 5000 }).catch(() => {});
      // A tab without charts (control, calibration): no hover shots.
      const b = (await plot.count()) ? await plot.boundingBox({ timeout: 1000 }).catch(() => null) : null;
      if (b) {
        await page.mouse.move(b.x + b.width * 0.85, b.y + b.height / 2);
        await page.waitForTimeout(300);
        await page.screenshot({ path: `${out}/${s.name}-${scheme}-hover.png` });
        // Drag-zoom on the first chart: one /history request at most.
        let hist = 0;
        page.on('request', (r) => {
          if (r.url().includes('/history')) hist++;
        });
        await page.mouse.move(b.x + b.width * 0.05, b.y + b.height / 2);
        await page.mouse.down();
        await page.mouse.move(b.x + b.width * 0.35, b.y + b.height / 2, { steps: 8 });
        await page.mouse.up();
        await page.waitForTimeout(1200);
        await page.screenshot({ path: `${out}/${s.name}-${scheme}-zoomed.png`, fullPage: true });
        console.log(`[${scheme} ${s.name}] /history requests for one drag: ${hist}`);
      }
    }
    await ctx.close();
  }
}
await browser.close();
console.log(errors ? `${errors} console problems` : 'no console errors');
