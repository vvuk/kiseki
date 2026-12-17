// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { parseKdl } from './mock/kdl';
import { mergeLayers } from './builder';
import { grouped, joinValues, pickerFor, socketFacts, splitValues, type PickContext } from './pickers';
import { schemaNodeFor } from './tree';
import printerSchema from './mock/fixtures/schema-printer.json';
import skrMini from './mock/fixtures/board-resources-skr-mini.json';
import type { BoardResources, Field, OutlineNode, Schema } from './types';

const schema = printerSchema as Schema;
const skr = skrMini as BoardResources;

function outline(t: string): OutlineNode[] {
  const r = parseKdl(t);
  if ('error' in r) throw r.error;
  return r.nodes;
}

const TEXT = `device "main" board="btt-skr-mini-e3-v3.0" { link "usb" id="a"; }
stepper "sx" motor="main:X" { rotation-distance 40; }
stepper "sy" motor="main:Y" { rotation-distance 40; }
heater "hotend" output="main:HE0" sensor="main:TH0" { max-temp 1; }
axis "x" { endstop "main:X-STOP" trigger="low"; }
`;

const ctx = (self: string | null, boards = new Map<string, BoardResources | null>([['main', skr]])): PickContext => ({
  merged: mergeLayers(schema, [{ from: null, nodes: outline(TEXT) }]),
  boards,
  boardFiles: [{ id: 'btt-skr-mini-e3-v3.0', title: 'SKR Mini' }, { id: 'btt-ebb36-v1.2', title: null }],
  self,
});
const field = (chain: string[], name: string): Field => {
  const s = schemaNodeFor(schema, chain)!;
  return [...s.args, ...s.props, ...s.values].find((f) => f.name === name)!;
};

describe('pickers', () => {
  it('a stepper socket lists the board steppers, used ones marked, own not', () => {
    const p = pickerFor(field(['stepper'], 'motor'), ['stepper'], ctx('stepper sx'))!;
    expect(p.kind).toBe('socket');
    expect(p.options.map((o) => o.value)).toEqual(['main:X', 'main:Y', 'main:Z', 'main:E']);
    expect(p.options.find((o) => o.value === 'main:X')!.used).toBeNull();
    expect(p.options.find((o) => o.value === 'main:Y')!.used).toBe('stepper sy');
    expect(p.options[0]).toMatchObject({ group: 'main: stepper sockets', detail: 'XM' });
  });

  it('heater outputs, thermistors, PWM outputs by kind', () => {
    expect(pickerFor(field(['heater'], 'output'), ['heater'], ctx(null))!.options.map((o) => o.label)).toEqual(['HB', 'HE0']);
    expect(pickerFor(field(['heater'], 'sensor'), ['heater'], ctx(null))!.options.map((o) => o.label)).toEqual(['TH0', 'THB']);
    expect(pickerFor(field(['fan'], 'output'), ['fan'], ctx(null))!.options.map((o) => o.label)).toEqual(['FAN0', 'FAN1', 'FAN2']);
  });

  it('an endstop input: board inputs, then header pins in their own groups', () => {
    const p = pickerFor(field(['axis', 'endstop'], 'input'), ['axis', 'endstop'], ctx('axis x'))!;
    expect(p.options[0]).toMatchObject({ value: 'main:X-STOP', used: null });
    const g = grouped(p.options).map((x) => x.group);
    expect(g[0]).toBe('main: inputs');
    expect(g).toContain('main: header EXP1');
    expect(p.options.find((o) => o.value === 'main:EXP1.3')).toMatchObject({ detail: 'LCD-EN · PD6' });
  });

  it('references pick from the names in the config; boards from the board files', () => {
    const k = pickerFor(field(['kinematics', 'x'], 'stepper'), ['kinematics', 'x'], ctx(null))!;
    expect(k).toMatchObject({ kind: 'ref', multi: true });
    expect(k.options.map((o) => o.value)).toEqual(['sx', 'sy']);
    expect(pickerFor(field(['extruder'], 'heater'), ['extruder'], ctx(null))!.options.map((o) => o.value)).toEqual(['hotend']);
    expect(pickerFor(field(['device'], 'board'), ['device'], ctx(null))!.options.map((o) => o.value)).toEqual(['btt-skr-mini-e3-v3.0', 'btt-ebb36-v1.2']);
    expect(pickerFor(field(['fan'], 'heater'), ['fan'], ctx(null))!.kind).toBe('ref');
    expect(pickerFor(field(['stepper'], 'rotation-distance'), ['stepper'], ctx(null))).toBeNull();
  });

  it('says why a list is empty', () => {
    expect(pickerFor(field(['stepper'], 'motor'), ['stepper'], ctx(null, new Map([['main', null]])))!.note).toContain('could not be read');
    expect(pickerFor(field(['eddy-probe'], 'from'), ['eddy-probe'], ctx(null))!.note).toContain('no eddy probes');
  });

  it('several values as one raw field', () => {
    expect(joinValues(['a', 'b c'])).toBe('"a" "b c"');
    expect(splitValues('"a" "b c" d')).toEqual(['a', 'b c', 'd']);
    expect(splitValues('')).toEqual([]);
  });

  it('the board’s facts about a socket', () => {
    const f = socketFacts(ctx(null), 'main:Z')!;
    expect(f.title).toBe('Stepper socket Z on btt-skr-mini-e3-v3.0');
    expect(f.lines).toEqual(['Connector ZAM + ZBM', 'Driver tmc2209 on TMC-UART-BUS, address 1', 'Sense resistor 0.11 ohm', 'DIAG PC2 (jumper Z-DIAG)']);
    expect(socketFacts(ctx(null), 'main:TH0')!.lines).toEqual(['MCU pin PA0', 'Pull-up 4700 ohm']);
    expect(socketFacts(ctx(null), 'other:X')).toBeNull();
  });
});
