// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The tabs' routes: every tab of the document, the old paths, and a path
// that names no tab (said, not silently the first tab: stage 3 fix round,
// finding 12).
import { describe, expect, it } from 'vitest';
import { defaultLayout } from './lib/panels/layout';
import { missingTab, routeFor, tabRoutes } from './routes';

describe('routes', () => {
  const routes = tabRoutes(defaultLayout());
  it('lead to each tab and from the old paths', () => {
    expect(routes.map((r) => r.path)).toEqual(['/dashboard', '/monitor', '/calibrate']);
    expect(routeFor(routes, '/control').layout).toBe('dashboard');
    expect(routeFor(routes, '/calibration').layout).toBe('calibrate');
    expect(missingTab(routes, '/calibration')).toBeNull();
    expect(missingTab(routes, '')).toBeNull();
    expect(missingTab(routes, '/')).toBeNull();
  });
  it('say a path that names no tab', () => {
    const only = routes.filter((r) => r.layout === 'dashboard');
    expect(missingTab(only, '/calibration')).toBe('calibration');
    expect(missingTab(routes, '/garage')).toBe('garage');
    expect(routeFor(routes, '/garage').layout).toBe('dashboard');
  });
});
