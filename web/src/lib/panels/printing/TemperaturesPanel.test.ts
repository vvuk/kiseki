// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Temperatures panel: rows from the objects and without them, the
// target field (Enter, Set, Esc, a bad value), Off, All off with its
// reason, the presets (applied, stored, edited), the legend and the span.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { ALL, delta } from '../../api/objects-testkit';
import { cleanup, key, panel, type } from './testkit.svelte';
import { prefs } from '../../shell/prefs.svelte';
import { PRESETS_KEY, parsePresets, presets, presetsWhy, shippedPresets } from './presets.svelte';

beforeEach(() => {
  localStorage.clear();
  presets().reset();
});
afterEach(() => cleanup());

const idle = { daemon: { ...ALL.daemon, summary: 'idle', queue_running: null } };
const faulted = { daemon: { ...ALL.daemon, summary: 'faulted', queue_running: null } };

describe('Temperatures panel', () => {
  it('shows each heater and sensor from the objects', async () => {
    const p = await panel('temperatures', idle);
    expect(p.text('heater-bed-now')).toBe('59.8°');
    expect(p.target.textContent).toContain('41%');
    expect(p.q<HTMLInputElement>('heater-bed-target')!.value).toBe('60');
    expect(p.text('sensor-chamber')).toContain('chamber');
    expect(p.target.textContent).toContain('open circuit');
    p.s.push(delta({ 'heaters.bed': { temp: 61.25, target: 0 } }));
    await p.flush();
    expect(p.text('heater-bed-now')).toBe('61.3°');
    expect(p.q<HTMLInputElement>('heater-bed-target')!.value).toBe('');
  });

  it('draws the small chart in the basic view only where the panel has room for it', async () => {
    const p = await panel('temperatures', idle);
    expect(p.q('mini-chart')).not.toBeNull();
    p.props.size = { w: 5, h: 3, px: { w: 500, h: 250 } };
    await p.flush();
    expect(p.q('mini-chart')).toBeNull();
    expect(p.q('preset-PLA')).not.toBeNull();
  });

  it('renders with every object absent and before any snapshot', async () => {
    for (const view of ['basic', 'advanced'] as const) {
      const p = await panel('temperatures', {}, view, false, 4);
      expect(p.target.textContent).toMatch(/No heaters or sensors|Not connected/);
      const q = await panel('temperatures', { 'heaters.bed': null, 'sensors.chamber': null, daemon: null, job: null }, view, true, 4);
      expect(q.q<HTMLButtonElement>('all-off')!.disabled).toBe(true);
    }
  });

  it('sets a target on Enter or Set, once; Esc puts the field back; Off sends 0', async () => {
    const p = await panel('temperatures', idle);
    const f = () => p.q<HTMLInputElement>('heater-bed-target')!;
    type(f(), '70');
    expect(p.q('heater-bed-set')).not.toBeNull();
    key(f(), 'Enter');
    expect(p.actions()).toEqual([{ method: 'heater.set_target', params: { heater: 'bed', target: 70 } }]);
    // Sent: the field shows the target in force again.
    expect(f().value).toBe('60');
    type(f(), '65');
    key(f(), 'Escape');
    expect(f().value).toBe('60');
    type(f(), '55');
    p.click(p.q('heater-bed-set'));
    expect(p.sent('heater.set_target').at(-1)!.params).toEqual({ heater: 'bed', target: 55 });
    p.click(p.q('heater-bed-off'));
    expect(p.sent('heater.set_target').at(-1)!.params).toEqual({ heater: 'bed', target: 0 });
    expect(p.sent('heater.set_target')).toHaveLength(3);
  });

  it('refuses a target above the limit here, sending nothing', async () => {
    const p = await panel('temperatures', idle);
    type(p.q<HTMLInputElement>('heater-bed-target'), '300');
    key(p.q('heater-bed-target'), 'Enter');
    expect(p.sent('heater.set_target')).toHaveLength(0);
    type(p.q<HTMLInputElement>('heater-bed-target'), 'abc');
    key(p.q('heater-bed-target'), 'Enter');
    expect(p.sent('heater.set_target')).toHaveLength(0);
  });

  it('disables the heaters with the reason while faulted, All off while printing or with an eddy session', async () => {
    const e = await panel('temperatures', idle);
    expect(e.q('all-off')!.title).toMatch(/eddy calibration session/);
    cleanup();
    const p = await panel('temperatures', faulted);
    const f = p.q<HTMLInputElement>('heater-bed-target')!;
    expect(f.disabled).toBe(true);
    expect(f.title).toMatch(/faulted/);
    expect(p.q<HTMLButtonElement>('heater-bed-off')!.disabled).toBe(true);
    expect(p.q<HTMLButtonElement>('preset-PLA')!.disabled).toBe(true);
    cleanup();
    const q = await panel('temperatures', { daemon: { ...ALL.daemon, summary: 'printing', queue_running: null } });
    expect(q.q<HTMLInputElement>('heater-bed-target')!.disabled).toBe(false);
    expect(q.q<HTMLButtonElement>('all-off')!.disabled).toBe(true);
    expect(q.q('all-off')!.title).toBe('Unavailable while a job is running.');
  });

  it('turns every heater off when idle after asking, one request', async () => {
    const p = await panel('temperatures', { ...idle, 'calibration.eddy': { ...ALL['calibration.eddy'], session: null } });
    p.click(p.q('all-off'));
    expect(p.actions()).toEqual([]);
    expect(p.text('alloff-ask-text')).toMatch(/every heater off/);
    expect(document.activeElement).toBe(p.q('alloff-ask-yes'));
    key(p.q('alloff-ask-yes'), 'Escape');
    expect(p.q('alloff-ask')).toBeNull();
    p.click(p.q('all-off'));
    p.click(p.q('alloff-ask-yes'));
    expect(p.actions()).toEqual([{ method: 'heater.off_all', params: {} }]);
    expect(p.q('alloff-ask')).toBeNull();
  });

  it('turns every heater off at once with the confirmation switched off', async () => {
    prefs.setConfirm('allOff', false);
    try {
      const p = await panel('temperatures', { ...idle, 'calibration.eddy': { ...ALL['calibration.eddy'], session: null } });
      p.click(p.q('all-off'));
      expect(p.actions()).toEqual([{ method: 'heater.off_all', params: {} }]);
      expect(p.q('alloff-ask')).toBeNull();
    } finally {
      prefs.setConfirm('allOff', true);
    }
  });

  it('applies a preset: one set_target per heater it names that this printer has', async () => {
    expect(shippedPresets(['hotend', 'bed', 'fan_heater'], new Set(['hotend'])).map((x) => x.targets)).toEqual([
      { hotend: 210, bed: 60 },
      { hotend: 240, bed: 80 },
      { hotend: 250, bed: 100 },
    ]);
    // The hotend is the toolhead's heater, whatever its name; a heater
    // called `hotend` that no toolhead names gets no hotend target.
    expect(shippedPresets(['melt', 'hotend', 'bed'], new Set(['melt']))[0].targets).toEqual({ melt: 210, bed: 60 });
    const p = await panel('temperatures', idle);
    // The bed is at PLA's 60 already.
    expect(p.q('preset-PLA')!.getAttribute('aria-pressed')).toBe('true');
    expect(p.q('preset-PETG')!.getAttribute('aria-pressed')).toBe('false');
    p.click(p.q('preset-PETG'));
    expect(p.actions()).toEqual([{ method: 'heater.set_target', params: { heater: 'bed', target: 80 } }]);
  });

  it("aims the shipped presets' targets by the heaters' kinds when the daemon states them", async () => {
    const h = (kind: string | null) => ({ ...ALL['heaters.bed'], kind, temp: 20, target: 0, max_target: 260 });
    const p = await panel('temperatures', {
      ...idle,
      'heaters.bed': h('other'),
      'heaters.plate': h('bed'),
      'heaters.nozzle': h('hotend'),
    });
    p.click(p.q('preset-PLA'));
    expect(p.actions()).toEqual([
      { method: 'heater.set_target', params: { heater: 'plate', target: 60 } },
      { method: 'heater.set_target', params: { heater: 'nozzle', target: 210 } },
    ]);
  });

  it("aims the shipped presets' hotend target at the toolhead's heater, whatever its name", async () => {
    const p = await panel('temperatures', {
      ...idle,
      'toolheads.t0': { ...ALL['toolheads.t0'], heater: 'heaters.melt' },
      'heaters.bed': { ...ALL['heaters.bed'], temp: 20, target: 0 },
      'heaters.melt': { ...ALL['heaters.bed'], kind: null, temp: 20, target: 0, max_target: 260 },
      'heaters.hotend': { ...ALL['heaters.bed'], kind: null, temp: 20, target: 0, max_target: 260 },
    });
    p.click(p.q('preset-PLA'));
    expect(p.actions()).toEqual([
      { method: 'heater.set_target', params: { heater: 'bed', target: 60 } },
      { method: 'heater.set_target', params: { heater: 'melt', target: 210 } },
    ]);
  });

  it('edits the presets and keeps them in this browser; 0 is off', async () => {
    const p = await panel('temperatures', idle, 'advanced', true, 4);
    p.click(p.q('presets-edit'));
    const ed = p.q('presets-editor')!;
    const inputs = [...ed.querySelectorAll<HTMLInputElement>('input')];
    // Name, bed per row: PLA, PETG, ABS.
    type(inputs[0], 'Cool');
    type(inputs[1], '0');
    p.click(p.q('presets-save'));
    expect(JSON.parse(localStorage.getItem(PRESETS_KEY)!)[0]).toEqual({ name: 'Cool', targets: { bed: 0 } });
    expect(p.q('presets-editor')).toBeNull();
    p.click(p.q('preset-Cool'));
    expect(p.actions()).toEqual([{ method: 'heater.set_target', params: { heater: 'bed', target: 0 } }]);
  });

  it('hides and shows a series from its legend row, and keeps the span in its options', async () => {
    const p = await panel('temperatures', idle, 'advanced', true, 4);
    expect(p.target.textContent).toContain('at least 6 rows');
    const lg = () => p.q('legend-bed')!;
    expect(lg().getAttribute('aria-pressed')).toBe('true');
    p.click(lg());
    expect(p.options.at(-1)).toEqual({ hidden: ['bed'] });
    expect(lg().getAttribute('aria-pressed')).toBe('false');
    p.click(p.q('legend-chamber'));
    expect(p.options.at(-1)).toEqual({ hidden: ['bed', 'chamber'] });
    p.click(lg());
    expect(p.options.at(-1)).toEqual({ hidden: ['chamber'] });
    p.click(p.btn('1 h'));
    expect(p.options.at(-1)).toEqual({ hidden: ['chamber'], span: '1h' });
    expect(p.btn('1 h')!.getAttribute('aria-checked')).toBe('true');
    // Control kind and limit per heater.
    expect(p.target.textContent).toContain('model · limit 120°');
  });

  it('has a row per fan in the advanced view only: a slider set by hand, or its rule', async () => {
    const free = { ...(ALL['fans.part'] as object), rule: null, forced: false, duty: 0.4 };
    const over = { ...idle, 'fans.part': free, 'fans.case': { ...free, rule: 'with-motors' } } as never;
    const p = await panel('temperatures', over, 'advanced');
    expect(p.text('fan-part')).toContain('40%');
    expect(p.q('fan-part-slider')).not.toBeNull();
    expect(p.q('fan-case-slider')).toBeNull();
    expect(p.text('fan-case-rule')).toContain('with-motors');
    // Its legend entry is its own, not that of a heater of the same name.
    p.click(p.q('legend-fan:part'));
    expect(p.options.at(-1)).toEqual({ hidden: ['fan:part'] });
    cleanup();
    expect((await panel('temperatures', over)).q('temps-fans')).toBeNull();
  });
});

describe('Temperatures panel: fixes of the review (K-845)', () => {
  const bedNoLimit = { ...idle, 'heaters.bed': { ...ALL['heaters.bed'], max_target: null } };
  const store = (v: unknown) => {
    localStorage.setItem(PRESETS_KEY, typeof v === 'string' ? v : JSON.stringify(v));
    // The page reads the stored presets once; a fresh store reads them again.
    const r = parsePresets(localStorage.getItem(PRESETS_KEY));
    presets().saved = r.list;
    presets().notice = r.notice;
  };

  // Plain decimal only, 0..max_target; nothing else reaches the daemon.
  for (const [raw, sent, max] of [
    ['0x50', null, 120],
    ['1e3', null, null],
    ['Infinity', null, 120],
    ['-0', null, 120],
    ['210,5', null, null],
    ['80abc', null, 120],
    ['121', null, 120],
    ['501', null, null],
    ['.5', 0.5, 120],
    ['  ', 0, 120],
    ['500', 500, null],
    ['120', 120, 120],
  ] as const) {
    it(`target ${JSON.stringify(raw)} (limit ${max})`, async () => {
      const p = await panel('temperatures', max === null ? bedNoLimit : idle);
      type(p.q<HTMLInputElement>('heater-bed-target'), raw);
      if (sent === null) {
        expect(p.q<HTMLButtonElement>('heater-bed-set')!.disabled).toBe(true);
        expect(p.q('heater-bed-target')!.getAttribute('aria-invalid')).toBe('true');
        expect(p.text('heater-bed-err')).toMatch(/^bed target: /);
        expect(p.q('heater-bed-set')!.getAttribute('aria-describedby')).toBe(p.q('heater-bed-err')!.id);
      }
      key(p.q('heater-bed-target'), 'Enter');
      expect(p.sent('heater.set_target').map((r) => r.params)).toEqual(sent === null ? [] : [{ heater: 'bed', target: sent }]);
    });
  }

  it('repairs a stored list with a name used twice instead of failing on every mount', async () => {
    store([{ name: 'PLA', targets: { bed: 60 } }, { name: 'pla ', targets: { bed: 100 } }, { name: 'ABS', targets: { bed: 90 } }]);
    const p = await panel('temperatures', idle);
    expect([...p.target.querySelectorAll('[data-testid^="preset-"]')].map((b) => b.textContent)).toEqual(['PLA', 'pla (2)', 'ABS']);
    expect(p.text('presets-notice')).toMatch(/"pla" was used twice: renamed "pla \(2\)"/);
    cleanup();
    // A second mount works too.
    const q = await panel('temperatures', idle, 'advanced');
    expect(q.q('preset-ABS')).not.toBeNull();
  });

  it('reads any damaged stored presets without throwing', () => {
    for (const text of ['{', '"x"', '{"name":"PLA"}', 'null', '[1, null, "PLA", []]', '[{"name":"   "}]', '[{"name":42}]', '[{"name":"x","targets":[1]}]', '[{"name":"x","targets":{"bed":"hot","e":-1,"f":1e999}}]']) {
      const r = parsePresets(text);
      expect(r.notice, text).not.toBeNull();
      for (const p of r.list ?? []) expect(p.name.trim(), text).not.toBe('');
    }
    expect(parsePresets(JSON.stringify([{ name: 'x'.repeat(40), targets: {} }])).list![0].name).toBe('x'.repeat(24));
    const many = Array.from({ length: 12 }, (_, i) => ({ name: `P${i}`, targets: {} }));
    expect(parsePresets(JSON.stringify(many)).list).toHaveLength(8);
    expect(parsePresets(null)).toEqual({ list: null, notice: null });
    expect(parsePresets(JSON.stringify([{ name: 'PLA', targets: { bed: 60 } }]))).toEqual({ list: [{ name: 'PLA', targets: { bed: 60 } }], notice: null });
  });

  it('shows the shipped presets with a notice when the stored text is not a list', async () => {
    store('{not json');
    const p = await panel('temperatures', idle);
    expect(p.q('preset-PLA')).not.toBeNull();
    expect(p.text('presets-notice')).toMatch(/could not be read/);
  });

  for (const [name2, msg] of [
    ['PLA ', /"PLA" is already preset 1's name/],
    ['  pla', /"pla" is already preset 1's name/],
    ['   ', /Preset 2: give it a name/],
    ['', /Preset 2: give it a name/],
  ] as const) {
    it(`refuses to save the preset name ${JSON.stringify(name2)}, storing nothing`, async () => {
      const p = await panel('temperatures', idle, 'advanced');
      p.click(p.q('presets-edit'));
      type(p.target.querySelector<HTMLInputElement>('[aria-label="Preset 2 name"]'), name2);
      p.click(p.q('presets-save'));
      expect(p.text('presets-note')).toMatch(msg);
      expect(p.q('presets-editor')).not.toBeNull();
      expect(localStorage.getItem(PRESETS_KEY)).toBeNull();
    });
  }

  it('checks every name rule in the store too', () => {
    expect(presetsWhy([{ name: 'x'.repeat(25), targets: {} }])).toMatch(/at most 24/);
    expect(presetsWhy([{ name: 'constructor', targets: {} }, { name: '__proto__', targets: {} }])).toBeNull();
    expect(presetsWhy(Array.from({ length: 9 }, (_, i) => ({ name: `P${i}`, targets: {} })))).toMatch(/At most 8/);
    expect(presets().save([{ name: 'A', targets: {} }, { name: 'a', targets: {} }])).toMatch(/already/);
    expect(localStorage.getItem(PRESETS_KEY)).toBeNull();
  });

  it("names the heater over its limit in the editor, and refuses text that is not a number", async () => {
    const p = await panel('temperatures', idle, 'advanced');
    p.click(p.q('presets-edit'));
    type(p.target.querySelector<HTMLInputElement>('[aria-label="Preset PLA bed °C"]'), '130');
    p.click(p.q('presets-save'));
    expect(p.text('presets-note')).toMatch(/PLA: bed target: 130 is outside 0 to 120 °C/);
    type(p.target.querySelector<HTMLInputElement>('[aria-label="Preset PLA bed °C"]'), '0x50');
    p.click(p.q('presets-save'));
    expect(p.text('presets-note')).toMatch(/not a plain number/);
    expect(localStorage.getItem(PRESETS_KEY)).toBeNull();
  });

  it('applies a preset only to the heaters the printer has', async () => {
    store([{ name: 'Two', targets: { bed: 70, ghost: 300 } }]);
    const p = await panel('temperatures', idle);
    p.click(p.q('preset-Two'));
    expect(p.actions()).toEqual([{ method: 'heater.set_target', params: { heater: 'bed', target: 70 } }]);
  });

  it('refuses a whole preset above a limit, naming the heater, sending nothing', async () => {
    store([{ name: 'Hot', targets: { bed: 999, ghost: 50 } }]);
    const p = await panel('temperatures', idle);
    expect(p.q('preset-Hot')!.title).toMatch(/bed 999 °C is above its limit of 120 °C/);
    p.click(p.q('preset-Hot'));
    expect(p.actions()).toEqual([]);
    expect(p.app.failures.at(-1)!.message).toMatch(/Preset Hot: bed 999 °C is above its limit of 120 °C; nothing was set/);
  });

  it('shows why the heaters are locked as a line, why All off is only in its tooltip', async () => {
    const f = await panel('temperatures', { ...idle, daemon: { ...ALL.daemon, summary: 'faulted' } });
    expect(f.text('temps-lock')).toMatch(/^Locked: The machine is faulted/);
    expect(f.q('heater-bed-off')!.getAttribute('aria-describedby')).toBe(f.q('temps-lock')!.id);
    expect(f.q('heater-bed-off')!.getAttribute('aria-label')).toBe('bed off');
    cleanup();
    const p = await panel('temperatures', { ...idle, daemon: { ...ALL.daemon, summary: 'printing' } });
    expect(p.q('temps-lock')).toBeNull();
    expect(p.text('alloff-why')).toBe('Unavailable while a job is running.');
    expect(p.q('alloff-why')!.className).toBe('sr-only');
    expect(p.q('all-off')!.getAttribute('aria-describedby')).toBe(p.q('alloff-why')!.id);
    cleanup();
    // A short command: no visible line, which would move the panel.
    const r = await panel('temperatures', { ...idle, daemon: { ...ALL.daemon, summary: 'idle', queue_running: 'machine.home' } });
    expect(r.q<HTMLButtonElement>('all-off')!.disabled).toBe(true);
    expect(r.q('all-off')!.title).toMatch(/machine\.home is running/);
    expect(r.q('alloff-why')!.className).toBe('sr-only');
  });
});

describe('Temperatures panel: preset keys', () => {
  it('draws presets with the same name without failing (keyed by place)', async () => {
    presets().saved = [
      { name: 'PLA', targets: { bed: 60 } },
      { name: 'PLA', targets: { bed: 100 } },
    ];
    const p = await panel('temperatures', idle, 'advanced');
    expect(p.target.querySelectorAll('[data-testid="preset-PLA"]')).toHaveLength(2);
    expect(p.q('panel-error')).toBeNull();
  });
});
