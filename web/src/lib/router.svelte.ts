// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A small hash router: `#/monitor`, later `#/control`, `#/config`. Hash
// routing needs nothing from the server, which serves one index.html.
class Router {
  path = $state(current());
  constructor() {
    addEventListener('hashchange', () => (this.path = current()));
  }
}

/** The path the address holds now (the router follows it on `hashchange`). */
export function current(): string {
  const h = location.hash.replace(/^#/, '');
  return h.startsWith('/') ? h.split('?')[0] : '/';
}

export const router = new Router();
