// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { parseKdl } from './mock/kdl';
import { addable, chainOf, duplicateText, marksOf, nodeLabel, placeDiagnostics, renameFirstArg, rows, schemaNodeFor, tidySchema } from './tree';
import printerSchema from './mock/fixtures/schema-printer.json';
import type { Diagnostic, OutlineNode, Schema, SchemaNode } from './types';

function outline(t: string): OutlineNode[] {
  const r = parseKdl(t);
  if ('error' in r) throw r.error;
  return r.nodes;
}

const sn = (name: string, parent: string, repeat: SchemaNode['repeat'], extra: Partial<SchemaNode> = {}): SchemaNode => ({
  name,
  parent,
  repeat,
  help: `${name} help`,
  doc: null,
  args: [],
  props: [],
  values: [],
  children: [],
  example: `${name} "${name}-1"`,
  required: false,
  ...extra,
});

const schema: Schema = {
  kind: 'printer',
  version: 't',
  nodes: [
    sn('format-version', '', 'single', { example: 'format-version 1' }),
    sn('machine', '', 'single', { example: 'machine {\n}' }),
    sn('stepper', '', 'keyed', { values: [{ name: 'microsteps', type: 'u32', required: false, help: '', default: 16 }, { name: 'run-current', type: 'f64', required: false, help: '' }], example: 'stepper "stepper-x" motor="main:X" {\n    rotation-distance 40\n}' }),
    sn('axis', '', 'keyed', { children: ['homing'], values: [{ name: 'position-max', type: 'f64', required: true, help: '' }] }),
    sn('homing', 'axis', 'single', { values: [{ name: 'speed', type: 'f64', required: false, help: '' }], example: 'homing {\n    speed 10\n}' }),
    sn('homing', 'probe', 'single', { help: 'other homing' }),
  ],
};

const TEXT = 'format-version 1\nstepper "stepper-x" motor="main:X" {\n    microsteps 16\n}\naxis "x" {\n    position-max 235\n    homing {\n        speed 10\n    }\n}\n';

describe('schema lookup', () => {
  it('finds a node by its chain, the full path first, then the parent', () => {
    expect(schemaNodeFor(schema, ['axis', 'homing'])?.help).toBe('homing help');
    expect(schemaNodeFor(schema, ['probe', 'homing'])?.help).toBe('other homing');
    expect(schemaNodeFor(schema, ['homing'])).toBeNull();
    const nested: Schema = { ...schema, nodes: [...schema.nodes, sn('control', 'heater', 'single'), sn('control', 'fan/heater', 'single', { help: 'deep' })] };
    expect(schemaNodeFor(nested, ['fan', 'heater', 'control'])?.help).toBe('deep');
    expect(schemaNodeFor(nested, ['heater', 'control'])?.help).toBe('control help');
  });
});

describe('tree rows', () => {
  const nodes = outline(TEXT);

  it('shows top-level nodes, and children of expanded ones, with value children marked', () => {
    let r = rows(nodes, schema, new Set(), new Map());
    expect(r.map((x) => x.label.name)).toEqual(['format-version', 'stepper', 'axis']);
    expect(r[1].label.rest).toBe('"stepper-x" motor="main:X"');
    r = rows(nodes, schema, new Set(['2', '2.1']), new Map());
    expect(r.map((x) => `${x.depth}${x.label.name}${x.value ? '=' : ''}`)).toEqual(['0format-version', '0stepper', '0axis', '1position-max=', '1homing', '2speed=']);
  });

  it('rolls marks of hidden children up to the collapsed row', () => {
    const marks = new Map([['2.1.0', { errors: 1, warnings: 0 }]]);
    expect(rows(nodes, schema, new Set(), marks)[2].marks).toEqual({ errors: 1, warnings: 0 });
    const open = rows(nodes, schema, new Set(['2', '2.1']), marks);
    expect(open.find((x) => x.key === '2')!.marks).toEqual({ errors: 0, warnings: 0 });
    expect(open.find((x) => x.key === '2.1.0')!.marks.errors).toBe(1);
  });

  it('cuts long labels', () => {
    const [n] = outline(`m ${'"x" '.repeat(40)}`);
    expect(nodeLabel(n, 20).rest.length).toBe(20);
  });
});

describe('diagnostics placed on nodes', () => {
  const nodes = outline(TEXT);
  const d = (line: number | null, col: number | null, file: string | null = 'printer'): Diagnostic => ({ severity: 'error', file, path: '/p', line, col, message: 'm', help: null });

  it('goes to the deepest node at the line and column', () => {
    const p = placeDiagnostics([d(8, 15), d(2, 21), d(6, null), d(1, 1)], 'printer', TEXT, nodes);
    expect(p.map((x) => x.path)).toEqual([[2, 1, 0], [1], [2, 0], [0]]);
    expect(marksOf(p).get('2.1.0')).toEqual({ errors: 1, warnings: 0 });
  });

  it('by the line when the column is between nodes; nowhere for other files', () => {
    const p = placeDiagnostics([d(9, 1), d(3, 1, 'include:x.kdl'), d(null, null)], 'printer', TEXT, nodes);
    expect(p[0].path).toEqual([2, 1]);
    expect(p[1].path).toBeNull();
    expect(p[2].path).toBeNull();
  });

  it('counts columns in characters across multi-byte text', () => {
    const t = '// é é é\nfan "é" output="m:F"\n';
    const n = outline(t);
    const p = placeDiagnostics([d(2, 9)], 'printer', t, n);
    expect(p[0].path).toEqual([0]);
    expect(p[0].index).toBe(t.indexOf('output'));
  });
});

describe('what may be added', () => {
  const nodes = outline(TEXT);

  it('top level: single nodes once, keyed ones always', () => {
    const a = addable(schema, nodes, []);
    expect(a.map((x) => x.name)).toEqual(['axis', 'machine', 'stepper']);
    // The example's name is made unique among its siblings.
    expect(a.find((x) => x.name === 'stepper')!.text).toMatch(/^stepper "stepper-x-2"/);
  });

  it('under a node: its node children and its absent values', () => {
    expect(addable(schema, nodes, [1]).map((x) => `${x.name}:${x.kind}:${x.text}`)).toEqual(['run-current:value:run-current 0']);
    expect(addable(schema, nodes, [2]).map((x) => x.name)).toEqual([]);
    const noHoming = outline('axis "x" {\n    position-max 1\n}\n');
    expect(addable(schema, noHoming, [0]).map((x) => x.name)).toEqual(['homing']);
    // An unknown node offers nothing.
    expect(addable(schema, outline('bogus {\n}\n'), [0])).toEqual([]);
  });

  it('names a duplicate uniquely and keeps its body', () => {
    const t = duplicateText(TEXT, nodes, [1])!;
    expect(t).toBe('stepper "stepper-x-2" motor="main:X" {\n    microsteps 16\n}');
    const nested = duplicateText(TEXT, nodes, [2, 1])!;
    expect(nested).toBe('homing {\n    speed 10\n}');
    expect(renameFirstArg('a "n-2"', outline('a "n-2"\na "n-3"'), 'a')).toBe('a "n-4"');
    expect(chainOf(nodes, [2, 1, 0])).toEqual(['axis', 'homing', 'speed']);
  });
});

describe('tidySchema', () => {
  const s = tidySchema(printerSchema as Schema);
  const node = (path: string) => s.nodes.find((n) => (n.parent ? `${n.parent}/${n.name}` : n.name) === path)!;
  it('hides refused fields, test kinds and saved data', () => {
    expect(node('eddy-probe').props.find((p) => p.name === 'sensor')?.hidden).toBe(true);
    expect(node('eddy-probe').props.find((p) => p.name === 'bus')?.hidden).toBeUndefined();
    expect(node('kinematics').args[0].enum).toEqual(['cartesian', 'corexy']);
    expect(node('eddy-probe/calibration').hidden).toBe(true);
  });
  it('does not offer them to add', () => {
    const nodes = parseKdl('eddy-probe "probe" bus="b" {\n}\n');
    if ('error' in nodes) throw nodes.error;
    expect(addable(s, nodes.nodes, [0]).map((a) => a.name)).not.toContain('calibration');
    expect(addable(printerSchema as Schema, nodes.nodes, [0]).map((a) => a.name)).toContain('calibration');
  });
});
