// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Where an overlay of the shell (a top bar popover, the settings) may
// start: under the top bar and under the banners, never over either
// (the emergency stop and the fault banner stay visible and take the
// first click; web/README.md, "The emergency stop and overlays").

/** The lowest bottom edge of the top bar and the banners, px from the
 *  top of the window. */
export function clearTop(): number {
  const bar = document.querySelector('[data-testid="top-bar"]')?.getBoundingClientRect();
  const banners = document.querySelector('[data-testid="banners"]')?.getBoundingClientRect();
  return Math.max(bar?.bottom ?? 0, banners && banners.height > 0 ? banners.bottom : 0, 0);
}

/** Call `cb(clearTop())` now and whenever it may have moved (a resize,
 *  a scroll, a banner coming, going or growing). Returns the stop. */
export function followClearTop(cb: (top: number) => void): () => void {
  const run = () => cb(clearTop());
  run();
  window.addEventListener('resize', run);
  window.addEventListener('scroll', run, true);
  const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(run);
  for (const sel of ['[data-testid="top-bar"]', '[data-testid="banners"]']) {
    const el = document.querySelector(sel);
    if (el && ro) ro.observe(el);
  }
  // A banner added or removed inside the banners' box.
  const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver(run);
  const b = document.querySelector('[data-testid="banners"]');
  if (b && mo) mo.observe(b, { childList: true, subtree: true });
  return () => {
    window.removeEventListener('resize', run);
    window.removeEventListener('scroll', run, true);
    ro?.disconnect();
    mo?.disconnect();
  };
}
