// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page's Firmware tab in a browser against a real daemon:
// `ks-printer serve --sim` on a copy of configs/printers/ender3-skr-mini-eddy.kdl
// (devices `main` and `eddy`), with `--fw-tool target/debug/ks-fw` and
// `--sim-firmware-mismatch eddy`, serving the built page. Checks the device
// table and its state tags, Flash refused under --sim (no --sim-flash),
// the hand-flashing guide and its commands, the build request download
// and an upload the import refuses.
// Needs a Chromium: CHROMIUM=/path/to/chrome (default: /snap/bin/chromium
// when present, else playwright's own). Screenshots go to SHOTS, if set.
//   node scripts/setup-firmware-check.mjs http://127.0.0.1:8780/setup/
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const [base = 'http://127.0.0.1:8780/setup/'] = process.argv.slice(2);
const shots = process.env.SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
function check(cond, what) {
  console.log(`${cond ? 'ok  ' : 'FAIL'} ${what}`);
  if (!cond) failed++;
}
async function shot(name) {
  if (shots) await page.screenshot({ path: join(shots, `${name}.png`), fullPage: true });
}
/** Polls `f` until it is truthy or `ms` pass; its last value. */
async function until(f, ms = 10000) {
  const end = Date.now() + ms;
  let v;
  while (Date.now() < end) {
    v = await f();
    if (v) return v;
    await page.waitForTimeout(150);
  }
  return v;
}
const text = async (id) => ((await page.getByTestId(id).count()) ? ((await page.getByTestId(id).first().textContent()) ?? '').trim() : '');

const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true })).newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(e.message));
page.on('console', (m) => m.type() === 'error' && !m.text().includes('status of 4') && errors.push(m.text()));

// 1. The tab, its notice and the tools line.
await page.goto(`${base}#/firmware`);
await page.getByTestId('firmware').waitFor();
check(await until(() => page.getByTestId('fw-devices').isVisible(), 15000), 'the device table is shown');
// A --sim daemon without --sim-flash does not flash: Flash is disabled and its title says why.
check(await until(() => page.getByTestId('fw-flash-main').isDisabled()), 'Flash is disabled under --sim');
const why = (await page.getByTestId('fw-flash-main').getAttribute('title')) ?? '';
check(why.includes('--sim-flash'), `why: "${why}"`);
check((await text('fw-tools')).includes('--fw-tool'), `the tools line: "${await text('fw-tools')}"`);

// 2. The devices and their state tags: the simulated main matches, the
//    simulated eddy runs another build (`--sim-firmware-mismatch eddy`).
check(await until(() => page.getByTestId('fw-device-main').isVisible()), 'device main is listed');
check(await page.getByTestId('fw-device-eddy').isVisible(), 'device eddy is listed');
const mainRow = (await text('fw-device-main')).replace(/\s+/g, ' ');
check(mainRow.includes('btt-skr-mini-e3-v3.0') && mainRow.includes('STM32G0B1RE') && mainRow.includes('Katapult over USB'), `main row: "${mainRow.slice(0, 160)}"`);
const eddyRow = (await text('fw-device-eddy')).replace(/\s+/g, ' ');
check(eddyRow.includes('RP2040') && eddyRow.includes('RP2040 ROM bootloader'), `eddy row: "${eddyRow.slice(0, 160)}"`);
check(await until(async () => (await text('fw-runs-eddy')) === 'other build', 20000), `eddy runs: "${await text('fw-runs-eddy')}"`);
check(eddyRow.includes('running'), 'eddy shows the build it runs');
// main's session never comes up while eddy is refused: what it runs is not known.
const mainRuns = await text('fw-runs-main');
check(['matches', 'not known'].includes(mainRuns), `main runs: "${mainRuns}"`);
check((await page.getByTestId('fw-image-main').count()) === 0, 'a checkout shows no saved-image tag');
await shot('fw-1-table');

// 3. Manual instructions for main: Katapult over USB, then the probe alternative.
await page.getByTestId('fw-how-main').click();
await page.getByTestId('fw-guide').waitFor();
const cmd = await text('fw-command');
check(cmd.startsWith('cargo fw flash --config /') && cmd.includes('--board-dir /') && cmd.endsWith('--device main'), `main's command: "${cmd}"`);
check((await page.getByTestId('fw-guide').textContent()).includes('usb-katapult_'), 'the waiting-in-Katapult case is given');
check((await text('fw-steps')).includes('turns its heaters off'), 'Katapult: the reset turns the heaters off');
await page.locator('[data-testid=fw-guide] .seg button', { hasText: 'Debug probe' }).click();
check(await until(async () => (await text('fw-command')).endsWith('--device main --flash-method probe-rs')), `probe command: "${await text('fw-command')}"`);
check((await page.locator('.fw').textContent()).includes('--dry-run'), 'the dry run is offered');
check(await until(async () => (await text('fw-steps')).includes('stays on')), `probe: a heater that is on stays on: "${(await text('fw-steps')).slice(0, 160)}"`);
check(!(await text('fw-steps')).includes('turns its heaters off'), 'probe: no "heaters turn off" step');
await shot('fw-2-guide');
await page.getByTestId('fw-how-eddy').click();
check(await until(async () => (await page.getByTestId('fw-guide').textContent()).includes('RP2040 ROM bootloader')), 'eddy: the RP2040 ROM guide');

// 4. The build request zip.
const dl = page.waitForEvent('download', { timeout: 60000 });
await page.getByTestId('fw-request').click();
try {
  const d = await dl;
  check(d.suggestedFilename() === 'request.zip', `the download is named ${d.suggestedFilename()}`);
} catch (e) {
  check(false, `the download: ${e.message}`);
}
check(await until(async () => (await text('fw-import-result')).includes('request.zip downloaded')), `request message: "${await text('fw-import-result')}"`);
// The same zip's bytes, read by the page (a snap Chromium keeps its
// downloads in a /tmp of its own).
const bytes = await page.evaluate(async () => Array.from(new Uint8Array(await (await fetch('/api/firmware/request')).arrayBuffer())));
const zip = Buffer.from(bytes);
check(zip.subarray(0, 2).toString('latin1') === 'PK', `the request is a zip (${zip.length} bytes)`);

// 5. Uploads ks-fw refuses: not a zip, then the request zip itself.
await page.getByTestId('fw-upload').setInputFiles({ name: 'junk.zip', mimeType: 'application/zip', buffer: Buffer.from('not a zip') });
check(await until(async () => (await text('fw-import-result')).includes('refused'), 30000), `junk upload: "${(await text('fw-import-result')).slice(0, 160)}"`);
await page.getByTestId('fw-upload').setInputFiles({ name: 'request.zip', mimeType: 'application/zip', buffer: zip });
check(await until(async () => (await text('fw-import-result')).includes('build request'), 30000), `request uploaded as images: "${(await text('fw-import-result')).slice(0, 200)}"`);
await shot('fw-3-upload');

check(errors.length === 0, `no page errors${errors.length ? `: ${errors.join(' | ')}` : ''}`);
await browser.close();
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
