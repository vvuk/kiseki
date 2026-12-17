// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The generic form of a node (pure, tested in form.test.ts): one field per
// schema argument, property and value child, typed from the schema, and
// the edits a changed field sends to `setup.edit`. Entries the schema does
// not know are shown too, as raw KDL values, so nothing in the file is
// hidden from the form.
//
// A field of several values (`xy-position 117.5 117.5`, the arguments of
// a `many` field) is one raw input; writing it replaces that node's text
// (remove, then add at the same place: the daemon keeps the rest). A value
// child that may repeat (`also-connector`) has one field per occurrence;
// another is added from the tree's list.
import { Offsets } from './text';
import type { Edit, EditValue, Field, KdlValue, NodePath, OutlineNode, SchemaNode, Span } from './types';

export type InputKind = 'number' | 'bool' | 'enum' | 'text' | 'multiline' | 'raw' | 'union';

export interface FormField {
  /** Unique in the form: `arg:0`, `prop:pin`, `value:microsteps`,
   *  `value:also-connector#1`. */
  id: string;
  label: string;
  where: 'arg' | 'prop' | 'value';
  index: number;
  key: string;
  field: Field;
  input: InputKind;
  /** Several values in one raw input. */
  multi: boolean;
  /** Present in the text. */
  present: boolean;
  /** The value as the input shows it (a string without its quotes). */
  text: string;
  /** The value child's node (where `value`). */
  childPath: NodePath | null;
  /** The entry's place in the text (for its diagnostics). */
  span: Span | null;
  /** Not in the schema: edited as a raw KDL value. */
  unknown: boolean;
  /** For a multi-value argument: the node's text before the first of
   *  its values and after the last (kept as they are). */
  around?: { head: string; tail: string };
}

const NUMERIC = new Set(['f64', 'i64', 'u32', 'u8', 'u16', 'i32', 'number', 'integer']);

const parts = (t: string) => t.split('|');

export function inputKind(f: Field): InputKind {
  if (f.type.includes('|')) return 'union';
  if (f.enum?.length) return 'enum';
  if (f.type === 'bool') return 'bool';
  if (NUMERIC.has(f.type)) return 'number';
  if (f.type === 'gcode') return 'multiline';
  return 'text';
}

/** The input's text for a value. */
export function valueText(v: KdlValue, raw: string | undefined, kind: InputKind): string {
  if (kind === 'raw') return raw ?? (typeof v === 'string' ? JSON.stringify(v) : String(v));
  if (v === null) return '';
  if (typeof v === 'boolean') return v ? 'true' : 'false';
  if (typeof v === 'number') return raw ?? String(v);
  return v;
}

function rawText(e: { value: KdlValue; raw?: string }): string {
  return valueText(e.value, e.raw, 'raw');
}

function rawField(name: string): Field {
  return { name, type: 'raw', required: false, help: 'Not in the schema: written as KDL (a quoted string, a number, #true).' };
}

/** The indentation (in characters) of the line a byte offset is on. */
function indentAt(o: Offsets, byte: number): number {
  const i = o.index(byte);
  const ls = o.text.lastIndexOf('\n', i - 1) + 1;
  return /^[ \t]*/.exec(o.text.slice(ls))![0].length;
}

/** Continuation lines with `n` characters of indentation taken off (a
 *  node's text for `add-node` starts at column 0). */
function dedent(t: string, n: number): string {
  return t
    .split('\n')
    .map((l, i) => (i === 0 ? l : l.slice(Math.min(n, /^[ \t]*/.exec(l)![0].length))))
    .join('\n');
}

const isMulti = (f: Field) => (f.count ?? 1) > 1 || !!f.many;

/** The fields of a node: the schema's first, then whatever else is in the
 *  text. `schema` null: every entry raw. `text` is the text the outline is
 *  of (for multi-value arguments). */
export function formFields(schema: SchemaNode | null, node: OutlineNode, path: NodePath, text?: string): FormField[] {
  const out: FormField[] = [];
  const kids = node.children ?? [];
  const sArgs = schema?.args ?? [];
  const o = text !== undefined ? new Offsets(text) : null;
  for (let i = 0; i < Math.max(sArgs.length, node.args.length); i++) {
    const f = sArgs[i];
    if (f && isMulti(f) && o) {
      // This field takes the rest of the arguments.
      const rest = node.args.slice(i);
      const start = i > 0 ? node.args[i - 1].span.end : node.name_span.end;
      const end = rest.length ? rest[rest.length - 1].span.end : start;
      out.push({
        id: `arg:${i}`,
        label: f.name,
        where: 'arg',
        index: i,
        key: '',
        field: f,
        input: 'raw',
        multi: true,
        present: rest.length > 0,
        text: rest.map(rawText).join(' '),
        childPath: null,
        span: rest.length ? { start: rest[0].span.start, end } : null,
        unknown: false,
        around: { head: o.slice({ start: node.span.start, end: start }), tail: dedent(o.slice({ start: end, end: node.span.end }), indentAt(o, node.span.start)) },
      });
      break;
    }
    const fld = f ?? rawField(`argument ${i + 1}`);
    const a = node.args[i];
    const kind = f ? inputKind(fld) : 'raw';
    out.push({ id: `arg:${i}`, label: fld.name, where: 'arg', index: i, key: '', field: fld, input: kind, multi: false, present: !!a, text: a ? valueText(a.value, a.raw, kind) : '', childPath: null, span: a?.span ?? null, unknown: !f });
  }
  for (const f of schema?.props ?? []) {
    const p = node.props.find((x) => x.key === f.name);
    if (f.hidden && !p) continue;
    const kind = inputKind(f);
    out.push({ id: `prop:${f.name}`, label: `${f.name}=`, where: 'prop', index: 0, key: f.name, field: f, input: kind, multi: false, present: !!p, text: p ? valueText(p.value, p.raw, kind) : '', childPath: null, span: p?.span ?? null, unknown: false });
  }
  for (const p of node.props) {
    if (schema?.props.some((f) => f.name === p.key)) continue;
    out.push({ id: `prop:${p.key}`, label: `${p.key}=`, where: 'prop', index: 0, key: p.key, field: rawField(p.key), input: 'raw', multi: false, present: true, text: rawText(p), childPath: null, span: p.span, unknown: true });
  }
  for (const f of schema?.values ?? []) {
    const at = kids.map((c, k) => [c, k] as const).filter(([c]) => c.name === f.name);
    if (f.hidden && !at.length) continue;
    const repeats = f.repeat === 'keyed' || f.repeat === 'list';
    const multi = isMulti(f);
    const one = (c: OutlineNode | null, k: number, n: number): FormField => {
      const odd = !!c && (c.props.length > 0 || !!c.children || (!multi && c.args.length !== 1));
      const kind: InputKind = multi || odd ? 'raw' : inputKind(f);
      return {
        id: n ? `value:${f.name}#${n}` : `value:${f.name}`,
        label: n ? `${f.name} (${n + 1})` : f.name,
        where: 'value',
        index: 0,
        key: f.name,
        field: f,
        input: kind,
        multi: multi || odd,
        present: !!c,
        text: !c ? '' : multi || odd ? (o ? o.slice({ start: c.name_span.end, end: c.span.end }).trim() : c.args.map(rawText).join(' ')) : c.args[0] ? valueText(c.args[0].value, c.args[0].raw, kind) : '',
        childPath: c ? [...path, k] : null,
        span: c?.span ?? null,
        unknown: false,
      };
    };
    if (!at.length) out.push(one(null, -1, 0));
    else (repeats ? at : at.slice(0, 1)).forEach(([c, k], n) => out.push(one(c, k, n)));
  }
  return out;
}

const NUMBER = /^[+-]?(?:0x[0-9a-fA-F_]+|0o[0-7_]+|0b[01_]+|[0-9][0-9_]*(?:\.[0-9][0-9_]*)?(?:[eE][+-]?[0-9]+)?)$/;

/** A typed value for a union field (`f64|enum`, `string|bool`): a number
 *  where the union takes one, `true`/`false` where it takes a bool, else
 *  a string. */
function unionValue(type: string, s: string): EditValue {
  const ts = parts(type);
  if (NUMBER.test(s) && ts.some((t) => NUMERIC.has(t))) return { raw: s };
  if ((s === 'true' || s === 'false') && ts.includes('bool')) return s === 'true';
  return s;
}

export type EditResult = { edits: Edit[] } | { error: string } | { none: true };

/** The edits that write `input` into a field, or why it cannot. Empty
 *  input removes an optional property or value child. */
export function editFor(f: FormField, input: string, path: NodePath): EditResult {
  const s = f.input === 'multiline' ? input : input.trim();
  if (s === f.text && f.present) return { none: true };
  if (s === '') {
    if (!f.present) return { none: true };
    if (f.where === 'arg') {
      if (f.multi && f.around && !f.field.required) return replaceNode(path, `${f.around.head.trimEnd()}${f.around.tail}`);
      return { error: 'An argument cannot be left out here: write a value, or remove the node.' };
    }
    if (f.where === 'prop') return { edits: [{ op: 'remove-prop', node: path, key: f.key }] };
    return { edits: [{ op: 'remove-node', node: f.childPath! }] };
  }
  if (f.multi) {
    if (f.where === 'arg') {
      if (!f.around) return { error: 'This field is edited in the raw view.' };
      return replaceNode(path, `${f.around.head.trimEnd()} ${s}${f.around.tail}`);
    }
    const text = `${f.key} ${s}`;
    if (!f.present) return { edits: [{ op: 'add-node', parent: path, index: null, text }] };
    return replaceNode(f.childPath!, text);
  }
  let value: EditValue;
  switch (f.input) {
    case 'number': {
      if (!NUMBER.test(s)) return { error: `“${s}” is not a number.` };
      const [lo, hi] = f.field.range ?? [null, null];
      const v = Number(s.replace(/_/g, ''));
      if (Number.isFinite(v) && ((lo !== null && v < lo) || (hi !== null && v > hi))) return { error: `Out of range: ${lo ?? '…'} to ${hi ?? '…'}.` };
      if (['u32', 'i64', 'integer'].includes(f.field.type) && /^[+-]?[0-9][0-9_]*\./.test(s)) return { error: 'A whole number is needed here.' };
      value = { raw: s };
      break;
    }
    case 'bool':
      if (s !== 'true' && s !== 'false') return { error: 'Choose true or false.' };
      value = s === 'true';
      break;
    case 'enum':
      value = NUMERIC.has(f.field.type) && NUMBER.test(s) ? { raw: s } : s;
      break;
    case 'union':
      value = unionValue(f.field.type, s);
      break;
    case 'raw':
      value = { raw: s };
      break;
    default:
      value = s;
  }
  if (f.where === 'arg') return { edits: [{ op: 'set-arg', node: path, index: f.index, value }] };
  if (f.where === 'prop') return { edits: [{ op: 'set-prop', node: path, key: f.key, value }] };
  // A repeating value: this occurrence.
  if (f.childPath && (f.field.repeat === 'keyed' || f.field.repeat === 'list')) return { edits: [{ op: 'set-arg', node: f.childPath, index: 0, value }] };
  return { edits: [{ op: 'set-child-value', node: path, child: f.key, value }] };
}

/** A node's text replaced in place: removed, then added at its index. */
function replaceNode(path: NodePath, text: string): { edits: Edit[] } {
  return {
    edits: [
      { op: 'remove-node', node: path },
      { op: 'add-node', parent: path.slice(0, -1), index: path[path.length - 1], text },
    ],
  };
}

/** The default a field shows as its placeholder. */
export function placeholderOf(f: Field): string {
  // Required only with some kinds or settings: the schema cannot mark
  // it, its help says when.
  if (f.default === undefined || f.default === null) return f.required ? 'required' : f.name !== 'required' && /\brequired\b/i.test(f.help) ? 'required in some cases: see its help' : isMulti(f) ? `${f.count ?? 1}${f.many ? ' or more' : ''} values` : '';
  return `default ${typeof f.default === 'boolean' ? (f.default ? 'true' : 'false') : String(f.default)}`;
}

/** Suggestions for a union field with named values (`f64|enum`). */
export function suggestions(f: Field): string[] {
  return f.enum ?? [];
}
