// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from './api/client';
import { ANSWER_MS, CONNECT_MS, ReconnectingSocket, serverAnswers, type SocketLike } from './socket';

class FakeSocket implements SocketLike {
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  closed = false;
  send(): void {}
  close(): void {
    this.closed = true;
    this.onclose?.();
  }
  open(): void {
    this.onopen?.();
  }
}

describe('reconnecting socket', () => {
  it('reconnects after the backoff and stops for good', () => {
    vi.useFakeTimers();
    const sockets: FakeSocket[] = [];
    const seen: string[] = [];
    const sock = new ReconnectingSocket(
      {
        open: () => seen.push('open'),
        message: (d) => seen.push(d),
        close: () => seen.push('close'),
        change: () => seen.push(`link:${sock.link}`),
      },
      'ws://test/ws',
      () => {
        const s = new FakeSocket();
        sockets.push(s);
        return s;
      },
    );
    sock.start();
    expect(sockets.length).toBe(1);
    sockets[0].open();
    expect(sock.link).toBe('open');
    expect(sock.attempt).toBe(0);
    sockets[0].onmessage?.({ data: 'x' });
    sockets[0].close();
    expect(sock.link).toBe('reconnecting');
    expect(sock.attempt).toBe(1);
    expect(seen).toContain('x');
    expect(seen).toContain('close');
    vi.advanceTimersByTime(500);
    expect(sockets.length).toBe(2);
    sock.stop();
    expect(sockets[1].closed).toBe(true);
    vi.advanceTimersByTime(60_000);
    expect(sockets.length).toBe(2);
    vi.useRealTimers();
  });
  it('does not report a lost connection when the page stops it', () => {
    const sockets: FakeSocket[] = [];
    const seen: string[] = [];
    const sock = new ReconnectingSocket(
      { open: () => {}, message: () => {}, close: () => seen.push('close'), change: () => {} },
      'ws://test/ws',
      () => {
        const s = new FakeSocket();
        sockets.push(s);
        return s;
      },
    );
    sock.start();
    sockets[0].open();
    sock.stop();
    // FakeSocket.close() fires onclose at once.
    expect(sockets[0].closed).toBe(true);
    expect(seen).toEqual([]);
    expect(sock.ws).toBeNull();
  });
  it('says closed after stop, also while it was reconnecting, and connecting after start', () => {
    vi.useFakeTimers();
    const sockets: FakeSocket[] = [];
    const links: string[] = [];
    const sock = new ReconnectingSocket(
      { open: () => {}, message: () => {}, close: () => {}, change: () => links.push(sock.link) },
      'ws://test/ws',
      () => {
        const s = new FakeSocket();
        sockets.push(s);
        return s;
      },
    );
    sock.start();
    sockets[0].open();
    sock.stop();
    expect(sock.link).toBe('closed');
    expect(links).toEqual(['connecting', 'open', 'closed']);
    // A lost connection, then a stop before the retry (a removed token).
    sock.start();
    sockets[1].open();
    sockets[1].close();
    expect(sock.link).toBe('reconnecting');
    sock.stop();
    expect(sock.link).toBe('closed');
    expect(sock.attempt).toBe(0);
    vi.advanceTimersByTime(60_000);
    expect(sockets.length).toBe(2);
    expect(sock.link).toBe('closed');
    vi.useRealTimers();
  });
});

describe('reconnecting with a check', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  function setup(ready?: () => Promise<boolean>) {
    vi.useFakeTimers();
    const sockets: FakeSocket[] = [];
    let closes = 0;
    const sock = new ReconnectingSocket(
      { open: () => {}, message: () => {}, close: () => closes++, change: () => {} },
      'ws://test/ws',
      () => {
        const s = new FakeSocket();
        sockets.push(s);
        return s;
      },
      ready,
    );
    return { sock, sockets, closes: () => closes };
  }

  it('opens no socket while the server is away, and one as soon as it answers', async () => {
    let up = false;
    const ready = vi.fn(async () => up);
    const { sock, sockets } = setup(ready);
    sock.start();
    // The first connection is not checked.
    expect(ready).not.toHaveBeenCalled();
    sockets[0].open();
    sockets[0].close();
    await vi.advanceTimersByTimeAsync(80_000);
    expect(ready.mock.calls.length).toBeGreaterThan(8);
    expect(sockets.length).toBe(1);
    expect(sock.link).toBe('reconnecting');
    up = true;
    await vi.advanceTimersByTimeAsync(8000);
    expect(sockets.length).toBe(2);
    sockets[1].open();
    expect(sock.link).toBe('open');
    expect(sock.attempt).toBe(0);
  });

  it('drops a check that a stop, or a stop and a start, overtook', async () => {
    const answers: ((up: boolean) => void)[] = [];
    const { sock, sockets } = setup(() => new Promise((r) => answers.push(r)));
    sock.start();
    sockets[0].close();
    await vi.advanceTimersByTimeAsync(500);
    expect(answers.length).toBe(1);
    sock.stop();
    sock.start();
    expect(sockets.length).toBe(2);
    answers[0](true);
    await vi.advanceTimersByTimeAsync(0);
    expect(sockets.length).toBe(2);
    sockets[1].close();
    await vi.advanceTimersByTimeAsync(500);
    sock.stop();
    answers[1](false);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(sockets.length).toBe(2);
    expect(sock.link).toBe('closed');
  });

  it('gives up an attempt that hangs, once, and leaves an open one alone', async () => {
    const { sock, sockets, closes } = setup();
    sock.start();
    await vi.advanceTimersByTimeAsync(CONNECT_MS);
    expect(sockets[0].closed).toBe(true);
    expect(closes()).toBe(1);
    expect(sock.link).toBe('reconnecting');
    expect(sock.attempt).toBe(1);
    await vi.advanceTimersByTimeAsync(500);
    expect(sockets.length).toBe(2);
    sockets[1].open();
    await vi.advanceTimersByTimeAsync(CONNECT_MS * 3);
    expect(sockets[1].closed).toBe(false);
    expect(sock.link).toBe('open');
  });

  it('takes only a network failure as a server that is away', async () => {
    for (const status of [200, 401, 404, 502]) {
      vi.stubGlobal('fetch', async () => ({ status }));
      expect(await serverAnswers()).toBe(true);
    }
    vi.stubGlobal('fetch', () => Promise.reject(new TypeError('refused')));
    expect(await serverAnswers()).toBe(false);
    // No answer in time: the socket is tried.
    vi.useFakeTimers();
    const hang = vi.fn((_: string, init: RequestInit) => new Promise((_r, no) => init.signal?.addEventListener('abort', () => no(new Error('aborted')))));
    vi.stubGlobal('fetch', hang);
    const p = serverAnswers();
    await vi.advanceTimersByTimeAsync(ANSWER_MS);
    expect(await p).toBe(true);
    // A path without a token check, and no redirect followed to a login
    // page of another origin (which fails as a server that is away does).
    expect(hang.mock.calls[0][0]).toBe('/favicon.svg');
    expect(hang.mock.calls[0][1]).toMatchObject({ credentials: 'same-origin', redirect: 'manual' });
  });

  it('checks the server for the API client of a real page', async () => {
    vi.useFakeTimers();
    const sockets: FakeSocket[] = [];
    vi.stubGlobal('WebSocket', function () {
      const s = new FakeSocket();
      sockets.push(s);
      return s;
    });
    const fetcher = vi.fn(() => Promise.reject(new TypeError('refused')));
    vi.stubGlobal('fetch', fetcher);
    const client = new ApiClient({ hello: () => {}, note: () => {}, change: () => {} }, 'ws://test/api/ws');
    client.start();
    sockets[0].close();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(fetcher.mock.calls.length).toBeGreaterThan(2);
    expect(sockets.length).toBe(1);
    client.stop();
  });
});
