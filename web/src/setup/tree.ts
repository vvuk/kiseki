// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The tree view's logic over the daemon's outline (pure, tested in
// tree.test.ts): schema lookup by node chain, rows, what may be added
// where, where a diagnostic belongs, and the KDL text of a new or
// duplicated node.
import { Offsets } from './text';
import type { Diagnostic, Field, FileId, KdlValue, NodePath, OutlineNode, Schema, SchemaNode } from './types';

/** The schema entry of a node, by the names from the top level down to
 *  it. A `parent` of `"a/b"` matches the whole chain, `"b"` the parent
 *  alone, `""` the top level. */
export function schemaNodeFor(schema: Schema | null, chain: string[]): SchemaNode | null {
  if (!schema || !chain.length) return null;
  const name = chain[chain.length - 1];
  const up = chain.slice(0, -1);
  const full = up.join('/');
  const parent = up[up.length - 1] ?? '';
  let best: SchemaNode | null = null;
  for (const n of schema.nodes) {
    if (n.name !== name) continue;
    if (n.parent === full) return n;
    if (n.parent === parent && !best) best = n;
  }
  return best;
}

export function nodeAt(nodes: OutlineNode[] | null, path: NodePath): OutlineNode | null {
  let list = nodes ?? [];
  let n: OutlineNode | null = null;
  for (const i of path) {
    n = list[i] ?? null;
    if (!n) return null;
    list = n.children ?? [];
  }
  return n;
}

/** The node names from the top level down to `path`. */
export function chainOf(nodes: OutlineNode[] | null, path: NodePath): string[] {
  const out: string[] = [];
  let list = nodes ?? [];
  for (const i of path) {
    const n = list[i];
    if (!n) break;
    out.push(n.name);
    list = n.children ?? [];
  }
  return out;
}

export const samePath = (a: NodePath | null, b: NodePath | null) => !!a && !!b && a.length === b.length && a.every((v, i) => v === b[i]);
export const pathKey = (p: NodePath) => p.join('.');

/** A value as the tree and form show it. */
export function showValue(v: KdlValue, raw?: string): string {
  if (raw !== undefined && typeof v !== 'string') return raw;
  if (typeof v === 'string') return v.includes('\n') ? `"${v.split('\n')[0]}…"` : JSON.stringify(v);
  if (v === null) return '#null';
  if (typeof v === 'boolean') return v ? '#true' : '#false';
  return String(v);
}

/** One line for a node: `name "arg" key=value`, cut at `max` characters. */
export function nodeLabel(n: OutlineNode, max = 80): { name: string; rest: string } {
  const parts = [...n.args.map((a) => showValue(a.value, a.raw)), ...n.props.map((p) => `${p.key}=${showValue(p.value, p.raw)}`)];
  let rest = parts.join(' ');
  if (rest.length > max) rest = rest.slice(0, max - 1) + '…';
  return { name: n.name, rest };
}

/** Is the node a plain value child of its parent (`microsteps 16`)? */
export function isValueChild(schema: Schema | null, chain: string[]): boolean {
  if (chain.length < 2) return false;
  const parent = schemaNodeFor(schema, chain.slice(0, -1));
  return !!parent?.values.some((v) => v.name === chain[chain.length - 1]);
}

export interface Marks {
  errors: number;
  warnings: number;
}

export interface Row {
  path: NodePath;
  key: string;
  depth: number;
  node: OutlineNode;
  label: { name: string; rest: string };
  /** Has children (and so an expand toggle). */
  parent: boolean;
  expanded: boolean;
  /** A plain value child (its form is the parent's). */
  value: boolean;
  /** Its own marks, plus its descendants' when collapsed. */
  marks: Marks;
}

/** The visible rows: top-level nodes, and the children of every expanded
 *  node. */
export function rows(nodes: OutlineNode[] | null, schema: Schema | null, expanded: Set<string>, marks: Map<string, Marks>): Row[] {
  const out: Row[] = [];
  const walk = (list: OutlineNode[], prefix: NodePath, chain: string[]) => {
    list.forEach((n, i) => {
      const path = [...prefix, i];
      const key = pathKey(path);
      const c = [...chain, n.name];
      const kids = n.children ?? [];
      const open = expanded.has(key);
      out.push({
        path,
        key,
        depth: prefix.length,
        node: n,
        label: nodeLabel(n),
        parent: kids.length > 0,
        expanded: open && kids.length > 0,
        value: isValueChild(schema, c),
        marks: open ? (marks.get(key) ?? NO_MARKS) : rolledUp(key, marks),
      });
      if (open && kids.length) walk(kids, path, c);
    });
  };
  walk(nodes ?? [], [], []);
  return out;
}

const NO_MARKS: Marks = { errors: 0, warnings: 0 };

function rolledUp(key: string, marks: Map<string, Marks>): Marks {
  let errors = 0;
  let warnings = 0;
  for (const [k, m] of marks) {
    if (k === key || k.startsWith(key + '.')) {
      errors += m.errors;
      warnings += m.warnings;
    }
  }
  return { errors, warnings };
}

/** The deepest node whose span holds a byte offset. */
export function nodeAtByte(nodes: OutlineNode[] | null, byte: number): NodePath | null {
  let found: NodePath | null = null;
  const walk = (list: OutlineNode[], prefix: NodePath) => {
    list.forEach((n, i) => {
      if (byte >= n.span.start && byte < Math.max(n.span.end, n.span.start + 1)) {
        found = [...prefix, i];
        if (n.children) walk(n.children, found);
      }
    });
  };
  walk(nodes ?? [], []);
  return found;
}

/** The deepest node whose lines hold `line` (the first of several). */
function nodeAtLine(nodes: OutlineNode[] | null, o: Offsets, line: number): NodePath | null {
  let found: NodePath | null = null;
  const walk = (list: OutlineNode[], prefix: NodePath) => {
    for (let i = 0; i < list.length; i++) {
      const n = list[i];
      const a = o.line(o.index(n.span.start));
      const b = o.line(o.index(n.span.end));
      if (line >= a && line <= b) {
        found = [...prefix, i];
        if (n.children) walk(n.children, found);
        return;
      }
    }
  };
  walk(nodes ?? [], []);
  return found;
}

export interface Placed {
  diag: Diagnostic;
  /** The node it belongs to, or null (another file, the whole file, or no
   *  node at that place). */
  path: NodePath | null;
  /** The string index in this file's text it points at, or null. */
  index: number | null;
}

/** Where each diagnostic of a draft belongs: the node whose range holds
 *  its line and column (the line alone when the column falls between
 *  nodes). Diagnostics of other files keep a null path. */
export function placeDiagnostics(diags: Diagnostic[], file: FileId, text: string, nodes: OutlineNode[] | null): Placed[] {
  const o = new Offsets(text);
  return diags.map((diag) => {
    if (diag.file !== file || diag.line === null) return { diag, path: null, index: null };
    const index = o.at(diag.line, diag.col ?? firstCol(o, diag.line));
    const path = nodeAtByte(nodes, o.byte(index)) ?? nodeAtLine(nodes, o, diag.line);
    return { diag, path, index };
  });
}

function firstCol(o: Offsets, line: number): number {
  const s = o.at(line, 1);
  const m = /^[ \t]*/.exec(o.text.slice(s))!;
  return m[0].length + 1;
}

/** Marks per node path key. */
export function marksOf(placed: Placed[]): Map<string, Marks> {
  const m = new Map<string, Marks>();
  for (const p of placed) {
    if (!p.path) continue;
    const k = pathKey(p.path);
    const cur = m.get(k) ?? { errors: 0, warnings: 0 };
    if (p.diag.severity === 'error') cur.errors++;
    else cur.warnings++;
    m.set(k, cur);
  }
  return m;
}

export interface Addable {
  name: string;
  help: string;
  /** `node`: a node with its own vocabulary (inserted from its example);
   *  `value`: a plain value child. */
  kind: 'node' | 'value';
  text: string;
}

/** Nodes the page does not offer to add: saved data a run writes. */
const NOT_OFFERED = new Set(['eddy-probe/calibration']);

/** The schema as the page offers it: a field whose help starts with
 *  "Refused" (the parser knows it only to refuse it with a clear message)
 *  is hidden, test-build values (`test-*`, the kinematics' test kinds)
 *  leave the enums, saved-data nodes are not offered to add. */
export function tidySchema(s: Schema): Schema {
  const field = (f: Field): Field => {
    const en = f.enum?.filter((e) => !e.startsWith('test-'));
    return { ...f, ...(f.enum ? { enum: en } : {}), ...(/^Refused\b/.test(f.help) ? { hidden: true } : {}) };
  };
  return {
    ...s,
    nodes: s.nodes.map((n) => ({
      ...n,
      args: n.args.map(field),
      props: n.props.map(field),
      values: n.values.map(field),
      ...(NOT_OFFERED.has(n.parent ? `${n.parent}/${n.name}` : n.name) ? { hidden: true } : {}),
    })),
  };
}

/** What the schema allows under a node (`path` empty: the top level), less
 *  what is there already and may be there only once. */
export function addable(schema: Schema | null, nodes: OutlineNode[] | null, path: NodePath): Addable[] {
  if (!schema) return [];
  const here = path.length ? (nodeAt(nodes, path)?.children ?? []) : (nodes ?? []);
  const present = new Set(here.map((n) => n.name));
  const chain = chainOf(nodes, path);
  const out: Addable[] = [];
  const parent = path.length ? schemaNodeFor(schema, chain) : null;
  if (path.length && !parent) return [];
  const kinds = path.length
    ? parent!.children.map((c) => schemaNodeFor(schema, [...chain, c])).filter((x): x is SchemaNode => !!x)
    : schema.nodes.filter((n) => n.parent === '');
  for (const s of kinds) {
    if (s.hidden || (s.repeat === 'single' && present.has(s.name))) continue;
    out.push({ name: s.name, help: s.help, kind: 'node', text: uniqueExample(s, here) });
  }
  for (const v of parent?.values ?? []) {
    if (v.hidden) continue;
    if (present.has(v.name) && v.repeat !== 'keyed' && v.repeat !== 'list') continue;
    const one = placeholder(v.type, v.default, v.enum);
    out.push({ name: v.name, help: v.help, kind: 'value', text: `${v.name} ${Array.from({ length: Math.max(1, v.count ?? 1) }, () => one).join(' ')}` });
  }
  return out.sort((a, b) => a.name.localeCompare(b.name));
}

/** A value to write for a field that has none yet. */
export function placeholder(type: string, def?: KdlValue, en?: string[]): string {
  type = type.split('|')[0];
  if (def !== undefined && def !== null) return typeof def === 'string' ? JSON.stringify(def) : typeof def === 'boolean' ? (def ? '#true' : '#false') : String(def);
  if (en?.length) return /^-?[0-9.]+$/.test(en[0]) ? en[0] : JSON.stringify(en[0]);
  if (type === 'bool') return '#false';
  if (['f64', 'i64', 'u32', 'number'].includes(type)) return '0';
  return '""';
}

/** The first argument of a node's text, if it is a quoted string. */
const FIRST_ARG = /^((?:\([^)]*\))?[^\s"{;]+\s+)"((?:[^"\\]|\\.)*)"/;

/** A schema example with its name made unique among `siblings`. */
export function uniqueExample(s: SchemaNode, siblings: OutlineNode[]): string {
  const ex = s.example || s.name;
  return s.repeat === 'keyed' ? renameFirstArg(ex, siblings, s.name) : ex;
}

/** `text` (a node's KDL) with its first string argument changed so no
 *  sibling of the same type has it. */
export function renameFirstArg(text: string, siblings: OutlineNode[], name: string): string {
  const m = FIRST_ARG.exec(text);
  if (!m) return text;
  const taken = new Set(siblings.filter((n) => n.name === name).map((n) => n.args[0]?.value).filter((v): v is string => typeof v === 'string'));
  const base = m[2].replace(/-\d+$/, '');
  let cand = m[2];
  for (let k = 2; taken.has(cand); k++) cand = `${base}-${k}`;
  return m[1] + JSON.stringify(cand) + text.slice(m[0].length);
}

/** The text of a node for a duplicate: its own text, indentation of its
 *  continuation lines brought to its first line's, name made unique. */
export function duplicateText(text: string, nodes: OutlineNode[] | null, path: NodePath): string | null {
  const n = nodeAt(nodes, path);
  if (!n) return null;
  const o = new Offsets(text);
  const start = o.index(n.span.start);
  const ls = text.lastIndexOf('\n', start - 1) + 1;
  const indent = /^[ \t]*/.exec(text.slice(ls))![0].length;
  const body = o
    .slice(n.span)
    .split('\n')
    .map((l, i) => (i === 0 ? l : l.slice(Math.min(indent, /^[ \t]*/.exec(l)![0].length))))
    .join('\n');
  const siblings = path.length > 1 ? (nodeAt(nodes, path.slice(0, -1))?.children ?? []) : (nodes ?? []);
  return renameFirstArg(body, siblings, n.name);
}

/** The path of the node a new child of `parent` at the end lands on. */
export function appendedPath(nodes: OutlineNode[] | null, parent: NodePath): NodePath {
  const list = parent.length ? (nodeAt(nodes, parent)?.children ?? []) : (nodes ?? []);
  return [...parent, list.length];
}

/** The paths of all nodes that have children (for "expand all"). */
export function parentKeys(nodes: OutlineNode[] | null): string[] {
  const out: string[] = [];
  const walk = (list: OutlineNode[], prefix: NodePath) =>
    list.forEach((n, i) => {
      if (n.children?.length) {
        out.push(pathKey([...prefix, i]));
        walk(n.children, [...prefix, i]);
      }
    });
  walk(nodes ?? [], []);
  return out;
}

/** The diagnostics a node's form shows: its own and its plain value
 *  children's. */
export function placedOn(placed: Placed[], nodes: OutlineNode[] | null, schema: Schema | null, path: NodePath): Placed[] {
  return placed.filter((p) => p.path && p.path.length >= path.length && samePath(p.path.slice(0, path.length), path) && (p.path.length === path.length || (p.path.length === path.length + 1 && isValueChild(schema, chainOf(nodes, p.path)))));
}
