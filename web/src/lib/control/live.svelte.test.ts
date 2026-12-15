// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The control view's `live` is reactive: a page that reads only it (the
// "values not live" chip) follows the store's subscription, not only a
// change of the link. The same for the eddy calibration view.
import { describe, expect, it } from 'vitest';
import { flushSync } from 'svelte';
import fixture from '../api/fixture.json';
import { ApiClient } from '../api/client';
import { serve } from '../api/objects-testkit';
import { FakeSocket, doc, reread, rig } from '../calibration/testkit';
import { ControlView } from './view.svelte';

describe('ControlView.live', () => {
  it('follows the subscription', async () => {
    const s = new FakeSocket();
    const view = new ControlView(
      (h) => new ApiClient(h, 'ws://test/api/ws', () => s),
      undefined,
      () => {},
    );
    const seen: boolean[] = [];
    const stop = $effect.root(() => {
      $effect(() => {
        seen.push(view.live);
      });
    });
    flushSync();
    view.start();
    s.onopen?.();
    s.push(fixture.hello);
    flushSync();
    expect(seen.at(-1)).toBe(false);
    await serve(s);
    flushSync();
    expect(seen.at(-1)).toBe(true);
    s.close();
    flushSync();
    expect(seen.at(-1)).toBe(false);
    stop();
    view.stop();
  });
});

describe('EddyCalView.live', () => {
  it('follows the subscription', async () => {
    const seen: boolean[] = [];
    const { view, s } = rig();
    const stop = $effect.root(() => {
      $effect(() => {
        seen.push(view.live);
      });
    });
    flushSync();
    expect(seen.at(-1)).toBe(false);
    await reread(s, doc(null));
    flushSync();
    expect(seen.at(-1)).toBe(true);
    stop();
    view.stop();
  });
});
