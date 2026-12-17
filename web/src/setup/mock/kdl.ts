// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The mock's KDL v2 reader and editor. The page never parses KDL: the
// daemon's `setup.outline` and `setup.edit` do (proposal section 4.3).
// This file stands in for them in the mock only (dev builds, `?mock=1`),
// close enough to drive the page: nodes, arguments, properties, children,
// strings (quoted, raw, multi-line), numbers, keywords, comments,
// slashdash, type annotations. Spans are UTF-8 byte offsets, as the
// daemon's.
import { Offsets } from '../text';
import type { Edit, EditValue, KdlValue, NodePath, OutlineNode, Span } from '../types';

export class KdlError extends Error {
  constructor(
    public index: number,
    message: string,
  ) {
    super(message);
  }
}

interface RawEntry {
  value: KdlValue;
  raw: string;
  start: number;
  end: number;
}

const DELIM = new Set([...'\\/(){};[]"#=']);

function isSpace(c: string): boolean {
  return c === ' ' || c === '\t' || c === '\uFEFF' || c === '\u00A0';
}
function isNewline(c: string): boolean {
  return c === '\n' || c === '\r' || c === '\u0085' || c === '\u2028' || c === '\u2029' || c === '\f' || c === '\v';
}
function isIdentChar(c: string): boolean {
  return c !== '' && !isSpace(c) && !isNewline(c) && !DELIM.has(c);
}

class Parser {
  i = 0;
  constructor(private s: string) {}

  private peek(o = 0): string {
    return this.s[this.i + o] ?? '';
  }
  private starts(t: string): boolean {
    return this.s.startsWith(t, this.i);
  }
  private fail(msg: string, at = this.i): never {
    throw new KdlError(at, msg);
  }

  /** Spaces, `/* *\/` comments and `\` line continuations. */
  private inlineSpace(): void {
    for (;;) {
      const c = this.peek();
      if (isSpace(c)) this.i++;
      else if (this.starts('/*')) this.blockComment();
      else if (c === '\\') {
        // A line continuation: `\`, spaces, an optional comment, a newline.
        const save = this.i;
        this.i++;
        while (isSpace(this.peek())) this.i++;
        if (this.starts('//')) while (this.i < this.s.length && !isNewline(this.peek())) this.i++;
        if (isNewline(this.peek())) this.newline();
        else if (this.i < this.s.length) this.fail('a `\\` here must end the line', save);
      } else return;
    }
  }
  private blockComment(): void {
    const start = this.i;
    let depth = 0;
    while (this.i < this.s.length) {
      if (this.starts('/*')) {
        depth++;
        this.i += 2;
      } else if (this.starts('*/')) {
        depth--;
        this.i += 2;
        if (depth === 0) return;
      } else this.i++;
    }
    this.fail('a `/*` comment is not closed', start);
  }
  private newline(): void {
    if (this.starts('\r\n')) this.i += 2;
    else this.i++;
  }
  /** Whitespace, newlines, comments and `;` between nodes. */
  private lineSpace(): void {
    for (;;) {
      this.inlineSpace();
      const c = this.peek();
      if (isNewline(c)) this.newline();
      else if (c === ';') this.i++;
      else if (this.starts('//')) while (this.i < this.s.length && !isNewline(this.peek())) this.i++;
      else return;
    }
  }

  document(): OutlineRaw[] {
    const nodes = this.nodes(false);
    if (this.i < this.s.length) this.fail('a `}` without its `{`');
    return nodes;
  }

  private nodes(inBlock: boolean): OutlineRaw[] {
    const out: OutlineRaw[] = [];
    for (;;) {
      this.lineSpace();
      if (this.i >= this.s.length) {
        if (inBlock) this.fail('a `{` is not closed: `}` expected before the end of the file');
        return out;
      }
      if (this.peek() === '}') return out;
      if (this.starts('/-')) {
        this.i += 2;
        this.lineSpace();
        this.node();
        continue;
      }
      out.push(this.node());
    }
  }

  private typeAnnotation(): void {
    if (this.peek() !== '(') return;
    const start = this.i;
    this.i++;
    while (this.i < this.s.length && this.peek() !== ')') {
      if (isNewline(this.peek())) this.fail('a type annotation `(` is not closed', start);
      this.i++;
    }
    if (this.peek() !== ')') this.fail('a type annotation `(` is not closed', start);
    this.i++;
  }

  private node(): OutlineRaw {
    const start = this.i;
    this.typeAnnotation();
    const nameStart = this.i;
    const name = this.value();
    if (typeof name.value !== 'string') this.fail('a node name must be a string or an identifier', nameStart);
    const node: OutlineRaw = {
      name: name.value,
      start,
      end: name.end,
      nameStart,
      nameEnd: name.end,
      args: [],
      props: [],
      children: null,
      childrenStart: 0,
      childrenEnd: 0,
    };
    for (;;) {
      const before = this.i;
      this.inlineSpace();
      const c = this.peek();
      if (this.i >= this.s.length || isNewline(c) || c === ';' || c === '}' || this.starts('//')) return node;
      if (this.i === before && c !== '{' && !this.starts('/-')) this.fail('a space is needed between entries');
      let skip = false;
      if (this.starts('/-')) {
        skip = true;
        this.i += 2;
        this.inlineSpace();
      }
      if (this.peek() === '{') {
        const cs = this.i;
        this.i++;
        const kids = this.nodes(true);
        this.i++; // `}`
        if (!skip) {
          node.children = kids;
          node.childrenStart = cs;
          node.childrenEnd = this.i;
          node.end = this.i;
        }
        continue;
      }
      if (node.children) this.fail('an entry after the children block');
      const es = this.i;
      this.typeAnnotation();
      const v = this.value();
      if (this.peek() === '=') {
        if (typeof v.value !== 'string') this.fail('a property name must be a string or an identifier', es);
        this.i++;
        this.typeAnnotation();
        const pv = this.value();
        if (!skip) node.props.push({ key: v.value, value: pv.value, raw: pv.raw, start: es, end: pv.end });
        if (!skip) node.end = pv.end;
      } else if (!skip) {
        node.args.push({ value: v.value, raw: v.raw, start: es, end: v.end });
        node.end = v.end;
      }
    }
  }

  private value(): { value: KdlValue; raw: string; end: number } {
    const start = this.i;
    const c = this.peek();
    let value: KdlValue;
    if (c === '"') value = this.quoted();
    else if (c === '#' && (this.peek(1) === '"' || this.peek(1) === '#')) value = this.rawString();
    else if (c === '#') {
      this.i++;
      const ks = this.i;
      while (isIdentChar(this.peek())) this.i++;
      const k = this.s.slice(ks, this.i);
      const kw: Record<string, KdlValue> = { true: true, false: false, null: null, inf: Infinity, '-inf': -Infinity, nan: NaN };
      if (!(k in kw)) this.fail(`unknown keyword \`#${k}\``, start);
      value = kw[k];
    } else if (/[0-9]/.test(c) || ((c === '-' || c === '+') && /[0-9]/.test(this.peek(1)))) value = this.number();
    else if (isIdentChar(c)) value = this.ident();
    else if (this.i >= this.s.length) this.fail('a value is expected before the end of the file');
    else this.fail(`unexpected \`${c}\``);
    return { value, raw: this.s.slice(start, this.i), end: this.i };
  }

  private ident(): string {
    const start = this.i;
    while (isIdentChar(this.peek())) this.i++;
    if (this.i === start) this.fail('an identifier is expected');
    const id = this.s.slice(start, this.i);
    if (id === 'true' || id === 'false' || id === 'null') this.fail(`write \`#${id}\` (KDL v2 keywords start with \`#\`)`, start);
    return id;
  }

  private number(): number {
    const start = this.i;
    while (isIdentChar(this.peek())) this.i++;
    const t = this.s.slice(start, this.i).replace(/_/g, '');
    const sign = t.startsWith('-') ? -1 : 1;
    const body = t.replace(/^[+-]/, '');
    let v: number;
    if (/^0x[0-9a-fA-F]+$/.test(body)) v = parseInt(body.slice(2), 16);
    else if (/^0o[0-7]+$/.test(body)) v = parseInt(body.slice(2), 8);
    else if (/^0b[01]+$/.test(body)) v = parseInt(body.slice(2), 2);
    else if (/^[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?$/.test(body)) v = Number(body);
    else this.fail(`\`${this.s.slice(start, this.i)}\` is not a number`, start);
    return sign * v;
  }

  private quoted(): string {
    const start = this.i;
    if (this.starts('"""')) {
      this.i += 3;
      const end = this.s.indexOf('"""', this.i);
      if (end < 0) this.fail('a `"""` string is not closed', start);
      const body = this.s.slice(this.i, end);
      this.i = end + 3;
      return dedent(body);
    }
    this.i++;
    let out = '';
    for (;;) {
      const c = this.peek();
      if (c === '') this.fail('a string is not closed', start);
      if (isNewline(c)) this.fail('a string is not closed on its line (use `"""` for several lines)', start);
      this.i++;
      if (c === '"') return out;
      if (c === '\\') {
        const e = this.peek();
        this.i++;
        const map: Record<string, string> = { n: '\n', r: '\r', t: '\t', '\\': '\\', '"': '"', b: '\b', f: '\f', s: ' ' };
        if (e in map) out += map[e];
        else if (e === 'u') {
          const m = /^\{([0-9a-fA-F]{1,6})\}/.exec(this.s.slice(this.i));
          if (!m) this.fail('a `\\u{...}` escape is malformed');
          out += String.fromCodePoint(parseInt(m[1], 16));
          this.i += m[0].length;
        } else if (isSpace(e) || isNewline(e)) {
          while (isSpace(this.peek()) || isNewline(this.peek())) this.i++;
        } else this.fail(`unknown escape \`\\${e}\``, this.i - 2);
      } else out += c;
    }
  }

  private rawString(): string {
    const start = this.i;
    let hashes = 0;
    while (this.peek() === '#') {
      hashes++;
      this.i++;
    }
    if (this.peek() !== '"') this.fail('a raw string needs `"` after its `#`', start);
    const multi = this.starts('"""');
    const open = multi ? '"""' : '"';
    this.i += open.length;
    const close = open + '#'.repeat(hashes);
    const end = this.s.indexOf(close, this.i);
    if (end < 0) this.fail('a raw string is not closed', start);
    const body = this.s.slice(this.i, end);
    this.i = end + close.length;
    return multi ? dedent(body) : body;
  }
}

/** A multi-line string's value: the lines between the quotes, less the
 *  closing line's indentation. */
function dedent(body: string): string {
  const lines = body.split(/\r?\n/);
  const last = lines[lines.length - 1];
  const indent = /^[ \t]*$/.test(last) ? last : '';
  const inner = lines.slice(1, -1);
  return inner.map((l) => (l.startsWith(indent) ? l.slice(indent.length) : l.trimStart())).join('\n');
}

interface OutlineRaw {
  name: string;
  start: number;
  end: number;
  nameStart: number;
  nameEnd: number;
  args: RawEntry[];
  props: (RawEntry & { key: string })[];
  children: OutlineRaw[] | null;
  childrenStart: number;
  childrenEnd: number;
}

function toOutline(n: OutlineRaw, o: Offsets): OutlineNode {
  const sp = (a: number, b: number): Span => ({ start: o.byte(a), end: o.byte(b) });
  return {
    name: n.name,
    span: sp(n.start, n.end),
    name_span: sp(n.nameStart, n.nameEnd),
    args: n.args.map((a) => ({ value: a.value, raw: a.raw, span: sp(a.start, a.end) })),
    props: n.props.map((p) => ({ key: p.key, value: p.value, raw: p.raw, span: sp(p.start, p.end) })),
    children: n.children ? n.children.map((c) => toOutline(c, o)) : null,
    children_span: n.children ? sp(n.childrenStart, n.childrenEnd) : null,
  };
}

/** The outline of a KDL text, or the place and reason it does not parse
 *  (string index). */
export function parseKdl(text: string): { nodes: OutlineNode[] } | { error: KdlError } {
  try {
    const raw = new Parser(text).document();
    const o = new Offsets(text);
    return { nodes: raw.map((n) => toOutline(n, o)) };
  } catch (e) {
    if (e instanceof KdlError) return { error: e };
    throw e;
  }
}

/** One value as KDL text. Multi-line strings become `"""` blocks
 *  indented by `indent`. */
export function formatValue(v: EditValue, indent = ''): string {
  if (v !== null && typeof v === 'object') return v.raw;
  if (v === null) return '#null';
  if (typeof v === 'boolean') return v ? '#true' : '#false';
  if (typeof v === 'number') {
    if (Number.isNaN(v)) return '#nan';
    if (v === Infinity) return '#inf';
    if (v === -Infinity) return '#-inf';
    return String(v);
  }
  if (v.includes('\n')) {
    const inner = indent + '    ';
    const lines = v.split('\n').map((l) => (l ? inner + l : l));
    return `"""\n${lines.join('\n')}\n${inner}"""`;
  }
  return '"' + v.replace(/\\/g, '\\\\').replace(/"/g, '\\"').replace(/\t/g, '\\t').replace(/\r/g, '\\r') + '"';
}

/** A string as a node or property name: bare when KDL allows it. */
export function formatName(n: string): string {
  if (/^[A-Za-z_][A-Za-z0-9_.:\-+*<>?!~$%^&]*$/.test(n) && !['true', 'false', 'null', 'inf', 'nan'].includes(n)) return n;
  return formatValue(n);
}

export class EditError extends Error {}

function nodeAt(nodes: OutlineNode[], path: NodePath): OutlineNode {
  let list = nodes;
  let n: OutlineNode | undefined;
  for (const i of path) {
    n = list?.[i];
    if (!n) throw new EditError(`no node at [${path.join(', ')}]`);
    list = n.children ?? [];
  }
  if (!n) throw new EditError('the empty path names no node');
  return n;
}

function outline(text: string): { nodes: OutlineNode[]; o: Offsets } {
  const r = parseKdl(text);
  if ('error' in r) throw new EditError(`the text does not parse: ${r.error.message}`);
  return { nodes: r.nodes, o: new Offsets(text) };
}

/** The indentation of the line a string index is on. */
function lineIndent(text: string, i: number): string {
  const ls = text.lastIndexOf('\n', i - 1) + 1;
  return /^[ \t]*/.exec(text.slice(ls))![0];
}

function splice(text: string, a: number, b: number, s: string): string {
  return text.slice(0, a) + s + text.slice(b);
}

/** Apply edits in order, each on the text the one before left (what the
 *  daemon's `setup.edit` does on its lossless document). */
export function applyEdits(text: string, edits: Edit[]): string {
  for (const e of edits) text = applyEdit(text, e);
  return text;
}

function applyEdit(text: string, e: Edit): string {
  const { nodes, o } = outline(text);
  switch (e.op) {
    case 'set-prop': {
      const n = nodeAt(nodes, e.node);
      const indent = lineIndent(text, o.index(n.span.start));
      const p = n.props.find((x) => x.key === e.key);
      const t = `${formatName(e.key)}=${formatValue(e.value, indent)}`;
      if (p) return splice(text, o.index(p.span.start), o.index(p.span.end), t);
      const after = n.props.length ? n.props[n.props.length - 1].span.end : n.args.length ? n.args[n.args.length - 1].span.end : n.name_span.end;
      const i = o.index(after);
      return splice(text, i, i, ' ' + t);
    }
    case 'remove-prop': {
      const n = nodeAt(nodes, e.node);
      const p = n.props.find((x) => x.key === e.key);
      if (!p) return text;
      let a = o.index(p.span.start);
      while (a > 0 && (text[a - 1] === ' ' || text[a - 1] === '\t')) a--;
      return splice(text, a, o.index(p.span.end), '');
    }
    case 'set-arg': {
      const n = nodeAt(nodes, e.node);
      const indent = lineIndent(text, o.index(n.span.start));
      const t = formatValue(e.value, indent);
      if (e.index < n.args.length) {
        const a = n.args[e.index];
        return splice(text, o.index(a.span.start), o.index(a.span.end), t);
      }
      if (e.index !== n.args.length) throw new EditError(`argument ${e.index} would leave a gap: the node has ${n.args.length}`);
      const after = n.args.length ? n.args[n.args.length - 1].span.end : n.name_span.end;
      const i = o.index(after);
      return splice(text, i, i, ' ' + t);
    }
    case 'set-child-value': {
      const n = nodeAt(nodes, e.node);
      const k = (n.children ?? []).findIndex((c) => c.name === e.child);
      if (k >= 0) return applyEdit(text, { op: 'set-arg', node: [...e.node, k], index: 0, value: e.value });
      const indent = lineIndent(text, o.index(n.span.start)) + '    ';
      return applyEdit(text, { op: 'add-node', parent: e.node, index: null, text: `${formatName(e.child)} ${formatValue(e.value, indent)}` });
    }
    case 'add-node':
      return addNode(text, nodes, o, e.parent, e.index, e.text);
    case 'remove-node': {
      const n = nodeAt(nodes, e.node);
      return removeRange(text, o.index(n.span.start), o.index(n.span.end));
    }
    case 'move-node': {
      const n = nodeAt(nodes, e.node);
      const body = o.slice(n.span);
      const removed = removeRange(text, o.index(n.span.start), o.index(n.span.end));
      return addNode(removed, outline(removed).nodes, new Offsets(removed), pathAfterRemoval(e.to_parent, e.node), e.index, reindent(body));
    }
  }
}

/** A path as it reads once the node at `removed` is gone (siblings after
 *  it move up by one). */
export function pathAfterRemoval(path: NodePath, removed: NodePath): NodePath {
  const out = [...path];
  const d = removed.length - 1;
  if (out.length > d && removed.slice(0, d).every((v, i) => v === out[i]) && out[d] > removed[d]) out[d]--;
  return out;
}

/** A node's text with its continuation lines' common indentation taken
 *  off (so it can be indented for its new place). */
function reindent(body: string): string {
  const lines = body.split('\n');
  const rest = lines.slice(1).filter((l) => l.trim());
  const common = rest.length ? Math.min(...rest.map((l) => /^[ \t]*/.exec(l)![0].length)) : 0;
  // The closing `}` is one level out from the children: keep that level.
  const base = Math.max(0, common - 4);
  return [lines[0], ...lines.slice(1).map((l) => l.slice(Math.min(base, /^[ \t]*/.exec(l)![0].length)))].join('\n');
}

/** Remove a node: its whole lines when nothing else is on them (with its
 *  trailing comment), else only its text. */
function removeRange(text: string, a: number, b: number): string {
  const ls = text.lastIndexOf('\n', a - 1) + 1;
  let le = text.indexOf('\n', b);
  if (le < 0) le = text.length;
  const before = text.slice(ls, a);
  const after = text.slice(b, le);
  if (/^[ \t]*$/.test(before) && /^[ \t;]*(\/\/.*)?$/.test(after)) return text.slice(0, ls) + text.slice(Math.min(le + 1, text.length));
  return text.slice(0, a) + text.slice(b).replace(/^[ \t]*;?/, '');
}

function addNode(text: string, nodes: OutlineNode[], o: Offsets, parent: NodePath, index: number | null, body: string): string {
  const siblings = parent.length ? (nodeAt(nodes, parent).children ?? null) : nodes;
  const indentOf = (n: OutlineNode) => lineIndent(text, o.index(n.span.start));
  const withIndent = (indent: string) => body.split('\n').map((l, i) => (i === 0 || !l ? l : indent + l)).join('\n');
  if (siblings && siblings.length) {
    const at = index === null || index >= siblings.length ? null : siblings[index];
    if (at) {
      const indent = indentOf(at);
      const ls = text.lastIndexOf('\n', o.index(at.span.start) - 1) + 1;
      return splice(text, ls, ls, indent + withIndent(indent) + '\n');
    }
    const last = siblings[siblings.length - 1];
    const lastEnd = o.index(last.span.end);
    if (parent.length) {
      // A block closed on its last child's line (`{ hysteresis 2; }`):
      // the new node goes before the `}`, on that line.
      const close = o.index(nodeAt(nodes, parent).children_span!.end) - 1;
      if (!text.slice(lastEnd, close).includes('\n')) {
        let j = close;
        while (j > lastEnd && text[j - 1] === ' ') j--;
        const semi = text.slice(lastEnd, j).includes(';');
        return splice(text, j, j, semi ? ` ${body};` : `; ${body}`);
      }
    }
    const indent = indentOf(last);
    const le = text.indexOf('\n', lastEnd);
    if (le < 0) return text + '\n' + indent + withIndent(indent);
    return splice(text, le + 1, le + 1, indent + withIndent(indent) + '\n');
  }
  if (!parent.length) {
    const sep = text.length && !text.endsWith('\n') ? '\n' : '';
    return text + sep + withIndent('') + '\n';
  }
  const p = nodeAt(nodes, parent);
  const pIndent = indentOf(p);
  const indent = pIndent + '    ';
  if (p.children_span) {
    // An empty block `{ }`: open it over lines.
    const a = o.index(p.children_span.start);
    const b = o.index(p.children_span.end);
    return splice(text, a, b, `{\n${indent}${withIndent(indent)}\n${pIndent}}`);
  }
  const i = o.index(p.span.end);
  return splice(text, i, i, ` {\n${indent}${withIndent(indent)}\n${pIndent}}`);
}
