// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it, vi } from 'vitest';
import fixture from '../api/fixture.json';
import { ApiClient, type SocketLike } from '../api/client';
import type { EddyState, StateDoc } from '../api/types';
import { BUSY_NOTE, EddyCalView, JOGS, LOST_NOTE, STALE_NOTE, eddyStep, jogLabel } from './eddy.svelte';

class FakeSocket implements SocketLike {
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  sent: { id: number; method: string; params: unknown }[] = [];
  send(data: string): void {
    this.sent.push(JSON.parse(data));
  }
  close(): void {
    this.onclose?.();
  }
  push(v: unknown): void {
    this.onmessage?.({ data: JSON.stringify(v) });
  }
  of(method: string) {
    return this.sent.filter((r) => r.method === method);
  }
  last(method: string) {
    return this.of(method).at(-1)!;
  }
  answer(method: string, result: unknown): void {
    this.push({ id: this.last(method).id, result });
  }
  refuse(method: string, code: string, message = 'no'): void {
    this.push({ id: this.last(method).id, error: { code, message, summary: null } });
  }
}

const base = fixture.notifications.state.data as unknown as StateDoc;
const eddyBase = base.eddy as EddyState;

/** A state document with `eddy` changed. */
function doc(eddy: Partial<EddyState> | null, over: Partial<StateDoc> = {}): StateDoc {
  return { ...base, summary: 'idle', ...over, eddy: eddy === null ? null : { ...eddyBase, ...eddy } };
}
const session = (jogs: number, step = 'open') => ({ id: 77, jogs, started_by: 2, step });
const noLocal = { upJog: null, resultDone: false };
const tick = () => new Promise((r) => setTimeout(r, 0));

function rig() {
  const sockets: FakeSocket[] = [];
  const view = new EddyCalView(
    (h) =>
      new ApiClient(h, 'ws://test/api/ws', () => {
        const s = new FakeSocket();
        sockets.push(s);
        return s;
      }),
  );
  view.start();
  const s = sockets[0];
  s.onopen?.();
  s.push(fixture.hello);
  return { view, s, sockets };
}

/** Answer the state read the view asks for after an answer. */
async function reread(s: FakeSocket, d: StateDoc) {
  await tick();
  s.answer('state.get', d);
  await tick();
}

describe('eddy step from the state', () => {
  it('follows the state document for every step', () => {
    expect(eddyStep(null, noLocal)).toBe('none');
    expect(eddyStep(undefined, noLocal)).toBe('none');
    const e = (x: Partial<EddyState>) => ({ ...eddyBase, ...x });
    expect(eddyStep(e({ session: null, last_result: null, closed: null }), noLocal)).toBe('check');
    expect(eddyStep(e({ session: session(0) }), noLocal)).toBe('direction');
    expect(eddyStep(e({ session: session(3) }), noLocal)).toBe('lower');
    expect(eddyStep(e({ session: session(3, 'sweeping') }), noLocal)).toBe('sweeping');
    expect(eddyStep(e({ session: null, closed: null }), noLocal)).toBe('result');
    expect(eddyStep(e({ session: null }), { upJog: null, resultDone: true })).toBe('check');
    // This page's up jog is open while the state shows its count.
    const up = { upJog: { session: 77, jogs: 1 }, resultDone: false };
    expect(eddyStep(e({ session: session(1) }), up)).toBe('confirm');
    // Another page (or a further jog) moved on: lower.
    expect(eddyStep(e({ session: session(2) }), up)).toBe('lower');
    expect(eddyStep(e({ session: { ...session(1), id: 78 } }), up)).toBe('lower');
  });

  it('goes back to the start with the reason when a session closes', () => {
    const { view, s } = rig();
    s.push({ topic: 'state', data: doc({ session: session(4), last_result: null, closed: null }) });
    expect(view.step).toBe('lower');
    s.push({ topic: 'state', data: doc({ session: null, last_result: null, closed: 'machine.disable: the motors were released' }) });
    expect(view.step).toBe('check');
    expect(view.eddy?.closed).toMatch(/motors were released/);
    view.stop();
  });

  it('labels jogs in words', () => {
    expect(JOGS.map(jogLabel)).toEqual(['Down 5 mm', 'Down 2 mm', 'Down 1 mm', 'Down 0.1 mm', 'Down 0.02 mm', 'Up 0.1 mm']);
  });
});

describe('eddy calibration requests', () => {
  it('a jog carries the state on screen and disables the buttons until the answer and a fresh state', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(5), closed: null }));
    expect(view.step).toBe('lower');
    expect(view.ready).toBe(true);
    const j = view.jog(-0.1);
    expect(s.last('eddy.jog').params).toEqual({ mm: -0.1, session: 77, jogs: 5 });
    expect(view.ready).toBe(false);
    // A second click before the answer sends nothing.
    await view.jog(-0.1);
    expect(s.of('eddy.jog').length).toBe(1);
    s.answer('eddy.jog', fixture.results['eddy.jog']);
    await tick();
    expect(view.ready).toBe(false); // the state is being read
    s.answer('state.get', doc({ session: session(6), closed: null }));
    await j;
    expect(view.ready).toBe(true);
    view.jog(-0.02);
    expect(s.last('eddy.jog').params).toEqual({ mm: -0.02, session: 77, jogs: 6 });
    view.stop();
  });

  it('stale: reads the state again, re-enables, never re-sends', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(5), closed: null }));
    const j = view.jog(-1);
    s.refuse('eddy.jog', 'stale', 'the view is out of date');
    await reread(s, doc({ session: session(6), closed: null }));
    await j;
    expect(view.note).toBe(STALE_NOTE);
    expect(view.failure).toBeNull();
    expect(view.ready).toBe(true);
    expect(s.of('eddy.jog').length).toBe(1);
    // The next press carries the new view.
    view.jog(-1);
    expect(s.last('eddy.jog').params).toEqual({ mm: -1, session: 77, jogs: 6 });
    view.stop();
  });

  it('busy: says something else runs, no re-send', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(5), closed: null }));
    const a = view.accept();
    expect(s.last('eddy.accept').params).toEqual({ session: 77, jogs: 5 });
    s.refuse('eddy.accept', 'busy');
    await a;
    expect(view.note).toBe(BUSY_NOTE);
    expect(view.ready).toBe(true);
    expect(s.of('eddy.accept').length).toBe(1);
    view.stop();
  });

  it('a lost connection re-sends nothing; the new connection reads the state', async () => {
    const { view, s, sockets } = rig();
    await reread(s, doc({ session: session(5), closed: null }));
    const j = view.jog(-2);
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    s.close();
    await j;
    expect(view.note).toBe(LOST_NOTE);
    expect(view.ready).toBe(false); // link down
    // Reconnect: the client's backoff timer (500 ms) fires.
    vi.advanceTimersByTime(600);
    vi.useRealTimers();
    const s2 = sockets[1];
    expect(s2).toBeDefined();
    s2.onopen?.();
    s2.push(fixture.hello);
    await tick();
    expect(s2.of('state.get').length).toBe(1);
    expect(s2.of('eddy.jog').length).toBe(0);
    s2.answer('state.get', doc({ session: session(6), closed: null }));
    await tick();
    expect(view.ready).toBe(true);
    expect(s2.of('eddy.jog').length).toBe(0);
    view.stop();
  });

  it('the direction jog asks "Did it go up?", and no is an estop', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(0), closed: null }));
    expect(view.step).toBe('direction');
    const j = view.jog(1);
    expect(s.last('eddy.jog').params).toEqual({ mm: 1, session: 77, jogs: 0 });
    // The state topic can show the jog before its answer: the question already.
    s.push({ topic: 'state', data: doc({ session: session(1), closed: null }) });
    expect(view.step).toBe('confirm');
    s.answer('eddy.jog', { ...fixture.results['eddy.jog'], jogs: 1 });
    await reread(s, doc({ session: session(1), closed: null }));
    await j;
    expect(view.step).toBe('confirm');
    view.wentUp();
    expect(view.step).toBe('lower');
    // Again, answered no.
    view.local.upJog = { session: 77, jogs: 1 };
    expect(view.step).toBe('confirm');
    void view.wentDown();
    expect(s.of('estop').length).toBe(1);
    // A direction jog that did not run asks nothing.
    await reread(s, doc({ session: { ...session(0), id: 78 }, closed: null }));
    const k = view.jog(1);
    s.refuse('eddy.jog', 'refused', 'outside the budget');
    await reread(s, doc({ session: { ...session(1), id: 78 }, closed: null }));
    await k;
    expect(view.step).toBe('lower');
    view.stop();
  });

  it('reset carries the view and the budget on screen', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(9), budget: { down: 2.5, up: 0.5, max_descent: 20 }, closed: null }));
    void view.resetBudget();
    expect(s.last('eddy.reset-jog').params).toEqual({ confirm: 'nozzle-clear', session: 77, jogs: 9, down: 2.5, up: 0.5 });
    s.refuse('eddy.reset-jog', 'stale');
    await reread(s, doc({ session: null, closed: null, last_result: null }));
    expect(view.note).toBe(STALE_NOTE);
    // Without a session: both absent.
    void view.resetBudget();
    expect(s.last('eddy.reset-jog').params).toMatchObject({ session: null, jogs: null });
    view.stop();
  });

  it('sweep progress, then the result with warnings and the file', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(5), closed: null, last_result: null }));
    const a = view.accept();
    s.push({ topic: 'state', data: doc({ session: session(5, 'sweeping'), sweep: { index: 12, total: 51, z: 3.75 }, last_result: null }) });
    expect(view.step).toBe('sweeping');
    expect(view.eddy?.sweep).toEqual({ index: 12, total: 51, z: 3.75 });
    // Stop goes out while the accept is in flight.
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
    expect(view.step).toBe('check');
    view.stop();
  });

  it('another client continues the session: a fresh page lands on its step', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(5, 'sweeping'), sweep: { index: 3, total: 51, z: 0.5 } }));
    expect(view.step).toBe('sweeping');
    view.stop();
  });
});
