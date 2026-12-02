// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it, vi } from 'vitest';
import type { EddyState } from '../api/types';
import { BUSY_NOTE, JOGS, LOST_NOTE, STALE_NOTE, eddyStep, jogLabel } from './eddy.svelte';
import { confirmedStore, doc, eddyBase, fixture, memStore, noLocal, reread, rig, session, tick } from './testkit';

describe('eddy step from the state', () => {
  it('follows the state document for every step', () => {
    expect(eddyStep(null, noLocal)).toBe('none');
    expect(eddyStep(undefined, noLocal)).toBe('none');
    const e = (x: Partial<EddyState>) => ({ ...eddyBase, ...x });
    expect(eddyStep(e({ session: null, last_result: null, closed: null }), noLocal)).toBe('check');
    expect(eddyStep(e({ session: session(0) }), noLocal)).toBe('direction');
    // Jogs ran: Down is offered only with the confirmation.
    expect(eddyStep(e({ session: session(3) }), noLocal)).toBe('confirm');
    expect(eddyStep(e({ session: session(3) }), noLocal, true)).toBe('lower');
    expect(eddyStep(e({ session: session(1) }), noLocal)).toBe('confirm');
    expect(eddyStep(e({ session: session(3, 'sweeping') }), noLocal)).toBe('sweeping');
    expect(eddyStep(e({ session: null, closed: null }), noLocal)).toBe('result');
    expect(eddyStep(e({ session: null }), { wrong: null, resultDone: true })).toBe('check');
    // "No": out of the jog step until the session is closed, then the start.
    expect(eddyStep(e({ session: session(1) }), { wrong: 77, resultDone: true }, true)).toBe('wrong');
    expect(eddyStep(e({ session: { ...session(1), id: 78 } }), { wrong: 77, resultDone: true })).toBe('confirm');
    expect(eddyStep(e({ session: null }), { wrong: 77, resultDone: true })).toBe('check');
  });

  it('goes back to the start with the reason when a session closes', () => {
    const { view, s } = rig(confirmedStore());
    s.push({ topic: 'state', data: doc({ session: session(4), last_result: null, closed: null }) });
    expect(view.step).toBe('lower');
    s.push({ topic: 'state', data: doc({ session: null, last_result: null, closed: 'machine.disable: the motors were released' }) });
    expect(view.step).toBe('check');
    expect(view.eddy?.closed).toMatch(/motors were released/);
    view.stop();
  });

  it('labels jogs in words', () => {
    expect(JOGS.map(jogLabel)).toEqual(['Up 0.1 mm', 'Up 1 mm', 'Up 5 mm', 'Down 1 mm', 'Down 2 mm', 'Down 5 mm', 'Down 0.1 mm', 'Down 0.02 mm']);
  });
});

describe('eddy calibration requests', () => {
  it('a jog carries the state on screen and disables the buttons until the answer and a fresh state', async () => {
    const { view, s } = rig(confirmedStore());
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
    const { view, s } = rig(confirmedStore());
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
    const { view, s, sockets } = rig(confirmedStore());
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

  it('with jogs in the session and no confirmation on this page, Down is refused and nothing is sent', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(4), closed: null }));
    expect(view.step).toBe('confirm');
    await view.jog(-5);
    expect(s.of('eddy.jog').length).toBe(0);
    view.wentUp();
    expect(view.step).toBe('lower');
    void view.jog(-5);
    expect(s.of('eddy.jog').length).toBe(1);
    view.stop();
  });

  it('finding 3: a reloaded page and a second page ask; the same tab remembers its answer', async () => {
    const store = memStore();
    const a = rig(store);
    await reread(a.s, doc({ session: session(0), closed: null }));
    expect(a.view.step).toBe('direction');
    const j = a.view.jog(1);
    a.s.answer('eddy.jog', { ...fixture.results['eddy.jog'], jogs: 1 });
    await reread(a.s, doc({ session: session(1), closed: null }));
    await j;
    expect(a.view.step).toBe('confirm');
    // A reload before answering: a new view with the same tab storage asks again.
    const r1 = rig(store);
    await reread(r1.s, doc({ session: session(1), closed: null }));
    expect(r1.view.step).toBe('confirm');
    // A second browser (other storage) asks, also after the first one answered.
    a.view.wentUp();
    expect(a.view.step).toBe('lower');
    const other = rig(memStore());
    await reread(other.s, doc({ session: session(1), closed: null }));
    expect(other.view.step).toBe('confirm');
    // A reload after answering does not ask again.
    const r2 = rig(store);
    await reread(r2.s, doc({ session: session(1), closed: null }));
    expect(r2.view.step).toBe('lower');
    // Another session id, or another daemon run: asks.
    r2.s.push({ topic: 'state', data: doc({ session: { ...session(1), id: 78 }, closed: null }) });
    expect(r2.view.step).toBe('confirm');
    for (const v of [a, r1, other, r2]) v.view.stop();
  });

  it('finding 1: a lost reply on the up jog never confirms; after the reconnect the question is asked', async () => {
    const { view, s, sockets } = rig();
    await reread(s, doc({ session: session(0), closed: null }));
    const j = view.jog(1);
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    s.close();
    await j;
    vi.advanceTimersByTime(600);
    vi.useRealTimers();
    const s2 = sockets[1];
    s2.onopen?.();
    s2.push(fixture.hello);
    await tick();
    s2.answer('state.get', doc({ session: session(1), closed: null }));
    await tick();
    expect(view.step).toBe('confirm');
    expect(view.confirmed).toBe(false);
    expect(s2.of('eddy.jog').length).toBe(0);
    view.stop();
  });

  it('the state topic ahead of the up jog answer does not confirm', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(0), closed: null }));
    const j = view.jog(1);
    s.push({ topic: 'state', data: doc({ session: session(1), closed: null }) });
    expect(view.step).toBe('confirm');
    s.answer('eddy.jog', { ...fixture.results['eddy.jog'], jogs: 1 });
    await reread(s, doc({ session: session(1), closed: null }));
    await j;
    expect(view.step).toBe('confirm');
    view.stop();
  });

  it('"No" sends eddy.abort and nothing else; the page stays out of the jog step until the session is closed', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(1), closed: null }));
    expect(view.step).toBe('confirm');
    const n = view.wentDown();
    expect(s.sent.filter((r) => r.method !== 'state.get' && r.method !== 'subscribe').map((r) => r.method)).toEqual(['eddy.abort']);
    expect(view.step).toBe('wrong');
    // Answered, but the state still shows the session: still out of the jog step.
    s.answer('eddy.abort', {});
    await tick();
    s.answer('state.get', doc({ session: session(1), closed: null }));
    await n;
    expect(view.step).toBe('wrong');
    // The state shows it closed: the start, with the message.
    s.push({ topic: 'state', data: doc({ session: null, closed: 'eddy.abort by client 1', last_result: null }) });
    expect(view.step).toBe('check');
    expect(view.local.wrong).toBe(77);
    expect(s.of('estop').length).toBe(0);
    view.stop();
  });

  it('finding 2: a failed abort keeps the question locked and Abort on offer', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(1), closed: null }));
    const n = view.wentDown();
    s.refuse('eddy.abort', 'io', 'x');
    await tick();
    s.answer('state.get', doc({ session: session(1), closed: null }));
    await n;
    expect(view.step).toBe('wrong');
    expect(view.failure).toMatch(/eddy\.abort/);
    expect(view.linked).toBe(true);
    // Abort again works, and is not held back by a jog in flight.
    const a = view.abort();
    expect(s.of('eddy.abort').length).toBe(2);
    s.answer('eddy.abort', {});
    await tick();
    s.answer('state.get', doc({ session: null, closed: 'eddy.abort by client 1', last_result: null }));
    await a;
    expect(view.step).toBe('check');
    view.stop();
  });

  it('"No" and Abort are sent while a jog reply is outstanding, and not with the link down', async () => {
    const { view, s } = rig();
    await reread(s, doc({ session: session(1), closed: null }));
    void view.jog(1);
    expect(view.ready).toBe(false);
    expect(view.linked).toBe(true);
    void view.wentDown();
    expect(s.of('eddy.abort').length).toBe(1);
    view.link = 'reconnecting';
    expect(view.linked).toBe(false);
    await view.abort();
    expect(s.of('eddy.abort').length).toBe(1);
    view.stop();
  });

  it('a result carries the daemon time it first showed; a page opened after it has none', async () => {
    const r = { ok: true, message: 'ok', calibration: eddyBase.calibrated };
    const { view, s } = rig();
    await reread(s, doc({ session: session(5, 'sweeping'), last_result: null }, { t_s: 100 }));
    s.push({ topic: 'state', data: doc({ session: null, last_result: r }, { t_s: 130 }) });
    expect(view.resultAt).toBe(130);
    const fresh = rig();
    await reread(fresh.s, doc({ session: null, last_result: r }, { t_s: 500 }));
    expect(fresh.view.resultAt).toBeNull();
    view.stop();
    fresh.view.stop();
  });

  it('a refused start leaves the previous result showing', async () => {
    const r = { ok: true, message: 'ok', calibration: eddyBase.calibrated };
    const { view, s } = rig();
    await reread(s, doc({ session: null, last_result: r, closed: null }));
    expect(view.step).toBe('result');
    view.done();
    const b = view.begin();
    s.refuse('eddy.start', 'refused', 'not now');
    await tick();
    s.answer('state.get', doc({ session: null, last_result: r, closed: null }));
    await b;
    expect(view.local.resultDone).toBe(true); // Done stays done; start did not hide it more
    view.local.resultDone = false;
    const c = view.begin();
    s.refuse('eddy.start', 'refused', 'not now');
    await tick();
    s.answer('state.get', doc({ session: null, last_result: r, closed: null }));
    await c;
    expect(view.step).toBe('result');
    view.stop();
  });

  it('the buttons wait for the state read after a connection (hello)', async () => {
    const { view, s } = rig();
    expect(view.ready).toBe(false);
    await reread(s, doc({ session: session(1), closed: null }));
    expect(view.ready).toBe(true);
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
