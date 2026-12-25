// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Flashing from the Setup page's Firmware tab, in a browser against a
// real daemon and a stand-in tool (no board is touched):
// `ks-printer serve --sim --sim-flash --data DATA
// --fw-tool crates/kiseki-printer/tests/fw-standin.sh
// --sim-firmware-mismatch eddy` on a copy of
// configs/printers/ender3-skr-mini-eddy.kdl, serving the built page. The
// stand-in plays `ks-fw flash` as DATA/fw-standin.mode says; this script
// writes that file. Checks the flash window (the plan at once, one button
// to confirm, the same size and buttons in the same place throughout), a
// flash followed live by two clients (phase, log, no cancel while the
// tool runs, Flash refused for the other device), its result and the
// device then matching; a flash that fails mid-write (a partial
// image) and its way back; a dry run that fails; a plan that changed
// between the check and the start.
// Needs a Chromium: CHROMIUM=/path/to/chrome (default: /snap/bin/chromium
// when present, else playwright's own). Screenshots go to SHOTS, if set.
//   DATA=DIR node scripts/setup-flash-check.mjs http://127.0.0.1:8780/setup/
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [base = 'http://127.0.0.1:8780/setup/'] = process.argv.slice(2);
const data = process.env.DATA;
if (!data) {
  console.error('DATA must name the daemon\'s --data directory');
  process.exit(2);
}
const mode = (m) => writeFileSync(join(data, 'fw-standin.mode'), m);
const go = join(data, 'fw-standin.go');
const planExtra = join(data, 'fw-standin.plan');
rmSync(go, { force: true });
rmSync(planExtra, { force: true });

const shots = process.env.SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
function check(cond, what) {
  console.log(`${cond ? 'ok  ' : 'FAIL'} ${what}`);
  if (!cond) failed++;
}
const errors = [];
async function open() {
  const p = await (await browser.newContext({ viewport: { width: 1440, height: 1000 } })).newPage();
  p.on('pageerror', (e) => errors.push(e.message));
  p.on('console', (m) => m.type() === 'error' && !m.text().includes('status of 4') && errors.push(m.text()));
  await p.goto(`${base}#/firmware`);
  await p.getByTestId('firmware').waitFor();
  return p;
}
const page = await open();
async function shot(name, p = page) {
  if (shots) await p.screenshot({ path: join(shots, `${name}.png`), fullPage: true });
}
/** Polls `f` until it is truthy or `ms` pass; its last value. */
async function until(f, ms = 15000) {
  const end = Date.now() + ms;
  let v;
  while (Date.now() < end) {
    v = await f();
    if (v) return v;
    await page.waitForTimeout(150);
  }
  return v;
}
const text = async (id, p = page) => ((await p.getByTestId(id).count()) ? ((await p.getByTestId(id).first().textContent()) ?? '').trim() : '');
const attr = async (id, a, p = page) => ((await p.getByTestId(id).count()) ? await p.getByTestId(id).first().getAttribute(a) : null);

// 1. Both devices can be flashed from the page; eddy runs another build.
check(await until(() => page.getByTestId('fw-device-eddy').isVisible()), 'the device table is shown');
check(await until(async () => (await text('fw-runs-eddy')) === 'other build', 20000), `eddy runs: "${await text('fw-runs-eddy')}"`);
check(await page.getByTestId('fw-flash-eddy').isEnabled(), 'Flash is offered for eddy');
check(await page.getByTestId('fw-flash-main').isEnabled(), 'Flash is offered for main');

// 2. The window: the plan at once, one button to confirm.
/** Where the window and its parts are: they must not move. */
const places = () =>
  page.evaluate(() => {
    const d = document.querySelector('[data-testid=flash-dialog]');
    const last = d.querySelector('.foot').lastElementChild;
    return [d, d.querySelector('.box'), last].map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].map(Math.round).join(','); }).join(' ');
  });
let first = '';
async function steady(when) {
  const now = await places();
  check(now === first, `the window has not moved ${when}: ${now}`);
}
mode('wait');
await page.getByTestId('fw-flash-eddy').click();
await page.getByTestId('flash-dialog').waitFor();
first = await places();
check(await until(async () => (await text('flash-plan')).includes('nothing is touched by --dry-run')), `the plan: "${(await text('flash-plan')).slice(0, 120)}"`);
check((await text('flash-plan')).includes('flash plan for eddy'), 'the plan names eddy');
check(await until(() => page.getByTestId('flash-go').isEnabled()), 'Flash can be pressed');
await steady('with the plan');
await shot('flash-1-dialog');

// 3. The flash: the tool waits (the stand-in's `wait` mode) while the page
//    follows it in the same window; a second client opens it by its link.
await page.getByTestId('flash-go').click();
check(await until(async () => (await attr('flash-job', 'data-phase')) === 'flashing'), `phase: ${await attr('flash-job', 'data-phase')}`);
check(await until(async () => (await text('flash-log')).includes('waiting for fw-standin.go')), `the live log: "${(await text('flash-log')).slice(-160)}"`);
const cmdLine = (await text('flash-log')).split('\n')[0];
check(cmdLine.startsWith('$ ') && cmdLine.includes('--device=eddy') && cmdLine.includes('--yes'), `the command line: "${cmdLine}"`);
check((await page.getByTestId('flash-cancel').count()) === 0, 'no Cancel while the tool runs');
check((await text('flash-status')).includes('Do not stop the daemon'), `the warning: "${await text('flash-status')}"`);
await steady('while it runs');
check(await page.getByTestId('fw-flash-main').isDisabled(), 'one flash at a time: main cannot be flashed now');
const other = await open();
await other.getByTestId('flash-show').click();
check(await until(async () => (await attr('flash-job', 'data-state', other)) === 'running'), 'a second client sees the running job');
check(await until(async () => (await text('flash-log', other)).includes('waiting for fw-standin.go')), "the second client sees the tool's log");
await shot('flash-2-running');
writeFileSync(go, '');
check(await until(async () => (await attr('flash-job', 'data-state')) === 'ok', 30000), `the result: ${await attr('flash-job', 'data-state')}`);
check((await text('flash-job-state')) === 'flashed', `state: "${await text('flash-job-state')}"`);
check((await text('flash-log')).includes('Done: verified 549 blocks'), 'the log has the tool\'s last lines');
check(await until(async () => (await text('fw-runs-eddy')) === 'matches', 30000), `eddy runs after the flash: "${await text('fw-runs-eddy')}"`);
check(await until(async () => (await attr('flash-job', 'data-state', other)) === 'ok'), 'the second client sees the result');
await steady('at the end');
await shot('flash-3-done');
await other.context().close();
await page.getByTestId('flash-close').click();
check((await page.getByTestId('flash-show').count()) === 0, 'nothing is left of a flash that went well');
rmSync(go, { force: true });

// 4. A flash that fails in the middle of the write (exit 3): a partial
// image, the board in Katapult; the way back names the port and never a
// plain power cycle.
mode('midwrite');
await page.getByTestId('fw-flash-main').click();
await page.getByTestId('flash-go').click();
check(await until(async () => (await attr('flash-job', 'data-state')) === 'bootloader', 30000), `bootloader: ${await attr('flash-job', 'data-state')}`);
const help = await text('flash-job-help');
check(help.includes('--port /dev/serial/by-id/usb-katapult_') && help.includes('Do not power-cycle'), `the way back: "${help.slice(0, 200)}"`);
check((await attr('flash-job', 'data-board')) === 'partial', `the board: ${await attr('flash-job', 'data-board')}`);
check((await text('flash-status')).includes('partial image'), `the status: "${await text('flash-status')}"`);
check((await text('flash-log')).includes('PARTIAL image and waits in Katapult'), "the tool's error is in the log");
await steady('after a failure');
await shot('flash-4-bootloader');
await page.reload();
check(await until(async () => (await text('flash-show')).includes('left in its bootloader')), `after a reload the failure keeps a link: "${await text('flash-show')}"`);
await page.getByTestId('flash-show').click();
check(await until(async () => (await text('flash-job-help')).includes('Do not power-cycle')), 'the link shows the way back again');
await page.keyboard.press('Escape');
check((await page.getByTestId('flash-dialog').count()) === 0 && (await page.getByTestId('flash-show').isVisible()), 'closed, the failure keeps its link');

// 5. A dry run that fails: no Flash button, only another check.
mode('dry-fail');
check(await until(() => page.getByTestId('fw-flash-main').isEnabled()), 'Flash is offered again');
await page.getByTestId('fw-flash-main').click();
check(await until(async () => (await text('flash-status')).includes('exit status 2')), `failed dry run: "${await text('flash-status')}"`);
check((await text('flash-plan')).includes("the stand-in's dry run fails"), "the tool's reason is shown");
check((await page.getByTestId('flash-go').count()) === 0, 'no way to flash after a failed dry run');

// 6. The plan changed between the check and the start: refused, and the
//    new plan is shown for another press.
mode('ok');
/** Two clicks on one place, `gap` ms apart. */
async function twice(id, gap) {
  const r = await page.getByTestId(id).boundingBox();
  const at = [r.x + r.width / 2, r.y + r.height / 2];
  await page.mouse.click(...at);
  await page.waitForTimeout(gap);
  await page.mouse.click(...at);
}
await twice('flash-check', 400);
await until(() => page.getByTestId('flash-go').isEnabled());
check((await attr('flash-job', 'data-state')) === null, 'a double click on Check again starts nothing');
writeFileSync(planExtra, '  image         another image\n');
await twice('flash-go', 400);
check(await until(async () => (await text('flash-error')).includes('the plan changed')), `changed plan: "${await text('flash-error')}"`);
check(await until(async () => (await text('flash-plan')).includes('another image')), 'the new plan is shown');
check((await attr('flash-job', 'data-state')) === null && (await until(() => page.getByTestId('flash-go').isEnabled())), 'nothing started; Flash can be pressed again');
await steady('with a changed plan');
// Longer than the 5 s status poll, which sees the refused start's job.
await page.waitForTimeout(7000);
check((await text('flash-plan')).includes('another image') && (await page.getByTestId('flash-go').isEnabled()), 'the new plan stays, ready to flash');
await shot('flash-5-conflict');
rmSync(planExtra, { force: true });

check(errors.length === 0, `no page errors${errors.length ? `: ${errors.join(' | ')}` : ''}`);
await browser.close();
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
