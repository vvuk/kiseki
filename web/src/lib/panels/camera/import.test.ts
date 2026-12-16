// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// A layout file cannot decide how a camera is loaded: the plain-load
// choice lives in this browser (`choice.svelte.ts`), keyed by the exact
// address, and an `allow_cookie` in a document (an earlier build's, or a
// hostile file's) is never read.
import { beforeEach, expect, it } from 'vitest';
import { known } from '../registry';
import { LayoutStore, type Storage } from '../store.svelte';
import { cameraOptions, cameraUrl, loadRule } from './camera';
import { CHOICE_KEY, CHOICE_MAX, cameraChoice } from './choice.svelte';

function mem(): Storage {
  const data: Record<string, string> = {};
  return { getItem: (k) => data[k] ?? null, setItem: (k, v) => void (data[k] = v) };
}
const page = new URL('http://printer.local:8795/');
const ruleOf = (options: Record<string, unknown>) => {
  const o = cameraOptions(options);
  const r = cameraUrl(o.url, page.href);
  if (!r.ok) throw new Error(r.why);
  return loadRule(r.url, page, true, cameraChoice.allowed(r.url.href));
};
const hostile = (options: Record<string, unknown>) =>
  JSON.stringify({
    v: 2,
    tabs: [{ id: 'cam', name: 'Cam', icon: 'layout-grid', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels: [{ id: 'c', type: 'camera', x: 0, y: 0, w: 4, h: 4, view: 'basic', options }] }],
  });

beforeEach(() => {
  localStorage.clear();
  cameraChoice.reload();
});

it('an imported camera with allow_cookie: true is still asked for (own origin) or anonymous (other hosts)', () => {
  for (const [url, want] of [
    ['/webcam/?action=stream', 'ask'],
    ['http://printer.local:8080/?action=stream', 'anonymous'],
    ['http://evil.example/redir', 'anonymous'],
  ] as const) {
    const l = new LayoutStore(known, mem(), null);
    const r = l.previewImport(hostile({ url, allow_cookie: true, plain: true, choice: true }));
    expect('plan' in r).toBe(true);
    if (!('plan' in r)) return;
    expect(l.applyImport(r.plan).ok).toBe(true);
    const cam = l.shown.tabs.flatMap((t) => t.panels).find((p) => p.type === 'camera')!;
    expect(ruleOf(cam.options)).toBe(want);
  }
});

it('a pasted, restored or stored document cannot carry the choice either', () => {
  const store = mem();
  store.setItem('kiseki.layout', hostile({ url: '/webcam/', allow_cookie: true }));
  const l = new LayoutStore(known, store, null);
  const cam = l.shown.tabs.flatMap((t) => t.panels).find((p) => p.type === 'camera');
  expect(cam && ruleOf(cam.options)).toBe('ask');
  // Nor can a document's own key in this browser's storage.
  localStorage.setItem(CHOICE_KEY, '{"not":"a list"}');
  cameraChoice.reload();
  expect(cameraChoice.allowed('http://printer.local:8795/webcam/')).toBe(false);
});

it("the user's choice: this browser, this exact address", () => {
  cameraChoice.set('http://printer.local:8795/webcam/', true);
  expect(ruleOf({ url: '/webcam/' })).toBe('plain');
  // Another address (a copy edited, a duplicate pointed elsewhere): asked.
  expect(ruleOf({ url: '/webcam/?b' })).toBe('ask');
  expect(JSON.parse(localStorage.getItem(CHOICE_KEY)!)).toEqual(['http://printer.local:8795/webcam/']);
  cameraChoice.set('http://printer.local:8795/webcam/', false);
  expect(ruleOf({ url: '/webcam/' })).toBe('ask');
  for (let i = 0; i < CHOICE_MAX + 5; i++) cameraChoice.set(`http://c${i}/`, true);
  expect(JSON.parse(localStorage.getItem(CHOICE_KEY)!)).toHaveLength(CHOICE_MAX);
  expect(cameraChoice.allowed('http://c0/')).toBe(false);
});
