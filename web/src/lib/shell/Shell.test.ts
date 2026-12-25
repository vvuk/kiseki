// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The shell against a fake daemon: the state pill per summary, heater
// chips from the objects, the emergency stop (one request per click,
// enabled only with an open link), the banner, the tabs and theme
// settings.
import { afterEach, beforeEach, describe, expect, it, beforeAll } from 'vitest';
import { ALL_CHUNKS } from './chunk';
import { PANELS } from '../panels/registry';
import { loadPanel } from '../panels/types';

import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import fixture from '../api/fixture.json';
import { ApiClient } from '../api/client';
import { ALL, delta, jobObj, LIST, pick, serve } from '../api/objects-testkit';
import type { JobStatus, ObjectValue } from '../api/types';
import { FakeSocket } from '../calibration/testkit';
import { Auth, type Fetch } from '../auth.svelte';
import { hubFor } from '../monitor/hub.svelte';
import { THEME_KEY, Theme } from '../theme.svelte';
import { tabRoutes, type Route } from '../../routes';
import { defaultLayout } from '../panels/layout';
import { LayoutStore } from '../panels/store.svelte';
import { known, panelDef } from '../panels/registry';
import { App, SHELL_WANT } from './app.svelte';
import { Prefs, TABS_KEY } from './prefs.svelte';
import Shell from './Shell.svelte';

// The app's tabs (the shipped layout's), without their pages.
const routes: Route[] = tabRoutes(defaultLayout());
// jsdom has no ResizeObserver (the popovers' panels measure themselves).
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

const tick = () => new Promise((r) => setTimeout(r, 0));
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const mounted: { c: object; app: App }[] = [];
// The parts loaded on demand, loaded first (as in a browser that has
// them already): the tests read the page synchronously.
beforeAll(async () => {
  await Promise.all([...ALL_CHUNKS.map((c) => c()), ...PANELS.filter((d) => ['machine', 'files', 'macros', 'fans', 'events'].includes(d.type)).map((d) => loadPanel(d))]);
});

beforeEach(() => localStorage.clear());
afterEach(() => {
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.app.stop();
  }
  document.body.innerHTML = '';
  delete document.documentElement.dataset.theme;
});

const daemon = (summary: string) => ({ ...ALL.daemon, summary, queue_running: null }) as unknown as ObjectValue;

/** A shell on a fake socket; `open` false leaves the link connecting. */
async function shell(opts: { open?: boolean; objects?: Record<string, ObjectValue>; token?: boolean; layouts?: LayoutStore; console?: boolean } = {}) {
  const sockets: FakeSocket[] = [];
  const app = new App(
    (h) =>
      new ApiClient(h, 'ws://test/api/ws', () => {
        const s = new FakeSocket();
        sockets.push(s);
        return s;
      }),
    () => {},
  );
  // What `/api/auth` answers (a test changes it, then calls `auth.check`).
  const answer = { status: 200, body: { required: !!opts.token, ok: true, name: opts.token ? 'desk' : null } as unknown };
  const f: Fetch = async () => ({ ok: answer.status < 300, status: answer.status, json: async () => answer.body });
  const auth = new Auth(f);
  await auth.check();
  const theme = new Theme();
  const prefs = new Prefs();
  app.start();
  const s = sockets[0];
  if (opts.open !== false) {
    s.onopen?.();
    s.push(fixture.hello);
    await serve(s, opts.objects ?? { daemon: daemon('idle') });
  }
  const target = document.createElement('div');
  document.body.appendChild(target);
  // The page: a line of text, or a real Console panel (whose line `/`
  // focuses).
  const children = opts.console
    ? createRawSnippet(() => ({
        render: () => '<div data-testid="page"></div>',
        setup: (el: Element) => {
          const def = panelDef('console')!;
          const p = mount(def.component!, {
            target: el,
            props: {
              app,
              get objs() {
                return app.objs.narrow(def.want);
              },
              view: 'basic',
              options: { ...def.defaults },
              setOptions: () => {},
              size: { w: 6, h: 6, px: { w: 500, h: 600 } },
            },
          });
          return () => void unmount(p);
        },
      }))
    : createRawSnippet(() => ({ render: () => '<p data-testid="page">page</p>' }));
  const c = mount(Shell, { target, props: { app, theme, prefs, auth, routes, current: routes[1], children, layouts: opts.layouts ?? null } });
  mounted.push({ c, app });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const qa = (id: string) => [...target.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`)];
  return { app, s, sockets, theme, prefs, auth, answer, target, q, qa };
}

const printing = () => {
  const j = { ...(fixture.notifications.job.data as unknown as JobStatus), state: 'running', progress: 0.42, remaining_s: 5880 } as JobStatus;
  return {
    daemon: daemon('printing'),
    job: jobObj(j),
    'heaters.bed': { ...ALL['heaters.bed'], temp: 60, target: 60 } as unknown as ObjectValue,
  };
};
const faulted = () => ({
  daemon: daemon('faulted'),
  machine: { ...ALL.machine, reason: 'heater bed: no heating', release_in_s: 589 } as unknown as ObjectValue,
});

async function push(s: FakeSocket, changed: Record<string, ObjectValue>, more: { added?: string[] } = {}) {
  s.push(delta(changed, more));
  await tick();
  flushSync();
}

describe('Shell', () => {
  it('follows what the top bar and the banner show, and nothing more', async () => {
    const { s } = await shell();
    const sub = s.last('objects.subscribe').params as { select: Record<string, unknown> };
    expect(Object.keys(sub.select).sort()).toEqual(['config', 'daemon', 'devices.main', 'heaters.bed', 'job', 'machine', 'toolheads.t0']);
    expect(Object.keys(SHELL_WANT)).toContain('heaters.*');
  });

  it('puts the summary in the state pill, with the job while printing', async () => {
    const { s, q } = await shell();
    expect(q('state-label')!.textContent).toBe('Idle');
    expect(q('state-pill')!.dataset.tone).toBe('ok');
    const j = { ...(fixture.notifications.job.data as unknown as JobStatus), state: 'running', progress: 0.42, remaining_s: 5880 } as JobStatus;
    await push(s, { daemon: daemon('printing'), job: jobObj(j) });
    expect(q('state-label')!.textContent).toBe('Printing');
    expect(q('state-detail')!.textContent).toBe('42% · 1h 38m left');
    await push(s, { daemon: daemon('paused') });
    expect(q('state-label')!.textContent).toBe('Paused');
    expect(q('state-pill')!.dataset.tone).toBe('warn');
    await push(s, { daemon: daemon('faulted'), machine: { reason: 'heater bed: no heating' } as ObjectValue });
    expect(q('state-label')!.textContent).toBe('Faulted');
    expect(q('state-detail')!.textContent).toBe('heater bed: no heating');
    expect(q('banner-fault')!.textContent).toMatch(/heater bed: no heating/);
    await push(s, { daemon: daemon('no-device') });
    expect(q('state-label')!.textContent).toBe('No device');
    expect(q('banner-fault')).toBeNull();
  });

  // Stage 5 fix round: on a small screen the fault banner is compact: its
  // words cut to two lines, a tap shows the rest; Recover beside them.
  it('shows a compact fault banner on a small screen, expanded on a tap', async () => {
    const was = globalThis.matchMedia;
    globalThis.matchMedia = ((m: string) => ({ matches: /max-width: 899px/.test(m), media: m, addEventListener() {}, removeEventListener() {} })) as unknown as typeof matchMedia;
    try {
      const { s, q } = await shell();
      await push(s, { daemon: daemon('faulted'), machine: { reason: 'heater bed: no heating' } as ObjectValue });
      const b = q('banner-fault')!;
      expect(b.classList.contains('compact')).toBe(true);
      const more = q('banner-fault-more')!;
      expect(more.textContent).toMatch(/heater bed: no heating/);
      expect(more.getAttribute('aria-expanded')).toBe('false');
      more.click();
      flushSync();
      expect(more.getAttribute('aria-expanded')).toBe('true');
      expect(b.classList.contains('open')).toBe(true);
      expect(q('banner-recover')).not.toBeNull();
    } finally {
      globalThis.matchMedia = was;
    }
  });

  it('shows every heater with its temperature and target', async () => {
    const { s, qa, q } = await shell({
      objects: { daemon: daemon('idle'), 'heaters.bed': { ...ALL['heaters.bed'], temp: 59.84, target: 60 } as unknown as ObjectValue },
    });
    let chips = qa('heater-chip');
    expect(chips.map((c) => c.dataset.heater)).toEqual(['bed']);
    expect(chips[0].querySelector('[data-testid="heater-now"]')!.textContent).toBe('59.8');
    expect(chips[0].querySelector('[data-testid="heater-target"]')!.textContent).toBe('/ 60°');
    // A heater the config adds later joins the chips; a target of 0 is off.
    await push(s, { 'heaters.hotend': { ...ALL['heaters.bed'], temp: 210.04, target: 0 } as unknown as ObjectValue }, { added: ['heaters.hotend'] });
    chips = qa('heater-chip');
    expect(chips.map((c) => c.dataset.heater)).toEqual(['bed', 'hotend']);
    expect(chips[1].querySelector('[data-testid="heater-now"]')!.textContent).toBe('210.0');
    expect(chips[1].querySelector('[data-testid="heater-target"]')).toBeNull();
    // The fixture's one device has a failed link.
    expect(q('devices')!.getAttribute('aria-label')).toBe('0 of 1 devices up');
  });

  // Fix round of stage 3: the stop is enabled unless the page knows there
  // is no printer (a recording) or a login is needed; with the link down a
  // click sends nothing, says so, and is never sent later.
  it('keeps the stop enabled without an open link; a click then sends nothing and says so', async () => {
    const { s, q, sockets } = await shell({ open: false });
    const stop = q('estop') as HTMLButtonElement;
    expect(stop.disabled).toBe(false);
    expect(stop.title).toMatch(/not connected/);
    expect(q('state-label')!.textContent).toBe('Connecting');
    stop.click();
    await tick();
    flushSync();
    expect(q('banner-failure')!.textContent).toMatch(/Couldn't send emergency stop: printer NOT stopped\. Reason: not connected/);
    expect(q('banner-failure')!.getAttribute('role')).toBe('alert');
    s.onopen?.();
    flushSync();
    expect(stop.disabled).toBe(false);
    // The click made before the link opened is not sent now.
    await tick();
    expect(sockets[0].of('estop')).toHaveLength(0);
    s.close();
    flushSync();
    expect(stop.disabled).toBe(false);
    expect(q('banner-link')).not.toBeNull();
    expect(q('state-label')!.textContent).toBe('Disconnected');
    stop.click();
    await tick();
    expect(sockets.flatMap((x) => x.of('estop'))).toHaveLength(0);
  });

  // Stage 5 fix round: a tap that stops a fling gets pointerdown and
  // pointerup but no click; the stop acts on the touch pointerup, and the
  // click that may follow the same tap sends nothing more.
  it('sends one estop on a touch tap without a click, and one with the click after it', async () => {
    const { s, q } = await shell();
    const stop = q('estop') as HTMLButtonElement;
    stop.getBoundingClientRect = () => ({ left: 0, right: 80, top: 0, bottom: 44, x: 0, y: 0, width: 80, height: 44, toJSON: () => ({}) });
    const ptr = (type: string, id: number) => stop.dispatchEvent(Object.assign(new Event(type, { bubbles: true }), { pointerType: 'touch', pointerId: id, clientX: 40, clientY: 20 }));
    ptr('pointerdown', 1);
    ptr('pointerup', 1);
    await tick();
    expect(s.of('estop')).toHaveLength(1);
    ptr('pointerdown', 2);
    ptr('pointerup', 2);
    stop.dispatchEvent(Object.assign(new MouseEvent('click', { bubbles: true, detail: 1 }), { pointerType: 'touch' }));
    await tick();
    expect(s.of('estop')).toHaveLength(2);
  });

  it('sends exactly one estop per click, and shows a refusal', async () => {
    const { s, q } = await shell();
    const stop = q('estop') as HTMLButtonElement;
    stop.click();
    await tick();
    expect(s.of('estop')).toHaveLength(1);
    expect(s.last('estop').params).toEqual({});
    s.refuse('estop', 'io', 'device gone');
    await tick();
    flushSync();
    expect(q('banner-failure')!.textContent).toMatch(/Emergency stop refused: io: device gone\. The printer may NOT be stopped/);
    expect(q('banner-failure')!.getAttribute('role')).toBe('alert');
    // Nothing is re-sent; the next click is the next request.
    await tick();
    expect(s.of('estop')).toHaveLength(1);
    stop.click();
    await tick();
    flushSync();
    expect(s.of('estop')).toHaveLength(2);
    // A new request clears the old refusal.
    expect(q('banner-failure')).toBeNull();
    s.answer('estop', { output: [] });
    await tick();
    flushSync();
    expect(q('banner-failure')).toBeNull();
  });

  it('keeps the tabs where the setting puts them', async () => {
    const { prefs, q, qa } = await shell();
    expect(q('shell')!.dataset.tabs).toBe('left');
    expect(qa('tab').map((a) => a.textContent?.trim())).toEqual(['Dashboard', 'Monitor', 'Calibrate']);
    expect(qa('tab').map((a) => a.getAttribute('aria-current'))).toEqual([null, 'page', null]);
    expect(qa('tab')[2].getAttribute('href')).toBe('#/calibrate');
    prefs.setTabs('top');
    flushSync();
    expect(q('shell')!.dataset.tabs).toBe('top');
    expect(localStorage.getItem(TABS_KEY)).toBe('top');
    expect(new Prefs().tabs).toBe('top');
    prefs.setTabs('left');
    expect(localStorage.getItem(TABS_KEY)).toBeNull();
  });

  it('keeps the colour scheme the menu chose', async () => {
    const { theme } = await shell();
    expect(theme.choice).toBe('system');
    theme.set('dark');
    expect(document.documentElement.dataset.theme).toBe('dark');
    expect(localStorage.getItem(THEME_KEY)).toBe('dark');
    expect(new Theme().choice).toBe('dark');
    const v = theme.version;
    theme.set('system');
    expect(localStorage.getItem(THEME_KEY)).toBeNull();
    expect(document.documentElement.dataset.theme).toBe(theme.system);
    expect(theme.version).toBe(v + 1);
  });

  it('sets the scheme and the tabs from its menu', async () => {
    const { theme, prefs, q } = await shell();
    const open = async () => {
      const t = q('settings-menu')!;
      t.focus();
      t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      await tick();
      flushSync();
    };
    const item = (id: string) => document.body.querySelector<HTMLElement>(`[data-testid="${id}"]`);
    await open();
    expect(item('settings-content')).not.toBeNull();
    item('scheme-dark')!.click();
    flushSync();
    expect(theme.choice).toBe('dark');
    expect(document.documentElement.dataset.theme).toBe('dark');
    item('tabs-top')!.click();
    flushSync();
    expect(prefs.tabs).toBe('top');
    expect(q('shell')!.dataset.tabs).toBe('top');
  });

  it('offers log out only with a token in use', async () => {
    const a = await shell();
    expect(a.q('logout')).toBeNull();
    const b = await shell({ token: true });
    expect(b.q('logout')).not.toBeNull();
  });
  // Stage 3: `ks-printer replay` has no `/api/` (its `/api/auth` is a
  // 404). Fix round, finding 1: a 404 alone decides nothing (a proxy
  // whose daemon restarts answers the same); the page says it is a
  // recording only once the monitor feed says `replay`, and drops it when
  // the API answers.
  it('a 404 from /api/auth: the stop stays enabled; a recording only by the feed\'s word', async () => {
    const { app, s, sockets, q, auth, answer } = await shell({ open: false });
    answer.status = 404;
    answer.body = null;
    await auth.check();
    s.close();
    flushSync();
    const stop = q('estop') as HTMLButtonElement;
    expect(app.link).toBe('reconnecting');
    expect(stop.disabled).toBe(false);
    expect(q('banner-noprinter')).toBeNull();
    // A click while the link is down sends nothing and says so.
    stop.click();
    await tick();
    flushSync();
    expect(sockets.flatMap((x) => x.of('estop'))).toHaveLength(0);
    expect(q('banner-failure')!.textContent).toMatch(/not connected/);
    // The feed says replay: a recording; the stop is disabled.
    const hub = hubFor(app);
    hub.status = { type: 'monitor', mode: 'replay', status: 'playing', ended: false, session: 1, dropped: 0 };
    flushSync();
    expect(q('state-label')!.textContent).toBe('Recording');
    expect(q('banner-noprinter')!.textContent).toMatch(/A recording, played by ks-printer replay/);
    // Not in the sticky banners: it scrolls away (finding 15).
    expect(q('banners')!.contains(q('banner-noprinter'))).toBe(false);
    expect(q('banner-link')).toBeNull();
    expect(stop.disabled).toBe(true);
    expect(stop.title).toMatch(/recording: there is no printer to stop/);
    stop.click();
    await tick();
    expect(sockets.flatMap((x) => x.of('estop'))).toHaveLength(0);
    // The pill opens no Machine popover.
    q('state-pill')!.click();
    flushSync();
    expect(q('machine-pop')).toBeNull();
    // The API socket opens (a daemon after all): dropped at once.
    await sleep(600);
    const last = sockets.at(-1)!;
    last.onopen?.();
    flushSync();
    expect(stop.disabled).toBe(false);
    expect(q('banner-noprinter')).toBeNull();
    expect(q('state-label')!.textContent).not.toBe('Recording');
  });

  // Delta review finding 1: a proxy routing `/monitor/` to a recording
  // while `/api/` reaches the printer disabled the stop for good.
  it('a replay record over an open API link: no Recording, the stop enabled, one click one estop', async () => {
    const { s, q } = await shell();
    const hub = hubFor((mounted.at(-1) as { app: App }).app);
    hub.status = { type: 'monitor', mode: 'replay', status: 'playing', ended: false, session: 1, dropped: 0 };
    flushSync();
    const stop = q('estop') as HTMLButtonElement;
    expect(q('state-label')!.textContent).toBe('Idle');
    expect(q('banner-noprinter')).toBeNull();
    expect(stop.disabled).toBe(false);
    stop.click();
    await tick();
    expect(s.of('estop')).toHaveLength(1);
    // The link drops: still no Recording, the stop still enabled.
    s.close();
    flushSync();
    expect(q('state-label')!.textContent).toBe('Disconnected');
    expect(stop.disabled).toBe(false);
  });

  // Review finding 2: after a log out the top bar showed the last state as
  // current and the stop looked ready.
  it('shows no printer state and disables the stop after a log out', async () => {
    const { app, s, q, qa, auth, answer } = await shell({ objects: { ...printing(), ...faulted() }, token: true });
    expect(q('banner-fault')).not.toBeNull();
    expect(qa('heater-chip')).toHaveLength(1);
    // What App.svelte does when `/api/auth` says a login is needed.
    answer.body = { required: true, ok: false, name: null };
    await auth.check();
    app.followAuth(auth.needed);
    flushSync();
    expect(app.link).toBe('closed');
    const stop = q('estop') as HTMLButtonElement;
    expect(stop.disabled).toBe(true);
    expect(stop.title).toMatch(/Connect to use the emergency stop/);
    expect(q('state-label')!.textContent).toBe('Not logged in');
    expect(q('state-pill')!.dataset.tone).toBe('off');
    expect(qa('heater-chip')).toHaveLength(0);
    expect(q('devices')).toBeNull();
    expect(q('banner-fault')).toBeNull();
    expect(q('banner-link')).toBeNull();
    stop.click();
    await tick();
    expect(s.of('estop')).toHaveLength(0);
    // Logged in again: a new connection, nothing shown until its snapshot.
    answer.body = { required: true, ok: true, name: 'desk' };
    await auth.check();
    app.followAuth(auth.needed);
    flushSync();
    expect(q('state-label')!.textContent).toBe('Connecting');
  });

  it('stops reconnecting and says so when the token is removed', async () => {
    const { app, s, q, auth, answer } = await shell({ token: true });
    // The daemon closes the connection of a removed token...
    s.close();
    flushSync();
    expect(q('banner-link')).not.toBeNull();
    // ...and `/api/auth` then says a login is needed.
    answer.body = { required: true, ok: false, name: null };
    await auth.check();
    app.followAuth(auth.needed);
    flushSync();
    expect(app.link).toBe('closed');
    expect(q('banner-link')).toBeNull();
    expect(q('state-label')!.textContent).toBe('Not logged in');
    expect((q('estop') as HTMLButtonElement).disabled).toBe(true);
  });

  it('says Not connected once stopped without a login needed', async () => {
    const { app, q } = await shell({ objects: printing() });
    app.stop();
    flushSync();
    expect(q('state-label')!.textContent).toBe('Not connected');
    expect(q('state-detail')).toBeNull();
  });

  // Review finding 6: the shell's stop waited for `/api/auth`.
  it('connects while /api/auth gives no answer', async () => {
    const { app } = await shell({ open: false });
    app.stop();
    // A 5xx while the daemon restarts, or a proxy's own error page.
    const a = new Auth(async () => ({ ok: false, status: 503, json: async () => ({}) }));
    await a.check();
    expect(a.status).toBeNull();
    expect(a.problem).not.toBeNull();
    app.followAuth(a.needed);
    expect(app.link).toBe('connecting');
  });

  // Review finding 3: open but not live showed the previous connection.
  it('shows the state as updating after a reconnect until the snapshot, and unknown when refused', async () => {
    const { app, s, sockets, q, qa } = await shell({ objects: { ...printing(), ...faulted(), daemon: daemon('printing') } });
    expect(q('state-label')!.textContent).toBe('Printing');
    s.close();
    flushSync();
    await sleep(600);
    const s2 = sockets[1];
    s2.onopen?.();
    s2.push(fixture.hello);
    await tick();
    flushSync();
    expect(app.live).toBe(false);
    expect(q('state-label')!.textContent).toBe('Updating');
    expect(q('state-detail')).toBeNull();
    expect(q('state-pill')!.dataset.tone).toBe('off');
    expect(qa('heater-chip')).toHaveLength(0);
    expect(q('devices')).toBeNull();
    // The stop can send: enabled.
    expect((q('estop') as HTMLButtonElement).disabled).toBe(false);
    // The list answers, the subscribe is refused: state unknown, with why.
    s2.push({ id: s2.last('objects.list').id, result: LIST });
    await tick();
    s2.refuse('objects.subscribe', 'busy', 'too many subscribers');
    await tick();
    flushSync();
    expect(q('state-label')!.textContent).toBe('State unknown');
    expect(q('state-detail')!.textContent).toMatch(/too many subscribers/);
    expect(q('state-pill')!.dataset.tone).toBe('warn');
    expect(qa('heater-chip')).toHaveLength(0);
    // The retry works: the state is back.
    await sleep(600);
    await serve(s2, printing());
    flushSync();
    expect(q('state-label')!.textContent).toBe('Printing');
    expect(qa('heater-chip')).toHaveLength(1);
  });

  it('drops a fault banner across a reconnect to a restarted daemon until the snapshot', async () => {
    const { s, sockets, q } = await shell({ objects: faulted() });
    expect(q('banner-fault')).not.toBeNull();
    s.close();
    await sleep(600);
    const s2 = sockets[1];
    s2.onopen?.();
    s2.push({ ...fixture.hello, instance: 'another' });
    await tick();
    flushSync();
    expect(q('banner-fault')).toBeNull();
    expect(q('state-label')!.textContent).toBe('Updating');
    await serve(s2, { daemon: daemon('idle') });
    flushSync();
    expect(q('state-label')!.textContent).toBe('Idle');
    expect(q('banner-fault')).toBeNull();
  });

  it('drops the old failures once a restarted daemon is up, not on a plain reconnect', async () => {
    const { app, s, sockets, q } = await shell({ objects: { daemon: daemon('idle') } });
    app.refuse('gcode.run', 'of the old daemon');
    s.close();
    await sleep(600);
    sockets[1].onopen?.();
    sockets[1].push(fixture.hello);
    await serve(sockets[1], { daemon: daemon('idle') });
    flushSync();
    expect(q('banner-failure')).not.toBeNull();
    sockets[1].close();
    await sleep(600);
    sockets[2].onopen?.();
    sockets[2].push({ ...fixture.hello, instance: 'another' });
    await serve(sockets[2], { daemon: daemon('idle') });
    flushSync();
    expect(q('banner-failure')).toBeNull();
  });

  // Review finding 4: a stop lost with the connection is not "Refused".
  it('says a stop lost with the connection may have been sent, and never re-sends it', async () => {
    const { app, s, sockets, q } = await shell();
    (q('estop') as HTMLButtonElement).click();
    await tick();
    expect(s.of('estop')).toHaveLength(1);
    s.close();
    await tick();
    flushSync();
    const b = q('banner-failure')!;
    expect(b.querySelector('[data-kind]')!.getAttribute('data-kind')).toBe('unanswered');
    expect(b.textContent).toMatch(/Emergency stop: no answer/);
    expect(b.getAttribute('role')).toBe('alert');
    expect(b.textContent).toMatch(/may or may not have reached the daemon/);
    expect(b.textContent).not.toMatch(/Refused/);
    await sleep(600);
    const s2 = sockets[1];
    s2.onopen?.();
    s2.push(fixture.hello);
    await serve(s2, { daemon: daemon('faulted') });
    flushSync();
    expect(s2.of('estop')).toHaveLength(0);
    // Without a link the request is not sent at all.
    app.stop();
    await app.estop();
    flushSync();
    const f = q('banner-failure')!;
    expect(f.textContent).toMatch(/Couldn't send emergency stop: printer NOT stopped\. Reason: not connected to the daemon\./);
    expect(f.getAttribute('role')).toBe('alert');
    expect(f.classList.contains('fault')).toBe(true);
  });

  // Delta review finding 4: the line stays (also across a log out and
  // other failures) until dismissed or until a later stop is sent.
  it('keeps the "NOT stopped" line of the stop until dismissed or a later stop is sent', async () => {
    const { app, s, q, qa, sockets } = await shell({ open: false });
    const stop = q('estop') as HTMLButtonElement;
    stop.click();
    await tick();
    flushSync();
    expect(q('banner-failure')!.dataset.method).toBe('estop');
    // Other failures do not push it out.
    for (let i = 0; i < 10; i++) app.refuse(`m${i}`, 'x');
    flushSync();
    expect(qa('banner-failure').filter((b) => b.dataset.method === 'estop')).toHaveLength(1);
    // The link opens: still there.
    s.onopen?.();
    s.push(fixture.hello);
    await serve(s, { daemon: daemon('idle') });
    flushSync();
    expect(qa('banner-failure').filter((b) => b.dataset.method === 'estop')).toHaveLength(1);
    // A log out closes the session: still there.
    app.stop();
    flushSync();
    expect(qa('banner-failure').filter((b) => b.dataset.method === 'estop')).toHaveLength(1);
    // Dismissed: gone.
    qa('banner-failure').find((b) => b.dataset.method === 'estop')!.querySelector('button')!.click();
    flushSync();
    expect(qa('banner-failure').filter((b) => b.dataset.method === 'estop')).toHaveLength(0);
    // Again, then a stop that is sent replaces it.
    app.start();
    stop.click();
    await tick();
    flushSync();
    expect(qa('banner-failure').filter((b) => b.dataset.method === 'estop')).toHaveLength(1);
    await sleep(600);
    const s2 = sockets.at(-1)!;
    s2.onopen?.();
    flushSync();
    stop.click();
    await tick();
    flushSync();
    expect(s2.of('estop')).toHaveLength(1);
    expect(qa('banner-failure').filter((b) => b.dataset.method === 'estop')).toHaveLength(0);
  });

  // Review finding 7: the printer's name at phone width (the media query
  // itself is checked in a browser: scripts/estop-check.mjs screenshots).
  it("has one printer name for every width (over the state below 900 px)", async () => {
    const { q } = await shell();
    expect(q('printer-name')!.textContent).toBe(fixture.hello.printer);
    // One name for every width (below 900 px it sits over the state).
    expect(document.querySelectorAll('[data-testid="printer-name"]').length).toBe(1);
  });
});

// Stage 2 part B: the top bar's popovers (the state pill opens Machine,
// a heater chip opens that heater's Temperatures row with its target
// focused), the settings, and the fault banner's Recover. A popover is
// not modal: the emergency stop stays one click.
describe('the first-run hint', () => {
  it('shows once, in the page below the bar and the banners; dismissed, it stays away', async () => {
    const a = await shell({ objects: faulted() });
    const hint = a.q('first-run')!;
    expect(hint.textContent).toMatch(/Edit layout/);
    expect(hint.textContent).toMatch(/STOP/);
    // In the content, after the banners: never over the bar.
    expect(a.q('top-bar')!.contains(hint)).toBe(false);
    expect(hint.closest('.content')).not.toBeNull();
    expect(a.q('banners')!.compareDocumentPosition(hint) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    a.q('first-run-close')!.click();
    flushSync();
    expect(a.q('first-run')).toBeNull();
    expect(localStorage.getItem('kiseki.hint')).toBe('seen');
    expect(a.s.sent.filter((r) => !['objects.list', 'objects.subscribe', 'subscribe', 'state.get'].includes(r.method))).toEqual([]);
    const b = await shell();
    expect(b.q('first-run')).toBeNull();
  });
});

describe('top bar popovers and settings', () => {
  const acts = (s: FakeSocket) => s.sent.filter((r) => !/^(objects|state|subscribe|unsubscribe|macros|files|job\.objects|hello|auth)/.test(r.method));

  it('the state pill opens and closes the machine popover; the stop still works', async () => {
    const { q, s } = await shell({ objects: faulted() });
    const pill = q('state-pill')!;
    expect(pill.getAttribute('aria-expanded')).toBe('false');
    pill.click();
    await tick();
    flushSync();
    expect(pill.getAttribute('aria-expanded')).toBe('true');
    const pop = q('machine-pop')!;
    expect(pop.getAttribute('role')).toBe('dialog');
    expect(pop.getAttribute('aria-modal')).toBe('false');
    expect(pop.querySelector('[data-testid="machine-recover"]')).not.toBeNull();
    expect(pop.querySelector('[data-testid="machine-more"]')).toBeNull();
    // One click on the stop while it is open: one estop.
    q('estop')!.click();
    expect(s.sent.filter((r) => r.method === 'estop')).toHaveLength(1);
    // Escape closes and gives the focus back to the pill.
    pop.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await tick();
    flushSync();
    expect(q('machine-pop')).toBeNull();
    expect(document.activeElement).toBe(pill);
  });

  // Review finding 6: the popover has no frame; it says "values not
  // live" itself.
  it('a popover shows "values not live" while the state is not live', async () => {
    const { q, s } = await shell({ objects: faulted() });
    q('state-pill')!.click();
    await tick();
    flushSync();
    expect(q('machine-pop')).not.toBeNull();
    // Its wider subscription not answered yet: not live, said.
    expect(q('pop-stale')!.textContent).toBe('values not live');
    const sub = s.sent.filter((r) => r.method === 'objects.subscribe').at(-1)!;
    s.push({ id: sub.id, result: { seq: 20, generation: LIST.generation, objects: pick(ALL as Record<string, ObjectValue>, (sub.params as { select: Record<string, string[] | null> }).select) } });
    for (let i = 0; i < 4; i++) await tick();
    flushSync();
    expect(q('pop-stale')).toBeNull();
    s.close();
    await tick();
    flushSync();
    expect(q('machine-pop')).not.toBeNull();
    expect(q('pop-stale')!.textContent).toBe('values not live');
  });

  // Review finding 12: the second chip, so that focusing the first field
  // does not pass for focusing the chip's own.
  it("the second heater's chip focuses that heater's target field", async () => {
    // A daemon with two heaters: the list and the values have both.
    const hotend = { ...ALL['heaters.bed'], temp: 210.04, target: 0 } as unknown as ObjectValue;
    const all = ALL as Record<string, ObjectValue>;
    LIST.objects.push({ id: 'heaters.hotend', kind: 'heater' } as never);
    all['heaters.hotend'] = hotend;
    try {
      const { q, qa, s } = await shell();
      qa('heater-chip').find((c) => c.dataset.heater === 'hotend')!.click();
      await tick();
      const sub = s.sent.filter((r) => r.method === 'objects.subscribe').at(-1)!;
      s.push({ id: sub.id, result: { seq: 30, generation: LIST.generation, objects: pick(all, (sub.params as { select: Record<string, string[] | null> }).select) } });
      for (let i = 0; i < 4; i++) await tick();
      flushSync();
      const pop = q('heater-pop')!;
      expect(pop.querySelector('[data-testid="heater-bed-target"]')).not.toBeNull();
      expect(document.activeElement).toBe(pop.querySelector('[data-testid="heater-hotend-target"]'));
    } finally {
      LIST.objects.pop();
      delete all['heaters.hotend'];
    }
  });

  it('a heater chip opens the temperatures rows with its target field focused', async () => {
    const { q, qa, s } = await shell();
    const chip = qa('heater-chip').find((c) => c.dataset.heater === 'bed')!;
    chip.click();
    await tick();
    // The popover's panel widens the subscription: answer it.
    const sub = s.sent.filter((r) => r.method === 'objects.subscribe').at(-1)!;
    s.push({ id: sub.id, result: { seq: 20, generation: LIST.generation, objects: pick(ALL as Record<string, ObjectValue>, (sub.params as { select: Record<string, string[] | null> }).select) } });
    for (let i = 0; i < 4; i++) await tick();
    flushSync();
    const pop = q('heater-pop')!;
    expect(pop).not.toBeNull();
    const field = pop.querySelector<HTMLInputElement>('[data-testid="heater-bed-target"]')!;
    expect(document.activeElement).toBe(field);
    // The popover is the basic rows only: no chart.
    expect(pop.querySelector('canvas, [data-testid="temp-chart"]')).toBeNull();
    // A click outside closes it, sending nothing.
    q('page')!.dispatchEvent(new Event('pointerdown', { bubbles: true }));
    flushSync();
    expect(q('heater-pop')).toBeNull();
    expect(acts(s).filter((r) => r.method !== 'estop')).toEqual([]);
  });

  it('the fault banner recovers with one request', async () => {
    const { q, s } = await shell({ objects: faulted() });
    expect(q('banner-fault')!.textContent).toMatch(/Recover/);
    q('banner-recover')!.click();
    q('banner-recover')!.click();
    expect(s.sent.filter((r) => r.method === 'machine.recover')).toHaveLength(1);
  });

  it('the settings store each question, the slider lock and the tabs', async () => {
    const { q, prefs, target } = await shell();
    const t = q('settings-menu')!;
    t.focus();
    t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    await tick();
    flushSync();
    document.body.querySelector<HTMLElement>('[data-testid="open-settings"]')!.click();
    await tick();
    flushSync();
    const set = q('settings')!;
    expect(set).not.toBeNull();
    for (const k of ['cancel', 'delete', 'exclude', 'allOff', 'machine'] as const) {
      const box = target.querySelector<HTMLInputElement>(`[data-testid="confirm-${k}"]`)!;
      expect(box.checked).toBe(true);
      box.checked = false;
      box.dispatchEvent(new Event('change', { bubbles: true }));
      flushSync();
      expect(prefs.confirm(k)).toBe(false);
    }
    expect(localStorage.getItem('kiseki.confirm.alloff')).toBe('off');
    expect(new Prefs().confirm('delete')).toBe(false);
    expect(new Prefs().confirm('cancel')).toBe(false);
    q('lock-on')!.click();
    flushSync();
    expect(prefs.sliderLock).toBe('on');
    expect(q('lock-now')!.textContent).toBe('Sliders are locked here.');
    expect(new Prefs().sliderLock).toBe('on');
    q('set-tabs-top')!.click();
    flushSync();
    expect(q('shell')!.dataset.tabs).toBe('top');
    // Sticky: a click elsewhere leaves it open; its close button closes it.
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }));
    flushSync();
    expect(q('settings')).not.toBeNull();
    q('settings-close')!.click();
    flushSync();
    expect(q('settings')).toBeNull();
  });

  // Review notes 14 and 15: the typed lines can be cleared; another
  // tab's change of a setting is followed.
  it('the settings clear the console history and follow another tab', async () => {
    localStorage.setItem('kiseki.console.history', JSON.stringify(['G28', 'M104 S200']));
    const { q, prefs } = await shell();
    const t = q('settings-menu')!;
    t.focus();
    t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    await tick();
    flushSync();
    document.body.querySelector<HTMLElement>('[data-testid="open-settings"]')!.click();
    await tick();
    flushSync();
    expect(q('history-count')!.textContent).toBe('2 kept in this browser.');
    q('set-clear-history')!.click();
    flushSync();
    expect(localStorage.getItem('kiseki.console.history')).toBeNull();
    expect(q('history-count')!.textContent).toBe('None kept.');
    expect(prefs.confirm('delete')).toBe(true);
    localStorage.setItem('kiseki.confirm.delete', 'off');
    window.dispatchEvent(new StorageEvent('storage', { key: 'kiseki.confirm.delete' }));
    expect(prefs.confirm('delete')).toBe(false);
  });

  it('settings read damaged storage as the safe defaults', () => {
    localStorage.setItem('kiseki.confirm.cancel', 'nonsense');
    localStorage.setItem('kiseki.sliderlock', '{"x":1}');
    const p = new Prefs();
    expect(p.confirm('cancel')).toBe(true);
    expect(p.confirm('exclude')).toBe(true);
    expect(p.sliderLock).toBe('auto');
  });
});

describe('the New tab box', () => {
  it('opens and closes without an error (its props are read as it closes)', async () => {
    const layouts = new LayoutStore(known);
    const errors: unknown[] = [];
    const onErr = (e: ErrorEvent) => errors.push(e.error);
    window.addEventListener('error', onErr);
    const { q } = await shell({ layouts });
    q('tab-new')!.click();
    flushSync();
    expect(document.querySelector('[data-testid="tab-dialog"]')).toBeTruthy();
    expect(() => {
      document.querySelector<HTMLElement>('[data-testid="tab-dialog-close"]')!.click();
      flushSync();
    }).not.toThrow();
    await tick();
    window.removeEventListener('error', onErr);
    expect(document.querySelector('[data-testid="tab-dialog"]')).toBeNull();
    expect(layouts.dialog).toBeNull();
    expect(errors).toEqual([]);
  });
});

describe('keyboard shortcuts', () => {
  const key = (k: string, init: KeyboardEventInit = {}, target: EventTarget = document.body) => {
    const e = new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(e);
    flushSync();
    return e;
  };

  // A key as the browser handles it: down on the focused element; if
  // nothing took it, a character goes into a focused text field, Enter
  // submits a field's form, Enter or space clicks a focused button.
  const press = (k: string) => {
    const el = (document.activeElement as HTMLElement | null) ?? document.body;
    const e = new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true });
    el.dispatchEvent(e);
    flushSync();
    if (e.defaultPrevented) return;
    if (el instanceof HTMLInputElement && el.type !== 'checkbox' && el.type !== 'radio') {
      if (k.length === 1) {
        el.value += k;
        el.dispatchEvent(new Event('input', { bubbles: true }));
      } else if (k === 'Enter' && el.form) el.form.requestSubmit();
    } else if (el instanceof HTMLButtonElement && (k === 'Enter' || k === ' ')) el.click();
    flushSync();
  };
  const printable = Array.from({ length: 95 }, (_, i) => String.fromCharCode(32 + i));
  const requests = (s: FakeSocket, from: number) => s.sent.slice(from).map((r) => r.method).filter((m) => !['objects.list', 'objects.subscribe', 'subscribe', 'macros.list'].includes(m));

  // The property (stage 4 review finding 2): no shortcut sends a request;
  // `/` only moves the focus into the console line; text typed into it
  // after `/` and sent with Enter is a console command like any other.
  // Every key is pressed as the browser would (typed into whatever has
  // the focus), on a page with a real Console panel.
  it('no shortcut sends a request: after each, Esc, then every printable key and Enter, idle, printing or faulted', async () => {
    for (const objects of [{ daemon: daemon('idle') }, printing(), faulted()]) {
      const { s, q, theme } = await shell({ objects, console: true });
      const scheme = theme.scheme;
      expect(q('console-input')).not.toBeNull();
      const before = s.sent.length;
      // Each shortcut (`SHORTCUTS`), and a key that is none.
      for (const k of ['g', 'e', ',', '/', 'd', '?', 'x']) {
        (document.activeElement as HTMLElement | null)?.blur();
        press(k);
        press('Escape');
        // Every printable key but `/` (it moves the typing into the line:
        // its own case below), then Enter.
        for (const c of printable) if (c !== '/') press(c);
        press('Enter');
        press('Escape');
        await tick();
      }
      expect(requests(s, before), JSON.stringify(objects.daemon)).toEqual([]);
      expect(q('estop')).toBeTruthy();
      theme.set(scheme);
      location.hash = '';
      localStorage.clear();
      for (const m of mounted.splice(0)) {
        void unmount(m.c);
        m.app.stop();
      }
      document.body.innerHTML = '';
    }
  }, 60_000);

  it('`/` only moves the focus; Esc leaves the line; what is typed there and sent with Enter is a console line', async () => {
    const { s, q } = await shell({ console: true });
    const input = q('console-input') as HTMLInputElement;
    const before = s.sent.length;
    press('/');
    expect(document.activeElement).toBe(input);
    expect(input.value).toBe('');
    expect(requests(s, before)).toEqual([]);
    // `/`, Esc, then text and Enter: typed on the page, nothing sent.
    press('Escape');
    expect(document.activeElement).toBe(document.body);
    for (const c of 'g1 x50') press(c);
    press('Enter');
    expect(input.value).toBe('');
    expect(requests(s, before)).toEqual([]);
    // `/`, text, Enter: a console line like any other.
    location.hash = '';
    press('/');
    for (const c of 'M117 hi') press(c);
    press('Enter');
    expect(s.sent.slice(before).filter((r) => r.method === 'gcode.run').map((r) => r.params)).toEqual([{ line: 'M117 hi' }]);
    // A recalled line: the first Esc drops it, the second leaves.
    (document.activeElement as HTMLElement).blur();
    const n = s.sent.length;
    press('/');
    press('ArrowUp');
    expect(input.value).toBe('M117 hi');
    press('Escape');
    expect(input.value).toBe('');
    expect(document.activeElement).toBe(input);
    press('Escape');
    expect(document.activeElement).toBe(document.body);
    press('Enter');
    // Completion candidates too go on the first Esc (advanced view only:
    // none here), and nothing was sent.
    expect(requests(s, n)).toEqual([]);
  });

  it('? opens the Keyboard box with the shortcut list; Esc closes it', async () => {
    const { q } = await shell();
    expect(q('keys-help')).toBeNull();
    key('?');
    const box = document.querySelector<HTMLElement>('[data-testid="keys-help"]')!;
    expect(box).toBeTruthy();
    expect(box.querySelector('[data-testid="keys-safe"]')).toBeNull();
    expect(box.querySelector('[data-testid="keys-console"]')).toBeNull();
    expect(box.querySelector('[data-testid="keys-list"]')!.textContent).toContain('Go to tab');
    // While it is open, no other shortcut acts (the box is a dialog).
    key(',');
    expect(document.querySelector('[data-testid="settings"]')).toBeNull();
    key('Escape', {}, box);
    expect(document.querySelector('[data-testid="keys-help"]')).toBeNull();
  });

  it(', opens the settings and d switches the scheme; neither with the setting off', async () => {
    const { theme, prefs } = await shell();
    const first = theme.scheme;
    key('d');
    expect(theme.scheme).not.toBe(first);
    key(',');
    expect(document.querySelector('[data-testid="settings"]')).toBeTruthy();
    // The settings are a dialog: d does nothing while they are open.
    key('d');
    expect(theme.scheme).not.toBe(first);
    document.querySelector<HTMLElement>('[data-testid="settings-close"]')?.click();
    flushSync();
    prefs.setShortcuts(false);
    const now = theme.scheme;
    key('d');
    key('?');
    expect(theme.scheme).toBe(now);
    expect(document.querySelector('[data-testid="keys-help"]')).toBeNull();
    expect(localStorage.getItem('kiseki.shortcuts')).toBe('off');
  });

  it('g then a digit goes to that tab of the strip', async () => {
    await shell();
    location.hash = '';
    key('g');
    key('2');
    expect(location.hash).toBe(`#${routes[1].path}`);
    key('g');
    key('9');
    expect(location.hash).toBe(`#${routes[1].path}`);
    location.hash = '';
  });
});
