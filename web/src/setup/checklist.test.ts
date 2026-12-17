// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import shipped from 'virtual:setup-mock-files';
import { applyEdits, parseKdl } from './mock/kdl';
import { MockSetupApi } from './mock/api';
import { mergeLayers, type BuildContext } from './builder';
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

  it('axes, homing without an endstop, an extruder without its stepper', () => {
    const its = items(`${DEV}axis "x" { position-min 0; position-max 1; homing { direction "min"; speed 5; } }\nkinematics "cartesian" { max-velocity 1; max-accel 1; }\nextruder { }\n`);
    expect(its.find((i) => i.id === 'axes')!.detail).toBe('No axis y, z');
    expect(its.find((i) => i.id === 'homing')).toMatchObject({ level: 'required', state: 'todo', detail: 'axis x has homing but no endstop' });
    expect(its.find((i) => i.id === 'extruder')).toMatchObject({ level: 'required', state: 'todo' });
    expect(its.find((i) => i.id === 'hotend')).toMatchObject({ level: 'print', state: 'todo' });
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
    const ctx = ctxOf(`${DEV}include "printers/k.kdl"\n`, new Map([['printers/k.kdl', { nodes: outline(inc), text: inc }]]));
    expect(state(checklist(ctx, new Map(), { formatVersion: true })).kinematics).toBe('ok');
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
