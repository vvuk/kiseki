// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Test helpers for the calibration view tests: a fake socket, state
// documents and a connected view.
import fixture from '../api/fixture.json';
import { ApiClient, type SocketLike } from '../api/client';
import type { EddyState, StateDoc } from '../api/types';
import { EddyCalView } from './eddy.svelte';

export { fixture };

export class FakeSocket implements SocketLike {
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
export const eddyBase = base.eddy as EddyState;

/** A state document with `eddy` changed. */
export function doc(eddy: Partial<EddyState> | null, over: Partial<StateDoc> = {}): StateDoc {
  return { ...base, summary: 'idle', ...over, eddy: eddy === null ? null : { ...eddyBase, ...eddy } };
}
export const session = (step = 'open') => ({ id: 77, started_by: 2, step });
export const tick = () => new Promise((r) => setTimeout(r, 0));

export function rig() {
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
export async function reread(s: FakeSocket, d: StateDoc) {
  await tick();
  s.answer('state.get', d);
  await tick();
}
