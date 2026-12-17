// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { parseKdl, applyEdits } from './mock/kdl';
import { editFor, formFields, inputKind, placeholderOf } from './form';
import type { Field, OutlineNode, SchemaNode } from './types';

function node(t: string): OutlineNode {
  const r = parseKdl(t);
  if ('error' in r) throw r.error;
  return r.nodes[0];
}

const f = (name: string, type: string, extra: Partial<Field> = {}): Field => ({ name, type, required: false, help: '', ...extra });

const stepper: SchemaNode = {
  name: 'stepper',
  parent: '',
  repeat: 'keyed',
  help: '',
  doc: null,
  args: [f('name', 'name', { required: true })],
  props: [f('motor', 'socket', { required: true })],
  values: [f('rotation-distance', 'f64', { unit: 'mm', required: true }), f('microsteps', 'u32', { enum: ['16', '32'], default: 16 }), f('invert-direction', 'bool', { default: false }), f('gcode', 'gcode')],
  children: [],
  example: '',
  required: false,
};

const TEXT = 'stepper "z" motor="main:Z" extra=0x10 {\n    rotation-distance 8 // lead screw\n    invert-direction #true\n}\n';

describe('form fields from the schema', () => {
  it('has one field per argument, property and value, plus unknown entries raw', () => {
    const fs = formFields(stepper, node(TEXT), [0]);
    expect(fs.map((x) => `${x.id}|${x.input}|${x.present ? x.text : '-'}`)).toEqual([
      'arg:0|text|z',
      'prop:motor|text|main:Z',
      'prop:extra|raw|0x10',
      'value:rotation-distance|number|8',
      'value:microsteps|enum|-',
      'value:invert-direction|bool|true',
      'value:gcode|multiline|-',
    ]);
    expect(fs[2].unknown).toBe(true);
    expect(fs[3].childPath).toEqual([0, 0]);
  });

  it('without a schema shows every entry raw', () => {
    const fs = formFields(null, node('x "a" 1 k=#true'), [3]);
    expect(fs.map((x) => `${x.label}:${x.input}:${x.text}`)).toEqual(['argument 1:raw:"a"', 'argument 2:raw:1', 'k=:raw:#true']);
  });

  it('picks the input from the type', () => {
    expect(inputKind(f('a', 'f64'))).toBe('number');
    expect(inputKind(f('a', 'string', { enum: ['x'] }))).toBe('enum');
    expect(inputKind(f('a', 'socket'))).toBe('text');
    expect(placeholderOf(f('a', 'u32', { default: 16 }))).toBe('default 16');
    expect(placeholderOf(f('a', 'u32', { required: true }))).toBe('required');
    expect(placeholderOf(f('offset', 'u32', { help: 'Flash offset; required unless "none"' }))).toBe('required in some cases: see its help');
  });
});

describe('edits from fields', () => {
  const n = node(TEXT);
  const fs = formFields(stepper, n, [0]);
  const by = (id: string) => fs.find((x) => x.id === id)!;
  const apply = (id: string, v: string) => {
    const r = editFor(by(id), v, [0]);
    if (!('edits' in r)) throw new Error(JSON.stringify(r));
    return applyEdits(TEXT, r.edits);
  };

  it('writes numbers as typed and keeps comments', () => {
    expect(apply('value:rotation-distance', '32')).toContain('rotation-distance 32 // lead screw');
    expect(editFor(by('value:rotation-distance'), 'eight', [0])).toEqual({ error: '“eight” is not a number.' });
    expect(editFor(by('value:rotation-distance'), ' 8 ', [0])).toEqual({ none: true });
  });

  it('adds, changes and removes values, properties and booleans', () => {
    expect(apply('value:microsteps', '32')).toContain('    invert-direction #true\n    microsteps 32\n}');
    expect(apply('value:invert-direction', 'false')).toContain('invert-direction #false');
    expect(apply('value:invert-direction', '')).not.toContain('invert-direction');
    expect(apply('prop:motor', 'main:X')).toContain('motor="main:X"');
    expect(apply('prop:extra', '')).toBe(TEXT.replace(' extra=0x10', ''));
    expect(apply('prop:extra', '#false')).toContain('extra=#false');
    expect(apply('arg:0', 'stepper-z')).toContain('stepper "stepper-z"');
    expect(editFor(by('arg:0'), '', [0])).toHaveProperty('error');
  });

  it('checks whole numbers and ranges', () => {
    const u = formFields({ ...stepper, values: [f('n', 'u32', { range: [1, 10] })] }, node('stepper "a" {\n}'), [0]).find((x) => x.id === 'value:n')!;
    expect(editFor(u, '1.5', [0])).toEqual({ error: 'A whole number is needed here.' });
    expect(editFor(u, '11', [0])).toEqual({ error: 'Out of range: 1 to 10.' });
    expect(editFor(u, '5', [0])).toEqual({ edits: [{ op: 'set-child-value', node: [0], child: 'n', value: { raw: '5' } }] });
  });

  it('writes multi-line text as a multi-line string', () => {
    const t = apply('value:gcode', 'G28\nG1 Z5');
    const back = node(t).children!.find((c) => c.name === 'gcode')!;
    expect(back.args[0].value).toBe('G28\nG1 Z5');
  });
});

describe('fields of several values, repeats and unions', () => {
  const homing: SchemaNode = {
    ...stepper,
    name: 'homing',
    args: [],
    props: [],
    values: [f('xy-position', 'f64', { count: 2, unit: 'mm' }), f('speed', 'f64'), f('also', 'string', { repeat: 'keyed' }), f('timeout', 'f64|enum', { enum: ['off'] })],
  };
  const T = 'axis "z" {\n    homing {\n        xy-position 117.5 117.5 // bed centre\n        also "A"\n        also "B"\n    }\n}\n';
  const n = () => {
    const r = parseKdl(T);
    if ('error' in r) throw r.error;
    return r.nodes[0].children![0];
  };
  const fs = () => formFields(homing, n(), [0, 0], T);
  const by = (id: string) => fs().find((x) => x.id === id)!;
  const apply = (id: string, v: string) => {
    const r = editFor(by(id), v, [0, 0]);
    if (!('edits' in r)) throw new Error(JSON.stringify(r));
    return applyEdits(T, r.edits);
  };

  it('shows several values in one raw input and rewrites only that node', () => {
    expect(by('value:xy-position')).toMatchObject({ multi: true, input: 'raw', text: '117.5 117.5' });
    const t = apply('value:xy-position', '100 50');
    expect(t).toContain('        xy-position 100 50\n        also "A"');
    expect(t).not.toContain('bed centre');
    const added = applyEdits('axis "z" {\n    homing {\n    }\n}\n', (editFor(formFields(homing, (parseKdl('axis "z" {\n    homing {\n    }\n}\n') as { nodes: OutlineNode[] }).nodes[0].children![0], [0, 0], '')[0], '1 2', [0, 0]) as { edits: never[] }).edits);
    expect(added).toContain('xy-position 1 2');
  });

  it('gives each occurrence of a repeating value its own field', () => {
    expect(fs().filter((x) => x.key === 'also').map((x) => `${x.id}=${x.text}`)).toEqual(['value:also=A', 'value:also#1=B']);
    expect(apply('value:also#1', 'C')).toContain('also "A"\n        also "C"');
    expect(apply('value:also#1', '')).not.toContain('"B"');
  });

  it('types a union value by what was typed', () => {
    expect(by('value:timeout').input).toBe('union');
    expect(apply('value:timeout', '30')).toContain('timeout 30');
    expect(apply('value:timeout', 'off')).toContain('timeout "off"');
  });

  it('takes the rest of the arguments into a `many` argument', () => {
    const x: SchemaNode = { ...stepper, name: 'x', args: [f('stepper', 'ref', { many: true, required: true })], props: [], values: [] };
    const K = 'kinematics "cartesian" {\n    x "a" "b" // two motors\n}\n';
    const node = (parseKdl(K) as { nodes: OutlineNode[] }).nodes[0].children![0];
    const [fld] = formFields(x, node, [0, 0], K);
    expect(fld).toMatchObject({ multi: true, text: '"a" "b"' });
    const r = editFor(fld, '"a" "b" "c"', [0, 0]) as { edits: never[] };
    // The node is rewritten whole: its trailing comment goes with it.
    expect(applyEdits(K, r.edits)).toContain('    x "a" "b" "c"\n}');
  });
});
