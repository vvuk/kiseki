// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The mock daemon for the Setup page in a dev build: `?mock=1` (or
// `?mock=missing|empty|errors|ok`, the daemon's config state to start in;
// `&summary=printing` to try the refusals). Imported only behind
// `import.meta.env.DEV`, so no production bundle carries it.
import shipped from 'virtual:setup-mock-files';
import { MockSetupApi, type Scenario } from './api';
import type { Summary } from '../../lib/api/types';

export function createMock(search: string): MockSetupApi {
  const q = new URLSearchParams(search);
  const m = q.get('mock') ?? '';
  const scenario: Scenario = m === 'empty' || m === 'errors' || m === 'ok' ? m : 'missing';
  const summary = (q.get('summary') as Summary | null) ?? undefined;
  const api = new MockSetupApi(shipped, { scenario, summary, latency: q.has('fast') ? 0 : 40 });
  // From the browser's console: `kisekiSetupMock.touch('printer')` changes
  // the file behind the page (the next save conflicts).
  (globalThis as unknown as { kisekiSetupMock: MockSetupApi }).kisekiSetupMock = api;
  return api;
}
