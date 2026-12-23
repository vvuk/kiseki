// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The browser half of docs/tools/screenshots.sh: drives Chromium with
// playwright-core from web/node_modules and takes the web interface's
// screenshots of the user guide.
//
//   node screenshots.mjs URL OUTDIR idle       (before the print)
//   node screenshots.mjs URL OUTDIR printing   (during it)
//
// Chromium: $CHROMIUM, else Playwright's own (~/.cache/ms-playwright).
// Exits 1 when a page logged an error or an expected element did not
// appear, so a broken screenshot is not taken for a good one.

import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const webRequire = createRequire(path.join(here, '..', '..', 'web', 'package.json'));
const { chromium } = webRequire('playwright-core');

const [url, out, phase] = process.argv.slice(2);
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM || undefined, headless: true });
let problems = 0;

async function context(opts) {
  const ctx = await browser.newContext(opts);
  // No first-run hint: it would cover the top of every screenshot.
  await ctx.addInitScript(() => localStorage.setItem('kiseki.hint', 'seen'));
  return ctx;
}

async function open(ctx, url, label) {
  const page = await ctx.newPage();
  page.on('console', (m) => {
    if (m.type() === 'error') {
      problems++;
      console.error(`${label}: console error: ${m.text()}`);
    }
  });
  page.on('pageerror', (e) => {
    problems++;
    console.error(`${label}: page error: ${e.message}`);
  });
  await page.goto(url);
  return page;
}

// Waits for the page to show live state: the printer's pill says it is
// printing (not Connecting, Updating, Disconnected).
async function live(page, label) {
  try {
    await page.getByText(/printing/i).first().waitFor({ timeout: 15000 });
  } catch {
    problems++;
    console.error(`${label}: the page never showed a printing state`);
  }
  // Charts and lazily loaded panels.
  await page.waitForTimeout(2500);
}

async function shot(page, file) {
  await page.screenshot({ path: file });
  console.log(`  ${path.basename(file)}`);
}

const desktop = { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 };
const MONITOR_HEIGHT = 1300;

// Before the print: the Calibrate tab, dark scheme, its upper part (the
// rest is empty), with X and Y homed and the printer idle, so that the
// eddy probe's calibration is ready to start.
async function idle(url, out) {
  const base = url.replace(/\/?$/, '/');
  const ctx = await context({ ...desktop, colorScheme: 'dark' });
  const page = await open(ctx, `${base}#/calibrate?section=eddy-probe`, 'calibrate');
  try {
    await page.getByTestId('start').and(page.locator(':enabled')).waitFor({ timeout: 15000 });
  } catch {
    problems++;
    console.error('calibrate: the eddy calibration never became ready to start');
  }
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${out}/web-calibrate.png`, clip: { x: 0, y: 0, width: 1440, height: 520 } });
  console.log('  web-calibrate.png');
  await ctx.close();
}

// During the print: every other screenshot.
async function web(url, out) {
  const base = url.replace(/\/?$/, '/');

  // The Dashboard while printing, light scheme.
  let ctx = await context({ ...desktop, colorScheme: 'light' });
  let page = await open(ctx, `${base}#/dashboard`, 'dashboard');
  await live(page, 'dashboard');
  await shot(page, `${out}/web-dashboard.png`);

  // The Dashboard in Edit layout, with the panel library open.
  await page.getByTestId('edit-layout').click();
  await page.getByTestId('library-toggle').click();
  await page.waitForTimeout(800);
  await shot(page, `${out}/web-edit-layout.png`);
  await ctx.close();

  // The Monitor tab, dark scheme: the charts from the Health strip down.
  // The Monitor controls panel above it is left out: its feed chip says
  // "host away" on every live daemon (the page expects a status the
  // daemon does not send), which would mislead a reader.
  // A taller window than the others, so that the panels below the strip
  // are whole; the shot ends above the Motion panel.
  ctx = await context({ ...desktop, viewport: { width: 1440, height: MONITOR_HEIGHT }, colorScheme: 'dark' });
  page = await open(ctx, `${base}#/monitor`, 'monitor');
  await live(page, 'monitor');
  await page.waitForTimeout(3000);
  const strip = await page.getByText('Health strip', { exact: true }).first().boundingBox();
  if (!strip) {
    problems++;
    console.error('monitor: no Health strip panel');
  }
  const top = strip ? Math.max(0, Math.floor(strip.y) - 20) : 0;
  // Down to the Motion panel, which the taller window would cut through.
  const motion = await page.getByText('Motion', { exact: true }).first().boundingBox();
  const bottom = motion ? Math.floor(motion.y) - 18 : MONITOR_HEIGHT;
  await page.screenshot({ path: `${out}/web-monitor.png`, clip: { x: 84, y: top, width: 1440 - 84, height: bottom - top } });
  console.log('  web-monitor.png');

  await ctx.close();

  // A phone: the Dashboard's single column, the bottom tab bar.
  ctx = await context({
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 1,
    isMobile: true,
    hasTouch: true,
    colorScheme: 'light',
  });
  page = await open(ctx, `${base}#/dashboard`, 'phone');
  await live(page, 'phone');
  await shot(page, `${out}/web-phone.png`);
  await ctx.close();
}

if (url && out && phase === 'idle') await idle(url, out);
else if (url && out && phase === 'printing') await web(url, out);
else {
  console.error('usage: node screenshots.mjs URL OUTDIR idle|printing');
  problems++;
}
await browser.close();
process.exit(problems ? 1 : 0);
