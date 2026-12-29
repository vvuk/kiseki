// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Temperatures chart's hover readout and the fans behind the
// temperatures (uPlot replaced by a stub that keeps what it was given).
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { HeatHistory, type Track } from './heat-history.svelte';

type Opts = { series: { label?: string; scale?: string }[]; axes: { scale?: string }[]; hooks: { setCursor: ((u: unknown) => void)[] } };
const made = vi.hoisted(() => [] as unknown[]);
vi.mock('uplot', () => ({
  default: class {
    cursor: { idx: number | null; left: number; top: number } = { idx: null, left: -10, top: -10 };
    over = document.createElement('div');
    constructor(
      public opts: unknown,
      public data: unknown,
    ) {
      made.push(this);
    }
    setData(d: unknown) {
      this.data = d;
    }
    setSize() {}
    destroy() {}
  },
}));
import TempChart from './TempChart.svelte';

beforeEach(() => {
  made.length = 0;
  vi.stubGlobal('ResizeObserver', class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({} as never);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const tr = (kind: Track['kind'], name: string, field: Track['field']) => ({ track: { kind, name, field }, color: '#123456' });

it('reads out every temperature (with its target when on) and fan at the cursor, not hidden series', () => {
  const h = new HeatHistory();
  const now = Date.now() / 1000;
  h.t = [now - 2, now - 1];
  h.cols = new Map([
    ['heater:hotend:temp', [200, 205.04]],
    ['heater:hotend:target', [0, 210]],
    ['sensor:mcu:temp', [40, null]],
    ['sensor:pi:temp', [50, 50]],
    ['fan:hotend:duty', [0, 40]],
    ['fan:case-fan:duty', [0, 100]],
  ]);
  const target = document.createElement('div');
  const c = mount(TempChart, {
    target,
    props: {
      history: h,
      tracks: [tr('heater', 'hotend', 'temp'), tr('heater', 'hotend', 'target'), tr('sensor', 'mcu', 'temp'), tr('sensor', 'pi', 'temp'), tr('fan', 'hotend', 'duty'), tr('fan', 'case-fan', 'duty')],
      span: 600,
      hidden: ['sensor:pi:temp'],
      height: 200,
    },
  });
  flushSync();
  const u = made.at(-1) as { opts: Opts; cursor: { idx: number | null; left: number; top: number } };
  // The fan first (behind), on its own scale with an axis.
  expect(u.opts.series.slice(1).map((s) => s.label)).toEqual(['fan:hotend:duty', 'fan:case-fan:duty', 'heater:hotend:temp', 'heater:hotend:target', 'sensor:mcu:temp']);
  expect(u.opts.series[1].scale).toBe('fan');
  expect(u.opts.axes.map((a) => a.scale)).toContain('fan');

  const tip = () => target.querySelector('[data-testid="temp-readout"]');
  const move = (idx: number | null, left: number) => {
    u.cursor = { idx, left, top: 10 };
    u.opts.hooks.setCursor[0](u);
    flushSync();
  };
  expect(tip()).toBeNull();
  move(1, 50);
  expect([...tip()!.querySelectorAll('.val')].map((r) => r.textContent!.trim())).toEqual(['hotend205.0 / 210.0°', 'mcu–', 'hotend fan40%', 'case-fan100%']);
  // Off: no target.
  move(0, 20);
  expect(tip()!.querySelector('.val')!.textContent!.trim()).toBe('hotend200.0°');
  move(null, -10);
  expect(tip()).toBeNull();
  void unmount(c);
});
