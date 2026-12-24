// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import shipped from 'virtual:setup-mock-files';
import { MockSetupApi } from './mock/api';
import { Draft, OUTLINE_MS, readStored, STORE_PREFIX, VALIDATE_MS, writeStored, type Storage } from './draft.svelte';
import { saveFlow, outcomeText, APPLY_WARNING } from './save';
import type { Question } from './ask.svelte';
import type { SetupApi } from './api';

function memory(): Storage & { m: Map<string, string> } {
  const m = new Map<string, string>();
  return { m, getItem: (k) => m.get(k) ?? null, setItem: (k, v) => void m.set(k, v), removeItem: (k) => void m.delete(k) };
}

const mock = (scenario: 'missing' | 'errors' | 'ok' = 'missing', summary?: 'idle' | 'printing') => new MockSetupApi(shipped, { scenario, latency: 0, summary });

/** Let the timers and the promises they start run. */
async function settle(ms = VALIDATE_MS + 10) {
  await vi.advanceTimersByTimeAsync(ms);
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('draft', () => {
  it('opens a missing file as an empty new file', async () => {
    const d = new Draft(mock(), 'printer', memory());
    await d.open();
    expect(d.baseHash).toBeNull();
    expect(d.text).toBe('');
    expect(d.dirty).toBe(false);
    expect(d.nodes).toEqual([]);
  });

  it('follows typing with the outline, then the check', async () => {
    const store = memory();
    const d = new Draft(mock(), 'printer', store);
    await d.open();
    d.setText('format-version 1\nbogus 1\n');
    expect(d.dirty).toBe(true);
    expect(readStored('printer', store)).toEqual({ base_hash: null, text: 'format-version 1\nbogus 1\n' });
    await settle(OUTLINE_MS + 5);
    expect(d.nodes?.map((n) => n.name)).toEqual(['format-version', 'bogus']);
    expect(d.validating).toBe(true);
    await settle();
    expect(d.validating).toBe(false);
    expect(d.diagnostics.map((x) => x.message)).toContain('unknown node `bogus` at the top level');
    expect(d.placed.find((p) => p.diag.message.startsWith('unknown node'))?.path).toEqual([1]);
  });

  it('turns tree and form off while the text does not parse', async () => {
    const d = new Draft(mock(), 'printer', memory());
    await d.open();
    d.setText('device "a" {\n');
    await settle();
    expect(d.nodes).toBeNull();
    expect(d.parseError?.line).toBe(2);
    d.setText('device "a" {\n}\n');
    await settle();
    expect(d.nodes).toHaveLength(1);
    expect(d.parseError).toBeNull();
  });

  it('keeps only the newest answer', async () => {
    const m = mock();
    let slow = true;
    const api: SetupApi = Object.assign(Object.create(m), {
      validate: async (t: string, dr: Record<string, string>) => {
        const wait = slow;
        slow = false;
        if (wait) await new Promise((r) => setTimeout(r, 5000));
        return m.validate(t, dr);
      },
    });
    const d = new Draft(api, 'printer', memory());
    await d.open();
    d.setText('bogus-one 1\n');
    await settle();
    d.setText('format-version 1\n');
    await settle(6000);
    expect(d.diagnostics.some((x) => x.message.includes('bogus-one'))).toBe(false);
  });

  it('edits through the daemon and keeps the draft in the tab', async () => {
    const store = memory();
    const m = mock('ok');
    const d = new Draft(m, 'printer', store);
    await d.open();
    const k = d.nodes!.findIndex((n) => n.name === 'device');
    await d.edit([{ op: 'set-prop', node: [k], key: 'board', value: 'btt-skr-mini-e3-v3.0' }]);
    expect(d.text).toContain('device "main" board="btt-skr-mini-e3-v3.0" {');
    expect(d.nodes![k].props[0].key).toBe('board');
    expect(store.m.has(STORE_PREFIX + 'printer')).toBe(true);
    // Opened again in the same tab: the draft comes back, on its old base.
    const again = new Draft(m, 'printer', store);
    await again.open();
    expect(again.restored).toBe(true);
    expect(again.text).toBe(d.text);
    expect(again.baseHash).toBe(d.baseHash);
    again.revert();
    expect(again.dirty).toBe(false);
    expect(store.m.size).toBe(0);
  });

  it('saves, then is clean and its storage gone', async () => {
    const store = memory();
    const d = new Draft(mock(), 'printer', store);
    await d.open();
    d.setText('format-version 1\n');
    const r = await d.save(true);
    expect(d.dirty).toBe(false);
    expect(d.baseHash).toBe(r.hash);
    expect(store.m.size).toBe(0);
  });

  it('opens with a seed (a new printer) as a dirty draft', async () => {
    const d = new Draft(mock('ok'), 'printer', memory());
    await d.open('format-version 1\n');
    expect(d.text).toBe('format-version 1\n');
    expect(d.dirty).toBe(true);
    expect(d.baseHash).not.toBeNull();
  });

  it('ignores a broken stored draft', () => {
    const s = memory();
    s.setItem(STORE_PREFIX + 'x', '{nope');
    expect(readStored('x', s)).toBeNull();
    writeStored('x', null, s);
    expect(s.m.size).toBe(0);
  });
});

describe('save and apply', () => {
  type Asked = { q: Question<string>; a: string };
  function deps(d: Draft, api: MockSetupApi, answers: string[], conflict: 'mine' | 'theirs' | 'cancel' = 'cancel') {
    const asked: Asked[] = [];
    const conflicts: string[] = [];
    let reloads = 0;
    return {
      asked,
      conflicts,
      reloads: () => reloads,
      deps: {
        draft: d,
        summary: api.summary,
        ask: async (q: Question<string>) => {
          const a = answers.shift() ?? q.cancel;
          asked.push({ q, a });
          return a;
        },
        conflict: async (_mine: string, theirs: string) => {
          conflicts.push(theirs);
          return conflict;
        },
        reload: () => {
          reloads++;
          return api.reload();
        },
      },
    };
  }

  async function opened(api: MockSetupApi, text?: string) {
    const d = new Draft(api, 'printer', memory());
    await d.open();
    if (text !== undefined) d.setText(text);
    await settle();
    return d;
  }

  it('saves a clean draft without a question', async () => {
    const api = mock();
    const d = await opened(api, (await api.read('template:ender3-skr-mini-eddy')).text);
    const t = deps(d, api, []);
    const o = await saveFlow(t.deps, false);
    expect(o.kind).toBe('saved');
    expect(t.asked).toEqual([]);
    expect(outcomeText(o)).toEqual({ text: 'Saved.', tone: 'ok' });
  });

  it('asks before applying over a running session, not in the config-error state', async () => {
    const api = mock('ok');
    const d = await opened(api);
    let t = deps(d, api, ['no']);
    expect((await saveFlow(t.deps, true)).kind).toBe('cancelled');
    expect(t.asked[0].q.body).toBe(APPLY_WARNING);
    t = deps(d, api, ['yes']);
    const o = await saveFlow(t.deps, true);
    expect(o.kind).toBe('applied');
    expect(t.reloads()).toBe(1);
    const empty = mock('missing');
    const e = await opened(empty, (await empty.read('template:sovol-zero')).text);
    t = deps(e, empty, []);
    expect((await saveFlow(t.deps, true)).kind).toBe('applied');
    expect(t.asked).toEqual([]);
  });

  it('asks before saving errors, and then does not apply', async () => {
    const api = mock('errors');
    const d = await opened(api);
    expect(d.errors).toBeGreaterThan(0);
    let t = deps(d, api, ['no']);
    expect((await saveFlow(t.deps, false)).kind).toBe('cancelled');
    t = deps(d, api, ['yes']);
    d.setText(d.text + '\n');
    await settle();
    const o = await saveFlow(t.deps, true);
    expect(o).toMatchObject({ kind: 'saved', notApplied: true });
    expect(t.reloads()).toBe(0);
  });

  it('asks when the daemon finds errors the page had not seen', async () => {
    const api = mock();
    const d = await opened(api);
    d.setText('format-version 1\nbogus 1\n');
    // Saved before the check came back.
    const t = deps(d, api, ['yes']);
    const o = await saveFlow(t.deps, false);
    expect(t.asked[0].q.body).toMatch(/^The daemon found errors/);
    expect(o).toMatchObject({ kind: 'saved', errors: 1 });
  });

  it('on a conflict writes over the file or takes its text', async () => {
    const api = mock('ok');
    const d = await opened(api);
    d.setText(d.text + '// mine\n');
    api.touch('printer');
    let t = deps(d, api, [], 'mine');
    const theirs = (await api.read('printer')).text;
    let o = await saveFlow(t.deps, false);
    expect(t.conflicts).toEqual([theirs]);
    expect(o.kind).toBe('saved');
    expect((await api.read('printer')).text).toContain('// mine');
    api.touch('printer');
    d.setText(d.text + '// again\n');
    t = deps(d, api, [], 'theirs');
    o = await saveFlow(t.deps, false);
    expect(o.kind).toBe('took-theirs');
    expect(d.text).toBe((await api.read('printer')).text);
    expect(d.dirty).toBe(false);
  });

  it('shows what the saved data overrides', () => {
    const note = 'note: p.kdl:3: `control` of heater "hotend" is overridden by the saved data';
    const text = (outcome: 'reloaded' | 'unchanged', output: string[]) =>
      outcomeText({ kind: 'applied', result: {} as never, reload: { outcome, errors: [], output, machine: null, diagnostics: [] } });
    for (const outcome of ['reloaded', 'unchanged'] as const) {
      expect(text(outcome, ['session ended', note])?.text).toContain(note);
      expect(text(outcome, ['session ended', note])?.tone).toBe('warn');
      expect(text(outcome, ['session ended'])?.tone).toBe('ok');
    }
  });

  it('reports a refusal while printing', async () => {
    const api = mock('ok', 'printing');
    const d = await opened(api);
    d.setText(d.text + '\n');
    await settle();
    const t = deps(d, api, ['yes']);
    const o = await saveFlow(t.deps, false);
    expect(o.kind).toBe('failed');
    expect(outcomeText(o)?.tone).toBe('fault');
  });
});
