// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The one confirmation pattern, at every asking action of the panels
// (review finding 1: a second click on the arming button confirmed):
// the arming button never sends, however often it is clicked; the
// question's buttons ignore clicks for 500 ms after it appears; a held
// Enter cannot arm and answer; the question names its target, captured
// when armed, and is withdrawn when the target changes or goes; it is
// withdrawn after 10 s; the panel's copy and the popover's copy of
// Machine keep their own questions. Times are literal: changing the
// constants fails here.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import { ALL } from '../../api/objects-testkit';
import type { ObjectValue } from '../../api/types';
import { ASK_GUARD_MS, ASK_MS, askGuard } from '../../control/AskLine.svelte';
import { transport, type Put } from '../../control/files.svelte';
import { cleanup, panel, type Rig } from './testkit.svelte';

const realPut = transport.put;
beforeEach(() => {
  transport.put = (() => new Promise(() => {})) as Put;
});
afterEach(() => {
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
    it(`${s.name}: the arming button never sends, the question's buttons wait 500 ms`, async () => {
      const p = await s.rig();
      guarded();
      // A double click, a triple click on the arming button: one question.
      // (Job's question takes the arming row's place: the later clicks
      // land on its safe button, inside the guard.)
      const at = s.arm(p);
      for (let i = 0; i < 3; i++) p.click(at.isConnected ? at : p.q(`${s.ask}-no`));
      expect(p.q(s.ask)).not.toBeNull();
      if (s.arm(p)) expect(s.arm(p).getAttribute('aria-expanded')).toBe('true');
      expect(sent(p, s.method)).toEqual([]);
      // Within the guard the act button and the safe one do nothing.
      p.click(p.q(`${s.ask}-yes`));
      p.click(p.q(`${s.ask}-no`));
      later(490);
      p.click(p.q(`${s.ask}-yes`));
      expect(sent(p, s.method)).toEqual([]);
      expect(p.q(s.ask)).not.toBeNull();
      // Clicking the arming button again (where it stays) restarts nothing
      // and sends nothing.
      if (s.arm(p)) p.click(s.arm(p));
      later(20);
      expect(sent(p, s.method)).toEqual([]);
      p.click(p.q(`${s.ask}-yes`));
      expect(sent(p, s.method)).toHaveLength(1);
      expect(p.q(s.ask)).toBeNull();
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

  it('the focus goes to the safe button', async () => {
    for (const s of SITES) {
      const p = await s.rig();
      p.click(s.arm(p));
      expect(document.activeElement, s.name).toBe(p.q(`${s.ask}-no`));
      cleanup();
    }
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
