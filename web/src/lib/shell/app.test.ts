// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The app's one connection: parts attach their wants and hear the
// connection; a request is sent exactly once however many parts are
// attached; the shell's values stay current while a panel's want is
// being subscribed.
import { describe, expect, it } from 'vitest';
import fixture from '../api/fixture.json';
import { ALL, LIST, delta, serve } from '../api/objects-testkit';
import type { Hello, Notification } from '../api/types';
import { FakeSocket, tick } from '../calibration/testkit';
import { openApp, testApp } from './app-testkit';
import { pill } from './status';

const selectOf = (s: FakeSocket) => (s.last('objects.subscribe').params as { select: Record<string, unknown> }).select;

describe('App: one connection', () => {
  it('opens one socket for every part attached', async () => {
    const made: FakeSocket[] = [];
    const app = testApp(() => {
      const s = new FakeSocket();
      made.push(s);
      return s;
    });
    app.start();
    const a = app.attach({}, { 'fans.*': null });
    const b = app.attach({}, { toolhead: null });
    expect(made).toHaveLength(1);
    a();
    b();
    app.stop();
  });

  it('merges the wants into one subscription and drops a detached part', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    await serve(s);
    expect(selectOf(s)).not.toHaveProperty('toolhead');
    const detach = app.attach({}, { toolhead: null });
    await serve(s);
    expect(selectOf(s)).toHaveProperty('toolhead', null);
    expect(selectOf(s)).toHaveProperty('daemon', null);
    const n = s.of('objects.subscribe').length;
    detach();
    await tick();
    expect(s.of('objects.subscribe')).toHaveLength(n + 1);
    expect(selectOf(s)).not.toHaveProperty('toolhead');
    app.stop();
  });

  it('greets a part attached to an open connection and fans out what follows', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    await serve(s);
    const seen: string[] = [];
    const detach = app.attach({
      hello: (h: Hello) => seen.push(`hello ${h.printer}`),
      change: () => seen.push(`change ${app.link}`),
      objects: () => seen.push('objects'),
      event: (e) => seen.push(`event ${e.seq}`),
      note: (n: Notification) => seen.push(`note ${n.topic}`),
    });
    expect(seen).toEqual(['hello trident', 'change open', 'objects']);
    seen.length = 0;
    s.push(fixture.notifications.event);
    // A replayed event is not new.
    s.push(fixture.notifications.event);
    expect(seen).toEqual(['event 3', 'note event', 'note event']);
    detach();
    seen.length = 0;
    s.push({ ...fixture.notifications.event, data: { ...fixture.notifications.event.data, seq: 4 } });
    expect(seen).toEqual([]);
    app.stop();
  });

  it('sends a request exactly once, never again after a reconnect', async () => {
    const made: FakeSocket[] = [];
    const app = testApp(() => {
      const s = new FakeSocket();
      made.push(s);
      return s;
    });
    app.start();
    const s = made[0];
    s.onopen?.();
    s.push(fixture.hello);
    // Several parts attached, as on the Dashboard.
    const parts = [app.attach({ hello: () => {} }, { job: null }), app.attach({}, { 'fans.*': null }), app.attach({}, {})];
    await serve(s);
    const r = app.run('machine.home', { axes: [] });
    expect(s.of('machine.home')).toHaveLength(1);
    expect(app.isBusy('machine.home')).toBe(true);
    // The connection is lost before the answer: never re-sent.
    s.close();
    expect(await r).toBeNull();
    expect(app.failure?.kind).toBe('unanswered');
    expect(app.isBusy('machine.home')).toBe(false);
    await new Promise((res) => setTimeout(res, 600));
    expect(made).toHaveLength(2);
    made[1].onopen?.();
    made[1].push(fixture.hello);
    await serve(made[1]);
    expect(made[1].of('machine.home')).toHaveLength(0);
    for (const p of parts) p();
    app.stop();
  });

  it('keeps the top bar current while a panel attached later is subscribed', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    await serve(s, { daemon: { ...ALL.daemon, summary: 'idle' } as never });
    expect(app.live).toBe(true);
    app.attach({}, { toolhead: null });
    // The new subscription is on its way: the panels wait, the bar does not.
    expect(app.panelsLive).toBe(false);
    expect(app.live).toBe(true);
    expect(pill(app.link, app.objs, app.live).label).toBe('Idle');
    await serve(s);
    expect(app.panelsLive).toBe(true);
    // A new connection: nothing is current until its own snapshot.
    s.push(fixture.hello);
    expect(app.live).toBe(false);
    s.push({ id: s.last('objects.list').id, result: LIST });
    app.stop();
  });

  it('forgets a failure when the connection is stopped (a log out), except the stop\'s', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    const r = app.run('machine.home', { axes: ['x'] });
    s.refuse('machine.home', 'state');
    await r;
    expect(app.failure?.kind).toBe('refused');
    const e = app.estop();
    s.refuse('estop', 'state');
    await e;
    app.stop();
    expect(app.failures.map((f) => f.method)).toEqual(['estop']);
  });

  it('says it cannot connect until the link was open once', () => {
    const s = new FakeSocket();
    const app = testApp(() => s);
    app.start();
    s.close();
    expect(app.link).toBe('reconnecting');
    expect(app.everOpen).toBe(false);
    expect(pill(app.link, app.objs, app.live, null, app.everOpen).label).toBe('Cannot connect');
    app.stop();
    const s2 = new FakeSocket();
    const app2 = openApp(s2);
    s2.close();
    expect(app2.everOpen).toBe(true);
    expect(pill(app2.link, app2.objs, app2.live, null, app2.everOpen).label).toBe('Disconnected');
    app2.stop();
  });
});

describe('App: a part that throws, and the failures kept', () => {
  it('a throwing port does not stop the others or escape the socket handler; its error goes to its owner', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    await serve(s);
    const errors: unknown[] = [];
    let armed = false;
    let seen = 0;
    const quiet = console.error;
    console.error = () => {};
    try {
      app.attach(
        {
          objects: () => {
            if (armed) throw new Error('panel model bug');
          },
          note: () => {
            if (armed) throw new Error('note bug');
          },
        },
        { toolhead: null },
        (e) => errors.push(e),
      );
      app.attach({ objects: () => seen++, note: () => seen++ }, { 'fans.*': null });
      await serve(s);
      armed = true;
      const before = seen;
      expect(() => s.push({ topic: 'objects', data: { seq: 50, generation: LIST.generation, changed: { daemon: { queue_pending: 3 } }, added: [], removed: [] } })).not.toThrow();
      expect(seen).toBe(before + 2);
      expect(errors.map((e) => (e as Error).message)).toEqual(['panel model bug', 'note bug']);
      // A port that throws when attached still returns its detach.
      const detach = app.attach({ change: () => { throw new Error('at once'); } }, { job: null }, (e) => errors.push(e));
      expect(typeof detach).toBe('function');
      expect(errors.at(-1)).toMatchObject({ message: 'at once' });
    } finally {
      console.error = quiet;
    }
  });

  it('keeps a refusal until dismissed or until the same method is sent again, one per method', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    await serve(s);
    const r = app.run('machine.recover', {});
    s.refuse('machine.recover', 'refused', 'nope');
    await r;
    const h = app.run('heater.set_target', { heater: 'bed', target: 400 });
    s.refuse('heater.set_target', 'out-of-range', 'too hot');
    await h;
    expect(app.failures.map((f) => f.method)).toEqual(['machine.recover', 'heater.set_target']);
    // Another panel's request (the stop included) leaves both.
    const e = app.estop();
    s.answer('estop', fixture.results.estop);
    await e;
    expect(app.failures).toHaveLength(2);
    // The same method again supersedes its own.
    const r2 = app.run('machine.recover', {});
    expect(app.failures.map((f) => f.method)).toEqual(['heater.set_target']);
    s.refuse('machine.recover', 'refused', 'still no');
    await r2;
    expect(app.failures.map((f) => [f.method, f.message])).toEqual([
      ['heater.set_target', 'out-of-range: too hot'],
      ['machine.recover', 'refused: still no'],
    ]);
    app.dismiss(app.failures[0]);
    expect(app.failures.map((f) => f.method)).toEqual(['machine.recover']);
    app.stop();
    expect(app.failures).toEqual([]);
  });

  it('drops the kept failures once the machine is up after a fault or a reload, but not the stop\'s', async () => {
    const s = new FakeSocket();
    const app = openApp(s);
    const now = async (summary: string) => {
      s.push(delta({ daemon: { summary } as never }));
      await tick();
    };
    await serve(s, { daemon: { ...ALL.daemon, summary: 'idle' } as never });
    for (const down of ['faulted', 'connecting']) {
      app.refuse('gcode.run', 'fault: heater bed');
      app.refuse('estop', 'not connected');
      await now('printing');
      await now('idle');
      expect(app.failures, 'a job is no recover').toHaveLength(2);
      await now(down);
      expect(app.failures, down).toHaveLength(2);
      await now('idle');
      expect(app.failures.map((f) => f.method), down).toEqual(['estop']);
    }
  });

  it('an exclude refused after its panel is gone still reaches the banner', async () => {
    const { ExcludeModel } = await import('../control/exclude.svelte');
    const s = new FakeSocket();
    const app = openApp(s);
    const m = new ExcludeModel(app);
    m.start();
    await serve(s);
    m.objects = { job: 'j1', objects: [] } as never;
    (m as unknown as { pick: unknown }).pick = { job: 'j1', name: 'a' };
    (m as unknown as { objectsKey: string }).objectsKey = 'j1|1';
    Object.defineProperty(m, 'job', { get: () => ({ id: 'j1' }) });
    const p = m.confirmExclude();
    expect(s.of('job.exclude_object')).toHaveLength(1);
    m.stop();
    s.refuse('job.exclude_object', 'state', 'the job has changed');
    await p;
    expect(app.failure).toMatchObject({ kind: 'refused', method: 'job.exclude_object' });
  });
});
