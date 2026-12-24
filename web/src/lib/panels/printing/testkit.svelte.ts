// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Test helper for the printing panels: one panel type mounted on the
// app's connection over a fake socket, its want attached as the frame
// does, the objects served from the fixture with `over` replacing whole
// objects; `view`, `options` and `size` are live props.
import { flushSync, mount, unmount } from 'svelte';
import { askGuard } from '../../control/AskLine.svelte';
import { serve, tick } from '../../api/objects-testkit';
import type { ObjectValue } from '../../api/types';
import { FakeSocket } from '../../calibration/testkit';
import { openApp } from '../../shell/app-testkit';
import { panelDef } from '../registry';
import { loadPanel } from '../types';

const mounted: (() => void)[] = [];

// What a question sends is tested without its guard time; the guard's
// own tests turn it on (`askGuard.ms = 500`).
askGuard.ms = 0;

/** Unmount everything `panel` mounted (afterEach). */
export function cleanup(): void {
  askGuard.ms = 0;
  for (const f of mounted.splice(0)) f();
  document.body.innerHTML = '';
}

export interface Rig {
  s: FakeSocket;
  app: ReturnType<typeof openApp>;
  props: { view: 'basic' | 'advanced'; options: Record<string, unknown>; size: { w: number; h: number; px: { w: number; h: number } } };
  target: HTMLElement;
  q<T extends HTMLElement = HTMLElement>(id: string): T | null;
  btn(text: string | RegExp): HTMLButtonElement | null;
  text(id: string): string;
  /** The requests of `method` sent so far. */
  sent(method: string): { id: number; method: string; params: unknown }[];
  /** Every request sent that is not part of the object subscription. */
  actions(): { method: string; params: unknown }[];
  click(el: Element | null): void;
  flush(): Promise<void>;
  /** Take the panel off the page; the app stays connected. */
  unmount(): void;
  /** Put it back (a tab switch and back). */
  remount(): void;
  options: Record<string, unknown>[];
}

/** Mount panel `type`. `serveIt` false: open, no snapshot (every object
 *  absent). */
export async function panel(type: string, over: Record<string, ObjectValue | null> = {}, view: 'basic' | 'advanced' = 'basic', serveIt = true, h = 6): Promise<Rig> {
  const def = panelDef(type)!;
  const s = new FakeSocket();
  const app = openApp(s);
  const detach = app.attach({}, def.want);
  if (serveIt) {
    const objs: Record<string, ObjectValue> = {};
    const drop: string[] = [];
    for (const [k, v] of Object.entries(over)) if (v === null) drop.push(k);
    else objs[k] = v;
    await serve(s, objs);
    if (drop.length) {
      app.store.onDelta({ seq: 99, generation: app.objs.generation ?? 0, changed: {}, added: [], removed: drop });
    }
  }
  const target = document.createElement('div');
  document.body.appendChild(target);
  const optionsSet: Record<string, unknown>[] = [];
  // The body of h rows of 88 px (12 px gaps, a 40 px header); 600 px
  // for the tall default.
  const props = $state({ view, options: { ...def.defaults }, size: { w: 6, h, px: { w: 500, h: h && h < 6 ? h * 100 - 52 : 600 } } });
  const C = await loadPanel(def);
  const put = () => mount(C, {
    target,
    props: {
      app,
      get objs() {
        return app.objs.narrow(def.want);
      },
      get view() {
        return props.view;
      },
      get options() {
        return props.options;
      },
      setOptions: (o: Record<string, unknown>) => {
        optionsSet.push(o);
        props.options = o;
      },
      get size() {
        return props.size;
      },
    },
  });
  let c: ReturnType<typeof put> | null = put();
  const off = () => {
    if (c) void unmount(c);
    c = null;
  };
  mounted.push(() => {
    off();
    detach();
    app.stop();
  });
  flushSync();
  const q = <T extends HTMLElement = HTMLElement>(id: string) => target.querySelector<T>(`[data-testid="${id}"]`);
  return {
    s,
    app,
    props,
    target,
    q,
    btn: (t) => [...target.querySelectorAll('button')].find((b) => (typeof t === 'string' ? b.textContent?.trim() === t : t.test(b.textContent ?? ''))) ?? null,
    text: (id) => q(id)?.textContent?.trim() ?? '',
    sent: (m) => s.sent.filter((r) => r.method === m),
    actions: () => s.sent.filter((r) => !['objects.list', 'objects.subscribe', 'subscribe', 'files.list', 'macros.list'].includes(r.method)).map(({ method, params }) => ({ method, params })),
    click(el) {
      if (!el) throw new Error('no such element');
      (el as HTMLElement).click();
      flushSync();
    },
    async flush() {
      await tick();
      flushSync();
    },
    unmount: off,
    remount() {
      c ??= put();
      flushSync();
    },
    options: optionsSet,
  };
}

/** Type into an input and fire `input`. */
export function type(el: HTMLInputElement | null, v: string): void {
  if (!el) throw new Error('no input');
  el.value = v;
  el.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}

/** A key on an element. */
export function key(el: Element | null, k: string): void {
  if (!el) throw new Error('no element');
  el.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
  flushSync();
}
