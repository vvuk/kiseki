// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Monitor page's banner: set from the probe after a lost feed,
// cleared when the feed opens, and taken from the latest probe only when
// two answer out of order.
import { describe, expect, it, vi } from 'vitest';
import type { FeedProblem } from './feed';

const h = vi.hoisted(() => ({
  feeds: [] as { link: string; onChange: () => void; onLost: () => void }[],
  probes: [] as ((p: FeedProblem | null) => void)[],
}));

vi.mock('../auth.svelte', () => ({ auth: { lost: () => {} } }));
vi.mock('./feed', async (orig) => ({
  ...(await orig<typeof import('./feed')>()),
  wsUrl: () => 'ws://test/monitor/ws',
  probeFeed: () => new Promise<FeedProblem | null>((r) => h.probes.push(r)),
  Feed: class {
    link = 'connecting';
    constructor(_store: unknown, onChange: () => void, _url: string, onLost: () => void) {
      h.feeds.push(Object.assign(this, { onChange, onLost }));
    }
    start() {}
    stop() {}
  },
}));

import { MonitorView } from './view.svelte';

const gone: FeedProblem = { status: 503, message: 'the monitor failed (x): restart the daemon to get it back' };
const busy: FeedProblem = { status: 503, message: 'too many' };

function rig() {
  h.feeds.length = 0;
  h.probes.length = 0;
  const v = new MonitorView();
  return { v, feed: h.feeds[0] };
}

describe('MonitorView banner', () => {
  it('shows the probe, clears when the feed opens', async () => {
    const { v, feed } = rig();
    feed.onLost();
    h.probes[0](gone);
    await Promise.resolve();
    await Promise.resolve();
    expect(v.away).toEqual(gone);
    feed.link = 'open';
    feed.onChange();
    expect(v.away).toBeNull();
  });

  it('ignores a probe answering after the feed opened', async () => {
    const { v, feed } = rig();
    feed.onLost();
    feed.link = 'open';
    feed.onChange();
    h.probes[0](gone);
    await Promise.resolve();
    await Promise.resolve();
    expect(v.away).toBeNull();
  });

  it('takes the latest probe when two answer out of order', async () => {
    const { v, feed } = rig();
    feed.onLost();
    feed.onLost();
    // The newer answers first, the older after it: the newer stays.
    h.probes[1](busy);
    await Promise.resolve();
    await Promise.resolve();
    h.probes[0](null);
    await Promise.resolve();
    await Promise.resolve();
    expect(v.away).toEqual(busy);
  });
});
