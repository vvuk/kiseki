// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Macros panel on a fake socket: buttons by group, one `gcode.run`
// per run with the line `macroLine` builds (every parameter type, the
// defaults left out, bad input refused with the reason and nothing
// sent), the enable rule with its reason, and the advanced view's hidden
// macros, descriptions and call line.
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import fixture from '../../api/fixture.json';
import { ALL } from '../../api/objects-testkit';
import type { MacroInfo } from '../../api/types';
import { ASK_GUARD_MS, askGuard } from '../../control/AskLine.svelte';
import { cleanup, key, panel, type, type Rig } from './testkit.svelte';

// The double-click guard has a test of its own.
beforeEach(() => void (askGuard.ms = 0));
afterEach(() => {
  askGuard.ms = ASK_GUARD_MS;
  cleanup();
});

const idle = { daemon: { ...(ALL.daemon as object), summary: 'idle', queue_running: null } as never };
const P = (name: string, t: 'number' | 'bool' | 'string', more: Partial<MacroInfo['params'][number]> = {}) => ({ name, type: t, default: null, min: null, max: null, required: false, description: null, ...more });
const MACROS: MacroInfo[] = [
  { name: 'PARK', description: 'Park the head', visible: true, group: 'motion', params: [] },
  { name: 'PURGE', description: 'Purge a line', visible: true, group: 'filament', params: [P('LEN', 'number', { min: '1', max: '100', required: true, description: 'mm' }), P('FAST', 'bool', { default: 'false' }), P('NOTE', 'string')] },
  { name: 'LIGHTS', description: '', visible: true, group: null, params: [] },
  { name: 'SECRET', description: 'hidden', visible: false, group: 'motion', params: [] },
];
async function rig(over = idle, view: 'basic' | 'advanced' = 'basic', macros = MACROS) {
  const p = await panel('macros', over, view);
  await p.flush();
  p.s.answer('macros.list', { macros });
  await p.flush();
  return p;
}
const groups = (p: Rig) => [...p.target.querySelectorAll<HTMLElement>('[data-testid="macro-group"]')].map((g) => `${g.dataset.group}: ${[...g.querySelectorAll('button')].map((b) => b.textContent!.trim()).join(',')}`);
const lines = (p: Rig) => p.sent('gcode.run').map((r) => (r.params as { line: string }).line);

describe('macros panel', () => {
  it('shows the visible macros by group, ungrouped last', async () => {
    const p = await rig();
    expect(groups(p)).toEqual(['motion: PARK', 'filament: PURGE', 'Other: LIGHTS']);
    // Parameters are marked by an icon, not by "…" (review note 18).
    expect(p.q('macro-PURGE')!.querySelector('[aria-label="has parameters"]')).not.toBeNull();
    expect(p.q('macro-PARK')!.querySelector('[aria-label="has parameters"]')).toBeNull();
  });

  it('runs a macro without parameters on a click: one gcode.run', async () => {
    const p = await rig();
    p.click(p.q('macro-PARK'));
    expect(p.actions()).toEqual([{ method: 'gcode.run', params: { line: 'PARK' } }]);
  });

  it('builds the line from the form: numbers, booleans bare, strings quoted, blanks left out', async () => {
    const p = await rig();
    p.click(p.q('macro-PURGE'));
    expect(p.actions()).toEqual([]);
    const run = p.q<HTMLButtonElement>('macro-run')!;
    // LEN is required.
    expect(run.disabled).toBe(true);
    expect(p.text('macro-error')).toBe('LEN is required');
    expect(run.getAttribute('aria-describedby')).toBe(p.q('macro-error')!.id);
    for (const [bad, why] of [
      ['abc', 'LEN: "abc" is not a plain number (1 to 100)'],
      ['0x10', 'LEN: "0x10" is not a plain number (1 to 100)'],
      ['1,5', 'LEN: use a point for decimals (1.5), not a comma'],
      ['101', 'LEN: 101 is outside 1 to 100'],
      ['0.5', 'LEN: 0.5 is outside 1 to 100'],
    ]) {
      type(p.q<HTMLInputElement>('param-LEN'), bad);
      expect(p.text('macro-error')).toBe(why);
      expect(run.disabled).toBe(true);
    }
    type(p.q<HTMLInputElement>('param-LEN'), '12.5');
    p.click(p.q('param-FAST-true'));
    type(p.q<HTMLInputElement>('param-NOTE'), 'say "hi"');
    expect(p.q('macro-error')).toBeNull();
    p.click(run);
    expect(lines(p)).toEqual(['PURGE LEN=12.5 FAST=true NOTE="say \\"hi\\""']);
    expect(p.q('macro-form')).toBeNull();
    // Defaults left out.
    p.click(p.q('macro-PURGE'));
    type(p.q<HTMLInputElement>('param-LEN'), '5');
    p.click(p.q('macro-run'));
    expect(lines(p).at(-1)).toBe('PURGE LEN=5');
    expect(p.sent('gcode.run')).toHaveLength(2);
  });

  it('the form takes the place of the list, under its highlighted macro; three ways back', async () => {
    const p = await rig();
    const box = p.target.querySelector<HTMLElement>('.macros')!;
    for (const back of [() => p.click(p.q('macro-close')), () => p.click(p.q('macro-PURGE')), () => key(p.q('param-LEN'), 'Escape')]) {
      box.scrollTop = 70;
      p.click(p.q('macro-PURGE'));
      await p.flush();
      expect(groups(p)).toEqual([]);
      expect(p.q('macro-PARK')).toBeNull();
      expect(p.q('macro-PURGE')!.getAttribute('aria-expanded')).toBe('true');
      expect(box.scrollTop).toBe(0);
      expect(document.activeElement).toBe(p.q('param-LEN'));
      back();
      await p.flush();
      expect(p.q('macro-form')).toBeNull();
      expect(groups(p)).toHaveLength(3);
      expect(box.scrollTop).toBe(70);
      expect(document.activeElement).toBe(p.q('macro-PURGE'));
    }
    expect(p.actions()).toEqual([]);
  });

  it('Escape in the form does not reach the window; without a form it does', async () => {
    const p = await rig();
    let seen = 0;
    const on = () => void seen++;
    window.addEventListener('keydown', on);
    p.click(p.q('macro-PURGE'));
    key(p.q('param-LEN'), 'Escape');
    expect(seen).toBe(0);
    // The same Escape, held.
    p.q('macro-PURGE')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', repeat: true, bubbles: true }));
    expect(seen).toBe(0);
    key(p.q('macro-PARK'), 'Escape');
    expect(seen).toBe(1);
    window.removeEventListener('keydown', on);
  });

  it('a macro gone from the config closes its form for good', async () => {
    const p = await rig();
    const reload = async (macros: MacroInfo[]) => {
      p.s.push(fixture.hello);
      await p.flush();
      p.s.answer('macros.list', { macros });
      await p.flush();
    };
    p.click(p.q('macro-PURGE'));
    await reload(MACROS.filter((m) => m.name !== 'PURGE'));
    expect(groups(p)).toEqual(['motion: PARK', 'Other: LIGHTS']);
    await reload(MACROS);
    expect(p.q('macro-form')).toBeNull();
    expect(groups(p)).toHaveLength(3);
  });

  it('closing keeps the focus in the panel when the macro has no button in the list', async () => {
    const p = await rig(idle, 'advanced', [{ ...MACROS[1], visible: false }]);
    p.click(p.q('macro-PURGE'));
    await p.flush();
    p.props.view = 'basic';
    flushSync();
    key(p.q('param-LEN'), 'Escape');
    await p.flush();
    expect(document.activeElement).toBe(p.target.querySelector('.macros'));
  });

  it('a double click runs nothing in what took the place of the first click', async () => {
    const p = await rig();
    p.click(p.q('macro-PURGE'));
    type(p.q<HTMLInputElement>('param-LEN'), '5');
    askGuard.ms = 60_000;
    p.click(p.q('macro-run'));
    p.click(p.q('macro-close'));
    p.click(p.q('macro-PURGE'));
    p.click(p.q('param-FAST-true'));
    expect(p.q('macro-form')).not.toBeNull();
    expect(p.q('param-FAST-true')!.getAttribute('aria-checked')).toBe('false');
    expect(p.actions()).toEqual([]);
    key(p.q('param-LEN'), 'Escape');
    p.click(p.q('macro-PARK'));
    expect(p.actions()).toEqual([]);
    askGuard.ms = 0;
    p.click(p.q('macro-PARK'));
    expect(lines(p)).toEqual(['PARK']);
  });

  it('is disabled with the reason when there is no machine; during a job it says the allow-list applies', async () => {
    const p = await rig({ daemon: { ...(ALL.daemon as object), summary: 'faulted' } as never });
    const b = p.q<HTMLButtonElement>('macro-PARK')!;
    expect(b.disabled).toBe(true);
    expect(p.text('macros-lock')).toMatch(/faulted/);
    expect(b.getAttribute('aria-describedby')).toBe(p.q('macros-lock')!.id);
    p.click(b);
    expect(p.actions()).toEqual([]);
    const q = await rig({ daemon: { ...(ALL.daemon as object), summary: 'printing' } as never });
    expect(q.q<HTMLButtonElement>('macro-PARK')!.disabled).toBe(false);
    expect(q.text('macros-job')).toMatch(/allow-list/);
  });

  it('advanced: hidden macros, descriptions and the line before it is sent', async () => {
    const p = await rig(idle, 'advanced');
    expect(groups(p)).toEqual(['motion: PARK', 'filament: PURGE', 'Other: LIGHTS', 'Hidden: SECRET']);
    p.click(p.q('macro-PURGE'));
    expect(p.q('macro-form')!.textContent).toContain('Purge a line');
    type(p.q<HTMLInputElement>('param-LEN'), '7');
    expect(p.text('macro-line')).toBe('Sends PURGE LEN=7');
    p.props.view = 'basic';
    flushSync();
    expect(p.q('macro-line')).toBeNull();
    expect(p.q('macro-SECRET')).toBeNull();
  });
});
