// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
// @vitest-environment jsdom

// The Camera panel in jsdom: its states, what it fetches and when, the
// settings form, and that it sends nothing to the printer.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, tick, unmount } from 'svelte';
import CameraPanel from './CameraPanel.svelte';
import { FakeSocket } from '../../calibration/testkit';
import { openApp } from '../../shell/app-testkit';
import { NO_OBJECTS } from '../../api/objects';
import { panelDef } from '../registry';
import { cameraChoice } from './choice.svelte';

const done: (() => void)[] = [];
afterEach(() => {
  for (const f of done.splice(0)) f();
  localStorage.clear();
  cameraChoice.reload();
  document.body.innerHTML = '';
  vi.useRealTimers();
});

// IntersectionObserver: off screen at will.
let seen: ((on: boolean) => void) | null = null;
globalThis.IntersectionObserver = class {
  cb: IntersectionObserverCallback;
  constructor(cb: IntersectionObserverCallback) {
    this.cb = cb;
    seen = (on) => this.cb([{ isIntersecting: on } as IntersectionObserverEntry], this as unknown as IntersectionObserver);
  }
  observe() {}
  disconnect() {}
  unobserve() {}
  takeRecords() {
    return [];
  }
} as unknown as typeof IntersectionObserver;

function cam(options: Record<string, unknown>) {
  const s = new FakeSocket();
  const app = openApp(s);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const props = $state({ options });
  const set: Record<string, unknown>[] = [];
  const c = mount(CameraPanel, {
    target,
    props: {
      app,
      objs: NO_OBJECTS,
      view: 'basic',
      get options() {
        return props.options;
      },
      setOptions: (o: Record<string, unknown>) => {
        set.push(o);
        props.options = o;
      },
      size: { w: 4, h: 4, px: { w: 400, h: 300 } },
    },
  });
  done.push(() => {
    void unmount(c);
    app.stop();
  });
  flushSync();
  const q = <T extends HTMLElement = HTMLElement>(id: string) => target.querySelector<T>(`[data-testid="${id}"]`);
  return { s, q, set, props, target };
}

describe('Camera panel', () => {
  it('is registered in Machine, loaded on demand, without objects', () => {
    const d = panelDef('camera')!;
    expect(d.group).toBe('machine');
    expect(d.load).toBeTypeOf('function');
    expect(d.want).toEqual({});
  });

  it('not set: says how, and the form saves a parsed address', async () => {
    const c = cam({});
    expect(c.q('camera')!.dataset.state).toBe('not set');
    expect(c.q('camera-unset')).not.toBeNull();
    c.q('camera-setup')!.click();
    flushSync();
    const url = c.q<HTMLInputElement>('camera-url')!;
    url.value = 'javascript:alert(1)';
    url.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(c.q('camera-form-why')!.textContent).toMatch(/Only http: and https:/);
    expect(c.q<HTMLButtonElement>('camera-save')!.disabled).toBe(true);
    url.value = 'http://u:p@10.0.0.5:8080/?action=stream';
    url.dispatchEvent(new Event('input', { bubbles: true }));
    const refresh = c.q<HTMLInputElement>('camera-refresh')!;
    refresh.value = '1,5';
    refresh.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(c.q('camera-form-why')!.textContent).toMatch(/point for decimals/);
    refresh.value = '5';
    refresh.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(c.target.textContent).toMatch(/this address has one/);
    c.q('camera-save')!.click();
    flushSync();
    await tick();
    expect(c.set.at(-1)).toMatchObject({
      url: 'http://u:p@10.0.0.5:8080/?action=stream',
      refresh_s: 5,
      kind: 'auto',
    });
  });

  it('a stream: one <img> without cookies or referrer, loading then live; nothing goes to the printer', async () => {
    const c = cam({ url: 'http://10.0.0.5:8080/?action=stream' });
    await tick();
    flushSync();
    const img = c.q<HTMLImageElement>('camera-img')!;
    expect(img.getAttribute('src')).toBe('http://10.0.0.5:8080/?action=stream');
    // Another host: still without cookies (it might redirect to the
    // printer's host), which needs CORS.
    expect(img.getAttribute('crossorigin')).toBe('anonymous');
    expect(img.getAttribute('referrerpolicy')).toBe('no-referrer');
    expect(c.q('camera-loading')).not.toBeNull();
    img.dispatchEvent(new Event('load'));
    flushSync();
    expect(c.q('camera-stream')!.textContent).toMatch(/Stream since/);
    expect(c.s.sent.filter((r) => !['objects.list', 'objects.subscribe', 'subscribe'].includes(r.method))).toEqual([]);
  });

  it('failed: the address and Retry (which loads again)', async () => {
    const c = cam({ url: 'http://10.0.0.5:8080/?action=stream' });
    await tick();
    flushSync();
    c.q('camera-img')!.dispatchEvent(new Event('error'));
    flushSync();
    expect(c.q('camera-failed')!.textContent).toMatch(/10\.0\.0\.5:8080/);
    c.q('camera-retry')!.click();
    flushSync();
    await tick();
    flushSync();
    expect(c.q('camera-failed')).toBeNull();
    expect(c.q('camera-loading')).not.toBeNull();
  });

  it('snapshots: refreshed after each load; stalled with the last frame time; paused off screen and when hidden', async () => {
    vi.useFakeTimers();
    const c = cam({ url: 'http://cam/snap.jpg', refresh_s: 2, stall_s: 5 });
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    const src = () => c.q<HTMLImageElement>('camera-img')?.getAttribute('src');
    const next = () => c.q<HTMLImageElement>('camera-next');
    const first = next()!.getAttribute('src');
    expect(first).toMatch(/snap\.jpg\?_ks=\d+$/);
    expect(c.q('camera-img')).toBeNull();
    next()!.dispatchEvent(new Event('load'));
    flushSync();
    expect(src()).toBe(first);
    expect(c.q('camera-time')).not.toBeNull();
    await vi.advanceTimersByTimeAsync(2000);
    flushSync();
    // The next one is fetched beside the shown one, not over it.
    expect(src()).toBe(first);
    expect(next()!.getAttribute('src')).not.toBe(first);
    // No new frame arrives (the fetch hangs): after 5 s it counts as a
    // failed try; stalled, the last picture's time shown.
    await vi.advanceTimersByTimeAsync(6000);
    flushSync();
    expect(c.q('camera-stalled')!.textContent).toMatch(/1 try failed; last picture .* ago/);
    expect(c.q('camera')!.dataset.state).toBe('stalled');
    // Off screen: no <img>, nothing fetched.
    seen!(false);
    flushSync();
    expect(c.q('camera-img')).toBeNull();
    expect(c.q('camera-paused')).not.toBeNull();
    seen!(true);
    flushSync();
    expect(next()).not.toBeNull();
    // The page hidden: the same.
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      value: 'hidden',
    });
    document.dispatchEvent(new Event('visibilitychange'));
    flushSync();
    expect(c.q('camera-img')).toBeNull();
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      value: 'visible',
    });
    document.dispatchEvent(new Event('visibilitychange'));
    flushSync();
    expect(next()).not.toBeNull();
  });

  // Fix round: a snapshot that fails after it worked keeps the last
  // picture, says so with its time, tries again with a backoff and
  // recovers by itself.
  it('snapshots: a failure after a success keeps the picture and retries with a backoff until the camera is back', async () => {
    vi.useFakeTimers();
    const c = cam({ url: 'http://cam/snap.jpg', refresh_s: 1, stall_s: 30 });
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    const next = () => c.q<HTMLImageElement>('camera-next');
    next()!.dispatchEvent(new Event('load'));
    flushSync();
    const good = c.q('camera-img')!.getAttribute('src');
    const tries: number[] = [];
    let t0 = Date.now();
    // Four failures in a row: 1 s, then 2, 4, 8 s apart.
    for (let i = 0; i < 4; i++) {
      for (let k = 0; k < 400 && !next(); k++) await vi.advanceTimersByTimeAsync(50);
      tries.push(Math.round((Date.now() - t0) / 1000));
      t0 = Date.now();
      next()!.dispatchEvent(new Event('error'));
      flushSync();
      expect(c.q('camera-img')!.getAttribute('src')).toBe(good);
      expect(c.q('camera-failed')).toBeNull();
      expect(c.q('camera')!.dataset.state).toBe('stalled');
      expect(c.q('camera-stalled')!.textContent).toMatch(new RegExp(`${i + 1} tr(y|ies) failed; last picture`));
    }
    expect(tries).toEqual([1, 2, 4, 8]);
    // Hidden: nothing is fetched however long.
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      value: 'hidden',
    });
    document.dispatchEvent(new Event('visibilitychange'));
    flushSync();
    await vi.advanceTimersByTimeAsync(120_000);
    flushSync();
    expect(next()).toBeNull();
    Object.defineProperty(document, 'visibilityState', {
      configurable: true,
      value: 'visible',
    });
    document.dispatchEvent(new Event('visibilitychange'));
    flushSync();
    // Back: the camera answers again; live, the normal refresh.
    for (let k = 0; k < 800 && !next(); k++) await vi.advanceTimersByTimeAsync(50);
    next()!.dispatchEvent(new Event('load'));
    flushSync();
    expect(c.q('camera')!.dataset.state).toBe('live');
    expect(c.q('camera-img')!.getAttribute('src')).not.toBe(good);
    await vi.advanceTimersByTimeAsync(1000);
    flushSync();
    expect(next()).not.toBeNull();
  });

  it('snapshots: the backoff is capped', async () => {
    vi.useFakeTimers();
    const c = cam({ url: 'http://cam/snap.jpg', refresh_s: 10, stall_s: 120 });
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    const next = () => c.q<HTMLImageElement>('camera-next');
    next()!.dispatchEvent(new Event('load'));
    flushSync();
    let t0 = Date.now();
    const gaps: number[] = [];
    for (let i = 0; i < 4; i++) {
      for (let k = 0; k < 2000 && !next(); k++) await vi.advanceTimersByTimeAsync(50);
      gaps.push(Math.round((Date.now() - t0) / 1000));
      t0 = Date.now();
      next()!.dispatchEvent(new Event('error'));
      flushSync();
    }
    expect(gaps).toEqual([10, 20, 30, 30]);
  });

  it('snapshots: a fetch that hangs after a success counts as failed after stall_s', async () => {
    vi.useFakeTimers();
    const c = cam({ url: 'http://cam/snap.jpg', refresh_s: 1, stall_s: 3 });
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    c.q('camera-next')!.dispatchEvent(new Event('load'));
    flushSync();
    await vi.advanceTimersByTimeAsync(1000);
    flushSync();
    expect(c.q('camera-next')).not.toBeNull();
    await vi.advanceTimersByTimeAsync(4500);
    flushSync();
    expect(c.q('camera-stalled')!.textContent).toMatch(/1 try failed/);
    expect(c.q('camera-img')).not.toBeNull();
  });

  it('a first picture that never comes: failed after stall_s', async () => {
    vi.useFakeTimers();
    const c = cam({ url: 'http://10.0.0.5:8080/?action=stream', stall_s: 4 });
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    expect(c.q('camera-loading')).not.toBeNull();
    await vi.advanceTimersByTimeAsync(3000);
    flushSync();
    expect(c.q('camera-failed')).toBeNull();
    await vi.advanceTimersByTimeAsync(2500);
    flushSync();
    expect(c.q('camera-failed')).not.toBeNull();
  });

  it('a video file plays in <video> without cookies', async () => {
    const c = cam({ url: 'http://cam/clip.mp4' });
    await tick();
    flushSync();
    const v = c.q<HTMLVideoElement>('camera-video')!;
    expect(v.getAttribute('crossorigin')).toBe('anonymous');
    expect(v.muted).toBe(true);
  });

  it("the printer's host on another port: without the cookie (CORS); a failure says why and offers the choice", async () => {
    const f = vi.fn<typeof fetch>().mockResolvedValue(new Response(null));
    vi.stubGlobal('fetch', f);
    done.push(() => vi.unstubAllGlobals());
    const c = cam({ url: `http://${location.hostname}:8080/?action=stream` });
    await tick();
    flushSync();
    expect(c.q('camera-img')!.getAttribute('crossorigin')).toBe('anonymous');
    c.q('camera-img')!.dispatchEvent(new Event('error'));
    flushSync();
    await vi.waitFor(() => expect(c.q('camera-why')!.textContent).toMatch(/no CORS header/));
    expect(f.mock.calls[0][1]).toMatchObject({
      credentials: 'omit',
      mode: 'no-cors',
    });
    const allow = c.q<HTMLInputElement>('camera-allow')!;
    expect(allow.checked).toBe(false);
    expect(allow.parentElement!.textContent).toMatch(/login cookie goes with it to the printer's own host/);
    allow.checked = true;
    allow.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();
    await tick();
    flushSync();
    // The choice is this browser's, not the layout's.
    expect(c.set).toEqual([]);
    expect(cameraChoice.allowed(`http://${location.hostname}:8080/?action=stream`)).toBe(true);
    expect(c.q('camera-img')!.hasAttribute('crossorigin')).toBe(false);
  });

  it('another host without CORS: why, and the plain load only as the choice (it may redirect)', async () => {
    vi.stubGlobal('fetch', vi.fn<typeof fetch>().mockResolvedValue(new Response(null)));
    done.push(() => vi.unstubAllGlobals());
    const c = cam({ url: 'http://10.0.0.5:8080/?action=stream' });
    await tick();
    flushSync();
    c.q('camera-img')!.dispatchEvent(new Event('error'));
    flushSync();
    await vi.waitFor(() => expect(c.q('camera-why')!.textContent).toMatch(/redirects to the printer's own host/));
    expect(c.q('camera-allow')!.parentElement!.textContent).toMatch(/if this camera redirects/);
  });

  it('a layout that says allow_cookie is not obeyed: the own origin is still asked for', async () => {
    const c = cam({ url: '/webcam/?action=stream', allow_cookie: true });
    await tick();
    flushSync();
    expect(c.q('camera-img')).toBeNull();
    expect(c.q('camera-ask')).not.toBeNull();
  });

  it("the printer's host not answering: says so, no choice", async () => {
    vi.stubGlobal('fetch', vi.fn<typeof fetch>().mockRejectedValue(new TypeError('net')));
    done.push(() => vi.unstubAllGlobals());
    const c = cam({ url: `http://${location.hostname}:8080/?action=stream` });
    await tick();
    flushSync();
    c.q('camera-img')!.dispatchEvent(new Event('error'));
    flushSync();
    await vi.waitFor(() => expect(c.q('camera-why')!.textContent).toMatch(/does not answer/));
    expect(c.q('camera-allow')).toBeNull();
  });

  it("the page's own origin: nothing loaded until the user allows the cookie", async () => {
    const c = cam({ url: '/webcam/?action=stream' });
    await tick();
    flushSync();
    expect(c.q('camera-img')).toBeNull();
    expect(c.q('camera')!.dataset.state).toBe('not loaded');
    expect(c.q('camera-ask')!.textContent).toMatch(/login cookie/);
    const allow = c.q<HTMLInputElement>('camera-allow')!;
    allow.checked = true;
    allow.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();
    await tick();
    flushSync();
    expect(c.q('camera-img')!.hasAttribute('crossorigin')).toBe(false);
  });

  it('no login asked by the daemon: no cookie to keep, the printer host loads plainly', async () => {
    const { auth } = await import('../../auth.svelte');
    const was = auth.status;
    auth.status = { required: false, ok: true, name: null };
    done.push(() => (auth.status = was));
    const c = cam({ url: '/webcam/?action=stream' });
    await tick();
    flushSync();
    expect(c.q('camera-img')!.hasAttribute('crossorigin')).toBe(false);
  });

  it('settings offer the plain-load choice for any address, saved in this browser only', () => {
    const c = cam({ url: 'http://10.0.0.5/s', allow_cookie: true });
    c.q('camera-settings')!.click();
    flushSync();
    expect(c.q('camera-cookie')!.parentElement!.textContent).toMatch(/if this camera redirects/);
    const url = c.q<HTMLInputElement>('camera-url')!;
    url.value = `http://${location.hostname}:8080/s`;
    url.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    const box = c.q<HTMLInputElement>('camera-cookie')!;
    expect(box.checked).toBe(false);
    expect(box.parentElement!.textContent).toMatch(/login cookie goes with it/);
    box.checked = true;
    box.dispatchEvent(new Event('change', { bubbles: true }));
    c.q('camera-save')!.click();
    flushSync();
    expect(c.set.at(-1)).not.toHaveProperty('allow_cookie');
    expect(cameraChoice.allowed(`http://${location.hostname}:8080/s`)).toBe(true);
  });

  it('a snapshot on another host: both the shown <img> and the next one load without cookies', async () => {
    vi.useFakeTimers();
    const c = cam({ url: 'http://cam/snap.jpg', refresh_s: 2, stall_s: 5 });
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    expect(c.q('camera-next')!.getAttribute('crossorigin')).toBe('anonymous');
    expect(c.q('camera-next')!.getAttribute('referrerpolicy')).toBe('no-referrer');
    c.q('camera-next')!.dispatchEvent(new Event('load'));
    flushSync();
    await vi.advanceTimersByTimeAsync(2000);
    flushSync();
    expect(c.q('camera-img')!.getAttribute('crossorigin')).toBe('anonymous');
    expect(c.q('camera-next')!.getAttribute('crossorigin')).toBe('anonymous');
  });

  it('the plain-load tick does not carry over to a changed address', () => {
    cameraChoice.set('http://cam.lan/', true);
    const c = cam({ url: 'http://cam.lan/' });
    c.q('camera-settings')!.click();
    flushSync();
    expect(c.q<HTMLInputElement>('camera-cookie')!.checked).toBe(true);
    const url = c.q<HTMLInputElement>('camera-url')!;
    for (const to of ['/webcam/?action=stream', `http://${location.hostname}:8080/s`]) {
      url.value = to;
      url.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
      // A new address: the box is cleared, its words for that address.
      expect(c.q<HTMLInputElement>('camera-cookie')!.checked).toBe(false);
    }
    c.q('camera-save')!.click();
    flushSync();
    expect(c.set.at(-1)).toMatchObject({
      url: `http://${location.hostname}:8080/s`,
    });
    expect(cameraChoice.allowed(new URL(`http://${location.hostname}:8080/s`).href)).toBe(false);
    expect(cameraChoice.allowed(new URL('/webcam/?action=stream', location.href).href)).toBe(false);
  });

  it('the tick is for the address it was ticked at: ticked, then the address changed, Save allows nothing new', () => {
    const c = cam({ url: 'http://10.0.0.5/s' });
    c.q('camera-settings')!.click();
    flushSync();
    const box = () => c.q<HTMLInputElement>('camera-cookie')!;
    box().checked = true;
    box().dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();
    const url = c.q<HTMLInputElement>('camera-url')!;
    url.value = 'http://10.0.0.6/s';
    url.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(box().checked).toBe(false);
    c.q('camera-save')!.click();
    flushSync();
    expect(cameraChoice.allowed('http://10.0.0.6/s')).toBe(false);
    expect(cameraChoice.allowed('http://10.0.0.5/s')).toBe(false);
  });

  it("back at the address it was given for, the box shows that address's choice again", () => {
    cameraChoice.set('http://cam.lan/', true);
    const c = cam({ url: 'http://cam.lan/' });
    c.q('camera-settings')!.click();
    flushSync();
    const url = c.q<HTMLInputElement>('camera-url')!;
    url.value = 'http://other.lan/';
    url.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(c.q<HTMLInputElement>('camera-cookie')!.checked).toBe(false);
    url.value = 'http://cam.lan/';
    url.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(c.q<HTMLInputElement>('camera-cookie')!.checked).toBe(true);
    c.q('camera-save')!.click();
    flushSync();
    expect(cameraChoice.allowed('http://cam.lan/')).toBe(true);
  });

  it('a broken stored address says why and shows no picture', () => {
    const c = cam({ url: 'data:image/png;base64,AAAA' });
    expect(c.q('camera-img')).toBeNull();
    expect(c.q('camera-url-why')!.textContent).toMatch(/Only http: and https:/);
  });
});
