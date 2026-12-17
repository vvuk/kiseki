// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { applyEdits, formatValue, parseKdl, pathAfterRemoval } from './kdl';
import { Offsets } from '../text';
import type { OutlineNode } from '../types';

const CONFIGS = join(__dirname, '../../../../configs');

function kdlFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? kdlFiles(p) : f.endsWith('.kdl') ? [p] : [];
  });
}

function nodes(text: string): OutlineNode[] {
  const r = parseKdl(text);
  if ('error' in r) throw new Error(`${r.error.message} at ${r.error.index}`);
  return r.nodes;
}

describe('mock KDL reader', () => {
  it('reads every shipped config and board file', () => {
    const files = kdlFiles(CONFIGS);
    expect(files.length).toBeGreaterThan(20);
    for (const f of files) {
      const r = parseKdl(readFileSync(f, 'utf8'));
      expect('error' in r ? `${f}: ${r.error.message} at ${r.error.index}` : null).toBeNull();
    }
  });

  it('gives names, entries, children and byte spans', () => {
    const t = 'device "main" board="b" {\n    link "usb" id="x" // c\n}\nfan "é" output="m:F"\n';
    const [dev, fan] = nodes(t);
    expect(dev.name).toBe('device');
    expect(dev.args.map((a) => a.value)).toEqual(['main']);
    expect(dev.props).toMatchObject([{ key: 'board', value: 'b' }]);
    expect(dev.children?.[0].props[0]).toMatchObject({ key: 'id', value: 'x' });
    const o = new Offsets(t);
    expect(o.slice(dev.children![0].span)).toBe('link "usb" id="x"');
    // The `é` is two bytes: spans after it are in bytes, not characters.
    expect(o.slice(fan.props[0].span)).toBe('output="m:F"');
    expect(fan.props[0].span.start).toBe(t.indexOf('output') + 1);
  });

  it('reads keywords, numbers, raw and multi-line strings, slashdash', () => {
    const t = 'a #true #null 0x20 8_000 -1.5 bare\nb #"x"y"# """\n    one\n      two\n    """\n/-c 1\nd /-1 2 /-{ e }\n';
    const n = nodes(t);
    expect(n.map((x) => x.name)).toEqual(['a', 'b', 'd']);
    expect(n[0].args.map((a) => a.value)).toEqual([true, null, 32, 8000, -1.5, 'bare']);
    expect(n[0].args[2].raw).toBe('0x20');
    expect(n[1].args.map((a) => a.value)).toEqual(['x"y', 'one\n  two']);
    expect(n[2].args.map((a) => a.value)).toEqual([2]);
    expect(n[2].children).toBeNull();
  });

  it('says where a text does not parse', () => {
    for (const [t, at] of [
      ['a {\n b 1\n', 0],
      ['a "open\n', 2],
      ['a true\n', 2],
      ['}\n', 0],
    ] as const) {
      const r = parseKdl(t);
      expect('error' in r).toBe(true);
      if ('error' in r) expect(r.error.index).toBeGreaterThanOrEqual(at);
    }
  });
});

describe('mock KDL edits', () => {
  const base = 'stepper "x" motor="main:X" {\n    rotation-distance 40 // belt\n    microsteps 16\n}\nfan "f" output="main:FAN0"\n';

  it('sets a property in place and keeps comments', () => {
    const t = applyEdits(base, [{ op: 'set-prop', node: [0], key: 'motor', value: 'main:Y' }]);
    expect(t).toBe(base.replace('main:X', 'main:Y'));
    const t2 = applyEdits(base, [{ op: 'set-prop', node: [1], key: 'pwm-hz', value: { raw: '25000' } }]);
    expect(t2).toContain('fan "f" output="main:FAN0" pwm-hz=25000\n');
  });

  it('sets, adds and removes value children', () => {
    let t = applyEdits(base, [{ op: 'set-child-value', node: [0], child: 'rotation-distance', value: { raw: '32' } }]);
    expect(t).toContain('rotation-distance 32 // belt');
    t = applyEdits(t, [{ op: 'set-child-value', node: [0], child: 'run-current', value: 0.5 }]);
    expect(t).toContain('    microsteps 16\n    run-current 0.5\n}');
    t = applyEdits(t, [{ op: 'remove-node', node: [0, 0] }]);
    expect(t).not.toContain('rotation-distance');
    expect(t).not.toContain('belt');
    // A node with no block gets one.
    t = applyEdits(t, [{ op: 'set-child-value', node: [1], child: 'heater', value: 'hotend' }]);
    expect(t).toContain('fan "f" output="main:FAN0" {\n    heater "hotend"\n}');
  });

  it('adds into a block closed on one line', () => {
    const t = applyEdits('h {\n    control "b" { hysteresis 2; }\n}\n', [{ op: 'add-node', parent: [0, 0], index: null, text: 'x 1' }]);
    expect(t).toContain('control "b" { hysteresis 2; x 1; }');
    expect(nodes(t)[0].children![0].children!.map((c) => c.name)).toEqual(['hysteresis', 'x']);
  });

  it('adds top-level nodes at an index and at the end', () => {
    let t = applyEdits(base, [{ op: 'add-node', parent: [], index: 1, text: 'machine {\n    x 1\n}' }]);
    expect(nodes(t).map((n) => n.name)).toEqual(['stepper', 'machine', 'fan']);
    t = applyEdits('', [{ op: 'add-node', parent: [], index: null, text: 'format-version 1' }]);
    expect(t).toBe('format-version 1\n');
  });

  it('moves a node and fixes paths after the removal', () => {
    const t = applyEdits(base, [{ op: 'move-node', node: [0], to_parent: [], index: 1 }]);
    expect(nodes(t).map((n) => n.name)).toEqual(['fan', 'stepper']);
    expect(t).toContain('stepper "x" motor="main:X" {\n    rotation-distance 40 // belt\n');
    expect(pathAfterRemoval([2, 1], [0])).toEqual([1, 1]);
    expect(pathAfterRemoval([0, 3], [0, 1])).toEqual([0, 2]);
    expect(pathAfterRemoval([1], [2])).toEqual([1]);
  });

  it('formats values as KDL', () => {
    expect(formatValue('a"b')).toBe('"a\\"b"');
    expect(formatValue(true)).toBe('#true');
    expect(formatValue(null)).toBe('#null');
    expect(formatValue(1.5)).toBe('1.5');
    expect(formatValue('G28\nG1 X1', '    ')).toBe('"""\n        G28\n        G1 X1\n        """');
    // A multi-line value reads back as written.
    const t = applyEdits('m "a" {\n    gcode "x"\n}\n', [{ op: 'set-child-value', node: [0], child: 'gcode', value: 'G28\nG1 X1' }]);
    expect(nodes(t)[0].children![0].args[0].value).toBe('G28\nG1 X1');
  });
});
