// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// A header aside shows whole items or none (stage 3 fix round, finding 5:
// "below 150 ms for (" was cut mid-figure).
import { describe, expect, it } from 'vitest';
import { fitAside } from './aside-slot.svelte';

/** An aside whose items are `w` px wide each (jsdom lays nothing out). */
function aside(html: string, w = 50) {
  const a = document.createElement('div');
  a.className = 'aside';
  a.innerHTML = html;
  const need = () => [...a.querySelectorAll('.pair, .stat, [data-aside-item]')].filter((e) => !e.hasAttribute('data-aside-cut')).length * w;
  return { a, need, cut: () => [...a.querySelectorAll('[data-aside-cut]')].map((e) => e.textContent) };
}

describe('fitAside', () => {
  const html = '<span class="pair-group"><b>main</b><span class="pair">now 1</span><span class="pair">least 2</span></span><span class="pair-group"><b>tool</b><span class="pair">now 3</span><span class="pair">below 4</span></span>';
  it('drops whole items from the end, and a group with all of its', () => {
    const x = aside(html);
    expect(fitAside(x.a, () => 200, x.need)).toBe(true);
    expect(x.cut()).toEqual([]);
    expect(x.a.title).toBe('');
    expect(fitAside(x.a, () => 120, x.need)).toBe(true);
    // 4 items of 50 px in 120 px: the last two go, and their group.
    expect(x.cut()).toEqual(['toolnow 3below 4', 'now 3', 'below 4']);
    // The full text is kept in the title.
    expect(x.a.title).toMatch(/below 4/);
    // Room again: everything back.
    expect(fitAside(x.a, () => 400, x.need)).toBe(true);
    expect(x.cut()).toEqual([]);
  });
  it('not even the first item: hidden as a whole, never cut', () => {
    const x = aside(html);
    expect(fitAside(x.a, () => 30, x.need)).toBe(false);
  });
  it('an aside without items is one item', () => {
    const a = document.createElement('div');
    a.innerHTML = '<span>3 fans · 1 LED output</span>';
    expect(fitAside(a, () => 40, () => 90)).toBe(false);
    expect(fitAside(a, () => 100, () => 90)).toBe(true);
  });
});
