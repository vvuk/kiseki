// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Camera panel in a real browser against `camera-fixture.mjs`, which
// logs every request it gets (`/_log`). The page is opened as
// `http://localhost:<daemon port>` and logged in (TOKEN), so the
// daemon's cookie `kiseki_token_<port>` (host-only, SameSite=Strict) is
// in the browser for the host `localhost`. The fixture is reached as
// `127.0.0.1:CAMPORT` (another host: stands in for a camera elsewhere on
// the network) and as `localhost:CAMPORT` (the printer's own host on
// another port: the cookie would go there with a plain load).
//   - another host with CORS: a stream and refreshed snapshots show,
//     loaded with crossorigin; a stalling snapshot is "stalled";
//   - another host without CORS: "failed", the reason (it may redirect
//     to the printer's host) and the choice; never a plain load first;
//   - a snapshot that fails after it worked keeps its picture, is
//     "stalled", keeps trying and is live again when the camera is back;
//   - redirects (fix round): a camera on another host that redirects to
//     the printer's host on another port, or to the page's own origin,
//     also from a layout that says `allow_cookie: true`: no request
//     carries the cookie (the fixture's log, and the browser's own
//     request headers for the hop to the page's origin);
//   - the printer's host with CORS: shown, loaded with crossorigin;
//   - the printer's host without CORS: "failed", the reason (no CORS
//     header) and the choice; after the choice it shows, and only then
//     does the fixture see the cookie; the choice is kept in this
//     browser (`kiseki.camera-plain`), not in the layout;
//   - the printer's host not answering: the reason, no choice;
//   - the page's own origin: nothing loaded, the choice;
//   - folded (phone), scrolled off screen and the page hidden: no more
//     requests;
//   - in every default mode no request to the camera carried a Cookie or
//     an Authorization header (the fixture's log).
// Screenshots of each state go to OUTDIR.
//
//   node scripts/camera-fixture.mjs 18899 &
//   ks-printer serve --config ... --sim --listen 127.0.0.1:PORT --socket S --data D \
//     --static web/dist --require-token --allow-origin http://localhost:PORT
//   TOKEN=... node scripts/camera-check.mjs http://localhost:PORT/ http://127.0.0.1:18899 OUTDIR
import { chromium } from 'playwright-core';
import { existsSync, mkdirSync } from 'node:fs';

const [url = 'http://localhost:8795/', camArg = 'http://127.0.0.1:8899', out = 'camera-shots'] = process.argv.slice(2);
const TOKEN = process.env.TOKEN;
mkdirSync(out, { recursive: true });
const camPort = new URL(camArg).port;
const OTHER = `http://127.0.0.1:${camPort}`;
const SAME = `http://localhost:${camPort}`;
const pagePort = new URL(url).port;
if (new URL(url).hostname !== 'localhost') {
  console.log('open the page as http://localhost:PORT/ (the camera as 127.0.0.1 is then another host)');
  process.exit(2);
}
const exe = process.env.CHROMIUM ?? (existsSync('/snap/bin/chromium') ? '/snap/bin/chromium' : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
const check = (ok, what) => {
  if (!ok) failed++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
};
const T = (id) => `[data-testid="${id}"]`;
const log = async (clear = false) => (await fetch(`${OTHER}/_log${clear ? '?clear' : ''}`)).json();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const doc = (panels) =>
  JSON.stringify({
    v: 2,
    tabs: [{ id: 'dashboard', name: 'Dashboard', icon: 'layout-grid', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels }],
  });
const camPanel = (id, options, y = 0) => ({ id, type: 'camera', x: 0, y, w: 6, h: 4, view: 'basic', options });

/** A page with these panels, logged in; the fixture's log cleared. */
async function open(panels, opts = {}) {
  const phone = !!opts.phone;
  const ctx = await browser.newContext(phone ? { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true } : { viewport: { width: 1440, height: opts.height ?? 900 } });
  await ctx.addInitScript((d) => {
    if (!sessionStorage.getItem('camera-check')) {
      localStorage.setItem('kiseki.layout', d);
      localStorage.removeItem('kiseki.collapsed');
      sessionStorage.setItem('camera-check', '1');
    }
  }, doc(panels));
  const page = await ctx.newPage();
  page.on('pageerror', (e) => console.log(`  page error: ${e.message}`));
  await page.goto(url + '#/dashboard');
  await page.waitForTimeout(800);
  if (TOKEN && (await page.locator('input[type="password"]').count())) {
    await page.fill('input[type="password"]', TOKEN);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(1500);
  }
  const cookies = await ctx.cookies(url);
  await log(true);
  // The panels mounted before the log was cleared: load them again.
  await page.reload();
  await page.waitForSelector(T('camera'));
  return { ctx, page, cookies };
}
/** Every request the page made whose address contains `marker`, with
 *  whether it carried a Cookie header (the headers as sent). */
function watchCookies(page, marker) {
  const seen = [];
  page.on('requestfinished', async (r) => {
    if (!r.url().includes(marker)) return;
    const h = await r.allHeaders().catch(() => ({}));
    seen.push({ url: r.url(), cookie: 'cookie' in h, authorization: 'authorization' in h });
  });
  page.on('requestfailed', async (r) => {
    if (!r.url().includes(marker)) return;
    const h = await r.allHeaders().catch(() => ({}));
    seen.push({ url: r.url(), cookie: 'cookie' in h, authorization: 'authorization' in h });
  });
  return seen;
}
const state = (page, id) => page.locator(`[data-id="${id}"] ${T('camera')}`).getAttribute('data-state');
async function until(page, id, want, ms = 8000) {
  for (let t = 0; t < ms; t += 200) {
    if (want.includes(await state(page, id))) return true;
    await page.waitForTimeout(200);
  }
  return false;
}
/** No request in the log carried the page's cookie or an Authorization
 *  header. */
async function clean(what) {
  const l = await log();
  const bad = l.filter((r) => r.cookies.length || r.authorization);
  check(l.length > 0 && bad.length === 0, `${what}: ${l.length} request(s) to the camera, none with a Cookie or Authorization header${bad.length ? ` (BAD: ${bad.map((r) => `${r.path} ${r.cookies.join(',')}`).slice(0, 3).join('; ')})` : ''}`);
  return l;
}

if (!TOKEN) console.log('note: no TOKEN, so the browser holds no login cookie: the leak checks prove less');
// 1. Another host with CORS: a stream, snapshots, a stalling snapshot.
{
  const { ctx, page, cookies } = await open([
    camPanel('s', { url: `${OTHER}/stream`, label: 'Stream' }),
    { ...camPanel('p', { url: `${OTHER}/snapshot.png`, refresh_s: 1, label: 'Snap' }), x: 6 },
    camPanel('st', { url: `${OTHER}/stall/snapshot.png`, refresh_s: 1, stall_s: 3, label: 'Stall' }, 4),
  ]);
  if (TOKEN) check(cookies.some((c) => c.name === `kiseki_token_${pagePort}` && c.httpOnly && c.sameSite === 'Strict'), `the login cookie is in the browser (${cookies.map((c) => `${c.name} ${c.sameSite}`).join(', ')})`);
  check(await until(page, 's', ['stream']), `another host with CORS: the stream shows (${await state(page, 's')})`);
  const img = page.locator(`[data-id="s"] ${T('camera-img')}`);
  check((await img.getAttribute('crossorigin')) === 'anonymous' && (await img.getAttribute('referrerpolicy')) === 'no-referrer', 'another host: loaded with crossorigin=anonymous, without a referrer');
  check(await until(page, 'p', ['live']), `another host with CORS: snapshots show (${await state(page, 'p')})`);
  await page.waitForTimeout(3000);
  const snaps = (await log()).filter((r) => r.path === '/snapshot.png').length;
  check(snaps >= 3, `snapshots refreshed: ${snaps} requests in about 4 s at 1 s`);
  check(await until(page, 'st', ['stalled'], 10000), `a snapshot that stops answering: ${await state(page, 'st')}`);
  await page.screenshot({ path: `${out}/camera-other-host.png` });
  const l = await clean('another host');
  check(!l.some((r) => r.referer), 'no request carried a Referer');
  await ctx.close();
}
// 1b. Another host without CORS: failed, the reason (a redirect would
// take the cookie), the choice; nothing loaded plainly before it.
{
  const { ctx, page } = await open([camPanel('x', { url: `${OTHER}/nocors/stream` })]);
  check(await until(page, 'x', ['failed']), `another host without CORS: ${await state(page, 'x')}`);
  await page.waitForSelector(`${T('camera-why')}:has-text("redirects")`, { timeout: 10000 }).catch(() => {});
  const why = (await page.locator(T('camera-why')).textContent({ timeout: 3000 }).catch(() => '')) ?? '';
  check(/no CORS header/.test(why) && /redirects to the printer's own host/.test(why), `the reason said: "${why.slice(0, 90)}…"`);
  await page.screenshot({ path: `${out}/camera-other-no-cors.png` });
  await clean('another host without CORS, before the choice');
  await page.locator(T('camera-allow')).click({ timeout: 3000 }).catch(() => {});
  check(await until(page, 'x', ['stream']), `another host without CORS, after the choice: shown (${await state(page, 'x')})`);
  await clean('another host without CORS, plain after the choice (no redirect: no cookie)');
  await ctx.close();
}
// 1c. A snapshot that fails after it worked: the last picture stays,
// "stalled", tries go on, live again when the camera is back.
{
  await fetch(`${OTHER}/_flaky?down=0`);
  const { ctx, page } = await open([camPanel('fl', { url: `${OTHER}/flaky/snapshot.png`, refresh_s: 1, stall_s: 3 })]);
  check(await until(page, 'fl', ['live']), `a flaky snapshot camera: live (${await state(page, 'fl')})`);
  await fetch(`${OTHER}/_flaky?down=1`);
  const a = (await log()).filter((r) => r.path === '/flaky/snapshot.png').length;
  check(await until(page, 'fl', ['stalled'], 6000), `the camera answers 500: ${await state(page, 'fl')}`);
  await page.waitForTimeout(3500);
  const pic = await page.locator(`[data-id="fl"] ${T('camera-img')}`).evaluate((i) => ({ w: i.naturalWidth, vis: getComputedStyle(i).visibility }));
  const b = (await log()).filter((r) => r.path === '/flaky/snapshot.png').length;
  check(pic.w > 0 && pic.vis === 'visible' && b - a >= 2, `while it fails: the last picture shown (${pic.w} px wide, ${pic.vis}), ${b - a} tries`);
  await page.screenshot({ path: `${out}/camera-retrying.png` });
  await fetch(`${OTHER}/_flaky?down=0`);
  check(await until(page, 'fl', ['live'], 15000), `the camera back: ${await state(page, 'fl')} by itself`);
  await page.screenshot({ path: `${out}/camera-recovered.png` });
  await ctx.close();
}
// 1d. Redirects to the printer's host: from another host to the
// printer's host on another port (without and with CORS), and to the
// page's own origin; one panel's layout says `allow_cookie: true` (an
// earlier build's, or a hostile file's): no request carries the cookie.
{
  const marker = 'kiseki-cam-marker';
  const { ctx, page } = await open([
    camPanel('r1', { url: `${OTHER}/nocors/redir?to=${encodeURIComponent(`${SAME}/nocors/snapshot.png`)}`, refresh_s: 1 }),
    { ...camPanel('r2', { url: `${OTHER}/redir?to=${encodeURIComponent(`${SAME}/snapshot.png`)}`, refresh_s: 1 }), x: 6 },
    camPanel('r3', { url: `${OTHER}/redir?to=${encodeURIComponent(`${url}${marker}.png`)}`, refresh_s: 1 }, 4),
    { ...camPanel('r4', { url: `${OTHER}/nocors/redir?to=${encodeURIComponent(`${SAME}/nocors/stream`)}`, allow_cookie: true }, 4), x: 6 },
  ]);
  const hop = watchCookies(page, marker);
  await page.reload();
  await page.waitForTimeout(6000);
  const st = { r1: await state(page, 'r1'), r2: await state(page, 'r2'), r3: await state(page, 'r3'), r4: await state(page, 'r4') };
  check(st.r1 === 'failed' && st.r4 === 'failed' && st.r2 === 'live' && st.r3 === 'failed', `redirecting cameras: ${JSON.stringify(st)} (without CORS: failed and asked; with CORS: shown without cookies)`);
  const l = await clean('redirects to the printer host, other port');
  check(l.some((r) => r.host.startsWith('localhost')), `the redirects reached the printer's host (${l.filter((r) => r.host.startsWith('localhost')).length} request(s))`);
  check(hop.length > 0 && hop.every((r) => !r.cookie && !r.authorization), `redirect to the page's own origin: ${hop.length} request(s), ${hop.filter((r) => r.cookie).length} with a Cookie`);
  await page.screenshot({ path: `${out}/camera-redirect-ask.png` });
  await ctx.close();
}
// 2. The printer's host with CORS: crossorigin, shown, no cookie.
{
  const { ctx, page } = await open([camPanel('c', { url: `${SAME}/stream` })]);
  check(await until(page, 'c', ['stream']), `the printer's host with CORS: shown (${await state(page, 'c')})`);
  check((await page.locator(T('camera-img')).getAttribute('crossorigin')) === 'anonymous', "the printer's host: loaded with crossorigin=anonymous");
  await clean("the printer's host with CORS");
  await ctx.close();
}
// 3. The printer's host without CORS: failed, the reason, the choice;
// the cookie goes only after the choice.
{
  const { ctx, page } = await open([camPanel('n', { url: `${SAME}/nocors/stream` })]);
  check(await until(page, 'n', ['failed']), `the printer's host without CORS: ${await state(page, 'n')}`);
  await page.waitForSelector(`${T('camera-why')}:has-text("no CORS header")`, { timeout: 10000 }).catch(() => {});
  const why = (await page.locator(T('camera-why')).textContent({ timeout: 3000 }).catch(() => '')) ?? '';
  check(/no CORS header/.test(why), `the reason said: "${why.slice(0, 60)}"`);
  const allow = page.locator(T('camera-allow'));
  check((await allow.count()) === 1 && !(await allow.isChecked()), 'the choice offered, off');
  await page.screenshot({ path: `${out}/camera-no-cors.png` });
  await clean("the printer's host without CORS, before the choice (the probe included)");
  await allow.click();
  check(await until(page, 'n', ['stream']), `after the choice: shown (${await state(page, 'n')})`);
  const stored = await page.evaluate(() => ({ list: JSON.parse(localStorage.getItem('kiseki.camera-plain') ?? '[]'), layout: 'allow_cookie' in JSON.parse(localStorage.getItem('kiseki.layout')).tabs[0].panels.find((p) => p.id === 'n').options }));
  check(stored.list.includes(`${SAME}/nocors/stream`) && !stored.layout, `the choice is kept in this browser, not in the layout (${JSON.stringify(stored)})`);
  const l = await log();
  if (TOKEN) check(l.some((r) => r.cookies.includes(`kiseki_token_${pagePort}`)), 'after the choice the camera gets the login cookie, as the choice says');
  await page.screenshot({ path: `${out}/camera-allowed.png` });
  await ctx.close();
}
// 4. The printer's host not answering: the reason, no choice.
{
  const { ctx, page } = await open([camPanel('u', { url: 'http://localhost:9/stream' })]);
  check(await until(page, 'u', ['failed']), `the printer's host, nothing listening: ${await state(page, 'u')}`);
  await page.waitForSelector(`${T('camera-why')}:has-text("does not answer")`, { timeout: 10000 }).catch(() => {});
  check(/does not answer/.test((await page.locator(T('camera-why')).textContent({ timeout: 3000 }).catch(() => '')) ?? '') && (await page.locator(T('camera-allow')).count()) === 0, 'says it does not answer, offers no choice');
  await page.screenshot({ path: `${out}/camera-unreachable.png` });
  await ctx.close();
}
// 5. The page's own origin: nothing loaded until the choice.
{
  const { ctx, page } = await open([camPanel('o', { url: '/webcam/?action=stream' })]);
  await page.waitForTimeout(1000);
  check((await state(page, 'o')) === 'not loaded' && (await page.locator(T('camera-img')).count()) === 0 && (await page.locator(T('camera-allow')).count()) === 1, `the page's own origin: not loaded, the choice offered (${await state(page, 'o')})`);
  await page.screenshot({ path: `${out}/camera-own-origin.png` });
  await ctx.close();
}
// 6. Folded on a phone, scrolled off screen, the page hidden: no more
// requests (snapshots at 1 s).
{
  const snapCount = async () => (await log()).filter((r) => r.path === '/snapshot.png').length;
  const { ctx, page } = await open([camPanel('f', { url: `${OTHER}/snapshot.png`, refresh_s: 1 })], { phone: true });
  check(await until(page, 'f', ['live']), `phone: snapshots live (${await state(page, 'f')})`);
  await page.locator(`[data-id="f"] ${T('panel-fold')}`).tap();
  await page.waitForTimeout(500);
  let a = await snapCount();
  await sleep(3000);
  let b = await snapCount();
  check(b === a, `folded: ${b - a} requests in 3 s`);
  await page.locator(`[data-id="f"] ${T('panel-fold')}`).tap();
  await page.waitForTimeout(2500);
  check((await snapCount()) > b, 'unfolded: fetching again');
  await page.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await page.waitForTimeout(500);
  a = await snapCount();
  await sleep(3000);
  b = await snapCount();
  check(b === a, `the page hidden: ${b - a} requests in 3 s`);
  await ctx.close();
  // Off screen: a tall tab, the camera at its bottom, the page at the top.
  const tall = [
    { id: 'm', type: 'machine', x: 0, y: 0, w: 12, h: 12, view: 'basic', options: {} },
    camPanel('far', { url: `${OTHER}/snapshot.png`, refresh_s: 1 }, 12),
  ];
  const o = await open(tall, { height: 700 });
  await o.page.waitForTimeout(1500);
  a = await snapCount();
  await sleep(3000);
  b = await snapCount();
  check(b === a && (await state(o.page, 'far')) === 'paused', `scrolled off screen: ${b - a} requests in 3 s (${await state(o.page, 'far')})`);
  await o.page.locator('[data-id="far"]').scrollIntoViewIfNeeded();
  await o.page.waitForTimeout(2500);
  check((await snapCount()) > b, 'scrolled into view: fetching');
  await o.ctx.close();
}

await browser.close();
console.log(failed ? `camera-check: ${failed} check(s) failed` : 'camera-check: all checks passed');
process.exit(failed ? 1 : 0);
