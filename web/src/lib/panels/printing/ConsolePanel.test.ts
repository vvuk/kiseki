// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Console panel on a fake socket: the shared console and the events
// merged by time, the filters (the panel's options), one `gcode.run` per
// Send, the typed history on up and down, the follow-the-newest scroll,
// the job's allow-list note, and in the advanced view Tab completion of
// macro names, copy and clear (view only).
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ALL } from '../../api/objects-testkit';
import { cleanup, key, panel, type, type Rig } from './testkit.svelte';
import { HISTORY_KEY, HISTORY_MAX, complete, isStop, readHistory, remember, Recall } from './console-history';

beforeEach(() => localStorage.clear());
afterEach(() => cleanup());

const idle = { daemon: { ...(ALL.daemon as object), summary: 'idle', queue_running: null } as never };
const line = (seq: number, t: number, l: string, more: Record<string, unknown> = {}) => ({ topic: 'console', data: { seq, t_s: t, client: 9, line: l, output: ['ok'], error: null, truncated: false, ...more } });
const ev = (seq: number, t: number, level: string, message: string) => ({ topic: 'event', data: { seq, t_s: t, level, message, progress: null } });
const rows = (p: Rig) => [...p.target.querySelectorAll('[data-testid="console-row"], [data-testid="event-row"]')].map((r) => r.textContent!.replace(/\s+/g, ' ').trim());
function send(p: Rig, text: string) {
  type(p.q<HTMLInputElement>('console-input'), text);
  p.q('console-input')!.closest('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
  flushSync();
}

describe('console panel', () => {
  it('merges the console and the events by time, each line coloured by kind', async () => {
    const p = await panel('console', idle);
    p.s.push(ev(1, 1, 'info', 'state: connecting -> idle'));
    p.s.push(line(1, 2, 'G28'));
    p.s.push(ev(2, 3, 'warn', 'hot'));
    p.s.push(line(2, 4, 'G1 X500', { output: [], error: { code: 'refused', message: 'out of range', summary: null } }));
    await p.flush();
    expect(rows(p)).toEqual([expect.stringContaining('state: connecting'), expect.stringContaining('G28'), expect.stringContaining('hot'), expect.stringContaining('G1 X500')]);
    expect(p.q('console-error')!.textContent).toBe('refused: out of range');
    expect(p.target.querySelector('[data-testid="event-row"].warn')).not.toBeNull();
    // Another client's line is marked.
    expect(p.target.querySelector('.cmd.other')).not.toBeNull();
  });

  // Review finding 8: a line refused before it ran sorts by the time it
  // was refused, not above every later event.
  it('a line that never ran stays between what came before and after it', async () => {
    const p = await panel('console', idle);
    p.s.push(line(1, 2, 'G28'));
    p.s.push(ev(1, 5, 'info', 'before'));
    await p.flush();
    send(p, 'M999');
    p.s.refuse('gcode.run', 'busy', 'no answer');
    await p.flush();
    p.s.push(ev(2, 9, 'info', 'after'));
    await p.flush();
    expect(rows(p)).toEqual([expect.stringContaining('G28'), expect.stringContaining('before'), expect.stringContaining('M999'), expect.stringContaining('after')]);
  });

  it('filters commands, events and levels through the options', async () => {
    const p = await panel('console', idle);
    p.s.push(line(1, 2, 'M105'));
    p.s.push(ev(1, 1, 'info', 'calm'));
    p.s.push(ev(2, 3, 'error', 'bad'));
    await p.flush();
    expect(rows(p)).toHaveLength(3);
    p.click(p.q('filter-info'));
    expect(p.options.at(-1)).toEqual({ show: { commands: true, events: true, info: false, warn: true, error: true } });
    expect(rows(p)).toEqual([expect.stringContaining('M105'), expect.stringContaining('bad')]);
    p.click(p.q('filter-commands'));
    expect(rows(p)).toEqual([expect.stringContaining('bad')]);
    p.click(p.q('filter-events'));
    expect(rows(p)).toEqual([]);
    // Levels apply to events only; with events hidden they are disabled.
    expect(p.q<HTMLButtonElement>('filter-warn')!.disabled).toBe(true);
  });

  it('sends one gcode.run per Send and keeps the line in the history', async () => {
    const p = await panel('console', idle);
    send(p, '  M114  ');
    expect(p.actions()).toEqual([{ method: 'gcode.run', params: { line: 'M114' } }]);
    expect(p.q<HTMLInputElement>('console-input')!.value).toBe('');
    send(p, '   ');
    expect(p.actions()).toHaveLength(1);
    expect(readHistory()).toEqual(['M114']);
    send(p, 'G28 X');
    const input = p.q<HTMLInputElement>('console-input')!;
    type(input, 'draft');
    key(input, 'ArrowUp');
    expect(input.value).toBe('G28 X');
    key(input, 'ArrowUp');
    expect(input.value).toBe('M114');
    key(input, 'ArrowUp');
    expect(input.value).toBe('M114');
    key(input, 'ArrowDown');
    expect(input.value).toBe('G28 X');
    key(input, 'ArrowDown');
    expect(input.value).toBe('draft');
  });

  it('sends nothing while the state is not live, and says why', async () => {
    const p = await panel('console', {}, 'basic', false);
    expect(p.text('console-lock')).toMatch(/State not live/);
    type(p.q<HTMLInputElement>('console-input'), 'M114');
    expect(p.q<HTMLButtonElement>('console-send')!.disabled).toBe(true);
    expect(p.q('console-send')!.getAttribute('aria-describedby')).toBe(p.q('console-lock')!.id);
    send(p, 'M114');
    expect(p.actions()).toEqual([]);
    // But the emergency stop, as the button.
    type(p.q<HTMLInputElement>('console-input'), 'm112');
    expect(p.q<HTMLButtonElement>('console-send')!.disabled).toBe(false);
    send(p, 'm112');
    expect(p.actions()).toEqual([expect.objectContaining({ method: 'estop' })]);
  });

  it('knows the emergency stop however it is written', () => {
    for (const l of ['M112', ' m112 ; now', 'N5 M 112*3', 'M112S1']) expect(isStop(l), l).toBe(true);
    for (const l of ['', '; M112', 'M1120', 'M112.1', 'M112_X', 'M117 M112', 'G1 X112']) expect(isStop(l), l).toBe(false);
  });

  it('notes the job allow-list while printing', async () => {
    const p = await panel('console', { daemon: { ...(ALL.daemon as object), summary: 'printing' } as never });
    expect(p.text('console-joblist')).toMatch(/only heater, fan, factor, offset, object and LED lines/);
    const q = await panel('console', idle);
    expect(q.q('console-joblist')).toBeNull();
  });

  it('follows the newest line until the user scrolls up, then counts new ones', async () => {
    const p = await panel('console', idle);
    const log = p.q('console-log')!;
    Object.defineProperty(log, 'scrollHeight', { configurable: true, value: 1000 });
    Object.defineProperty(log, 'clientHeight', { configurable: true, value: 100 });
    log.scrollTop = 0;
    log.dispatchEvent(new Event('scroll'));
    p.s.push(line(1, 1, 'M105'));
    p.s.push(line(2, 2, 'M105'));
    await p.flush();
    expect(p.text('console-newer')).toBe('2 new');
    p.click(p.q('console-newer'));
    expect(p.q('console-newer')).toBeNull();
    expect(log.scrollTop).toBe(1000);
  });

  it('advanced: Tab completes a macro name, a line is copied, the view is cleared', async () => {
    const p = await panel('console', idle, 'advanced');
    await p.flush();
    p.s.answer('macros.list', {
      macros: ['PURGE_LINE', 'PARK', 'PAUSE_HERE', 'LOAD'].map((name) => ({ name, description: '', visible: true, group: null, params: [] })),
    });
    await p.flush();
    const input = p.q<HTMLInputElement>('console-input')!;
    type(input, 'lo');
    key(input, 'Tab');
    expect(input.value).toBe('LOAD ');
    type(input, 'pa');
    key(input, 'Tab');
    expect(input.value).toBe('PA');
    expect(p.text('console-candidates')).toBe('PARK  PAUSE_HERE');
    // Esc (stage 4 review finding 2): first drops the candidates and keeps
    // the typing in the line, then leaves the line; nothing sent.
    input.focus();
    key(input, 'Escape');
    expect(p.q('console-candidates')).toBeNull();
    expect(input.value).toBe('PA');
    expect(document.activeElement).toBe(input);
    key(input, 'Escape');
    expect(document.activeElement).not.toBe(input);
    expect(p.sent('gcode.run')).toEqual([]);
    // Basic: Tab is left to the browser.
    p.props.view = 'basic';
    flushSync();
    type(input, 'lo');
    key(input, 'Tab');
    expect(input.value).toBe('lo');
    p.props.view = 'advanced';
    flushSync();

    const write = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: write } });
    p.s.push(line(1, 1, 'M105', { output: ['T:20'] }));
    await p.flush();
    p.click(p.q('console-copy'));
    expect(write).toHaveBeenCalledWith('M105\nT:20');

    p.click(p.q('console-clear'));
    expect(rows(p)).toEqual([]);
    p.s.push(line(2, 2, 'M114'));
    await p.flush();
    expect(rows(p)).toEqual([expect.stringContaining('M114')]);
    // The shared console itself is kept.
    expect(p.app.console).toHaveLength(2);
    expect(p.actions()).toEqual([]);
  });
});

describe('console history and completion', () => {
  it('keeps at most 50 lines (the newest), a repeat once, and reads damaged storage as none', () => {
    expect(HISTORY_MAX).toBe(50);
    let h: string[] = [];
    for (let i = 0; i < 60; i++) h = remember(h, `L${i}`);
    expect(h).toHaveLength(50);
    expect(h[0]).toBe('L10');
    expect(h.at(-1)).toBe('L59');
    h = [];
    for (let i = 0; i < HISTORY_MAX + 5; i++) h = remember(h, `L${i}`);
    expect(h).toHaveLength(HISTORY_MAX);
    expect(remember(h, h.at(-1)!)).toHaveLength(HISTORY_MAX);
    localStorage.setItem(HISTORY_KEY, '{nope');
    expect(readHistory()).toEqual([]);
    localStorage.setItem(HISTORY_KEY, JSON.stringify(['a', 3, null, '', 'b']));
    expect(readHistory()).toEqual(['a', 'b']);
    const r = new Recall(['a', 'b']);
    expect(r.down()).toBeNull();
    expect(r.recalling).toBe(false);
    expect(r.up('x')).toBe('b');
    expect(r.recalling).toBe(true);
    // Leaving the history gives back what was typed before it.
    expect(r.reset()).toBe('x');
    expect(r.recalling).toBe(false);
    expect(r.up('y')).toBe('b');
  });
  it('completes only the command word', () => {
    expect(complete('pur', ['PURGE'])).toEqual({ text: 'PURGE ', candidates: ['PURGE'] });
    expect(complete('PURGE X=1', ['PURGE'])).toBeNull();
    expect(complete('zz', ['PURGE'])).toBeNull();
    expect(complete('', ['PURGE'])).toBeNull();
  });
});
