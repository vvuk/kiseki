// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom

// The appearance (stage 4): every accent in both schemes measured from
// `theme.css` itself (WCAG 2 contrast: AA), the accents never touching a
// state, heater or fault colour or the stop, the density tokens, and
// `Theme` keeping its choices, putting them on <html> and never
// throwing on stored nonsense.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { ACCENT_KEY, ACCENTS, DENSITY_KEY, MOTION_KEY, Theme, THEME_KEY } from './theme.svelte';

// Vitest runs in web/.
const css = readFileSync(resolve('src/styles/theme.css'), 'utf8');
const settings = readFileSync(resolve('src/lib/shell/Settings.svelte'), 'utf8');

/** The custom properties set by the rule whose selector is exactly `sel`. */
function block(sel: string): Record<string, string> {
  const at = css.indexOf(`${sel} {`);
  if (at < 0) throw new Error(`no rule ${sel}`);
  const body = css.slice(css.indexOf('{', at) + 1, css.indexOf('}', at));
  const out: Record<string, string> = {};
  for (const m of body.matchAll(/(--[\w-]+):\s*([^;]+);/g)) out[m[1]] = m[2].trim();
  return out;
}

const lin = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
function luminance(hex: string): number {
  const m = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!m) throw new Error(`not a #rrggbb colour: ${hex}`);
  const [r, g, b] = [0, 2, 4].map((i) => lin(parseInt(m[1].slice(i, i + 2), 16) / 255));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

const palette = { light: block(':root'), dark: block(":root[data-theme='dark']") };
const ACCENT_VARS = ['--accent', '--accent-fg', '--accent-soft', '--accent-text'];

function accentOf(a: string, scheme: 'light' | 'dark'): Record<string, string> {
  if (a === 'blue') return Object.fromEntries(ACCENT_VARS.map((v) => [v, palette[scheme][v]]));
  return scheme === 'light' ? block(`:root[data-accent='${a}']`) : block(`:root[data-theme='dark'][data-accent='${a}']`);
}

describe('accents', () => {
  it('the contrast function is WCAG 2’s', () => {
    expect(contrast('#000000', '#ffffff')).toBeCloseTo(21, 5);
    expect(contrast('#ffffff', '#ffffff')).toBeCloseTo(1, 5);
    expect(contrast('#767676', '#ffffff')).toBeCloseTo(4.54, 2);
  });

  for (const a of ACCENTS)
    for (const scheme of ['light', 'dark'] as const)
      it(`${a} in ${scheme}: every token set, AA on its own surfaces`, () => {
        const acc = accentOf(a, scheme);
        expect(Object.keys(acc).sort()).toEqual([...ACCENT_VARS].sort());
        const p = palette[scheme];
        // The accent's own text on every surface it is drawn on.
        for (const ground of [p['--surface'], p['--bg'], p['--surface-2'], acc['--accent-soft']]) expect(contrast(acc['--accent-text'], ground), `accent text on ${ground}`).toBeGreaterThanOrEqual(4.5);
        // The text on an accent fill (a main button, a chosen segment).
        expect(contrast(acc['--accent-fg'], acc['--accent']), 'text on the accent').toBeGreaterThanOrEqual(4.5);
        // The accent as a mark (focus ring, border, slider) on the surfaces.
        for (const ground of [p['--surface'], p['--bg']]) expect(contrast(acc['--accent'], ground), `accent on ${ground}`).toBeGreaterThanOrEqual(3);
        // Body text on the accent's soft tint (the edit bar).
        expect(contrast(p['--text'], acc['--accent-soft'])).toBeGreaterThanOrEqual(7);
        expect(contrast(p['--text-2'], acc['--accent-soft'])).toBeGreaterThanOrEqual(4.5);
      });

  // Stage 4 review finding 8: every text colour drawn on the accent's
  // tint, read from the components themselves. In the edit bar (and its
  // grid fields) a rule with a text colour and no background of its own
  // sits on the tint; in the tab strip, a rule that paints the tint. A
  // disabled control is exempt (WCAG 1.4.3).
  it('every text the edit bar and the tabs draw on the tint is AA, in every accent and scheme', () => {
    const rules = (file: string) => {
      const src = readFileSync(resolve(file), 'utf8');
      const style = src.slice(src.indexOf('<style>'));
      return [...style.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({ sel: m[1].trim(), body: m[2] }));
    };
    const tokenOf = (body: string, prop: string) => new RegExp(`(?:^|[;\\s])${prop}:\\s*var\\((--[\\w-]+)\\);`).exec(body)?.[1];
    const onTint: { where: string; token: string }[] = [];
    for (const f of ['src/lib/panels/EditBar.svelte', 'src/lib/panels/GridFields.svelte'])
      for (const r of rules(f)) {
        const t = tokenOf(r.body, 'color');
        // `.note` and the question lines are below the bar, on the page.
        if (t && !/background/.test(r.body) && !/:disabled/.test(r.sel) && !/^\.(note|ask)/.test(r.sel)) onTint.push({ where: `${f} ${r.sel}`, token: t });
      }
    for (const r of rules('src/lib/shell/TabStrip.svelte')) {
      const t = tokenOf(r.body, 'color');
      if (t && tokenOf(r.body, 'background') === '--accent-soft') onTint.push({ where: `TabStrip ${r.sel}`, token: t });
    }
    // The labels are there (the test reads what it should).
    expect(onTint.map((x) => x.where)).toEqual(expect.arrayContaining([expect.stringMatching(/EditBar.svelte \.l$/), expect.stringMatching(/GridFields.svelte \.l$/), expect.stringMatching(/TabStrip .*aria-current/)]));
    for (const a of ACCENTS)
      for (const scheme of ['light', 'dark'] as const) {
        const acc = accentOf(a, scheme);
        const colours = { ...palette.light, ...palette[scheme], ...acc };
        for (const { where, token } of onTint) {
          const c = colours[token];
          expect(c, `${token} (${where})`).toMatch(/^#[0-9a-f]{6}$/i);
          expect(contrast(c, acc['--accent-soft']), `${a} ${scheme}: ${token} on the tint (${where})`).toBeGreaterThanOrEqual(4.5);
        }
      }
  });

  it('an accent sets only the accent: never a state, heater or fault colour, nor the stop', () => {
    const rules = [...css.matchAll(/:root(?:\[data-theme='dark'\])?\[data-accent='(\w+)'\] \{([^}]*)\}/g)];
    expect(rules.map((r) => r[1]).sort()).toEqual(ACCENTS.filter((a) => a !== 'blue').flatMap((a) => [a, a]).sort());
    for (const r of rules) for (const m of r[2].matchAll(/(--[\w-]+):/g)) expect(ACCENT_VARS).toContain(m[1]);
    // The busy state has its own blue, not the accent.
    expect(css).toMatch(/--state-busy: var\(--busy\);/);
    expect(css).not.toMatch(/--(state|heater)-[\w-]+: var\(--accent/);
    expect(css).not.toMatch(/--(estop|fault|warn|ok|hot|cool|chamber)[\w-]*: var\(--accent/);
  });

  it('the settings’ swatches show each accent’s own colour in each scheme', () => {
    for (const a of ACCENTS)
      for (const scheme of ['light', 'dark'] as const) {
        const want = accentOf(a, scheme)['--accent'];
        const sel = scheme === 'dark' ? `:global([data-theme='dark']) [data-accent-swatch='${a}'] .sw { background: ${want}; }` : `  [data-accent-swatch='${a}'] .sw { background: ${want}; }`;
        expect(settings, `${a} ${scheme}`).toContain(sel);
      }
  });
});

describe('density', () => {
  it('compact sets the control height (28 px), spacing and type, never the bar; a coarse pointer keeps 40 px controls', () => {
    const c = block(":root[data-density='compact']");
    for (const v of ['--control-h', '--s3', '--s4', '--f-sm', '--f-md']) expect(c, v).toHaveProperty(v);
    // The values themselves (review mutation M22).
    expect(c['--control-h']).toBe('28px');
    expect(css).toMatch(/\n {2}--control-h: 34px;\n {2}--bar-h: 56px;/);
    // The top bar keeps its height in every density: the stop never moves
    // (review finding 9; estop-check.mjs measures its box).
    expect(c).not.toHaveProperty('--bar-h');
    const top = readFileSync(resolve('src/lib/shell/TopBar.svelte'), 'utf8');
    const bar = /\n {2}\.bar \{([^}]*)\}/.exec(top)![1];
    // 8 px and 16 px insets on a desktop (the notch's insets are 0 there).
    expect(bar).toMatch(/padding: max\(8px, env\(safe-area-inset-top\)\) max\(16px, env\(safe-area-inset-right\)\) 8px max\(16px, env\(safe-area-inset-left\)\);/);
    expect(top).toMatch(/@media \(pointer: coarse\) \{\s*\.estop \{\s*height: 44px;/);
    const coarse = /@media \(pointer: coarse\) \{\s*:root,\s*:root\[data-density='compact'\] \{\s*--control-h: (\d+)px;/.exec(css);
    expect(coarse && Number(coarse[1])).toBeGreaterThanOrEqual(44);
    // After the compact rule, so it wins over it.
    expect(css.indexOf('@media (pointer: coarse)')).toBeGreaterThan(css.indexOf(":root[data-density='compact'] {"));
  });
});

describe('Theme', () => {
  const html = document.documentElement;
  beforeEach(() => localStorage.clear());
  afterEach(() => {
    localStorage.clear();
    for (const k of ['accent', 'density', 'motion']) delete html.dataset[k];
  });

  it('applies and keeps the accent, density and motion; the default leaves no attribute', () => {
    const t = new Theme();
    t.apply();
    expect(html.dataset.accent).toBeUndefined();
    const v = t.version;
    t.setAccent('teal');
    expect(html.dataset.accent).toBe('teal');
    expect(localStorage.getItem(ACCENT_KEY)).toBe('teal');
    // Charts redraw on a change.
    expect(t.version).toBeGreaterThan(v);
    t.setDensity('compact');
    expect(html.dataset.density).toBe('compact');
    t.setMotion('reduce');
    expect(html.dataset.motion).toBe('reduce');
    expect(t.reduceMotion).toBe(true);
    // A new page reads them back.
    const t2 = new Theme();
    expect([t2.accent, t2.density, t2.motion]).toEqual(['teal', 'compact', 'reduce']);
    t2.setAccent('blue');
    t2.setDensity('comfortable');
    t2.setMotion('system');
    expect(html.dataset.accent).toBeUndefined();
    expect(html.dataset.density).toBeUndefined();
    expect(html.dataset.motion).toBeUndefined();
    expect([localStorage.getItem(ACCENT_KEY), localStorage.getItem(DENSITY_KEY), localStorage.getItem(MOTION_KEY)]).toEqual([null, null, null]);
  });

  it('reads stored nonsense as the defaults', () => {
    localStorage.setItem(ACCENT_KEY, 'red');
    localStorage.setItem(DENSITY_KEY, 'tiny');
    localStorage.setItem(MOTION_KEY, '1');
    localStorage.setItem(THEME_KEY, 'purple');
    const t = new Theme();
    expect([t.accent, t.density, t.motion, t.choice]).toEqual(['blue', 'comfortable', 'system', 'system']);
    t.setAccent('red' as never);
    expect(t.accent).toBe('blue');
  });

  it('toggles between the schemes, forcing one', () => {
    const t = new Theme();
    const first = t.scheme;
    t.toggle();
    expect(t.scheme).not.toBe(first);
    expect(t.choice).toBe(t.scheme);
    t.toggle();
    expect(t.scheme).toBe(first);
  });

  it('follows another tab of this browser', () => {
    const t = new Theme();
    localStorage.setItem(ACCENT_KEY, 'magenta');
    window.dispatchEvent(new StorageEvent('storage', { key: ACCENT_KEY }));
    expect(t.accent).toBe('magenta');
    expect(html.dataset.accent).toBe('magenta');
  });
});

// Stage 4 review note 14: the boot script (public/theme-boot.js, run in
// <head> before the first paint) puts the same attributes on <html> as
// `Theme.apply()` does once the app runs, for every stored choice.
describe('the boot script', () => {
  const boot = readFileSync(resolve('public/theme-boot.js'), 'utf8');
  const attrs = () => ({ ...document.documentElement.dataset });
  const clear = () => {
    for (const k of Object.keys(document.documentElement.dataset)) delete document.documentElement.dataset[k];
  };
  it('sets what Theme.apply() sets, for every stored value and nonsense', () => {
    const cases: Record<string, string | null>[] = [];
    for (const t of [null, 'light', 'dark', 'bogus'])
      for (const a of [null, ...ACCENTS, 'red'])
        for (const d of [null, 'compact', 'comfortable', 'x'])
          for (const m of [null, 'reduce', 'full', 'x']) cases.push({ [THEME_KEY]: t, [ACCENT_KEY]: a, [DENSITY_KEY]: d, [MOTION_KEY]: m });
    for (const c of cases) {
      localStorage.clear();
      for (const [k, v] of Object.entries(c)) if (v !== null) localStorage.setItem(k, v);
      clear();
      new Function(boot)();
      const fromBoot = attrs();
      clear();
      new Theme().apply();
      expect(fromBoot, JSON.stringify(c)).toEqual(attrs());
    }
    clear();
    localStorage.clear();
  });
  it('is loaded in <head> before the app, from a file (no inline script)', () => {
    const html = readFileSync(resolve('index.html'), 'utf8');
    const head = html.slice(0, html.indexOf('</head>'));
    expect(head).toContain('<script src="./theme-boot.js"></script>');
    expect(html).not.toMatch(/<script>(?!<\/script>)/);
  });
});

