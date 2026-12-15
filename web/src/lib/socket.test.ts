// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it, vi } from 'vitest';
import { ReconnectingSocket, type SocketLike } from './socket';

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
