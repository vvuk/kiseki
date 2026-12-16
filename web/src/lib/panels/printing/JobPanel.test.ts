// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Job panel: its views from the objects and without them, one request
// per click, the enable rules with their reasons, the cancel confirmation.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import { ALL, delta } from '../../api/objects-testkit';
import type { ObjectValue } from '../../api/types';
import { prefs } from '../../shell/prefs.svelte';
import { cleanup, panel } from './testkit.svelte';

afterEach(() => {
  cleanup();
  prefs.setConfirmCancel(true);
});

const running: ObjectValue = { ...ALL.job, state: 'running', reason: null, waiting: null, progress: 0.42, remaining_s: 5880, elapsed_s: 4320, layer: 84, z_mm: 16.8, current_object: 'clip_c', excluded_objects: ['clip_e'], object_count: 6 };
const printing = { daemon: { ...ALL.daemon, summary: 'printing' }, job: running };
const idle = { daemon: { ...ALL.daemon, summary: 'idle', queue_running: null }, job: { ...Object.fromEntries(Object.keys(ALL.job).map((k) => [k, null])), state: 'none' } };

describe('Job panel', () => {
  it('shows the running job from the objects', async () => {
    const p = await panel('job', printing);
    expect(p.text('job-name')).toBe('benchy.gcode');
    expect(p.text('job-percent')).toBe('42%');
    expect(p.text('job-elapsed')).toBe('1h 12m');
    expect(p.text('job-remaining')).toBe('1h 38m');
    expect(p.text('job-finish')).toMatch(/\d\d?:\d\d/);
    expect(p.text('job-excluded')).toBe('1 of 6');
    expect(p.text('job-state')).toBe('Printing');
    expect(p.target.textContent).toContain('Printing object clip_c');
    // The factors are shown, set in Live tune.
    expect(p.target.textContent).toContain('90% · 105%');
    p.s.push(delta({ job: { progress: 0.5 } }));
    await p.flush();
    expect(p.text('job-percent')).toBe('50%');
  });

  it('renders with every object absent and before any snapshot', async () => {
    for (const view of ['basic', 'advanced'] as const) {
      const p = await panel('job', {}, view, false);
      expect(p.target.textContent).toContain('No job is printing');
      expect(p.q<HTMLButtonElement>('job-pause')!.disabled).toBe(true);
      // Before the snapshot nothing is acted on: the state is not live.
      expect(p.q('job-pause')!.title).toBe('State not live: waiting for the current values');
      expect(p.text('job-lock')).toBe('Locked: State not live: waiting for the current values');
      const q = await panel('job', { job: null, last_job: null, factors: null, daemon: null }, view);
      expect(q.target.textContent).toContain('Start one from the Files panel');
    }
  });

  it('pauses, resumes and cancels with one request per click', async () => {
    const p = await panel('job', printing);
    p.click(p.q('job-pause'));
    expect(p.actions()).toEqual([{ method: 'job.pause', params: {} }]);
    // Busy while in flight: a second click sends nothing.
    p.click(p.q('job-pause'));
    expect(p.sent('job.pause')).toHaveLength(1);
    p.s.push({ id: p.sent('job.pause')[0].id, result: {} });
    p.s.push(delta({ job: { state: 'paused' } }));
    await p.flush();
    expect(p.q('job-pause')).toBeNull();
    expect(p.q<HTMLButtonElement>('job-resume')!.disabled).toBe(false);
    p.click(p.q('job-resume'));
    expect(p.sent('job.resume')).toHaveLength(1);
  });

  it('asks before cancelling, unless the setting is off', async () => {
    const p = await panel('job', printing);
    expect(p.text('job-cancel')).toBe('Cancel…');
    p.click(p.q('job-cancel'));
    expect(p.sent('job.cancel')).toHaveLength(0);
    expect(p.text('job-cancel-ask-text')).toBe('Cancel benchy.gcode? Heaters go off; it cannot be resumed.');
    // Keep printing: nothing sent, the buttons are back.
    p.click(p.btn('Keep printing'));
    expect(p.q('job-cancel')).not.toBeNull();
    p.click(p.q('job-cancel'));
    p.click(p.q('job-cancel-ask-yes'));
    expect(p.actions()).toEqual([{ method: 'job.cancel', params: {} }]);
    cleanup();
    prefs.setConfirmCancel(false);
    const q = await panel('job', printing);
    expect(q.text('job-cancel')).toBe('Cancel');
    q.click(q.q('job-cancel'));
    expect(q.actions()).toEqual([{ method: 'job.cancel', params: {} }]);
  });

  it('disables each button with its reason', async () => {
    const p = await panel('job', idle);
    for (const id of ['job-pause', 'job-cancel']) expect(p.q<HTMLButtonElement>(id)!.disabled, id).toBe(true);
    expect(p.q('job-pause')!.title).toBe('No job is printing');
    expect(p.q('job-cancel')!.title).toBe('No job');
    p.s.push(delta({ job: { ...running, state: 'cancelling' } }));
    await p.flush();
    expect(p.q('job-cancel')!.title).toBe('The job is cancelling');
    expect(p.q('job-pause')!.title).toBe('The job is cancelling');
  });

  it('shows the last job when none runs, and its report in the advanced view', async () => {
    const p = await panel('job', idle);
    expect(p.q('last-job')!.textContent).toContain('benchy.gcode');
    expect(p.q('job-report')).toBeNull();
    p.props.view = 'advanced';
    await p.flush();
    expect(p.q('job-report')!.textContent).toContain('hotend');
    expect(p.text('job-output')).toBe('done');
  });

  it('shows the counters while a job runs in the advanced view', async () => {
    const p = await panel('job', printing, 'advanced');
    expect(p.target.textContent).toContain('120 of 9 000');
    expect(p.target.textContent).toContain('Read to line');
  });
});

describe('Job panel: the cancel question (review of K-845)', () => {
  afterEach(() => vi.useRealTimers());
  const tick = () => new Promise<void>((r) => setTimeout(r, 0));

  it('puts the focus on Keep printing, and back on Cancel when it backs out', async () => {
    const p = await panel('job', printing);
    p.q<HTMLButtonElement>('job-cancel')!.focus();
    p.click(p.q('job-cancel'));
    await tick();
    expect(document.activeElement).toBe(p.q('job-cancel-ask-no'));
    p.click(p.q('job-cancel-ask-no'));
    await tick();
    expect(document.activeElement).toBe(p.q('job-cancel'));
    expect(p.actions()).toEqual([]);
  });

  it('backs out on Esc', async () => {
    const p = await panel('job', printing);
    p.click(p.q('job-cancel'));
    await tick();
    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await p.flush();
    expect(p.q('job-cancel-ask-yes')).toBeNull();
    expect(p.q('job-cancel')).not.toBeNull();
    expect(p.actions()).toEqual([]);
  });

  it('withdraws the question when the job or its state changes', async () => {
    const p = await panel('job', printing);
    p.click(p.q('job-cancel'));
    expect(p.q('job-cancel-ask-yes')).not.toBeNull();
    p.s.push(delta({ job: { state: 'paused' } }));
    await p.flush();
    expect(p.q('job-cancel-ask-yes')).toBeNull();
    p.click(p.q('job-cancel'));
    p.s.push(delta({ job: { id: 'another-job' } }));
    await p.flush();
    expect(p.q('job-cancel-ask-yes')).toBeNull();
    expect(p.actions()).toEqual([]);
  });

  it('withdraws it when the link drops', async () => {
    const p = await panel('job', printing);
    p.click(p.q('job-cancel'));
    p.app.link = 'reconnecting';
    await p.flush();
    expect(p.q('job-cancel-ask-yes')).toBeNull();
  });

  it('withdraws it after 10 s, and a remounted panel does not ask', async () => {
    const p = await panel('job', printing);
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    p.click(p.q('job-cancel'));
    vi.advanceTimersByTime(9_000);
    flushSync();
    expect(p.q('job-cancel-ask-yes')).not.toBeNull();
    vi.advanceTimersByTime(1_500);
    flushSync();
    expect(p.q('job-cancel-ask-yes')).toBeNull();
    p.click(p.q('job-cancel'));
    vi.useRealTimers();
    cleanup();
    const q = await panel('job', printing);
    expect(q.q('job-cancel-ask-yes')).toBeNull();
  });

  it('says tomorrow for a finish past midnight', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 0, 1, 23, 0));
    const p = await panel('job', { ...printing, job: { ...(running as object), remaining_s: 7200 } as ObjectValue });
    expect(p.text('job-finish')).toMatch(/tomorrow$/);
  });
});
