// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { blocks, inlines, linkTarget, loadDoc, section, slug, splitRef } from './docs';
import printerSchema from './mock/fixtures/schema-printer.json';

describe('doc references', () => {
  it('slugs headings as the anchors are written', () => {
    expect(slug('Kinematics and steppers')).toBe('kinematics-and-steppers');
    expect(slug('The `machine` node')).toBe('the-machine-node');
    expect(slug('Analyser mirror pins (`stepper-mirror`)')).toBe('analyser-mirror-pins-stepper-mirror');
  });

  it('cuts out a section up to the next heading of its level', () => {
    const t = '# A\nintro\n## B\none\n### B1\ntwo\n## C\nthree\n```\n## not a heading\n```\n';
    expect(section(t, 'b')).toBe('## B\none\n### B1\ntwo');
    expect(section(t, 'c')).toContain('## not a heading');
    expect(section(t, 'nope')).toBeNull();
  });

  it('reads blocks and inline marks', () => {
    const b = blocks('## H\n\nSome `code` and **bold** [x](y.md#z).\n\n* one\n  more\n* two\n\n| a | b |\n|---|---|\n| 1 | `x\\|y` |\n\n```kdl\nnode 1\n```\n');
    expect(b.map((x) => x.type)).toEqual(['h', 'p', 'ul', 'table', 'code']);
    expect(inlines('a `b` **c** [d](e)')).toEqual([
      { t: 'text', text: 'a ' },
      { t: 'code', text: 'b' },
      { t: 'text', text: ' ' },
      { t: 'b', text: 'c' },
      { t: 'text', text: ' ' },
      { t: 'link', text: 'd', href: 'e' },
    ]);
    const ul = b[2];
    expect(ul.type === 'ul' && ul.items.length).toBe(2);
    const tb = b[3];
    expect(tb.type === 'table' && tb.rows[0][1]).toEqual([{ t: 'code', text: 'x|y' }]);
  });

  it('follows links to doc sections, outside links as they are', () => {
    expect(linkTarget('#x', 'config.md')).toEqual({ doc: 'config.md#x' });
    expect(linkTarget('thermal.md#y', 'config.md')).toEqual({ doc: 'thermal.md#y' });
    expect(linkTarget('https://a.b/', 'config.md')).toEqual({ url: 'https://a.b/' });
    expect(linkTarget('user/06-running-kiseki.md', 'config.md')).toBeNull();
    // Only the config reference and what it links to are bundled.
    expect(linkTarget('development.md', 'config.md')).toBeNull();
    expect(linkTarget('board-definition.md#schema', 'config.md')).toEqual({ doc: 'board-definition.md#schema' });
  });

  it('every doc reference of the printer schema names a bundled section', async () => {
    const refs = new Set((printerSchema as { nodes: { doc: string | null }[] }).nodes.map((n) => n.doc).filter((d): d is string => !!d));
    for (const r of refs) {
      const { file, anchor } = splitRef(r);
      const t = await loadDoc(file);
      expect(t, file).not.toBeNull();
      expect(section(t!, anchor), r).not.toBeNull();
    }
  });
});
