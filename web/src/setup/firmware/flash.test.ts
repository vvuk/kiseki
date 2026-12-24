// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { DaemonFirmwareApi } from './api';
import { afterFailure, boardOf, boardText, confirmed, DRIVEN, elapsed, flashOffer, flashSteps, JobLog, LOG_LINES, noCancelReason, phaseText, stateText } from './flash';
import { MockFirmwareApi, mockStatus } from './mock';
import type { FlashJob, FlashJobResult, FlashPhase, FlashState } from './types';

const main = mockStatus().devices[0];

function job(over: Partial<FlashJob> = {}): FlashJob {
  return {
    id: 'flash-1',
    device: 'main',
    method: 'katapult-usb',
    state: 'running',
    phase: 'flashing',
    cancellable: false,
    elapsed_s: 3,
    exit: null,
    message: null,
    adopted: false,
    matches: null,
    running: null,
    ...over,
  };
}

const res = (j: FlashJob | null, lines: string[], next: number, dropped = 0): FlashJobResult => ({ job: j, lines, next, dropped });

describe('the confirm dialog', () => {
  it('says what a flash does for each driven method, heaters included', () => {
    for (const m of DRIVEN) {
      const s = flashSteps(main, m);
      expect(s[0]).toContain('ends the printer session');
      expect(s.join(' ')).toContain('heaters off');
      expect(s[s.length - 1]).toContain('applies the config on disk');
    }
    expect(flashSteps(main, 'katapult-usb')[1]).toContain('same USB port');
    expect(flashSteps(main, 'katapult-can')[1]).toContain('UUID');
    expect(flashSteps(main, 'katapult-uart')[1]).toContain('same serial port');
    expect(flashSteps(main, 'rp2040-rom')[1]).toContain('ROM bootloader');
  });

  it('needs the device name typed exactly', () => {
    expect(confirmed('main', 'main')).toBe(true);
    expect(confirmed('  main ', 'main')).toBe(true);
    expect(confirmed('Main', 'main')).toBe(false);
    expect(confirmed('', 'main')).toBe(false);
    expect(confirmed('mai', 'main')).toBe(false);
  });
});

describe('the device row', () => {
  it('offers Flash only where the daemon can drive the method and no job runs', () => {
    expect(flashOffer(main, null)).toEqual({ ok: true, why: null });
    expect(flashOffer(main, job({ state: 'ok', phase: 'done' })).ok).toBe(true);
    const busy = flashOffer(main, job());
    expect(busy.ok).toBe(false);
    expect(busy.why).toContain('one at a time');
    const probe = flashOffer({ ...main, flash_refusal: 'a debug probe needs wiring' }, null);
    expect(probe).toEqual({ ok: false, why: 'a debug probe needs wiring' });
    // An older daemon sends no flash_refusal: it cannot flash.
    const old = { ...main };
    delete old.flash_refusal;
    expect(flashOffer(old, null).ok).toBe(false);
  });
});

describe('the job', () => {
  it('names every state and phase', () => {
    const states: FlashState[] = ['running', 'ok', 'refused', 'failed', 'bootloader', 'timeout', 'cancelled', 'unknown'];
    for (const s of states) expect(stateText(s).text).not.toBe('');
    expect(stateText('ok').tone).toBe('ok');
    expect(stateText('bootloader').tone).toBe('fault');
    // A refusal alone does not say whether the board was reset first.
    expect(stateText('refused').text).toBe('refused');
    for (const b of ['untouched', 'not-written', 'partial', 'unknown', 'flashed'] as const) expect(boardText(b).text).not.toBe('');
    const phases: FlashPhase[] = ['queued', 'checking', 'ending-session', 'flashing', 'bringing-up', 'done'];
    for (const p of phases) expect(phaseText(p)).not.toBe('');
  });

  it('says why Cancel is not offered while the tool runs', () => {
    expect(noCancelReason(job())).toContain('half written');
    expect(noCancelReason(job({ phase: 'bringing-up' }))).toContain('opened');
    expect(noCancelReason(job({ state: 'ok', phase: 'done' }))).toContain('ended');
  });

  it('gives the way back by what the board was left in, per method', () => {
    expect(afterFailure(job({ state: 'ok', board: 'flashed' }))).toEqual([]);
    expect(afterFailure(job({ state: 'cancelled', board: 'untouched' }))).toEqual([]);
    // Refused with nothing touched: the old image runs.
    const untouched = afterFailure(job({ state: 'refused', board: 'untouched' })).join(' ');
    expect(untouched).toContain('runs what it ran before');
    // Refused after the reset: the old image is intact, the board may wait
    // in its bootloader; a power cycle starts the old image.
    const reset = afterFailure(job({ state: 'refused', board: 'not-written', method: 'katapult-can' })).join(' ');
    expect(reset).toContain('old image is intact');
    expect(reset).toContain('--katapult-uuid');
    expect(reset).not.toContain('runs what it ran before');
    // A partial image (exit 3) or not known how far (exit 1, a signal, the
    // time limit, a daemon restart): the per-method way back, and never a
    // plain power cycle for Katapult.
    for (const state of ['bootloader', 'failed', 'timeout', 'unknown'] as const) {
      const board = state === 'bootloader' ? 'partial' : 'unknown';
      const usb = afterFailure(job({ state, board })).join(' ');
      expect(usb).toContain('--port /dev/serial/by-id/usb-katapult_');
      expect(usb).toContain('Do not power-cycle');
      expect(usb).not.toContain('runs what it ran before');
      const can = afterFailure(job({ state, board, method: 'katapult-can' })).join(' ');
      expect(can).toContain('--katapult-uuid');
      expect(can).toContain('Do not power-cycle');
      const uart = afterFailure(job({ state, board, method: 'katapult-uart' })).join(' ');
      expect(uart).toContain('--port <path> --yes');
      expect(uart).not.toContain('/dev/serial/by-id');
      expect(uart).toContain('Do not power-cycle');
      const rp = afterFailure(job({ state, board, method: 'rp2040-rom' })).join(' ');
      expect(rp).toContain('--usb-path');
      expect(rp).toContain('hold BOOT');
    }
    // The daemon owns the board again after a failed flash.
    for (const method of DRIVEN) {
      for (const board of ['partial', 'unknown', 'not-written'] as const) {
        expect(afterFailure(job({ state: 'failed', board, method })).join(' ')).toMatch(/stop the daemon/i);
      }
    }
    expect(afterFailure(job({ state: 'unknown', board: 'unknown' })).join(' ')).toContain('systemd');
    expect(afterFailure(job({ state: 'failed', board: 'unknown' })).join(' ')).toContain('partial image');
    // Failed before ks-fw ran (the record could not be written): not "ks-fw refused".
    const never = afterFailure(job({ state: 'failed', board: 'untouched' })).join(' ');
    expect(never).toContain('ks-fw never ran');
    expect(never).not.toContain('why ks-fw refused');
  });

  it('takes an older daemon without `board` as not known, but for success and cancel', () => {
    expect(boardOf(job())).toBe(null);
    expect(boardOf(job({ state: 'ok' }))).toBe('flashed');
    expect(boardOf(job({ state: 'cancelled' }))).toBe('untouched');
    expect(boardOf(job({ state: 'refused' }))).toBe('unknown');
    expect(afterFailure(job({ state: 'refused' })).join(' ')).toContain('Do not power-cycle');
  });

  it('shows elapsed time in seconds, then minutes', () => {
    expect(elapsed(4.4)).toBe('4 s');
    expect(elapsed(65)).toBe('1 min 05 s');
    expect(elapsed(-1)).toBe('0 s');
  });
});

describe('the job log', () => {
  it('appends from the asked line on and marks lines no longer kept', () => {
    const l = new JobLog();
    expect(l.take(res(job(), ['a', 'b'], 2))).toBe(true);
    expect(l.next).toBe(2);
    expect(l.take(res(job(), [], 2))).toBe(false);
    l.take(res(job(), ['x'], 10, 7));
    expect(l.lines).toEqual(['a', 'b', '(… 7 lines no longer kept …)', 'x']);
    expect(l.next).toBe(10);
  });

  it('starts over for a new job, asking it from line 0', () => {
    const l = new JobLog();
    l.take(res(job(), ['a', 'b', 'c'], 3));
    // The answer to `since 3` is already the next job's: its lines from 3
    // on are not its whole log, so they are dropped and line 0 asked.
    expect(l.take(res(job({ id: 'flash-2' }), ['d'], 4))).toBe(true);
    expect(l.lines).toEqual([]);
    expect(l.next).toBe(0);
    l.take(res(job({ id: 'flash-2' }), ['p', 'q', 'd'], 4));
    expect(l.lines).toEqual(['p', 'q', 'd']);
  });

  it('keeps at most LOG_LINES lines', () => {
    const l = new JobLog();
    const many = Array.from({ length: LOG_LINES + 10 }, (_, i) => `l${i}`);
    l.take(res(job(), many, many.length));
    expect(l.lines.length).toBe(LOG_LINES);
    expect(l.lines[0]).toBe('l10');
  });
});

describe('the daemon calls', () => {
  it('send the device, the plan hash, the line number and the job id', async () => {
    const sent: [string, unknown][] = [];
    const client = {
      call: (m: string, p: unknown) => {
        sent.push([m, p]);
        return Promise.resolve({});
      },
    };
    const api = new DaemonFirmwareApi(client as never);
    await api.plan('main');
    await api.start('main', 'abc');
    await api.job(5);
    await api.cancel('flash-3');
    expect(sent).toEqual([
      ['setup.flash.plan', { device: 'main' }],
      ['setup.flash.start', { device: 'main', plan_hash: 'abc' }],
      ['setup.flash.job', { since: 5 }],
      ['setup.flash.cancel', { job_id: 'flash-3' }],
    ]);
  });

  it('turn a daemon refusal into a setup error with its code', async () => {
    const client = { call: () => Promise.reject(Object.assign(new Error('a flash job holds the devices'), { code: 'busy' })) };
    const api = new DaemonFirmwareApi(client as never);
    await expect(api.start('main', 'x')).rejects.toThrow('a flash job holds the devices');
  });

  it('play a whole flash in the mock', async () => {
    const api = new MockFirmwareApi();
    const plan = await api.plan('main');
    expect(plan.ok).toBe(true);
    expect(plan.plan).toContain('nothing is touched');
    const j = await api.start('main', plan.plan_hash);
    const l = new JobLog();
    let last = j;
    for (let i = 0; i < 20 && last.state === 'running'; i++) {
      const r = await api.job(l.next);
      l.take(r);
      if (r.job) last = r.job;
    }
    expect(last.state).toBe('ok');
    expect(l.lines.some((x) => x.startsWith('Done: verified'))).toBe(true);
    expect((await api.status()).flash_job?.state).toBe('ok');
  });
});
