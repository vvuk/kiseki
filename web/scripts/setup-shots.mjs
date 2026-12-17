// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Screenshots of the Setup page's main screens against its mock daemon
// (a dev server: `npm run dev`), at desktop, tablet and phone widths in
// both colour schemes, with console errors and horizontal overflow
// reported. Needs a Chromium: CHROMIUM=/path/to/chrome (default:
// playwright's own, else /snap/bin/chromium).
//   node scripts/setup-shots.mjs [BASE_URL] [OUTDIR]
// BASE_URL defaults to http://localhost:5173/setup/.
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync } from 'node:fs';

const [base = 'http://localhost:5173/setup/', out = 'setup-shots'] = process.argv.slice(2);
mkdirSync(out, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
const sizes = [
  { name: 'desktop', width: 1440, height: 900 },
  { name: 'tablet', width: 820, height: 1180, mobile: true },
  { name: 'phone', width: 390, height: 844, mobile: true },
];

/** Each scene: a mock state, a route, and what to do before the shot. */
const scenes = [
  { name: '1-home-empty', q: 'mock=missing', hash: '#/' },
  { name: '2-home-errors', q: 'mock=errors', hash: '#/' },
  {
    name: '3-editor-tree',
    q: 'mock=errors',
    hash: '#/file/printer',
    act: async (p) => {
      await p.getByTestId('view-tree').click();
      await p.locator('[data-testid=tree-row]', { hasText: 'stepper-z' }).first().click();
    },
  },
  {
    name: '4-editor-raw',
    q: 'mock=errors',
    hash: '#/file/printer',
    act: async (p) => {
      await p.getByTestId('view-raw').click();
    },
  },
  {
    name: '5-board-editor',
    q: 'mock=ok',
    hash: '#/board/my-skr-mini-e3',
    act: async (p) => {
      await p.locator('[data-testid=tree-row]', { hasText: 'PROBE-IN' }).first().click();
      await p.getByTestId('add-top').click();
    },
  },
  {
    name: '6-new-board',
    q: 'mock=ok',
    hash: '#/boards',
    act: async (p) => {
      await p.getByTestId('new-board').click();
      await p.getByTestId('new-board-id').fill('my-ebb36');
    },
  },
  {
    name: '7-save-apply',
    q: 'mock=ok',
    hash: '#/file/printer',
    act: async (p) => {
      await p.getByTestId('view-tree').click();
      await p.locator('[data-testid=tree-row]', { hasText: 'eddy-probe' }).first().click();
      const f = p.locator('[data-field="value:calibration-xy"], [data-field="prop:from"]').first();
      if (await f.count()) await f.focus();
      await p.getByTestId('save-apply').click();
    },
  },
  // The printer builder.
  { name: '8-components', q: 'mock=errors', hash: '#/file/printer' },
  {
    name: '9-component-stepper',
    q: 'mock=errors',
    hash: '#/file/printer',
    act: async (p) => {
      await p.locator('[data-testid=comp][data-key="stepper:stepper-z"]').click();
    },
  },
  {
    name: '10-new-printer',
    q: 'mock=missing',
    hash: '#/',
    act: async (p) => {
      await p.getByTestId('start-new').click();
    },
  },
  {
    name: '11-components-new',
    q: 'mock=missing',
    hash: '#/',
    act: async (p) => {
      await p.getByTestId('start-new').click();
      await p.getByTestId('np-how-sim').check();
      await p.getByTestId('new-printer-create').click();
      await p.getByTestId('components').waitFor();
    },
  },
  {
    name: '12-component-axis',
    q: 'mock=ok',
    hash: '#/file/printer',
    act: async (p) => {
      await p.locator('[data-testid=comp][data-key="axis:x"]').click();
    },
  },
  {
    name: '13-docs',
    q: 'mock=ok',
    hash: '#/file/printer',
    act: async (p) => {
      await p.locator('[data-testid=comp][data-key="heater:hotend"]').click();
      await p.getByTestId('doc-link').click();
    },
  },
];

let problems = 0;
// SCHEMES=light SIZES=desktop to take fewer.
const schemes = (process.env.SCHEMES ?? 'light,dark').split(',');
const only = process.env.SIZES?.split(',');
for (const scheme of schemes) {
  for (const s of sizes.filter((x) => !only || only.includes(x.name))) {
    for (const sc of scenes) {
      const ctx = await browser.newContext({ viewport: { width: s.width, height: s.height }, deviceScaleFactor: 1, isMobile: !!s.mobile, hasTouch: !!s.mobile, colorScheme: scheme });
      const page = await ctx.newPage();
      page.on('console', (m) => {
        if (m.type() === 'error' || m.type() === 'warning') {
          problems++;
          console.log(`[${scheme} ${s.name} ${sc.name}] console ${m.type()}: ${m.text()}`);
        }
      });
      page.on('pageerror', (e) => {
        problems++;
        console.log(`[${scheme} ${s.name} ${sc.name}] page error: ${e.message}`);
      });
      await page.goto(`${base}?${sc.q}&fast${sc.hash}`);
      await page.waitForSelector('[data-testid=setup-top]');
      await page.waitForTimeout(700);
      if (sc.act) {
        try {
          await sc.act(page);
        } catch (e) {
          problems++;
          console.log(`[${scheme} ${s.name} ${sc.name}] step failed: ${e.message.split('\n')[0]}`);
        }
        await page.waitForTimeout(700);
      }
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      if (overflow > 0) {
        problems++;
        console.log(`[${scheme} ${s.name} ${sc.name}] horizontal overflow ${overflow}px`);
      }
      await page.screenshot({ path: `${out}/${sc.name}-${s.name}-${scheme}.png`, fullPage: s.name !== 'desktop' });
      await ctx.close();
    }
  }
}
await browser.close();
console.log(problems ? `${problems} problems` : 'no console errors, no overflow');
