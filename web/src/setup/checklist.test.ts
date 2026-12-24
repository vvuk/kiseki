// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import shipped from 'virtual:setup-mock-files';
import { applyEdits, parseKdl } from './mock/kdl';
import { MockSetupApi } from './mock/api';
import { axisText, clearVerify, heaterText, mergeLayers, SETUP_CHECK, stepperNodes, verifyMarks, type BuildContext } from './builder';
import { checklist, linkProblem, progress, type CheckItem, type Marks } from './checklist';
import { builtPrinter, includingTemplate } from './start';
import { layersOf, type Included } from './builder.svelte';
import { placeDiagnostics } from './tree';
import printerSchema from './mock/fixtures/schema-printer.json';
import skrMini from './mock/fixtures/board-resources-skr-mini.json';
import type { BoardResources, OutlineNode, Schema } from './types';

const schema = printerSchema as Schema;
const skr = skrMini as BoardResources;

function outline(t: string): OutlineNode[] {
  const r = parseKdl(t);
  if ('error' in r) throw r.error;
  return r.nodes;
}

function ctxOf(text: string, includes = new Map<string, Included>()): BuildContext {
  return { merged: mergeLayers(schema, layersOf(outline(text), includes)), boards: new Map([['main', skr]]) };
}

const items = (text: string, marks = new Map<number, Marks>()) => {
  const ctx = ctxOf(text);
  return checklist(ctx, marks, { formatVersion: ctx.merged.some((m) => m.name === 'format-version') });
};
const state = (its: CheckItem[]) => Object.fromEntries(its.map((i) => [i.id, i.state]));

const DEV = 'format-version 1\ndevice "main" board="btt-skr-mini-e3-v3.0" { link "usb" id="abc"; }\n';

describe('checklist rules', () => {
  it('an empty config needs the format line and a device', () => {
    const its = items('');
    expect(its[0]).toMatchObject({ id: 'format', state: 'todo' });
    expect(its.find((i) => i.id === 'device')).toMatchObject({ state: 'todo', action: { kind: 'edit' } });
    expect(its.find((i) => i.id === 'kinematics')!.state).toBe('todo');
  });

  it('a link needs what its kind needs', () => {
    const dev = (l: string) => ctxOf(`device "main" board="b" { ${l} }`).merged[0];
    expect(linkProblem(dev('link "usb"'), 'usb')).toContain('needs id=');
    expect(linkProblem(dev('link "usb" id="x"'), 'usb')).toBeNull();
    expect(linkProblem(dev('link "usb" sim=#true'), 'usb')).toBeNull();
    expect(linkProblem(dev('link "can" id="x"'), 'can')).toContain('interface=');
    expect(linkProblem(dev('link "tft-uart" id="x"'), 'uart')).toContain('path=');
    expect(linkProblem(dev(''), null)).toContain('no link');
  });

  it('cartesian roles, the steppers they name, a stepper on no role', () => {
    let s = state(items(`${DEV}kinematics "cartesian" { max-velocity 1; max-accel 1; x "sx"; }\n`));
    expect(s).toMatchObject({ kinematics: 'ok', roles: 'todo', steppers: 'todo' });
    s = state(items(`${DEV}kinematics "corexy" { max-velocity 1; max-accel 1; a "p"; b "q"; z "r"; }\nstepper "p" motor="main:X" { rotation-distance 40; }\nstepper "q" motor="main:Y" { rotation-distance 40; }\nstepper "r" motor="main:Z" { rotation-distance 8; }\nstepper "s" motor="main:E" { rotation-distance 8; }\n`));
    expect(s).toMatchObject({ roles: 'ok', steppers: 'ok', stray: 'todo' });
  });

  it('axes, homing without an endstop, a toolhead extruder without its stepper', () => {
    const its = items(`${DEV}axis "x" { position-min 0; position-max 1; homing { direction "min"; speed 5; } }\nkinematics "cartesian" { max-velocity 1; max-accel 1; }\ntoolhead "t0" { extruder { } }\n`);
    expect(its.find((i) => i.id === 'axes')!.detail).toBe('No axis y, z');
    expect(its.find((i) => i.id === 'homing')).toMatchObject({ level: 'required', state: 'todo', detail: 'axis x has homing but no endstop' });
    expect(its.find((i) => i.id === 'toolhead')).toMatchObject({ level: 'required', state: 'todo', detail: 'toolhead t0: its extruder names no stepper' });
    expect(its.find((i) => i.id === 'hotend')).toMatchObject({ level: 'print', state: 'todo' });
  });

  it('no toolhead: one action adds the extruder stepper and the toolhead naming it', () => {
    const its = items(`${DEV}kinematics "cartesian" { max-velocity 1; max-accel 1; }\nheater "hotend" output="main:HE0" sensor="main:TH0" { max-temp 1; }\nfan "part" output="main:FAN0"\n`);
    const t = its.find((i) => i.id === 'toolhead')!;
    expect(t).toMatchObject({ level: 'print', state: 'todo', detail: 'No toolhead: nothing extrudes' });
    const texts = t.action?.kind === 'edit' ? t.action.edits.map((e) => (e.op === 'add-node' ? e.text : '')) : [];
    expect(texts[0]).toMatch(/^stepper "extruder" motor="main:E"/);
    expect(texts.at(-1)).toBe('toolhead "t0" {\n    heater "hotend"\n    part-fan "part"\n    extruder {\n        stepper "extruder"\n        min-extrude-temp 170\n    }\n}');
    // The extruder's stepper is no stray once a toolhead names it.
    const s = state(items(`${DEV}kinematics "cartesian" { max-velocity 1; max-accel 1; x "a"; y "b"; z "c"; }\nstepper "a" motor="main:X" { rotation-distance 1; }\nstepper "b" motor="main:Y" { rotation-distance 1; }\nstepper "c" motor="main:Z" { rotation-distance 1; }\nstepper "e" motor="main:E" { rotation-distance 1; }\ntoolhead "t0" { heater "hotend"; extruder { stepper "e"; } }\n`));
    expect(s).toMatchObject({ steppers: 'ok', toolhead: 'ok', hotend: 'todo', 'part-fan': 'optional' });
    expect(s.stray).toBeUndefined();
  });

  it('an error on a component turns its item red and opens it', () => {
    const t = `${DEV}kinematics "cartesian" { max-velocity 1; max-accel 1; x "a"; y "b"; z "c"; }\nstepper "a" motor="main:X" { rotation-distance 1; }\nstepper "b" motor="main:Y" { rotation-distance 1; }\nstepper "c" motor="main:Z2" { rotation-distance 1; }\n`;
    const its = items(t, new Map([[5, { errors: 1, warnings: 0, message: 'unknown socket `main:Z2`' }]]));
    expect(its.find((i) => i.id === 'steppers')).toMatchObject({ state: 'error', detail: 'unknown socket `main:Z2`', action: { kind: 'open', key: 'stepper:c' } });
  });

  it('optional items and the count', () => {
    const its = items(DEV);
    expect(its.find((i) => i.id === 'bed')).toMatchObject({ level: 'optional', state: 'optional' });
    const p = progress(its);
    expect(p.total).toBe(its.filter((i) => i.level !== 'optional').length);
  });

  it('sees nodes an include defines', () => {
    const inc = 'kinematics "cartesian" { max-velocity 1; max-accel 1; }\n';
    const ctx = ctxOf(`${DEV}include "printers/k.kdl"\n`, new Map([['printers/k.kdl', { id: 'include:printers/k.kdl', nodes: outline(inc), text: inc }]]));
    expect(state(checklist(ctx, new Map(), { formatVersion: true })).kinematics).toBe('ok');
  });
});

describe('values the presets cannot know', () => {
  const ctx = ctxOf(DEV);
  const limit = (t: string, k: string) => Number(new RegExp(`${k} (\\d+)`).exec(t)![1]);

  it('heater limits are no higher than the shipped first-run values, every guess marked', () => {
    const hot = heaterText(ctx, 'hotend');
    const bed = heaterText(ctx, 'bed');
    expect(limit(hot, 'max-temp')).toBeLessThanOrEqual(275);
    expect(limit(hot, 'max-target')).toBeLessThanOrEqual(220);
    expect(limit(bed, 'max-temp')).toBeLessThanOrEqual(120);
    expect(limit(bed, 'max-target')).toBeLessThanOrEqual(70);
    for (const t of [hot, bed]) for (const k of ['sensor-type', 'max-temp', 'max-target']) expect(t.split('\n').find((l) => l.includes(k))).toContain(SETUP_CHECK);
    const st = stepperNodes(ctx, 'stepper-x', 'x').join('\n');
    expect(st.split('\n').find((l) => l.includes('rotation-distance'))).toContain(SETUP_CHECK);
    const ax = axisText(ctx, 'x').split('\n');
    for (const k of ['position-max', 'endstop', 'direction']) expect(ax.find((l) => l.includes(k))).toContain(SETUP_CHECK);
  });

  it('a marked component stays to check until the user says so, then the comments go', () => {
    const text = `${DEV}${heaterText(ctx, 'hotend', 'hotend')}\n`;
    const its = checklist(ctxOf(text), new Map(), { formatVersion: true, text, nodes: outline(text) });
    const v = its.find((i) => i.id === 'verify:heater:hotend')!;
    expect(v).toMatchObject({ level: 'print', state: 'todo', action: { kind: 'text' } });
    expect(v.detail).toContain('max-temp');
    expect(progress(its).open).toBeGreaterThan(0);
    const after = v.action?.kind === 'text' ? v.action.text : '';
    expect(after).not.toContain(SETUP_CHECK);
    expect(after).toContain('max-temp 275\n');
    expect(parseKdl(after)).not.toHaveProperty('error');
    expect(checklist(ctxOf(after), new Map(), { formatVersion: true, text: after, nodes: outline(after) }).some((i) => i.id.startsWith('verify:'))).toBe(false);
  });

  /** Setup's marks in `text`'s top-level nodes, and the text with them cleared. */
  const marksOf = (text: string) => {
    const nodes = outline(text);
    let after = text;
    for (const n of [...nodes].reverse()) after = clearVerify(after, n);
    return { marks: nodes.flatMap((n) => verifyMarks(text, n)), after };
  };

  it("only Setup's own marks go, never a string, a block comment or a user's VERIFY note", () => {
    const keep = [
      // A raw string, a multi-line string (a macro's G-code), a block
      // comment: the mark's wording inside them is text, not a mark.
      `macro "m" {\n    gcode #"M118 say "hi ${SETUP_CHECK} later"#\n}`,
      `macro "n" {\n    gcode """\n        G28 ${SETUP_CHECK} homing order\n        """\n}`,
      `heater "h" {\n    /* old ${SETUP_CHECK} */ max-temp 275\n    max-target 220 /* ${SETUP_CHECK} x */\n}`,
      `fan "part" output="main:FAN0" { name "x ${SETUP_CHECK} y"; }`,
      // The user's own notes, the shipped configs' wording.
      `axis "y" {\n    // VERIFY with a ruler: every millimetre the\n    // bed moves must be a millimetre on the scale.\n    position-max 220 // VERIFY: the travel\n}`,
    ].join('\n') + '\n';
    expect(marksOf(keep)).toEqual({ marks: [], after: keep });
    // With Setup's marks among them, only those go, values kept.
    const mixed = keep.replace('position-max 220 // VERIFY: the travel', `position-max 220 ${SETUP_CHECK} the travel\n    position-min 0 // VERIFY: mine`)
      .replace('max-temp 275\n', `max-temp 275   ${SETUP_CHECK} what your hotend takes\r\n`);
    const r = marksOf(mixed);
    expect(r.marks).toEqual([`/* old ${SETUP_CHECK} */ max-temp 275   ${SETUP_CHECK} what your hotend takes`, `position-max 220 ${SETUP_CHECK} the travel`]);
    expect(r.after).toBe(keep.replace('max-temp 275\n', 'max-temp 275\r\n').replace('position-max 220 // VERIFY: the travel', 'position-max 220\n    position-min 0 // VERIFY: mine'));
    expect(parseKdl(r.after)).not.toHaveProperty('error');
  });

  it('a shipped config has no Setup marks: its VERIFY notes stay', () => {
    const text = (shipped as Record<string, string>)['printers/ender3-skr-mini-eddy.kdl'];
    expect(text).toContain('// VERIFY with a ruler');
    expect(marksOf(text)).toEqual({ marks: [], after: text });
  });
});

describe('builder flow', () => {
  it('a new printer from its board, then every checklist action, loads', async () => {
    const api = new MockSetupApi(shipped, { scenario: 'missing', latency: 0 });
    let text = builtPrinter({ device: 'main', board: 'btt-skr-mini-e3-v3.0', link: { name: 'usb', how: 'id', id: 'q0eysk1s87ex' }, kinematics: 'cartesian' });
    const boards = new Map([['main', await api.boardResources('btt-skr-mini-e3-v3.0')]]);
    for (let round = 0; round < 12; round++) {
      const nodes = outline(text);
      const v = await api.validate('printer', { printer: text });
      const marks = new Map<number, Marks>();
      for (const p of placeDiagnostics(v.diagnostics, 'printer', text, nodes)) {
        if (!p.path) continue;
        const m = marks.get(p.path[0]) ?? { errors: 0, warnings: 0, message: null };
        if (p.diag.severity === 'error') m.errors++;
        else m.warnings++;
        m.message ??= p.diag.message;
        marks.set(p.path[0], m);
      }
      const its = checklist({ merged: mergeLayers(schema, [{ from: null, nodes }]), boards }, marks, { formatVersion: true });
      const next = its.find((i) => i.state !== 'ok' && i.state !== 'optional' && i.action?.kind === 'edit');
      if (!next) {
        expect(its.filter((i) => i.level !== 'optional').every((i) => i.state === 'ok')).toBe(true);
        expect(v.loads).toBe(true);
        expect(v.diagnostics.filter((d) => d.severity === 'error')).toEqual([]);
        expect(text).toContain('heater "hotend"');
        expect(text).toContain('toolhead "t0"');
        expect(text).not.toMatch(/^\s*e "/m);
        return;
      }
      if (next.action?.kind === 'edit') text = applyEdits(text, next.action.edits);
    }
    throw new Error('the checklist did not settle');
  });

  it('a template included: the include is read through the daemon', async () => {
    const api = new MockSetupApi(shipped, { scenario: 'missing', latency: 0 });
    const r = await api.read('include:printers/ender3-skr-mini-eddy.kdl');
    expect(r.info.kind).toBe('include');
    expect(includingTemplate('ender3-skr-mini-eddy')).toContain('include "printers/ender3-skr-mini-eddy.kdl"');
  });
});
