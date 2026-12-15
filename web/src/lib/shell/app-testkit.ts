// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Test helper: the app's one connection on fake sockets.
import fixture from '../api/fixture.json';
import { ApiClient, type SocketLike } from '../api/client';
import { App } from './app.svelte';

/** An `App` whose sockets come from `make` (no login handling). */
export function testApp(make: () => SocketLike, authLost: () => void = () => {}): App {
  return new App((h) => new ApiClient(h, 'ws://test/api/ws', make), authLost);
}

/** Started on `s`, opened and greeted with the fixture's hello. */
export function openApp(s: SocketLike & { push(v: unknown): void }, authLost?: () => void): App {
  const app = testApp(() => s, authLost);
  app.start();
  s.onopen?.();
  s.push(fixture.hello);
  return app;
}
