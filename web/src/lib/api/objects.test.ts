// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it, vi } from 'vitest';
import fixture from './fixture.json';
import { jobStatus, mergeValue, ObjectStore, selection, type Call } from './objects';
import type { HeaterObj, JobObj, ObjectsDelta, ObjectsGetResult, ObjectsListResult, ObjectValue, ToolheadObj } from './types';

const LIST = fixture.results['objects.list'] as unknown as ObjectsListResult;
const ALL = (fixture.results['objects.get'] as unknown as ObjectsGetResult).objects;

/** A fake request function: every call waits until the test answers it. */
function fake() {
  const calls: { method: string; params: unknown; resolve(v: unknown): void; reject(e: Error): void }[] = [];
  const call = ((method: string, params: unknown) =>
    new Promise((resolve, reject) => {
      calls.push({ method, params, resolve, reject });
    })) as unknown as Call;
  const open = (m: string) => calls.filter((c) => c.method === m);
  return { call, calls, open, last: (m: string) => open(m).at(-1)! };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

/** The values of `select` from `objects` (every field or the paths). */
function pick(objects: Record<string, ObjectValue>, select: Record<string, string[] | null>): Record<string, ObjectValue> {
  const out: Record<string, ObjectValue> = {};
  for (const [id, f] of Object.entries(select)) {
    const v = objects[id];
    if (!v) continue;
    out[id] = f === null ? v : Object.fromEntries(f.map((k) => [k, v[k]]));
  }
  return out;
}

/** A store connected and subscribed to `want` with the fixture's objects. */
async function rig(want: Record<string, string[] | null> = { '*': null }) {
  const f = fake();
  let changes = 0;
  const store = new ObjectStore(f.call, () => changes++);
  store.want('page', want);
  expect(f.calls.length).toBe(0); // not connected yet
  store.connect();
  f.last('objects.list').resolve(LIST);
  await tick();
  const sub = f.last('objects.subscribe');
  const select = (sub.params as { select: Record<string, string[] | null> }).select;
  const objects = '*' in select ? ALL : pick(ALL, select);
  sub.resolve({ seq: 10, generation: LIST.generation, objects });
  await tick();
  return { store, f, changes: () => changes, select };
}

const delta = (d: Partial<ObjectsDelta>): ObjectsDelta => ({ seq: 11, generation: LIST.generation, changed: {}, added: [], removed: [], ...d });

describe('object store', () => {
  it('full values, then deltas member by member; arrays whole; null leaves', async () => {
    const { store, changes } = await rig();
    expect(store.live).toBe(true);
    const v0 = store.view;
    expect(v0.generation).toBe(LIST.generation);
    expect(v0.get<HeaterObj>('heaters.bed')?.temp).toBe(59.8);
    // The daemon's order (objects.list), not the wire's sorted keys.
    expect(v0.ids).toEqual(LIST.objects.map((o) => o.id));
    const before = changes();
    store.onDelta(
      delta({
        changed: {
          'heaters.bed': { temp: 61, target: null },
          toolhead: { live_position: { x: 120 } },
          job: { excluded_objects: ['a', 'b'] },
        },
      }),
    );
    expect(changes()).toBe(before + 1);
    const v = store.view;
    expect(v).not.toBe(v0); // a new look; the old one is unchanged
    expect(v0.get<HeaterObj>('heaters.bed')?.temp).toBe(59.8);
    const bed = v.get<HeaterObj>('heaters.bed')!;
    expect(bed.temp).toBe(61);
    expect(bed.target).toBeNull();
    expect(bed.duty).toBe((ALL['heaters.bed'] as unknown as HeaterObj).duty);
    const th = v.get<ToolheadObj>('toolhead')!;
    expect(th.live_position).toEqual({ ...(ALL.toolhead as unknown as ToolheadObj).live_position, x: 120 });
    expect(v.get<JobObj>('job')?.excluded_objects).toEqual(['a', 'b']);
    // A structured field that becomes null, and comes back.
    store.onDelta(delta({ seq: 12, changed: { machine: { mesh_correction: null } } }));
    expect(store.view.get<{ mesh_correction: unknown }>('machine')?.mesh_correction).toBeNull();
    store.onDelta(delta({ seq: 13, changed: { machine: { mesh_correction: { x: 1, y: 2 } } } }));
    expect(store.view.get<{ mesh_correction: unknown }>('machine')?.mesh_correction).toEqual({ x: 1, y: 2 });
    // An old or repeated delta changes nothing.
    const v13 = store.view;
    store.onDelta(delta({ seq: 13, changed: { 'heaters.bed': { temp: 1 } } }));
    expect(store.view).toBe(v13);
  });

  it('a full active-toolhead delta replaces every selected field', async () => {
    const { store } = await rig();
    const t1 = { ...(ALL.toolhead as unknown as ToolheadObj), id: 'toolheads.t1', live_position: { x: null, y: null, z: null } };
    store.onDelta(delta({ changed: { toolhead: t1 as unknown as ObjectValue } }));
    expect(store.view.get<ToolheadObj>('toolhead')).toEqual(t1);
  });

  it('added and removed ids; a new generation lists and subscribes again', async () => {
    const { store, f } = await rig({ 'fans.*': null, daemon: ['summary'] });
    expect(store.view.members('fans').map((m) => m.name)).toEqual(['part']);
    const list2: ObjectsListResult = {
      generation: LIST.generation + 1,
      objects: [...LIST.objects.filter((o) => o.id !== 'fans.part'), { id: 'fans.aux', kind: 'fan' }, { id: 'fans.zz', kind: 'fan' }],
    };
    store.onDelta(delta({ generation: list2.generation, removed: ['fans.part'], added: ['fans.aux'], changed: { 'fans.aux': { duty: 0.5, forced: false } } }));
    expect(store.view.has('fans.part')).toBe(false);
    expect(store.view.members('fans')).toEqual([{ name: 'aux', value: { duty: 0.5, forced: false } }]);
    expect(store.view.generation).toBe(list2.generation);
    // `fans.*` names other ids now: listed and subscribed again.
    expect(f.open('objects.list').length).toBe(2);
    f.last('objects.list').resolve(list2);
    await tick();
    const sub = f.last('objects.subscribe');
    expect(f.open('objects.subscribe').length).toBe(2);
    expect((sub.params as { select: unknown }).select).toEqual({ 'fans.aux': null, 'fans.zz': null, daemon: ['summary'] });
    // Deltas of the old selection before the answer are dropped.
    expect(store.live).toBe(false);
    const v = store.view;
    store.onDelta(delta({ seq: 12, generation: list2.generation, changed: { 'fans.aux': { duty: 0.9 } } }));
    expect(store.view).toBe(v);
    sub.resolve({ seq: 14, generation: list2.generation, objects: { 'fans.aux': { duty: 0.7, forced: false }, 'fans.zz': { duty: 0, forced: false }, daemon: { summary: 'idle' } } });
    await tick();
    expect(store.live).toBe(true);
    expect(store.view.members<{ duty: number }>('fans').map((m) => [m.name, m.value.duty])).toEqual([
      ['aux', 0.7],
      ['zz', 0],
    ]);
  });

  it('wants merge into one selection; a change subscribes again, the same one does not', async () => {
    const { store, f, select } = await rig({ daemon: ['summary'], 'heaters.*': ['temp'] });
    expect(select).toEqual({ daemon: ['summary'], 'heaters.bed': ['temp'] });
    store.want('plate', { job: null, 'heaters.*': ['target'], 'calibration.nope': null });
    await tick();
    expect(f.open('objects.list').length).toBe(1); // the list is kept
    const sub = f.last('objects.subscribe');
    expect((sub.params as { select: unknown }).select).toEqual({ daemon: ['summary'], 'heaters.bed': ['temp', 'target'], job: null });
    sub.resolve({ seq: 20, generation: LIST.generation, objects: {} });
    await tick();
    // The same want again: nothing sent.
    store.want('plate', { job: null, 'heaters.*': ['target'] });
    await tick();
    expect(f.open('objects.subscribe').length).toBe(2);
    // Dropping every want unsubscribes.
    store.drop('plate');
    await tick();
    f.last('objects.subscribe').resolve({ seq: 21, generation: LIST.generation, objects: {} });
    await tick();
    store.drop('page');
    await tick();
    expect(f.open('objects.unsubscribe').length).toBe(1);
  });

  it('reconnect: subscribes again and replaces the values; no resume', async () => {
    const { store, f } = await rig({ 'heaters.*': null });
    store.disconnect();
    expect(store.live).toBe(false);
    // A delta of the old connection cannot apply.
    const v = store.view;
    store.onDelta(delta({ seq: 50, changed: { 'heaters.bed': { temp: 1 } } }));
    expect(store.view).toBe(v);
    // The values stay on show until the new snapshot.
    expect(store.view.get<HeaterObj>('heaters.bed')?.temp).toBe(59.8);
    store.connect();
    f.last('objects.list').resolve(LIST);
    await tick();
    // A restarted daemon counts from 1 again: the snapshot is taken as is.
    f.last('objects.subscribe').resolve({ seq: 1, generation: 1, objects: { 'heaters.bed': { ...ALL['heaters.bed'], temp: 30 } } });
    await tick();
    expect(store.live).toBe(true);
    expect(store.view.get<HeaterObj>('heaters.bed')?.temp).toBe(30);
    expect(store.view.generation).toBe(1);
    store.onDelta(delta({ seq: 2, generation: 1, changed: { 'heaters.bed': { temp: 31 } } }));
    expect(store.view.get<HeaterObj>('heaters.bed')?.temp).toBe(31);
  });

  it('a refused subscribe is shown; an answer for a superseded request is dropped', async () => {
    const f = fake();
    const store = new ObjectStore(f.call);
    store.want('a', { daemon: null });
    store.connect();
    f.last('objects.list').resolve(LIST);
    await tick();
    const first = f.last('objects.subscribe');
    store.want('b', { job: null });
    await tick();
    const second = f.last('objects.subscribe');
    expect(second).not.toBe(first);
    first.resolve({ seq: 5, generation: 2, objects: { daemon: ALL.daemon } });
    await tick();
    expect(store.live).toBe(false);
    second.reject(new Error('bad-request: unknown object `job`'));
    await tick();
    expect(store.error).toMatch(/unknown object/);
    // A new connection starts clean.
    store.disconnect();
    store.connect();
    expect(store.error).toBeNull();
  });

  it('a refused subscribe is retried: it lists and subscribes again after a backoff', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    try {
      const flush = () => vi.advanceTimersByTimeAsync(0);
      const f = fake();
      const store = new ObjectStore(f.call);
      store.want('a', { 'heaters.*': null });
      store.connect();
      f.last('objects.list').resolve(LIST);
      await flush();
      f.last('objects.subscribe').reject(new Error('bad-request: unknown object `heaters.bed`'));
      await flush();
      expect(store.live).toBe(false);
      expect(store.error).toMatch(/unknown object/);
      // The backoff passes: the store lists again, then subscribes again.
      await vi.advanceTimersByTimeAsync(600);
      expect(f.open('objects.list').length).toBe(2);
      f.last('objects.list').resolve(LIST);
      await flush();
      expect(f.open('objects.subscribe').length).toBe(2);
      const sub = f.last('objects.subscribe');
      sub.resolve({ seq: 10, generation: LIST.generation, objects: ALL });
      await flush();
      expect(store.live).toBe(true);
      expect(store.error).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('dropping a want while its subscribe is in flight unsubscribes and applies no leaked delta', async () => {
    const f = fake();
    const store = new ObjectStore(f.call);
    store.want('a', { 'heaters.*': null });
    store.connect();
    f.last('objects.list').resolve(LIST);
    await tick();
    const sub = f.last('objects.subscribe');
    store.drop('a');
    await tick();
    // The daemon is told to unsubscribe even though the answer was pending.
    expect(f.open('objects.unsubscribe').length).toBe(1);
    // The superseded answer is dropped, and a leaked delta of the old
    // selection is not applied as a bare partial object.
    sub.resolve({ seq: 5, generation: LIST.generation, objects: { 'heaters.bed': ALL['heaters.bed'] } });
    await tick();
    store.onDelta(delta({ seq: 6, changed: { 'heaters.bed': { temp: 70 } } }));
    expect(store.view.ids).toEqual([]);
    expect(store.view.has('heaters.bed')).toBe(false);
  });

  it('a generation change between the list and the subscribe answer lists again', async () => {
    const f = fake();
    const store = new ObjectStore(f.call);
    store.want('a', { 'fans.*': null });
    store.connect();
    f.last('objects.list').resolve(LIST);
    await tick();
    // The daemon reloaded (added fans.aux) before it took the subscribe:
    // the answer is at generation+1 for the ids expanded from the old list.
    const list2 = { generation: LIST.generation + 1, objects: [...LIST.objects, { id: 'fans.aux', kind: 'fan' }] };
    f.last('objects.subscribe').resolve({ seq: 9, generation: list2.generation, objects: { 'fans.part': ALL['fans.part'], 'fans.aux': { duty: 0.1, forced: false } } });
    await tick();
    // The mismatch is noticed: the store lists and subscribes again, so the
    // new collection member appears.
    expect(f.open('objects.list').length).toBe(2);
    f.last('objects.list').resolve(list2);
    await tick();
    const sub = f.last('objects.subscribe');
    expect((sub.params as { select: unknown }).select).toEqual({ 'fans.part': null, 'fans.aux': null });
    sub.resolve({ seq: 10, generation: list2.generation, objects: { 'fans.part': ALL['fans.part'], 'fans.aux': { duty: 0.2, forced: false } } });
    await tick();
    expect(store.view.members('fans').map((m) => m.name)).toEqual(['part', 'aux']);
  });
});

describe('object helpers', () => {
  it('merge leaves both inputs alone', () => {
    const a = { p: { x: 1, y: 2 }, c: [1, 2] };
    const m = mergeValue(a, { p: { x: 3 }, c: [9] });
    expect(m).toEqual({ p: { x: 3, y: 2 }, c: [9] });
    expect(a).toEqual({ p: { x: 1, y: 2 }, c: [1, 2] });
    expect(mergeValue({ p: { x: 1 } }, { p: null })).toEqual({ p: null });
  });

  it('`*` selects everything; unknown ids are left out', () => {
    expect(selection([{ daemon: null }, { '*': null }], LIST)).toEqual({ '*': null });
    expect(selection([{ nothing: null, 'fans.*': ['duty'] }], LIST)).toEqual({ 'fans.part': ['duty'] });
  });

  it('the job object as the pages show it', () => {
    expect(jobStatus(null)).toBeNull();
    const none = { ...(ALL.job as unknown as JobObj), state: 'none' };
    expect(jobStatus(none)).toBeNull();
    const j = jobStatus(ALL.job as unknown as JobObj)!;
    expect(j.name).toBe('benchy.gcode');
    expect(j.excluded_objects).toEqual(['a']);
    const sparse = jobStatus({ ...(ALL.job as unknown as JobObj), line: null, excluded_objects: null })!;
    expect(sparse.line).toBe(0);
    expect(sparse.excluded_objects).toEqual([]);
  });
});

describe('object store: what a reader is handed', () => {
  it('an object held with fewer fields than a want asks for is absent from that want until its snapshot', async () => {
    const { store, f } = await rig({ toolhead: ['homed'], daemon: ['summary'] });
    const jog = { toolhead: ['homed'] };
    const machine = { toolhead: null, daemon: null };
    expect(store.view.narrow(jog).get('toolhead')).toEqual({ homed: (ALL.toolhead as unknown as ToolheadObj).homed });
    store.want('machine', machine);
    // Not live from the moment the want is there.
    expect(store.live).toBe(false);
    await tick();
    // The held `toolhead` has `homed` only: Machine is not handed it.
    expect(store.view.narrow(machine).get('toolhead')).toBeNull();
    expect(store.view.narrow(machine).get('daemon')).toBeNull();
    expect(store.view.narrow(jog).get('toolhead')).not.toBeNull();
    const sub = f.last('objects.subscribe');
    sub.resolve({ seq: 12, generation: LIST.generation, objects: pick(ALL, (sub.params as { select: Record<string, string[] | null> }).select) });
    await tick();
    expect(store.view.narrow(machine).get<ToolheadObj>('toolhead')?.live_position).toEqual((ALL.toolhead as unknown as ToolheadObj).live_position);
    // Only what the want names.
    expect(store.view.narrow(jog).get('daemon')).toBeNull();
    // The same look narrowed twice is the same object (a page can compare).
    expect(store.view.narrow(jog)).toBe(store.view.narrow(jog));
  });

  it('collections and nested paths: a member is handed out when its fields cover the want', async () => {
    const { store } = await rig({ 'heaters.*': ['temp'], toolhead: ['live_position'] });
    expect(store.view.narrow({ 'heaters.*': ['temp'] }).members('heaters').length).toBeGreaterThan(0);
    expect(store.view.narrow({ 'heaters.*': ['temp', 'target'] }).members('heaters')).toEqual([]);
    expect(store.view.narrow({ toolhead: ['live_position.x'] }).get('toolhead')).not.toBeNull();
    expect(store.view.narrow({ '*': null }).ids).toEqual([]);
  });

  it('subscribes once for wants changed together, and not again for the selection in flight', async () => {
    const { store, f } = await rig({ daemon: ['summary'] });
    const before = f.open('objects.subscribe').length;
    store.want('a', { toolhead: null });
    store.want('b', { job: null });
    store.want('c', { toolhead: ['homed'] });
    await tick();
    expect(f.open('objects.subscribe').length).toBe(before + 1);
    // A part remounted with the same want while the answer is on its
    // way, and the same selection asked for again: nothing new is sent.
    store.drop('a');
    store.want('a', { toolhead: null });
    await tick();
    store.want('b', { job: null });
    await tick();
    expect(f.open('objects.subscribe').length).toBe(before + 1);
    const sub = f.last('objects.subscribe');
    sub.resolve({ seq: 12, generation: LIST.generation, objects: pick(ALL, (sub.params as { select: Record<string, string[] | null> }).select) });
    await tick();
    expect(store.live).toBe(true);
  });
});
