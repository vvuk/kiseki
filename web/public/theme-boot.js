// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The appearance chosen in this browser, put on <html> before the first
// paint (a classic script in <head>, a file of its own: no inline
// script). The same attributes `Theme.apply()` (src/lib/theme.svelte.ts)
// sets once the app runs; theme.test.ts checks the two agree.
(function () {
  var d = document.documentElement.dataset;
  function read(k) {
    try {
      return localStorage.getItem(k);
    } catch {
      return null;
    }
  }
  var t = read('kiseki.theme');
  var dark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
  d.theme = t === 'light' || t === 'dark' ? t : dark ? 'dark' : 'light';
  var a = read('kiseki.accent');
  if (a === 'violet' || a === 'teal' || a === 'magenta' || a === 'slate') d.accent = a;
  if (read('kiseki.density') === 'compact') d.density = 'compact';
  var m = read('kiseki.motion');
  if (m === 'reduce' || m === 'full') d.motion = m;
})();
