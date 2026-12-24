// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { parseKdl } from './mock/kdl';
import { axisText, catalogue, components, freeSocket, groupOf, mergeLayers, newComponentText, socketUses, stepperNodes, summaryOf, type BuildContext } from './builder';
import { BuilderData, includeText, layersOf } from './builder.svelte';
import type { Session } from './session.svelte';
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

const CONFIG = `format-version 1
include "printers/base.kdl"
device "main" board="btt-skr-mini-e3-v3.0" { link "usb" id="abc"; }
stepper "stepper-x" motor="main:X" { rotation-distance 40; run-current 0.5; }
heater "hotend" output="main:HE0" sensor="main:TH0" { max-temp 285; }
fan "part" output="main:FAN0"
gcode-macro "PARK" { gcode "G28" }
mystery 1
`;

const BASE = `stepper "stepper-x" motor="main:Y" { rotation-distance 20; microsteps 32; }
stepper "stepper-y" motor="main:Y" { rotation-distance 40; }
axis "x" { position-min 0; position-max 200; endstop "main:X-STOP" trigger="low"; homing { direction "min"; speed 50; } }
`;

describe('components', () => {
  const nodes = outline(CONFIG);
  const merged = mergeLayers(schema, layersOf(nodes, new Map([['printers/base.kdl', { id: 'include:printers/base.kdl', nodes: outline(BASE), text: BASE }]])));

  it('groups every top-level node, unknown ones too', () => {
    const cs = components(merged, new Map());
    const by = Object.fromEntries(cs.map((c) => [c.key, c.group]));
    expect(by['device:main']).toBe('machine');
    expect(by['stepper:stepper-x']).toBe('motion');
    expect(by['axis:x']).toBe('motion');
    expect(by['heater:hotend']).toBe('thermal');
    expect(by['gcode-macro:PARK']).toBe('macros');
    expect(by['mystery']).toBe('extras');
    expect(by['format-version']).toBe('file');
    expect(cs.some((c) => c.name === 'include')).toBe(true);
    expect(groupOf('eddy-probe')).toBe('probing');
  });

  it('merges includes: overrides, include-only components', () => {
    const cs = components(merged, new Map());
    const x = cs.find((c) => c.key === 'stepper:stepper-x')!;
    expect(x.path).toEqual([3]);
    expect(x.overrides).toBe('printers/base.kdl');
    // This file's motor and travel win; the include's microsteps stay.
    const mx = merged.find((m) => m.name === 'stepper' && m.arg === 'stepper-x')!;
    expect(summaryOf(mx.node)).toBe('main:X · 40 mm/rev · 0.5 A');
    expect(mx.node.children!.some((c) => c.name === 'microsteps')).toBe(true);
    const y = cs.find((c) => c.key === 'stepper:stepper-y')!;
    expect(y).toMatchObject({ path: null, from: 'printers/base.kdl' });
    expect(cs.find((c) => c.key === 'axis:x')!.summary).toBe('0 to 200 · main:X-STOP · home min');
  });

  it('a remove takes an included node out', () => {
    const own = outline('include "printers/base.kdl"\nremove stepper "stepper-y"\n');
    const m = mergeLayers(schema, layersOf(own, new Map([['printers/base.kdl', { id: 'include:printers/base.kdl', nodes: outline(BASE), text: BASE }]])));
    expect(m.some((x) => x.name === 'stepper' && x.arg === 'stepper-y')).toBe(false);
  });

  it('an include’s own include is read from the file that names it', async () => {
    const files: Record<string, [string, string]> = {
      'printer include:macros/all.kdl': ['include:macros/all.kdl', 'include "printing.kdl"\n'],
      'include:macros/all.kdl include:printing.kdl': ['include:macros/printing.kdl', 'fan "part"\n'],
    };
    const api = {
      read: async (id: string, _backup: undefined, from: string) => {
        const f = files[`${from} ${id}`];
        if (!f) throw new Error('not there');
        return { info: { id: f[0] }, text: f[1] };
      },
      outline: async (t: string) => ({ nodes: outline(t) }),
    };
    const b = new BuilderData({ api } as unknown as Session);
    b.sync(['macros/all.kdl'], []);
    await expect.poll(() => b.includes.size).toBe(2);
    const layers = layersOf(outline('include "macros/all.kdl"\n'), b.includes);
    expect(layers.map((l) => l.from)).toEqual(['macros/printing.kdl', 'macros/all.kdl', null]);
    expect(includeText(b.includes, layers[0].from!)).toBe('fan "part"\n');
    // The same name in the config itself is another file.
    b.sync(['printing.kdl'], []);
    await expect.poll(() => b.includes.get('printing.kdl')).toEqual({ error: 'not there' });
  });

  it('marks come from this file’s diagnostics', () => {
    const cs = components(merged, new Map([[4, { errors: 2, warnings: 0, message: 'unknown socket' }]]));
    expect(cs.find((c) => c.key === 'heater:hotend')).toMatchObject({ errors: 2, message: 'unknown socket' });
    expect(cs.find((c) => c.key === 'device:main')!.errors).toBe(0);
  });

  it('summaries say what each is', () => {
    expect(summaryOf(outline('device "m" board="b"')[0])).toBe('b · no link');
    expect(summaryOf(outline('kinematics "corexy" { a "p"; b "q"; max-velocity 300; max-accel 3000; }')[0])).toBe('a p, b q · 300 mm/s, 3000 mm/s²');
    expect(summaryOf(outline('fan "f" output="main:FAN1" { heater "hotend"; on-above 50; }')[0])).toBe('main:FAN1 · follows hotend above 50 °C');
    // A toolhead's part fan by the toolhead, not by the name `part`.
    expect(summaryOf(outline('fan "blower" output="main:FAN0"')[0], new Set(['blower']))).toBe('main:FAN0 · part cooling (M106)');
    expect(summaryOf(outline('fan "part" output="main:FAN0"')[0])).toBe('main:FAN0 · manual');
  });
});

describe('catalogue', () => {
  const merged = mergeLayers(schema, [{ from: null, nodes: outline('format-version 1\nkinematics "cartesian" { max-velocity 1; max-accel 1; }\n') }]);

  it('lists the key components first, singles already there left out', () => {
    const c = catalogue(schema, merged);
    expect(c.slice(0, 4).map((e) => e.id)).toEqual(['device', 'stepper', 'axis', 'toolhead']);
    expect(c.some((e) => e.id === 'kinematics')).toBe(false);
    expect(c.some((e) => e.id === 'heater:bed') && c.some((e) => e.id === 'heater:hotend')).toBe(true);
    // The rest of the schema's top-level nodes follow, not the format line.
    expect(c.some((e) => e.id === 'neopixel' && !e.key)).toBe(true);
    expect(c.some((e) => e.id === 'format-version')).toBe(false);
  });

  it('searches every word in the name, label and help', () => {
    expect(catalogue(schema, merged, 'bed').map((e) => e.id)).toEqual(expect.arrayContaining(['heater:bed', 'bed-mesh']));
    expect(catalogue(schema, merged, 'probe eddy').map((e) => e.id)).toContain('eddy-probe');
    expect(catalogue(schema, merged, 'zzz')).toEqual([]);
  });
});

describe('new component text', () => {
  const nodes = outline('device "main" board="btt-skr-mini-e3-v3.0" { link "usb" id="a"; }\nstepper "stepper" motor="main:X" { rotation-distance 40; }\nheater "hotend" output="main:HE0" sensor="main:TH0" { max-temp 1; }\n');
  const ctx: BuildContext = { merged: mergeLayers(schema, [{ from: null, nodes }]), boards: new Map([['main', skr]]) };
  const entry = (id: string) => catalogue(schema, ctx.merged).find((e) => e.id === id)!;

  it('puts a new component on a free socket of the board', () => {
    expect(socketUses(ctx.merged).get('main:X')).toBe('stepper stepper');
    expect(freeSocket(ctx, 'stepper')).toBe('main:Y');
    const t = newComponentText(schema, entry('stepper'), ctx);
    expect(t).toContain('stepper "stepper-2" motor="main:Y"');
    expect(t).toContain('run-current'); // a TMC2209 on the board's UART
    expect(newComponentText(schema, entry('heater:bed'), ctx)).toContain('heater "bed" output="main:HB" sensor="main:THB"');
    expect(newComponentText(schema, entry('fan'), ctx)).toBe('fan "part" output="main:FAN0"');
    expect(newComponentText(schema, entry('axis'), ctx)).toContain('endstop "main:X-STOP"');
  });

  it('else the schema example, its name unique and its sockets on this device', () => {
    const t = newComponentText(schema, entry('neopixel'), { merged: mergeLayers(schema, [{ from: null, nodes: outline('device "tool" board="x"') }]), boards: new Map() });
    expect(t.startsWith('neopixel')).toBe(true);
    expect(t).not.toContain('"main:');
    // The text parses as one node.
    expect(outline(t)).toHaveLength(1);
  });
});

describe('stepper presets on real board resources', () => {
  // The daemon's `setup.board_resources` of a board whose drivers are on
  // an SPI bus (the Sovol Zero main board), cut to what the preset reads.
  const zero = {
    ...skr,
    id: 'sovol-zero-main',
    steppers: ['X', 'Y', 'Z'].map((n) => ({ name: n, connector: null, also_connectors: [], driver: 'tmc5160', uart_bus: null, address: null, spi_bus: 'DRV-SPI-BUS', sense_ohm: 0.075, diag: null, diag_jumper: null })),
  } as BoardResources;
  const ctxOf = (t: string): BuildContext => ({ merged: mergeLayers(schema, layersOf(outline(t), new Map())), boards: new Map([['main', zero]]) });
  const DEV = 'format-version 1\ndevice "main" board="sovol-zero-main" { link "usb" sim=#true; }\n';

  it('declares the SPI bus the drivers talk on, once', () => {
    const taken = new Set<string>();
    const ctx = ctxOf(DEV);
    const x = stepperNodes(ctx, 'stepper-x', 'x', taken);
    expect(x).toHaveLength(2);
    expect(x[0]).toBe('spi-bus "drivers" from="main:DRV-SPI-BUS"');
    expect(x[1]).toContain('driver bus="drivers"');
    expect(x[1]).toContain('run-current 0.5');
    const y = stepperNodes(ctx, 'stepper-y', 'y', taken);
    expect(y).toHaveLength(1);
    expect(y[0]).toContain('motor="main:Y"');
    expect(y[0]).toContain('driver bus="drivers"');
  });

  it('uses a bus the config declares already', () => {
    const ctx = ctxOf(DEV + 'spi-bus "drv" from="main:DRV-SPI-BUS"\n');
    const x = stepperNodes(ctx, 'stepper-x', 'x');
    expect(x).toHaveLength(1);
    expect(x[0]).toContain('driver bus="drv"');
  });

  it('leaves motor= out when no socket is free', () => {
    const ctx = ctxOf(DEV + 'stepper "a" motor="main:X"\nstepper "b" motor="main:Y"\nstepper "c" motor="main:Z"\n');
    const e = stepperNodes(ctx, 'extruder', 'e');
    expect(e.at(-1)).toMatch(/^stepper "extruder" \{/);
  });

  it('gives Z its own speed limits', () => {
    expect(axisText(ctxOf(DEV), 'z')).toContain('max-velocity 10');
    expect(axisText(ctxOf(DEV), 'x')).not.toContain('max-velocity');
  });
});
