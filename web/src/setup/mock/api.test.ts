// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import shipped from 'virtual:setup-mock-files';
import { hashOf, MockSetupApi } from './api';
import { SetupError } from '../api';
import { basedOnBoard } from '../start';

const mock = (scenario: 'missing' | 'empty' | 'errors' | 'ok' = 'missing') => new MockSetupApi(shipped, { scenario, latency: 0 });

async function failure(p: Promise<unknown>): Promise<SetupError> {
  try {
    await p;
  } catch (e) {
    if (e instanceof SetupError) return e;
    throw e;
  }
  throw new Error('expected a refusal');
}

describe('mock daemon', () => {
  it('reports each config state', async () => {
    expect((await mock('missing').state()).config.kind).toBe('missing');
    expect((await mock('empty').state()).config.kind).toBe('empty');
    const err = await mock('errors').state();
    expect(err.config.kind).toBe('errors');
    expect(err.config.diagnostics.map((d) => d.message)).toEqual(expect.arrayContaining(['unknown socket `main:Z2`', 'no `axis "z"`']));
    const ok = await mock('ok').state();
    expect(ok.config).toMatchObject({ kind: 'ok', diagnostics: [] });
    expect(ok.summary).toBe('idle');
  });

  it('finds no error in the shipped printers and boards', async () => {
    const m = mock();
    for (const f of await m.files()) {
      if (f.kind === 'template') {
        const t = (await m.read(f.id)).text;
        const v = await m.validate('printer', { printer: t });
        expect(v.diagnostics.filter((d) => d.severity === 'error').map((d) => `${f.id}: ${d.message}`)).toEqual([]);
      }
      if (f.kind === 'board') {
        const v = await m.validate(f.id, {});
        expect(v.diagnostics.map((d) => `${f.id}: ${d.message}`)).toEqual([]);
      }
    }
  });

  it('writes with optimistic concurrency, backups and refusals', async () => {
    const m = mock('ok');
    const r = await m.read('printer');
    const t2 = r.text.replace('jv4d97r6md1r', 'abc');
    const w = await m.write('printer', t2, r.hash);
    expect(w.hash).toBe(hashOf(t2));
    expect(w.backup).not.toBeNull();
    // The old hash no longer matches: a conflict carrying the current text.
    const c = await failure(m.write('printer', r.text, r.hash));
    expect(c.code).toBe('conflict');
    expect(c.conflict).toEqual({ text: t2, hash: w.hash });
    const b = await m.backups('printer');
    expect(b.length).toBeGreaterThanOrEqual(2);
    expect((await m.read('printer', w.backup!)).text).toBe(r.text);
    // Read-only and broken drafts.
    expect((await failure(m.write('template:sovol-zero', 'x', null))).code).toBe('refused');
    const bad = await failure(m.write('printer', t2.replace('"main"', '"main" {'), w.hash));
    expect(bad.code).toBe('bad-request');
    expect(bad.diagnostics.length).toBeGreaterThan(0);
    await m.write('printer', t2 + '\nbogus 1\n', w.hash, true);
    // As the daemon: the state is the last load's until a reload.
    expect((await m.state()).config).toMatchObject({ kind: 'ok', changed: true });
    await m.reload();
    expect((await m.state()).config).toMatchObject({ kind: 'errors', changed: false });
  });

  it('creates a new board and refuses a new file over an existing one', async () => {
    const m = mock();
    const text = 'format-version 1\nbased-on "btt-skr-mini-e3-v3.0"\n';
    const w = await m.write('board:mine', text, null);
    expect(w.info).toMatchObject({ kind: 'board', writable: true, exists: true });
    expect((await failure(m.write('board:mine', text, null))).code).toBe('conflict');
    expect((await failure(m.read('board:other'))).code).toBe('not-found');
  });

  it('checks a new board based on a shipped one', async () => {
    const m = mock();
    const ok = await m.validate('board:mine', { 'board:mine': basedOnBoard('btt-skr-mini-e3-v3.0') });
    expect(ok.loads).toBe(true);
    const bad = await m.validate('board:mine', { 'board:mine': basedOnBoard('no-such-board') });
    expect(bad.loads).toBe(false);
    expect(bad.diagnostics.map((d) => d.message)).toContain('base board `no-such-board` not found');
  });

  it('refuses writes and reloads while printing', async () => {
    const m = new MockSetupApi(shipped, { scenario: 'ok', latency: 0, summary: 'printing' });
    const r = await m.read('printer');
    expect((await failure(m.write('printer', r.text + '\n', r.hash))).code).toBe('state');
    expect((await failure(m.reload())).code).toBe('state');
    expect((await m.state()).writable).toBe(false);
  });

  it('reloads a saved config and brings the summary up', async () => {
    const m = mock('missing');
    const t = (await m.read('template:ender3-skr-mini-eddy')).text;
    await m.write('printer', t, null);
    const r = await m.reload();
    expect(r.outcome).toBe('reloaded');
    expect((await m.state()).config.kind).toBe('ok');
  });

  it('gives a board its resources', async () => {
    const r = await mock().boardResources('btt-skr-mini-e3-v3.0');
    expect(r.steppers.map((s) => s.name)).toEqual(['X', 'Y', 'Z', 'E']);
    expect(r.mcu.chip).toBe('STM32G0B1RE');
  });

  it('has a schema with help for the common nodes', async () => {
    const s = await mock().schema('printer');
    const stepper = s.nodes.find((n) => n.name === 'stepper' && n.parent === '')!;
    expect(stepper.repeat).toBe('keyed');
    expect(stepper.values.map((v) => v.name)).toContain('rotation-distance');
    expect(stepper.values.find((v) => v.name === 'rotation-distance')).toMatchObject({ unit: 'mm', required: true });
    expect(s.nodes.find((n) => n.name === 'format-version')?.repeat).toBe('single');
  });
});
