// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Test helpers for pages on the object store: answer a page's
// `objects.list` and `objects.subscribe` on a fake socket, push deltas.
import fixture from './fixture.json';
import type { JobStatus, ObjectsGetResult, ObjectsListResult, ObjectValue, Selection } from './types';

export const LIST = fixture.results['objects.list'] as unknown as ObjectsListResult;
/** One object of every kind (the fixture's `objects.get`). */
export const ALL = (fixture.results['objects.get'] as unknown as ObjectsGetResult).objects;

interface Sock {
  sent: { id: number; method: string; params: unknown }[];
  push(v: unknown): void;
}

export const tick = () => new Promise((r) => setTimeout(r, 0));

const lastOf = (s: Sock, m: string) => s.sent.filter((r) => r.method === m).at(-1);

/** The values of `select` in `objects`. */
export function pick(objects: Record<string, ObjectValue>, select: Selection): Record<string, ObjectValue> {
  if ('*' in select) return { ...objects };
  const out: Record<string, ObjectValue> = {};
  for (const [id, f] of Object.entries(select)) {
    const v = objects[id];
    if (v) out[id] = f === null ? v : Object.fromEntries(f.map((k) => [k, v[k]]));
  }
  return out;
}

/** The kind of a collection member the fixture does not list. */
const MEMBER_KIND: Record<string, string> = { heaters: 'heater', fans: 'fan', sensors: 'sensor', toolheads: 'toolhead', steppers: 'stepper', leds: 'led', devices: 'device', probes: 'probe' };

/** Answer the page's `objects.list`, then its `objects.subscribe` with the
 *  fixture's objects, `over` replacing whole objects. A collection member
 *  of `over` the fixture does not have (`heaters.melt`) is listed too. */
export async function serve(s: Sock, over: Record<string, ObjectValue> = {}, seq = 10): Promise<void> {
  await tick();
  const l = lastOf(s, 'objects.list');
  if (!l) throw new Error('the page did not list the objects');
  const extra = Object.keys(over)
    .filter((id) => !LIST.objects.some((o) => o.id === id) && MEMBER_KIND[id.split('.')[0]])
    .map((id) => ({ id, kind: MEMBER_KIND[id.split('.')[0]] }));
  s.push({ id: l.id, result: extra.length ? { ...LIST, objects: [...LIST.objects, ...extra] } : LIST });
  await tick();
  const sub = lastOf(s, 'objects.subscribe');
  if (!sub) throw new Error('the page did not subscribe');
  const select = (sub.params as { select: Selection }).select;
  s.push({ id: sub.id, result: { seq, generation: LIST.generation, objects: pick({ ...ALL, ...over }, select) } });
  await tick();
}

let next = 1000;

/** A notification of topic `objects` changing `changed`. */
export function delta(changed: Record<string, ObjectValue>, more: { added?: string[]; removed?: string[]; generation?: number } = {}) {
  return {
    topic: 'objects',
    data: { seq: ++next, generation: more.generation ?? LIST.generation, changed, added: more.added ?? [], removed: more.removed ?? [] },
  };
}

/** The `job` object for a job status (null: no job). */
export function jobObj(j: JobStatus | null): ObjectValue {
  const empty: Record<string, unknown> = Object.fromEntries(Object.keys(ALL.job).map((k) => [k, null]));
  return j === null ? { ...empty, state: 'none' } : { ...empty, ...j };
}
