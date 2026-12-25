// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Job panel: its views from the objects and without them, one request
// per click, the enable rules with their reasons, the cancel confirmation.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import { ALL, delta } from '../../api/objects-testkit';
import type { ObjectValue } from '../../api/types';
import { prefs } from '../../shell/prefs.svelte';
import { transport, type Put } from '../../control/files.svelte';
import { cleanup, panel, type Rig } from './testkit.svelte';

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
    // The X: nothing sent, the button is back.
    expect(p.text('job-cancel-ask-yes')).toBe('Confirm');
    p.click(p.q('job-cancel-ask-no'));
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

  it('keeps the focus on the button, also when it backs out', async () => {
    const p = await panel('job', printing);
    p.q<HTMLButtonElement>('job-cancel')!.focus();
    p.click(p.q('job-cancel'));
    await tick();
    expect(document.activeElement).toBe(p.q('job-cancel-ask-yes'));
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

describe('Upload & Print', () => {
  const realPut = transport.put;
  let puts: { url: string; done: (r: { ok: boolean; status: number; body: string }) => void }[] = [];
  beforeEach(() => {
    puts = [];
    transport.put = ((url, _body, _progress, signal) =>
      new Promise((resolve, reject) => {
        signal?.addEventListener('abort', () => reject(new Error('the upload was stopped')));
        puts.push({ url, done: (r) => resolve({ ok: r.ok, status: r.status, text: async () => r.body }) });
      })) as Put;
  });
  afterEach(() => {
    transport.put = realPut;
  });

  const ready = { ...idle, files: { dir: '/gcode', files: [{ name: 'old.gcode', size: 10 }] } as never };
  const stored = (name: string) => ({ ok: true, status: 201, body: JSON.stringify({ name, size: 4, replaced: false }) });
  async function choose(p: Rig, name: string) {
    const el = p.q<HTMLInputElement>('job-upload-picker')!;
    Object.defineProperty(el, 'files', { value: [new File(['G28\n'], name)], configurable: true });
    el.dispatchEvent(new Event('change', { bubbles: true }));
    await p.flush();
  }

  it('uploads the picked file, then starts it once', async () => {
    const p = await panel('job', ready);
    const open = vi.spyOn(p.q<HTMLInputElement>('job-upload-picker')!, 'click');
    p.click(p.q('job-upload'));
    expect(open).toHaveBeenCalledOnce();
    await choose(p, 'new.gcode');
    expect(puts.map((x) => x.url)).toEqual(['/api/files/new.gcode']);
    expect(p.text('job-upload-progress')).toContain('Uploading new.gcode');
    expect(p.q<HTMLButtonElement>('job-upload')!.disabled).toBe(true);
    expect(p.actions()).toEqual([]);
    puts[0].done(stored('new.gcode'));
    await p.flush();
    expect(p.actions()).toEqual([{ method: 'job.start', params: { file: 'new.gcode' } }]);
  });

  it('starts nothing after a refused or a stopped upload', async () => {
    const p = await panel('job', ready);
    await choose(p, 'new.gcode');
    puts[0].done({ ok: false, status: 507, body: JSON.stringify({ code: 'io', message: 'disk full' }) });
    await p.flush();
    expect(p.text('job-upload-refused')).toBe('upload new.gcode: io: disk full');
    await choose(p, 'new.gcode');
    p.click(p.q('job-upload-stop'));
    await p.flush();
    expect(p.text('job-upload-stopped')).toContain('was stopped');
    expect(p.actions()).toEqual([]);
  });

  it('asks before replacing a file, saying it prints', async () => {
    const p = await panel('job', ready);
    await choose(p, 'old.gcode');
    expect(puts).toHaveLength(0);
    expect(p.text('job-upload-replace-text')).toMatch(/^Replace old\.gcode .*, and print it\?$/);
    p.click(p.q('job-upload-replace-yes'));
    await p.flush();
    puts[0].done(stored('old.gcode'));
    await p.flush();
    expect(p.actions()).toEqual([{ method: 'job.start', params: { file: 'old.gcode' } }]);
  });

  it('does not start when the printer left idle during the upload, and says so', async () => {
    const p = await panel('job', ready);
    await choose(p, 'new.gcode');
    p.s.push(delta({ daemon: { summary: 'printing' }, job: { ...(running as object), id: 7 } }));
    await p.flush();
    // The job's view replaced the button; the upload still shows.
    expect(p.q('job-upload')).toBeNull();
    expect(p.q('job-upload-progress')).not.toBeNull();
    puts[0].done(stored('new.gcode'));
    await p.flush();
    expect(p.actions()).toEqual([]);
    expect(p.app.failure).toMatchObject({ method: 'job.start', message: expect.stringMatching(/^new\.gcode was uploaded but not started\. /) });
  });

  it('still starts when the panel was unmounted during the upload', async () => {
    const p = await panel('job', ready);
    await choose(p, 'new.gcode');
    p.unmount();
    puts[0].done(stored('new.gcode'));
    await p.flush();
    expect(p.actions()).toEqual([{ method: 'job.start', params: { file: 'new.gcode' } }]);
  });

  // The print is called off for good: idle again does not bring it back.
  const summary = (p: Rig, s: string) => p.s.push(delta({ daemon: { summary: s } }));
  const CALLS_OFF: [string, (p: Rig) => void, RegExp][] = [
    ['a fault and a recover', (p) => (summary(p, 'faulted'), summary(p, 'idle')), /faulted/],
    ['another job that ran and ended', (p) => (summary(p, 'printing'), summary(p, 'idle')), /Another job ran/],
    ["this page's emergency stop", (p) => void p.app.estop(), /emergency stop/],
    ['a lost connection', (p) => p.s.onclose?.(), /connection was lost/],
  ];
  for (const [what, happen, why] of CALLS_OFF)
    for (const mounted of [true, false])
      it(`does not start after ${what} during the upload (panel ${mounted ? 'shown' : 'gone'})`, async () => {
        const p = await panel('job', ready);
        await choose(p, 'new.gcode');
        if (!mounted) p.unmount();
        happen(p);
        await p.flush();
        puts[0].done(stored('new.gcode'));
        await p.flush();
        expect(p.sent('job.start')).toEqual([]);
        expect(p.app.failures.find((f) => f.method === 'job.start')?.message).toMatch(why);
      });

  it('starts while a tab switch is still subscribing', async () => {
    const p = await panel('job', ready);
    await choose(p, 'new.gcode');
    p.unmount();
    p.app.attach({}, { 'fans.*': null });
    expect(p.app.panelsLive).toBe(false);
    puts[0].done(stored('new.gcode'));
    await p.flush();
    expect(p.sent('job.start')).toHaveLength(1);
  });

  it('shows the upload again after a tab switch, and stops it there', async () => {
    const p = await panel('job', ready);
    await choose(p, 'new.gcode');
    p.unmount();
    p.remount();
    expect(p.text('job-upload-progress')).toContain('Uploading new.gcode');
    expect(p.q<HTMLButtonElement>('job-upload')!.disabled).toBe(true);
    p.click(p.q('job-upload-stop'));
    await p.flush();
    expect(p.q('job-upload-progress')).toBeNull();
    expect(p.actions()).toEqual([]);
  });

  it('drops the line of an earlier upload once a job runs', async () => {
    const p = await panel('job', ready);
    await choose(p, 'new.gcode');
    p.click(p.q('job-upload-stop'));
    await p.flush();
    expect(p.q('job-upload-stopped')).not.toBeNull();
    p.s.push(delta({ daemon: { summary: 'printing' }, job: running }));
    await p.flush();
    expect(p.q('job-upload-stopped')).toBeNull();
  });

  it('is disabled with the reason unless the printer is idle', async () => {
    const p = await panel('job', { ...ready, daemon: { ...ALL.daemon, summary: 'faulted' } });
    const b = p.q<HTMLButtonElement>('job-upload')!;
    expect(b.disabled).toBe(true);
    expect(b.title).toMatch(/faulted/);
    expect(p.text('job-print-why')).toMatch(/^Print: .*faulted/);
    expect(b.getAttribute('aria-describedby')).toBe(p.q('job-print-why')!.id);
    await choose(p, 'new.gcode');
    expect(puts).toHaveLength(0);
  });
});
