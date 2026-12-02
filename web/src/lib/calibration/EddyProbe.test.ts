// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The page's markup: which buttons exist and which are disabled, by step.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import EddyProbe from './EddyProbe.svelte';
import type { EddyCalView } from './eddy.svelte';
import { confirmedStore, doc, fixture, reread, rig, session, tick } from './testkit';

const mounted: { c: object; view: EddyCalView }[] = [];
function page(r: ReturnType<typeof rig>) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(EddyProbe, { target, props: { view: r.view, autostart: false } });
  mounted.push({ c, view: r.view });
  const q = (id: string) => target.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`);
  const btn = (text: string) => [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === text) ?? null;
  const texts = () => [...target.querySelectorAll('button')].map((b) => b.textContent?.trim() ?? '');
  return { target, q, btn, texts, ...r };
}
afterEach(() => {
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.view.stop();
  }
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
});
const down = (texts: string[]) => texts.filter((t) => t.startsWith('Down '));

describe('eddy page markup', () => {
  it('a fresh page with no jog offers only Up 1 mm', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(0), closed: null }));
    flushSync();
    expect(p.texts().filter((t) => /^(Up|Down) /.test(t))).toEqual(['Up 1 mm']);
    expect(p.q('abort')).not.toBeNull();
  });

  it('a page without the confirmation (fresh, reloaded or second) asks and offers no Down button', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(3), closed: null }));
    flushSync();
    expect(p.target.textContent).toContain('Did Z go up on the Up jog?');
    expect(down(p.texts())).toEqual([]);
    expect(p.q('yes')).not.toBeNull();
    expect(p.q('no')).not.toBeNull();
    expect(p.q('jog-up-again')).not.toBeNull();
    expect(p.q('abort')).not.toBeNull();
    // Yes unlocks, in this page only.
    p.q('yes')!.click();
    flushSync();
    expect(down(p.texts()).length).toBe(5);
    const other = page(rig());
    await reread(other.s, doc({ session: session(3), closed: null }));
    flushSync();
    expect(down(other.texts())).toEqual([]);
  });

  it('after a lost reply on the up jog the question is asked, not the Down buttons', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(0), closed: null }));
    flushSync();
    p.q('jog-up-first')!.click();
    p.s.close(); // the answer never comes
    await tick();
    flushSync();
    p.s.push({ topic: 'state', data: doc({ session: session(1), closed: null }) });
    flushSync();
    expect(p.target.textContent).toContain('Did Z go up on the Up jog?');
    expect(down(p.texts())).toEqual([]);
  });

  it('the jog groups: Up 0.1, 1, 5; coarse Down apart from fine Down; all disabled between click and reply', async () => {
    const p = page(rig(confirmedStore()));
    await reread(p.s, doc({ session: session(2), closed: null }));
    flushSync();
    const names = (id: string) => [...p.target.querySelectorAll(`[data-testid="${id}"] button`)].map((b) => b.textContent?.trim());
    expect(names('jogs-up')).toEqual(['Up 0.1 mm', 'Up 1 mm', 'Up 5 mm']);
    expect(names('jogs-coarse')).toEqual(['Down 1 mm', 'Down 2 mm', 'Down 5 mm']);
    expect(names('jogs-fine')).toEqual(['Down 0.1 mm', 'Down 0.02 mm']);
    const jogs = () => [...p.target.querySelectorAll<HTMLButtonElement>('[data-testid="jogs"] button')];
    expect(jogs().every((b) => !b.disabled)).toBe(true);
    p.btn('Down 0.1 mm')!.click();
    flushSync();
    expect(p.s.of('eddy.jog').length).toBe(1);
    expect(jogs().every((b) => b.disabled)).toBe(true);
    // Abort stays pressable while the jog reply is outstanding.
    expect(p.q('abort')!.disabled).toBe(false);
    p.s.answer('eddy.jog', fixture.results['eddy.jog']);
    await tick();
    p.s.answer('state.get', doc({ session: session(3), closed: null }));
    await tick();
    flushSync();
    expect(jogs().every((b) => !b.disabled)).toBe(true);
  });

  it('Abort is on the direction, confirm, wrong and lower steps', async () => {
    const p = page(rig(confirmedStore()));
    await reread(p.s, doc({ session: session(0), closed: null }));
    for (const [jogs, confirmedStep] of [[0, 'direction'], [2, 'lower']] as const) {
      p.s.push({ topic: 'state', data: doc({ session: session(jogs), closed: null }) });
      flushSync();
      expect(p.view.step, confirmedStep).toBe(confirmedStep);
      expect(p.q('abort'), confirmedStep).not.toBeNull();
    }
    const c = page(rig());
    await reread(c.s, doc({ session: session(2), closed: null }));
    flushSync();
    expect(c.view.step).toBe('confirm');
    expect(c.q('abort')).not.toBeNull();
    void c.view.wentDown();
    flushSync();
    expect(c.view.step).toBe('wrong');
    expect(c.q('abort')).not.toBeNull();
  });

  it('"No" sends eddy.abort and nothing else, then the page says what to fix', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(1), closed: null }));
    flushSync();
    p.q('no')!.click();
    flushSync();
    expect(p.s.sent.map((r) => r.method).filter((m) => m !== 'state.get' && m !== 'subscribe')).toEqual(['eddy.abort']);
    expect(p.target.textContent).toContain('invert-direction');
    expect(down(p.texts())).toEqual([]);
    p.s.answer('eddy.abort', {});
    await tick();
    p.s.answer('state.get', doc({ session: null, closed: 'eddy.abort by client 1', last_result: null }));
    await tick();
    flushSync();
    expect(p.view.step).toBe('check');
    expect(p.q('wrong-note')!.textContent).toContain('reload the config');
    expect(p.s.of('estop').length).toBe(0);
  });

  it('"No" is pressable while a jog reply is outstanding; a failed abort keeps Down locked and Abort on offer', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(1), closed: null }));
    flushSync();
    p.q('jog-up-again')!.click();
    flushSync();
    expect(p.q('yes')!.disabled).toBe(true);
    expect(p.q('no')!.disabled).toBe(false);
    p.q('no')!.click();
    flushSync();
    p.s.refuse('eddy.abort', 'io', 'link');
    await tick();
    p.s.answer('state.get', doc({ session: session(1), closed: null }));
    await tick();
    flushSync();
    expect(p.target.textContent).toContain('eddy.abort');
    expect(down(p.texts())).toEqual([]);
    expect(p.q('abort')!.disabled).toBe(false);
    expect(p.q('estop')!.disabled).toBe(false);
  });

  it('Reset jog budget asks first and sends nothing on cancel', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(2), closed: null }));
    flushSync();
    const ask = vi.fn(() => false);
    vi.stubGlobal('confirm', ask);
    p.btn('Reset jog budget…')!.click();
    expect(ask).toHaveBeenCalledOnce();
    expect(p.s.of('eddy.reset-jog').length).toBe(0);
    ask.mockReturnValue(true);
    p.btn('Reset jog budget…')!.click();
    expect(p.s.of('eddy.reset-jog').length).toBe(1);
  });

  it('the result says when it was produced, or that the page cannot know', async () => {
    const r = { ok: true, message: 'ok', calibration: doc(null).eddy?.calibrated ?? null };
    const p = page(rig());
    await reread(p.s, doc({ session: session(5, 'sweeping'), last_result: null }, { t_s: 100 }));
    p.s.push({ topic: 'state', data: doc({ session: null, last_result: r }, { t_s: 130 }) });
    p.s.push({ topic: 'state', data: doc({ session: null, last_result: r }, { t_s: 190 }) });
    flushSync();
    expect(p.target.querySelector('[data-testid="result-age"]')!.textContent).toContain('Produced 1:00 ago');
    const f = page(rig());
    await reread(f.s, doc({ session: null, last_result: r }, { t_s: 500 }));
    flushSync();
    expect(f.target.querySelector('[data-testid="result-age"]')!.textContent).toContain('page opened after it');
  });
});
