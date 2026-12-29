// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The page's markup: which buttons exist and which are disabled, by step.
import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { askGuard } from '../control/ask.svelte';
import EddyProbe from './EddyProbe.svelte';
import type { EddyCalView } from './eddy.svelte';
import { doc, reread, rig, session, tick } from './testkit';
import type { EddyTap } from '../api/types';
import { LIST, delta } from '../api/objects-testkit';

// What a press sends is tested without the guard time (`Steps.svelte`).
askGuard.ms = 0;

const mounted: { c: object; view: EddyCalView }[] = [];
function page(r: ReturnType<typeof rig>) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(EddyProbe, { target, props: { view: r.view } });
  mounted.push({ c, view: r.view });
  const q = (id: string) => target.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`);
  const row = (id: string) => [...target.querySelectorAll<HTMLButtonElement>(`[data-testid="${id}"] button`)];
  return { target, q, row, ...r };
}
afterEach(() => {
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.view.stop();
  }
  document.body.innerHTML = '';
});

describe('eddy page markup', () => {
  it('step 2: the instruction and the start button, nothing else to move', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }, { machine: { state: 'ready (motors enabled)' }, homed: { x: true, y: true, z: false } }));
    flushSync();
    expect(p.target.textContent).toContain('Move the sensor over the bed, then start');
    const b = p.q('start')!;
    expect(b.textContent?.trim()).toBe('Start eddy sensor calibration');
    expect(b.disabled).toBe(false);
    expect(p.row('z-up')).toEqual([]);
    b.click();
    expect(p.s.of('eddy.start').length).toBe(1);
  });

  it('step 2: Move to centre jogs X and Y to the middle of the travel, Z stays', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }, { machine: { state: 'ready' }, homed: { x: true, y: true, z: false } }));
    flushSync();
    const b = p.q('centre')!;
    expect(b.disabled).toBe(false);
    b.click();
    flushSync();
    expect(p.s.of('machine.jog')).toEqual([]);
    expect(p.q('centre-ask-text')!.textContent).toContain('Z is not homed, so the height of the nozzle is not known');
    p.q('centre-ask-yes')!.click();
    // The fixture: X and Y 0..250, the toolhead at (1, 2): a jog by the difference.
    expect(p.s.of('machine.jog').map((r) => r.params)).toEqual([{ x: 124, y: 123 }]);
  });

  it('step 1: X and Y not homed: heat the bed and home them; nothing to start or move yet', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }, { machine: { state: 'ready' }, homed: { x: false, y: true, z: false } }));
    flushSync();
    expect(p.q('step-title')!.textContent).toBe('Step 1 of 5: Heat the bed, home X and Y');
    expect(p.q('start')).toBeNull();
    expect(p.q('centre')).toBeNull();
    p.q('home-xy')!.click();
    expect(p.s.of('machine.home').map((r) => r.params)).toEqual([{ axes: ['x', 'y'] }]);
  });

  it('step 2: Move to centre says why it waits (daemon busy)', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }, { summary: 'printing', machine: { state: 'ready' }, homed: { x: true, y: true, z: false } }));
    flushSync();
    expect(p.q('centre')!.disabled).toBe(true);
    expect(p.q('centre-why')!.textContent).toContain('moves need it idle');
    expect(p.q('start')!.disabled).toBe(true);
    p.q('centre')!.click();
    expect(p.s.of('machine.jog')).toEqual([]);
  });

  it('step 2: Move to centre waits while the values are not live', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }, { machine: { state: 'ready' }, homed: { x: true, y: true, z: false } }));
    flushSync();
    expect(p.q('centre')!.disabled).toBe(false);
    // A new generation: the store subscribes again, the values are stale.
    p.s.push(delta({ daemon: {} }, { generation: LIST.generation + 1 }));
    await tick();
    p.s.push({ id: p.s.last('objects.list').id, result: { ...LIST, generation: LIST.generation + 1 } });
    await tick();
    flushSync();
    expect(p.q('centre')!.disabled).toBe(true);
    expect(p.q('centre-why')!.textContent).toContain('not live');
    p.q('centre')!.click();
    expect(p.s.of('machine.jog')).toEqual([]);
  });

  it('no Emergency stop button of its own', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }));
    flushSync();
    expect(p.q('estop')).toBeNull();
  });

  it('step 3: two rows of Z buttons, confirm and abort; each click one force-move', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(), closed: null }));
    flushSync();
    expect(p.target.textContent).toContain('Lower the nozzle until a sheet of paper under it just drags');
    expect(p.row('z-up').map((b) => b.textContent?.trim())).toEqual(['+0.05', '+0.1', '+0.25', '+0.5', '+1', '+5', '+10', '+25']);
    expect(p.row('z-down').map((b) => b.textContent?.trim())).toEqual(['-0.05', '-0.1', '-0.25', '-0.5', '-1', '-5', '-10', '-25']);
    expect(p.q('confirm')).not.toBeNull();
    expect(p.q('abort')).not.toBeNull();
    p.row('z-down')[7].click();
    p.row('z-up')[0].click();
    expect(p.s.of('machine.force_move').map((r) => r.params)).toEqual([{ z: -25 }, { z: 0.05 }]);
    flushSync();
    // Confirm waits for the moves.
    expect(p.q('confirm')!.disabled).toBe(true);
    expect(p.q('abort')!.disabled).toBe(false);
  });

  it('step 3: the Z buttons are disabled when the daemon is not idle', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(), closed: null }, { summary: 'faulted' }));
    flushSync();
    expect(p.row('z-down').every((b) => b.disabled)).toBe(true);
    expect(p.q('confirm')!.disabled).toBe(true);
  });

  it('step 4: progress while calibrating', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session('sweeping'), sweep: { index: 3, total: 51, z: 0.5 } }));
    flushSync();
    expect(p.q('sweep')!.textContent).toContain('Point 3 of 51');
    expect(p.q('eddy-stop')!.textContent).toBe('Stop (halts the printer)');
    expect(p.q('eddy-stop-after')!.textContent).toContain('Recover');
  });

  it('step 5: the result, then Home Z; once homed, Done', async () => {
    const p = page(rig());
    const last = { session: null, closed: null };
    await reread(p.s, doc(last, { homed: { x: true, y: true, z: false } }));
    flushSync();
    expect(p.q('step-title')!.textContent).toContain('Step 5 of 5');
    p.q('home-z')!.click();
    expect(p.s.of('machine.home').map((r) => r.params)).toEqual([{ axes: ['z'] }]);
    p.s.answer('machine.home', { output: [] });
    await reread(p.s, doc(last, { homed: { x: true, y: true, z: true } }));
    flushSync();
    expect(p.q('home-z')).toBeNull();
    p.q('done')!.click();
    flushSync();
    expect(p.q('step-title')!.textContent).toContain('Step 2 of 5');
  });
});

describe('the tap', () => {
  const base = { session: null, last_result: null, closed: null };
  const all = { homed: { x: true, y: true, z: true } };
  const tap: EddyTap = {
    sensitivity_hz: 800,
    adjust_mm: -0.02,
    homed: { x: 75, y: 75, z: 0.012, spread: 0.006, samples: 3, taps: 4, pressed: 0.11 },
    measured: { lowest_hz: 390, highest_hz: 980, recommended_hz: 730, press_mm: 0.041, press_max_mm: 0.058, touches: 6, above_bed: 9 },
  };
  const correction = { at_mm: 2, offset_mm: -0.084, scale: 1.031 };
  /** The objects, no command running. */
  const idle = (e: Parameters<typeof doc>[0], over: Parameters<typeof doc>[1] = all) => {
    const d = doc(e, over);
    return { ...d, daemon: { ...d.daemon, queue_running: null } };
  };
  const text = (e: HTMLElement | null) => e?.textContent?.replace(/\s+/g, ' ').trim();

  it('is there only with a tap block, and not in an open session', async () => {
    const p = page(rig());
    await reread(p.s, doc({ ...base, tap: null }, all));
    flushSync();
    expect(p.q('start')).not.toBeNull();
    expect(p.q('eddy-tap')).toBeNull();
    await reread(p.s, doc({ ...base, tap, session: session() }, all));
    flushSync();
    expect(p.q('eddy-tap')).toBeNull();
    await reread(p.s, doc({ ...base, tap }, all));
    flushSync();
    expect(p.q('eddy-tap')).not.toBeNull();
  });

  it('shows the result, the correction and the measurement', async () => {
    const p = page(rig());
    await reread(p.s, doc({ ...base, tap, correction }, all));
    flushSync();
    expect(text(p.q('tap-homed'))).toMatch(/^bed .?0\.012.*from the Z 0 before.*0\.006.*3 of 4 taps used/);
    // Kept when Z is lost, but not as the present state.
    await reread(p.s, doc({ ...base, tap, correction }, { ...all, homed: { x: true, y: true, z: false } }));
    flushSync();
    expect(text(p.q('tap-homed'))).toMatch(/^Z is not homed now; bed/);
    expect(text(p.q('tap-correction'))).toMatch(/in force: offset .0\.084.*scale 1\.031/);
    expect(text(p.q('tap-measured'))).toMatch(/390 to 980.*use 730.*0\.041.*0\.058/);
    await reread(p.s, doc({ ...base, tap: { ...tap, homed: null, measured: null }, correction: null }, all));
    flushSync();
    expect(text(p.q('tap-homed'))).toBe('none yet');
    expect(text(p.q('tap-correction'))).toBe('none in force');
    expect(p.q('tap-apply')).toBeNull();
  });

  it.each([
    ['home', 'gcode.run', { line: 'HOME_AXIS Z METHOD=tap' }, 'must be clean'],
    ['measure', 'eddy.sensitivity', {}, 'must be clean'],
    ['apply', 'eddy.sensitivity_apply', {}, '730'],
    ['offset', 'eddy.offset_apply', {}, 'live Z offset'],
  ])('%s asks, then sends its request; a refusal is kept as worded', async (k, method, params, says) => {
    const p = page(rig());
    await reread(p.s, idle({ ...base, tap }));
    flushSync();
    p.q(`tap-${k}`)!.click();
    flushSync();
    expect(p.s.of(method)).toEqual([]);
    expect(text(p.q('tap-question'))).toContain(says);
    p.q(`tap-ask-${k}-yes`)!.click();
    expect(p.s.of(method).map((r) => r.params)).toEqual([params]);
    p.s.refuse(method, 'refused', 'Z was not last homed by tap');
    await tick();
    expect(p.app.failure?.message).toContain('Z was not last homed by tap');
  });

  it.each(['printing', 'paused'] as const)('nothing can be pressed while %s', async (summary) => {
    const p = page(rig());
    await reread(p.s, idle({ ...base, tap }, { ...all, summary }));
    flushSync();
    for (const k of ['home', 'measure', 'apply', 'offset']) expect(p.q(`tap-${k}`)!.disabled, k).toBe(true);
  });

  it('while it measures, one press stops it', async () => {
    const p = page(rig());
    const d = doc({ ...base, tap }, all);
    await reread(p.s, { ...d, daemon: { ...d.daemon, queue_running: 'eddy.sensitivity' } });
    flushSync();
    expect(text(p.q('tap-running'))).toContain("measuring the tap's sensitivity");
    expect(p.q('tap-measure')!.disabled).toBe(true);
    expect(p.q('tap-stop')!.textContent).toBe('Stop (halts the printer)');
    expect(p.q('tap-stop')!.nextElementSibling!.textContent).toContain('home all axes');
    p.q('tap-stop')!.click();
    expect(p.s.of('machine.abort').length).toBe(1);
  });
});
