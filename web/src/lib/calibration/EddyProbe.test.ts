// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The page's markup: which buttons exist and which are disabled, by step.
import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import EddyProbe from './EddyProbe.svelte';
import type { EddyCalView } from './eddy.svelte';
import { doc, fixture, reread, rig, session } from './testkit';

const mounted: { c: object; view: EddyCalView }[] = [];
function page(r: ReturnType<typeof rig>) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(EddyProbe, { target, props: { view: r.view, autostart: false } });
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
const homedXY = { ...(fixture.notifications.state.data.machine as object), homed: [true, true, false], state: 'ready (motors enabled)' };

describe('eddy page markup', () => {
  it('step 1: the instruction and the start button, nothing else to move', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: null, last_result: null, closed: null }, { machine: homedXY as never }));
    flushSync();
    expect(p.target.textContent).toContain('Move the sensor over the bed, then start');
    const b = p.q('start')!;
    expect(b.textContent?.trim()).toBe('Start eddy sensor calibration');
    expect(b.disabled).toBe(false);
    expect(p.row('z-up')).toEqual([]);
    b.click();
    expect(p.s.of('eddy.start').length).toBe(1);
  });

  it('step 2: two rows of Z buttons, confirm and abort; each click one force-move', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(), closed: null }));
    flushSync();
    expect(p.target.textContent).toContain('down until it just touches the bed');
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

  it('step 2: the Z buttons are disabled when the daemon is not idle', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session(), closed: null }, { summary: 'faulted' }));
    flushSync();
    expect(p.row('z-down').every((b) => b.disabled)).toBe(true);
    expect(p.q('confirm')!.disabled).toBe(true);
  });

  it('step 3: progress while calibrating', async () => {
    const p = page(rig());
    await reread(p.s, doc({ session: session('sweeping'), sweep: { index: 3, total: 51, z: 0.5 } }));
    flushSync();
    expect(p.q('sweep')!.textContent).toContain('Point 3 of 51');
  });
});
