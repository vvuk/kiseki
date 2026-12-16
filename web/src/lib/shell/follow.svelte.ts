// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// How the page follows its server (App.svelte calls it at init; tests in
// an effect root). The API socket runs unless a login is known to be
// needed, whatever `/api/auth` answers: a `404`, a `5xx` or a network
// error never stops it. Whether the page plays a recording is the
// monitor feed's own statement (`FeedStatus.recording`): on a `404` the
// feed is asked (`probe`); any auth status, or the API socket opening
// (`App`), drops it for good (`FeedStatus.apiSeen`).
import { untrack } from 'svelte';
import type { Auth } from '../auth.svelte';
import type { FeedStatus } from '../monitor/feed-status.svelte';
import type { App } from './app.svelte';

export function followServer(
  app: Pick<App, 'followAuth'>,
  auth: Pick<Auth, 'needed' | 'notFound' | 'answers'>,
  feed: FeedStatus,
  probe: () => void,
  loc: { hash: string } = location,
): void {
  $effect(() => {
    const needed = auth.needed;
    untrack(() => app.followAuth(needed));
  });
  // `/api/auth` answered `404` (a proxy without its daemon, or `ks-printer
  // replay`): ask the feed what it is, unless it said so already or a
  // printer API has answered this page (then the feed counts for
  // nothing).
  $effect(() => {
    if (auth.notFound > 0 && !untrack(() => feed.recording || feed.apiSeen)) untrack(probe);
  });
  // An auth status is the printer API answering: no recording any more.
  $effect(() => {
    if (auth.answers > 0) untrack(() => feed.apiAnswered());
  });
  // A recording opens on the Monitor tab (a page opened without a tab
  // named in its address).
  $effect(() => {
    if (feed.recording && /^#?\/?$/.test(untrack(() => loc.hash))) untrack(() => (loc.hash = '#/monitor'));
  });
}
