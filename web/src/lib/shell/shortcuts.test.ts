// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The keyboard shortcuts: which key is which, when a key may act (not
// typing, no modifier, no menu, dialog or question open, the setting
// on), `g` then a digit against the monitor's digits, and that the
// module cannot reach the printer (it imports nothing that can, and its
// actions are the page's).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { WINDOWS } from '../monitor/view.svelte';
import { G_WINDOW_MS, MONITOR_KEYS, SHORTCUTS, shortcutFor, shortcutListener, type ShortcutActions } from './shortcuts';

afterEach(() => (document.body.innerHTML = ''));

function actions(on = true) {
  const calls: string[] = [];
  const a: ShortcutActions = {
    on: () => on,
    tab: (n) => (calls.push(`tab ${n}`), n <= 3),
    edit: () => void calls.push('edit'),
    settings: () => void calls.push('settings'),
    console: () => (calls.push('console'), true),
    scheme: () => void calls.push('scheme'),
    help: () => void calls.push('help'),
  };
  return { a, calls };
}

/** A key pressed on `target` (the body by default), through a window
 *  listener in the capture phase, as the shell adds it; a bubble-phase
 *  listener after it stands for the monitor. */
function rig(on = true) {
  const { a, calls } = actions(on);
  let t = 1000;
  const l = shortcutListener(a, () => t);
  const later: KeyboardEvent[] = [];
  const monitor = (e: KeyboardEvent) => void later.push(e);
  window.addEventListener('keydown', l, true);
  window.addEventListener('keydown', monitor);
  const press = (key: string, init: KeyboardEventInit = {}, target: Element = document.body) => {
    const e = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(e);
    return e;
  };
  const done = () => {
    window.removeEventListener('keydown', l, true);
    window.removeEventListener('keydown', monitor);
  };
  return { calls, press, later, done, advance: (ms: number) => (t += ms) };
}

describe('shortcutFor', () => {
  it('knows its keys and nothing else', () => {
    expect(shortcutFor('g', null, 0)).toEqual({ kind: 'g' });
    expect(shortcutFor('e', null, 0)).toEqual({ kind: 'edit' });
    expect(shortcutFor(',', null, 0)).toEqual({ kind: 'settings' });
    expect(shortcutFor('/', null, 0)).toEqual({ kind: 'console' });
    expect(shortcutFor('d', null, 0)).toEqual({ kind: 'scheme' });
    expect(shortcutFor('?', null, 0)).toEqual({ kind: 'help' });
    // Every other printable key, and the monitor's, are none of ours.
    const ours = new Set(['g', 'e', ',', '/', 'd', '?']);
    for (let c = 32; c < 127; c++) {
      const k = String.fromCharCode(c);
      if (!ours.has(k)) expect(shortcutFor(k, null, 0), k).toBeNull();
    }
    for (const k of ['Escape', 'Enter', ' ', 'Tab', 'Delete', 'Backspace', 'F5', 'E', 'G', 'D']) expect(shortcutFor(k, null, 0), k).toBeNull();
  });

  it('a digit is a tab only within the window after g', () => {
    for (let n = 1; n <= 9; n++) expect(shortcutFor(String(n), 0, G_WINDOW_MS)).toEqual({ kind: 'tab', n });
    expect(shortcutFor('1', 0, G_WINDOW_MS + 1)).toBeNull();
    expect(shortcutFor('1', null, 5)).toBeNull();
    expect(shortcutFor('0', 0, 1)).toBeNull();
    // After g, a non-digit is itself.
    expect(shortcutFor('e', 0, 1)).toEqual({ kind: 'edit' });
  });

  it('the help lists exactly its keys, and the monitor’s keys apart', () => {
    const listed = SHORTCUTS.flatMap((s) => s.keys).filter((k) => k !== '1…9');
    expect(listed.sort()).toEqual(['g', 'e', ',', '/', 'd', '?'].sort());
    // No key of ours is a monitor key (1-4, space, p, -, Esc).
    const monitor = MONITOR_KEYS.flatMap((m) => m.keys);
    for (const k of listed) expect(monitor).not.toContain(k);
    // The digits' spans are the monitor's own.
    expect(MONITOR_KEYS[0].what).toBe(`Show the last ${WINDOWS.slice(0, 3).map((w) => w.label).join(', ')} or all`);
  });
});

describe('shortcutListener', () => {
  it('acts on a free key, and takes it from the page', () => {
    const r = rig();
    for (const k of ['e', ',', 'd', '?', '/']) expect(r.press(k).defaultPrevented, k).toBe(true);
    expect(r.calls).toEqual(['edit', 'settings', 'scheme', 'help', 'console']);
    r.done();
  });

  it('g then a digit goes to the tab, and the monitor never sees that digit', () => {
    const r = rig();
    r.press('g');
    const d = r.press('2');
    expect(r.calls).toEqual(['tab 2']);
    expect(d.defaultPrevented).toBe(true);
    expect(r.later.filter((e) => e.key === '2')).toEqual([]);
    // A digit alone is the monitor's: not taken, not prevented.
    const alone = r.press('3');
    expect(alone.defaultPrevented).toBe(false);
    expect(r.later.filter((e) => e.key === '3')).toHaveLength(1);
    expect(r.calls).toEqual(['tab 2']);
    // A tab that does not exist: still taken (never also a monitor key).
    r.press('g');
    expect(r.press('9').defaultPrevented).toBe(true);
    expect(r.later.filter((e) => e.key === '9')).toEqual([]);
    r.done();
  });

  it('g waits a moment only, and once', () => {
    const r = rig();
    r.press('g');
    r.advance(G_WINDOW_MS + 1);
    r.press('1');
    r.press('g');
    r.press('1');
    r.press('1');
    expect(r.calls).toEqual(['tab 1']);
    // Any other key in between ends it.
    r.press('g');
    r.press('x');
    r.press('2');
    expect(r.calls).toEqual(['tab 1']);
    r.done();
  });

  it('does nothing while typing, with a modifier, on a held key, or with a menu, dialog or question open', () => {
    const r = rig();
    for (const tag of ['input', 'textarea', 'select']) {
      const f = document.createElement(tag);
      document.body.appendChild(f);
      for (const k of ['e', ',', '/', 'd', '?', 'g']) expect(r.press(k, {}, f).defaultPrevented, `${tag} ${k}`).toBe(false);
      f.remove();
    }
    const ed = document.createElement('div');
    ed.contentEditable = 'true';
    Object.defineProperty(ed, 'isContentEditable', { value: true });
    document.body.appendChild(ed);
    r.press('e', {}, ed);
    ed.remove();
    for (const mod of ['ctrlKey', 'altKey', 'metaKey']) r.press('e', { [mod]: true });
    r.press('e', { repeat: true });
    for (const role of ['menu', 'dialog', 'alertdialog', 'listbox']) {
      const o = document.createElement('div');
      o.setAttribute('role', role);
      document.body.appendChild(o);
      r.press('?');
      r.press('g');
      r.press('1');
      o.remove();
    }
    const q = document.createElement('div');
    q.dataset.question = 'x';
    document.body.appendChild(q);
    r.press(',');
    q.remove();
    // g before a dialog opened, then the digit while it is open: no tab.
    r.press('g');
    const o = document.createElement('div');
    o.setAttribute('role', 'dialog');
    document.body.appendChild(o);
    r.press('1');
    o.remove();
    r.press('1');
    expect(r.calls).toEqual([]);
    r.done();
  });

  it('does nothing when the setting is off', () => {
    const r = rig(false);
    for (const k of ['g', '1', 'e', ',', '/', 'd', '?']) expect(r.press(k).defaultPrevented, k).toBe(false);
    expect(r.calls).toEqual([]);
    r.done();
  });

  it('a slash with no console is typed as usual', () => {
    const { a, calls } = actions();
    a.console = () => (calls.push('console'), false);
    const l = shortcutListener(a);
    window.addEventListener('keydown', l, true);
    const e = new KeyboardEvent('keydown', { key: '/', bubbles: true, cancelable: true });
    document.body.dispatchEvent(e);
    window.removeEventListener('keydown', l, true);
    expect(calls).toEqual(['console']);
    expect(e.defaultPrevented).toBe(false);
  });

  it('cannot reach the printer: the module imports nothing that talks to it', () => {
    const src = readFileSync(resolve('src/lib/shell/shortcuts.ts'), 'utf8');
    const imports = [...src.matchAll(/^import .* from '([^']+)';$/gm)].map((m) => m[1]);
    expect(imports).toEqual(['../keys']);
    expect(readFileSync(resolve('src/lib/keys.ts'), 'utf8')).not.toMatch(/^import /m);
    expect(src).not.toMatch(/\.run\(|\.call\(|send\(|fetch\(/);
  });
});
