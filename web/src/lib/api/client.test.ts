// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import fixture from './fixture.json';
import { ApiClient, ApiFailure, apiProblem, apiUrl, parseMessage, type SocketLike } from './client';
import type { Hello, Notification } from './types';

class FakeSocket implements SocketLike {
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  sent: { id: number; method: string; params: unknown }[] = [];
  closed = false;
  send(data: string): void {
    this.sent.push(JSON.parse(data));
  }
  close(): void {
    this.closed = true;
    this.onclose?.();
  }
  open(): void {
    this.onopen?.();
    this.push(fixture.hello);
  }
  push(v: unknown): void {
    this.onmessage?.({ data: JSON.stringify(v) });
  }
}

function rig() {
  const sockets: FakeSocket[] = [];
  const seen = { hellos: [] as Hello[], notes: [] as Notification[], changes: 0 };
  const client = new ApiClient(
    { hello: (h) => seen.hellos.push(h), note: (n) => seen.notes.push(n), change: () => seen.changes++ },
    'ws://test/api/ws',
    () => {
      const s = new FakeSocket();
      sockets.push(s);
      return s;
    },
  );
  return { client, sockets, seen };
}

describe('api messages', () => {
  it('reads every message of the Rust fixture', () => {
    expect(parseMessage(JSON.stringify(fixture.hello))).toMatchObject({ type: 'hello', api: 0 });
    for (const [topic, n] of Object.entries(fixture.notifications)) {
      expect(parseMessage(JSON.stringify(n))).toMatchObject({ topic });
    }
    expect(parseMessage(JSON.stringify(fixture.response))).toMatchObject({ id: 7 });
    expect(Object.keys(fixture.requests).sort()).toEqual([...fixture.hello.methods].sort());
  });
  it('refuses what is not a message', () => {
    for (const t of ['{nope', '[1]', '"x"', '{"topic":"weather","data":{}}', '{"topic":"state"}', '{"result":1}']) {
      expect(parseMessage(t)).toBeNull();
    }
    expect(parseMessage('{"id":null,"error":{"code":"bad-request","message":"x","summary":null}}')).not.toBeNull();
  });
  it('names another API version', () => {
    const h = fixture.hello as Hello;
    expect(apiProblem(h)).toBeNull();
    expect(apiProblem({ ...h, api: 3 })).toMatch(/version 3/);
  });
  it('builds the WebSocket address from the page', () => {
    expect(apiUrl({ protocol: 'http:', host: '127.0.0.1:8780' })).toBe('ws://127.0.0.1:8780/api/ws');
    expect(apiUrl({ protocol: 'https:', host: 'printer.lan' })).toBe('wss://printer.lan/api/ws');
  });
});

describe('api client', () => {
  it('matches answers to requests by id', async () => {
    const { client, sockets, seen } = rig();
    client.start();
    const s = sockets[0];
    await expect(client.call('estop', {})).rejects.toMatchObject({ code: 'io' });
    s.open();
    expect(client.link).toBe('open');
    expect(seen.hellos.length).toBe(1);
    const a = client.call('gcode.run', { line: 'M114' });
    const b = client.call('job.start', { file: 'x.gcode' });
    expect(s.sent.map((r) => r.method)).toEqual(['gcode.run', 'job.start']);
    // Answered out of order, with a notification in between.
    s.push({ id: s.sent[1].id, error: { code: 'state', message: 'printing', summary: 'printing' } });
    s.push(fixture.notifications.event);
    s.push({ id: s.sent[0].id, result: fixture.results['gcode.run'] });
    await expect(a).resolves.toEqual(fixture.results['gcode.run']);
    const e = await b.catch((x: unknown) => x);
    expect(e).toBeInstanceOf(ApiFailure);
    expect(e).toMatchObject({ code: 'state', summary: 'printing', message: 'printing' });
    expect(seen.notes.map((n) => n.topic)).toEqual(['event']);
    // An answer nobody waits for and an answer without an id are ignored.
    s.push({ id: 999, result: {} });
    s.push({ id: null, error: { code: 'bad-request', message: 'x', summary: null } });
    client.stop();
  });
  it('fails what was pending and subscribes again after a reconnect', async () => {
    const { client, sockets } = rig();
    client.subscribe(['console', 'event']);
    client.start();
    sockets[0].open();
    expect(sockets[0].sent).toEqual([{ id: 1, method: 'subscribe', params: { topics: ['console', 'event'] } }]);
    client.subscribe(['job']);
    expect(sockets[0].sent[1].params).toEqual({ topics: ['job'] });
    const lost = client.call('machine.home', { axes: [] });
    sockets[0].close();
    // Sent, the answer lost: the daemon may have acted on it.
    await expect(lost).rejects.toMatchObject({ code: 'io', delivery: 'lost' });
    // Nothing to send on: never sent.
    await expect(client.call('machine.home', { axes: [] })).rejects.toMatchObject({ code: 'io', delivery: 'unsent' });
    expect(client.link).toBe('reconnecting');
    expect(client.attempt).toBe(1);
    client.stop();
    // The next connection (as the retry timer would open it).
    client.start();
    sockets[1].open();
    const again = sockets[1].sent.filter((r) => r.method === 'subscribe');
    expect(again.map((r) => r.params)).toEqual([{ topics: ['console', 'event', 'job'] }]);
    client.stop();
    expect(sockets[1].closed).toBe(true);
  });
  it('fails a pending call as closed by the page when it stops', async () => {
    const { client, sockets } = rig();
    client.start();
    sockets[0].open();
    const pending = client.call('machine.home', { axes: [] });
    // FakeSocket.close() fires onclose at once; the page's reason wins.
    client.stop();
    expect(sockets[0].closed).toBe(true);
    await expect(pending).rejects.toMatchObject({ code: 'io', message: 'the page closed the connection', delivery: 'lost' });
    // Stopped by the page: `closed`, not connecting or reconnecting.
    expect(client.link).toBe('closed');
  });
});
