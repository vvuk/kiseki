// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it, vi } from 'vitest';
import type { EddyCalibrationObj } from '../api/types';
import { BUSY_NOTE, LOST_NOTE, Z_DOWN, Z_UP, eddyStep, zLabel } from './eddy.svelte';
import { doc, eddyBase, fixture, reread, rig, session } from './testkit';

describe('eddy step from the state', () => {
  it('follows the state document for every step', () => {
    expect(eddyStep(null, false)).toBe('none');
    expect(eddyStep(undefined, false)).toBe('none');
    const e = (x: Partial<EddyCalibrationObj>) => ({ ...eddyBase, ...x });
    expect(eddyStep(e({ session: null, last_result: null, closed: null }), false)).toBe('start');
    expect(eddyStep(e({ session: session() }), false)).toBe('lower');
    expect(eddyStep(e({ session: session('sweeping') }), false)).toBe('sweeping');
    expect(eddyStep(e({ session: null, closed: null }), false)).toBe('result');
    expect(eddyStep(e({ session: null }), true)).toBe('start');
  });

  it('goes back to the start with the reason when a session closes', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(), last_result: null, closed: null }));
    expect(view.step).toBe('lower');
    await reread(s, doc({ session: null, last_result: null, closed: 'machine.disable: the motors were released' }));
    expect(view.step).toBe('start');
    expect(view.eddy?.closed).toMatch(/motors were released/);
    view.stop();
  });

  it('the reading age: unknown for one there before the page subscribed, then counted on the page', async () => {
    let t = 1_000;
    const { view, s } = rig(() => t);
    await reread(s, doc({ session: session(), closed: null }));
    expect(view.eddy?.last_reading_t_s).not.toBeNull();
    expect(view.readingAge).toBeNull();
    t = 5_000;
    await reread(s, doc({ session: session(), closed: null, last_reading_t_s: 99 }));
    expect(view.readingAge).toBe(0);
    // Counted to the last change the page saw.
    t = 8_500;
    await reread(s, doc({ session: session(), closed: null, last_reading_t_s: 99 }, { homed: { z: true } }));
    expect(view.readingAge).toBe(3.5);
    view.stop();
  });

  it('a reading of unknown age after a reconnect shows no age', async () => {
    let t = 1_000;
    const { view, s, sockets } = rig(() => t);
    await reread(s, doc({ session: session(), closed: null, last_reading_t_s: 10 }));
    expect(view.readingAge).toBeNull();
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    s.close();
    vi.advanceTimersByTime(600);
    vi.useRealTimers();
    const s2 = sockets[1];
    s2.onopen?.();
    s2.push(fixture.hello);
    t = 600_000; // ten minutes later on the page's clock
    await reread(s2, doc({ session: session(), closed: null, last_reading_t_s: 20 }));
    expect(view.readingAge).toBeNull(); // its age is not known: it was already there
    view.stop();
  });

  it('the Z buttons: two rows of the same distances, up then down', () => {
    expect(Z_UP.map(zLabel)).toEqual(['+0.05', '+0.1', '+0.25', '+0.5', '+1', '+5', '+10', '+25']);
    expect(Z_DOWN.map(zLabel)).toEqual(['-0.05', '-0.1', '-0.25', '-0.5', '-1', '-5', '-10', '-25']);
  });
});

describe('eddy calibration requests', () => {
  it('start sends eddy.start once', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: null, last_result: null, closed: null }));
    const b = view.begin();
    expect(s.of('eddy.start').length).toBe(1);
    await view.begin(); // a second click while it runs sends nothing
    expect(s.of('eddy.start').length).toBe(1);
    s.answer('eddy.start', fixture.results['eddy.start']);
    await reread(s, doc({ session: session(), closed: null }));
    await b;
    expect(view.step).toBe('lower');
    view.stop();
  });

  it('each Z click is one force-move; clicks queue; confirm waits for them', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(), closed: null }));
    const a = view.moveZ(-5);
    const b = view.moveZ(-0.25);
    expect(s.of('machine.force_move').map((r) => r.params)).toEqual([{ z: -5 }, { z: -0.25 }]);
    expect(view.moving).toBe(2);
    // Confirm is held back while moves are unanswered.
    await view.accept();
    expect(s.of('eddy.accept').length).toBe(0);
    for (const r of s.of('machine.force_move')) s.push({ id: r.id, result: fixture.results['machine.force_move'] });
    await a;
    await b;
    expect(view.moving).toBe(0);
    void view.accept();
    expect(s.last('eddy.accept').params).toEqual({ session: 77 });
    view.stop();
  });

  it('busy: says so, no re-send', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(), closed: null }));
    const m = view.moveZ(-1);
    s.refuse('machine.force_move', 'busy');
    await m;
    expect(view.note).toBe(BUSY_NOTE);
    expect(s.of('machine.force_move').length).toBe(1);
    view.stop();
  });

  it('a refusal shows; nothing is re-sent', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(), closed: null }));
    const m = view.moveZ(1);
    s.refuse('machine.force_move', 'refused', 'not now');
    await m;
    expect(view.failure).toMatch(/machine.force_move: refused: not now/);
    expect(s.of('machine.force_move').length).toBe(1);
    view.stop();
  });

  it('a lost connection re-sends nothing; the new connection reads the state', async () => {
    const { view, s, sockets } = rig();
    await reread(s, doc({ session: session(), closed: null }));
    const j = view.moveZ(-2);
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    s.close();
    await j;
    expect(view.note).toBe(LOST_NOTE);
    expect(view.ready).toBe(false);
    vi.advanceTimersByTime(600);
    vi.useRealTimers();
    const s2 = sockets[1];
    expect(s2).toBeDefined();
    s2.onopen?.();
    s2.push(fixture.hello);
    // The new connection subscribes again; the buttons wait for it.
    expect(view.ready).toBe(false);
    await reread(s2, doc({ session: session(), closed: null }));
    expect(s2.of('objects.subscribe').length).toBe(1);
    expect(view.ready).toBe(true);
    expect(s2.of('machine.force_move').length).toBe(0);
    view.stop();
  });

  it('abort is sent while a move is outstanding', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(), closed: null }));
    void view.moveZ(-25);
    void view.abort();
    expect(s.of('eddy.abort').length).toBe(1);
    view.stop();
  });

  it('calibration progress, then the result with warnings and the file', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(), closed: null, last_result: null }));
    const a = view.accept();
    await reread(s, doc({ session: session('sweeping'), sweep: { index: 12, total: 51, z: 3.75 }, last_result: null }));
    expect(view.step).toBe('sweeping');
    void view.stopSweep();
    expect(s.of('machine.abort').length).toBe(1);
    s.answer('eddy.accept', fixture.results['eddy.accept']);
    await reread(s, doc({ session: null, closed: null, sweep: null }));
    await a;
    expect(view.step).toBe('result');
    expect(view.accepted?.warnings).toEqual(['few points']);
    expect(view.accepted?.file).toBe('/home/user/printer.eddy-probe.kdl');
    void view.home(['z']);
    expect(s.last('machine.home').params).toEqual({ axes: ['z'] });
    view.done();
    expect(view.step).toBe('start');
    view.stop();
  });
});
