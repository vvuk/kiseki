// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The one confirmation pattern, at every asking action of the panels:
// the button itself turns into Confirm with an X; presses are ignored for
// 500 ms after it was armed (a double click never confirms); a held Enter
// cannot arm and confirm; the target is captured when armed, and it is
// withdrawn when the target changes or goes, and after 10 s; the panel's
// copy and the popover's copy of Machine are armed on their own. Times
// are literal: changing the constants fails here.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import { ALL } from '../../api/objects-testkit';
import type { ObjectValue } from '../../api/types';
import { ASK_GUARD_MS, ASK_MS, askGuard } from '../../control/ask.svelte';
import { transport, type Put } from '../../control/files.svelte';
import { cleanup, panel, type Rig } from './testkit.svelte';

const realPut = transport.put;
beforeEach(() => {
  transport.put = (() => new Promise(() => {})) as Put;
});
afterEach(() => {
  // Its window listeners go by timer.
  if (vi.isFakeTimers()) vi.runOnlyPendingTimers();
  vi.useRealTimers();
  transport.put = realPut;
  cleanup();
});
/** The guard on, the timers fake (after the panel is mounted and served). */
function guarded() {
  askGuard.ms = ASK_GUARD_MS;
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
}
const later = (ms: number) => {
  vi.advanceTimersByTime(ms);
  flushSync();
};

const D = ALL.daemon as Record<string, unknown>;
const daemon = (summary: string, more: Record<string, unknown> = {}) => ({ ...D, summary, queue_running: null, queue_pending: 0, ...more }) as never;
const noJob = { ...(ALL.job as object), state: 'none', name: null } as never;
const FILES = { dir: '/gcode', files: [{ name: 'a.gcode', size: 10 }, { name: 'b.gcode', size: 20 }] } as never;
const running = { ...ALL.job, state: 'running', reason: null, waiting: null, progress: 0.4, remaining_s: 60, elapsed_s: 60, layer: 3, z_mm: 1, current_object: null, excluded_objects: [], object_count: 0 } as ObjectValue;

type Site = {
  name: string;
  rig: () => Promise<Rig>;
  arm: (p: Rig) => HTMLElement;
  ask: string;
  method: string;
};
const fileDelete = (p: Rig) => p.target.querySelector<HTMLElement>('[data-testid="file-row"][data-name="a.gcode"] [data-testid="file-delete"]')!;
const SITES: Site[] = [
  ...(['reconnect', 'reload'] as const).map((k) => ({
    name: `Machine ${k}`,
    rig: () => panel('machine', { daemon: daemon('idle') }),
    arm: (p: Rig) => p.q(`machine-${k}`)!,
    ask: `ask-${k}`,
    method: k === 'reconnect' ? 'session.reconnect' : 'config.reload',
  })),
  ...(['abort', 'clear'] as const).map((k) => ({
    name: `Machine ${k}`,
    rig: () => panel('machine', { daemon: daemon('idle', { queue_running: 'G28', queue_pending: 2 }) }),
    arm: (p: Rig) => p.q(`machine-${k}`)!,
    ask: `ask-${k}`,
    method: k === 'abort' ? 'machine.abort' : 'queue.clear',
  })),
  { name: 'Files delete', rig: () => panel('files', { daemon: daemon('idle'), job: noJob, files: FILES }), arm: fileDelete, ask: 'files-delete-ask', method: 'files.delete' },
  { name: 'Temperatures All off', rig: () => panel('temperatures', { daemon: daemon('idle'), 'calibration.eddy': { ...(ALL['calibration.eddy'] as object), session: null } as never }), arm: (p) => p.q('all-off')!, ask: 'alloff-ask', method: 'heater.off_all' },
  { name: 'Job cancel', rig: () => panel('job', { daemon: daemon('printing'), job: running }), arm: (p) => p.q('job-cancel')!, ask: 'job-cancel-ask', method: 'job.cancel' },
];
const sent = (p: Rig, m: string) => p.actions().filter((a) => a.method === m);

describe('the confirmation, at every asking action', () => {
  it('pins the times the docs quote', () => {
    expect(ASK_GUARD_MS).toBe(500);
    expect(ASK_MS).toBe(10_000);
  });

  for (const s of SITES) {
    it(`${s.name}: the button itself confirms, never within 500 ms`, async () => {
      const p = await s.rig();
      guarded();
      const at = s.arm(p);
      // A double click, a triple click: armed, nothing sent.
      for (let i = 0; i < 3; i++) p.click(at);
      expect(p.q(`${s.ask}-yes`)).toBe(at);
      expect(at.textContent!.trim()).toBe('Confirm');
      later(490);
      p.click(at);
      expect(sent(p, s.method)).toEqual([]);
      expect(p.q(s.ask)).not.toBeNull();
      later(20);
      p.click(at);
      expect(sent(p, s.method)).toHaveLength(1);
      expect(p.q(s.ask)).toBeNull();
    });

    it(`${s.name}: the X backs out at once, nothing sent`, async () => {
      const p = await s.rig();
      guarded();
      const at = s.arm(p);
      const idle = at.textContent;
      p.click(at);
      p.click(p.q(`${s.ask}-no`));
      expect(p.q(s.ask)).toBeNull();
      expect(s.arm(p)).toBe(at);
      expect(at.textContent).toBe(idle);
      expect(document.activeElement).toBe(at);
      later(600);
      expect(sent(p, s.method)).toEqual([]);
    });

    it(`${s.name}: withdrawn 10 s after it appears; a held Enter repeats nothing in it`, async () => {
      const p = await s.rig();
      guarded();
      p.click(s.arm(p));
      later(600);
      // A held key: repeats are not activations.
      const yes = p.q(`${s.ask}-yes`)!;
      const ev = new KeyboardEvent('keydown', { key: 'Enter', repeat: true, bubbles: true, cancelable: true });
      yes.dispatchEvent(ev);
      expect(ev.defaultPrevented).toBe(true);
      later(9390);
      expect(p.q(s.ask)).not.toBeNull();
      later(20);
      expect(p.q(s.ask)).toBeNull();
      expect(sent(p, s.method)).toEqual([]);
    });
  }

  it('after the X, a click where it was presses no neighbour for 500 ms; the emergency stop and the keyboard still work', async () => {
    const p = await panel('machine', { daemon: daemon('idle') });
    guarded();
    p.click(p.q('machine-reconnect'));
    p.click(p.q('ask-reconnect-no'));
    // jsdom has no layout: every button is at 0,0, where this click is.
    const press = (el: Element, detail = 1) => {
      el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail }));
      flushSync();
    };
    const stop = document.createElement('button');
    stop.dataset.testid = 'estop';
    const stopped = vi.fn();
    stop.onclick = stopped;
    document.body.append(stop);
    press(stop);
    expect(stopped).toHaveBeenCalledTimes(1);
    press(p.q('machine-reload')!);
    expect(p.q('ask-reload')).toBeNull();
    press(p.q('machine-reload')!, 0);
    expect(p.q('ask-reload')).not.toBeNull();
    p.click(p.q('ask-reload-no'));
    later(510);
    press(p.q('machine-reload')!);
    expect(p.q('ask-reload')).not.toBeNull();
  });

  it('withdrawn by itself with the focus on the X, the focus goes to the button; its name is Confirm while armed', async () => {
    const p = await panel('files', { daemon: daemon('idle'), job: noJob, files: FILES });
    guarded();
    const b = fileDelete(p);
    p.click(b);
    expect(b.getAttribute('aria-label')).toBeNull();
    p.q('files-delete-ask-no')!.focus();
    later(10_010);
    expect(p.q('files-delete-ask')).toBeNull();
    expect(document.activeElement).toBe(b);
    expect(b.getAttribute('aria-label')).toBe('Delete a.gcode');
  });

  it('Files: the question names the file captured when armed, and is withdrawn when it changes or goes', async () => {
    const p = await panel('files', { daemon: daemon('idle'), job: noJob, files: FILES });
    p.click(fileDelete(p));
    expect(p.text('files-delete-ask-text')).toMatch(/^Delete a\.gcode \(10 B\)/);
    // The same name, another file (uploaded over it): withdrawn.
    p.s.push({ topic: 'objects', data: { seq: 60, generation: p.app.objs.generation ?? 0, changed: { files: { files: [{ name: 'a.gcode', size: 99 }, { name: 'b.gcode', size: 20 }] } }, added: [], removed: [] } });
    await p.flush();
    expect(p.q('files-delete-ask')).toBeNull();
    p.click(fileDelete(p));
    expect(p.q('files-delete-ask')).not.toBeNull();
    p.s.push({ topic: 'objects', data: { seq: 61, generation: p.app.objs.generation ?? 0, changed: { files: { files: [{ name: 'b.gcode', size: 20 }] } }, added: [], removed: [] } });
    await p.flush();
    expect(p.q('files-delete-ask')).toBeNull();
    expect(sent(p, 'files.delete')).toEqual([]);
  });

  it('Job: the question names the job and is withdrawn when the job changes', async () => {
    const p = await panel('job', { daemon: daemon('printing'), job: running });
    p.click(p.q('job-cancel'));
    expect(p.text('job-cancel-ask-text')).toMatch(/^Cancel benchy\.gcode\?/);
    p.s.push({ topic: 'objects', data: { seq: 62, generation: p.app.objs.generation ?? 0, changed: { job: { id: 'another' } }, added: [], removed: [] } });
    await p.flush();
    expect(p.q('job-cancel-ask')).toBeNull();
  });

  it("Machine: the popover's copy and the panel's copy ask on their own", async () => {
    const a = await panel('machine', { daemon: daemon('idle') });
    const b = await panel('machine', { daemon: daemon('idle') });
    b.props.options = { ...b.props.options, popover: true };
    flushSync();
    a.click(a.q('machine-reconnect'));
    expect(a.q('ask-reconnect')).not.toBeNull();
    expect(b.q('ask-reconnect')).toBeNull();
    b.click(b.q('machine-reconnect'));
    b.click(b.q('ask-reconnect-no'));
    expect(a.q('ask-reconnect')).not.toBeNull();
  });
});
