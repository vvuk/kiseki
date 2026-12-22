// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The mock's stand-in for the daemon's loader (`setup.validate`): KDL
// syntax, the schema's vocabulary, required fields, boards and sockets
// that exist, kinematics names that exist, an axis per motion axis. The
// daemon's real loader judges every draft; this only gives the page
// realistic diagnostics to show.
import { parseKdl } from './kdl';
import { Offsets } from '../text';
import { schemaNodeFor } from '../tree';
import type { Diagnostic, FileId, OutlineNode, Schema, ValidateResult, ValidateSummary } from '../types';

export interface Source {
  id: FileId;
  path: string;
  text: string;
}

export interface Lookup {
  /** The source of an include as the printer config names it, or null. */
  include(name: string): Source | null;
  /** A board file by id, or null. */
  board(id: string): Source | null;
  schema(kind: 'printer' | 'board'): Schema;
}

class Diags {
  list: Diagnostic[] = [];
  constructor(private src: Source) {}
  private o = new Offsets('');
  setText(t: string) {
    this.o = new Offsets(t);
  }
  at(byte: number | null, severity: Diagnostic['severity'], message: string, help: string | null = null) {
    let line: number | null = null;
    let col: number | null = null;
    if (byte !== null) {
      const i = this.o.index(byte);
      line = this.o.line(i);
      col = this.o.col(i);
    }
    this.list.push({ severity, file: this.src.id, path: this.src.path, line, col, message, help });
  }
}

function parse(src: Source, d: Diags): OutlineNode[] | null {
  d.setText(src.text);
  const r = parseKdl(src.text);
  if ('error' in r) {
    const o = new Offsets(src.text);
    d.at(o.byte(r.error.index), 'error', r.error.message);
    return null;
  }
  return r.nodes;
}

/** Check nodes against the schema: unknown nodes and properties, required
 *  arguments, properties and values. */
function vocabulary(nodes: OutlineNode[], schema: Schema, d: Diags, chain: string[] = [], merged: OutlineNode[] = nodes) {
  for (const n of nodes) {
    // `remove` is allowed at any depth.
    if (n.name === 'remove') continue;
    const c = [...chain, n.name];
    const s = schemaNodeFor(schema, c);
    if (!s) {
      const parentNode = chain.length ? schemaNodeFor(schema, chain) : null;
      // A plain value child of its parent is no node of its own.
      if (parentNode?.values.some((v) => v.name === n.name)) continue;
      const where = chain.length ? `in \`${chain[chain.length - 1]}\`` : 'at the top level';
      const allowed = chain.length ? [...(parentNode?.children ?? []), ...(parentNode?.values.map((v) => v.name) ?? [])] : schema.nodes.filter((x) => x.parent === '').map((x) => x.name);
      d.at(n.name_span.start, 'error', `unknown node \`${n.name}\` ${where}`, allowed.length ? `allowed here: ${allowed.slice(0, 12).join(', ')}${allowed.length > 12 ? ', ...' : ''}` : null);
      continue;
    }
    for (const p of n.props) {
      if (!s.props.some((f) => f.name === p.key)) d.at(p.span.start, 'error', `unknown property \`${p.key}\` on \`${n.name}\``, s.props.length ? `\`${n.name}\` takes: ${s.props.map((f) => f.name).join(', ')}` : `\`${n.name}\` takes no properties`);
    }
    s.args.forEach((f, i) => {
      if (f.required && n.args.length <= i) d.at(n.name_span.end, 'error', `\`${n.name}\` needs its ${f.name}`);
    });
    // Required entries are judged on the merged result (an override in
    // this file over an included node names only what changes).
    const m = merged.find((x) => x.name === n.name && argStr(x) === argStr(n)) ?? n;
    // The Linux host as a board (`mcu "linux"`) has no flash, bootloader or bus pins.
    const host = (n.name === 'mcu' && n.args[0]?.value === 'linux') || (n.name === 'spi-bus' && n.props.some((p) => p.key === 'peripheral' && String(p.value).startsWith('spidev')));
    for (const f of s.props) if (f.required && !host && !m.props.some((p) => p.key === f.name)) d.at(n.name_span.start, 'error', `\`${n.name}\` needs \`${f.name}=\``, f.help || null);
    const kids = m.children ?? [];
    for (const f of s.values) if (f.required && !host && !kids.some((k) => k.name === f.name)) d.at(n.name_span.start, 'error', `\`${n.name}\` needs \`${f.name}\``, f.help || null);
    if (n.children) vocabulary(n.children, schema, d, c, m.children ?? n.children);
  }
}

function argStr(n: OutlineNode, i = 0): string | null {
  const v = n.args[i]?.value;
  return typeof v === 'string' ? v : null;
}

/** A merge of nodes by type and first argument (enough for the checks
 *  below: an override's children are added to the base's). */
function mergeNodes(base: OutlineNode[], over: OutlineNode[]): OutlineNode[] {
  const out = [...base];
  for (const n of over) {
    if (n.name === 'remove') {
      const k = out.findIndex((x) => x.name === argStr(n, 0) && (n.args.length < 2 || argStr(x) === argStr(n, 1)));
      if (k >= 0) out.splice(k, 1);
      continue;
    }
    const k = out.findIndex((x) => x.name === n.name && argStr(x) === argStr(n));
    if (k >= 0 && n.name !== 'include' && n.name !== 'gcode-macro') {
      const b = out[k];
      out[k] = { ...b, props: [...b.props.filter((p) => !n.props.some((q) => q.key === p.key)), ...n.props], children: n.children ? mergeNodes(b.children ?? [], n.children) : b.children };
    } else out.push(n);
  }
  return out;
}

const SOCKET_KINDS: Record<string, string[]> = {
  motor: ['stepper'],
  output: ['heater', 'pwm-output', 'output', 'led', 'neopixel'],
  sensor: ['thermistor', 'rtd'],
  endstop: ['input'],
};

/** A board's own nodes with its `based-on` chain resolved. */
function boardNodes(id: string, look: Lookup, depth = 0): OutlineNode[] | null {
  const src = look.board(id);
  if (!src || depth > 4) return null;
  const r = parseKdl(src.text);
  if ('error' in r) return null;
  const base = r.nodes.find((n) => n.name === 'based-on');
  const b = base && argStr(base) ? boardNodes(argStr(base)!, look, depth + 1) : [];
  return mergeNodes(b ?? [], r.nodes.filter((n) => n.name !== 'based-on'));
}

export function validateBoard(src: Source, look: Lookup): ValidateResult {
  const d = new Diags(src);
  const nodes = parse(src, d);
  if (nodes) {
    const base = nodes.find((n) => n.name === 'based-on');
    const baseNodes = base && argStr(base) ? boardNodes(argStr(base)!, look) : null;
    vocabulary(nodes, look.schema('board'), d, [], mergeNodes(baseNodes ?? [], nodes.filter((n) => n.name !== 'based-on')));
    if (base && argStr(base) && !look.board(argStr(base)!)) d.at(base.args[0].span.start, 'error', `base board \`${argStr(base)}\` not found`);
    if (!base) {
      for (const need of ['format-version', 'board']) if (!nodes.some((n) => n.name === need)) d.at(null, 'error', `a board file needs \`${need}\``);
    }
  }
  const loads = !d.list.some((x) => x.severity === 'error');
  return { loads, diagnostics: d.list, summary: null };
}

export function validatePrinter(src: Source, look: Lookup): ValidateResult {
  const all: Diagnostic[] = [];
  const d = new Diags(src);
  const own = parse(src, d);
  let merged: OutlineNode[] = [];
  if (own) {
    const schema = look.schema('printer');
    // Included files first, then this file over them.
    for (const n of own) {
      if (n.name !== 'include') continue;
      const name = argStr(n);
      const inc = name ? look.include(name) : null;
      if (!inc) {
        d.at(n.args[0]?.span.start ?? n.span.start, 'error', `include \`${name}\` not found`, 'searched beside the config, then the include directories');
        continue;
      }
      const di = new Diags(inc);
      const inodes = parse(inc, di);
      if (inodes) {
        vocabulary(inodes, schema, di);
        merged = mergeNodes(merged, inodes);
      }
      all.push(...di.list);
    }
    merged = mergeNodes(merged, own.filter((n) => n.name !== 'include'));
    vocabulary(own, schema, d, [], merged);
    if (!own.some((n) => n.name === 'format-version') && !merged.some((n) => n.name === 'format-version')) d.at(null, 'error', 'the config needs `format-version 1`');
    semantic(own, merged, look, d);
    if (!merged.some((n) => n.name !== 'format-version')) d.at(null, 'error', 'no printer is configured yet', 'add a device, then the rest');
  }
  all.unshift(...d.list);
  const loads = !all.some((x) => x.severity === 'error');
  return { loads, diagnostics: all, summary: loads ? summary(merged) : null };
}

function semantic(own: OutlineNode[], merged: OutlineNode[], look: Lookup, d: Diags) {
  const devices = new Map<string, { board: string; nodes: OutlineNode[] | null }>();
  for (const n of merged.filter((x) => x.name === 'device')) {
    const name = argStr(n);
    const board = n.props.find((p) => p.key === 'board')?.value;
    if (!name || typeof board !== 'string') continue;
    devices.set(name, { board, nodes: boardNodes(board, look) });
  }
  // Checks report on this file's nodes only (an include's own problems
  // came with it).
  for (const n of own) {
    if (n.name === 'device') {
      const b = n.props.find((p) => p.key === 'board');
      if (b && typeof b.value === 'string' && !look.board(b.value)) d.at(b.span.start, 'error', `unknown board \`${b.value}\``, 'a board file `<id>.board.kdl` in the board search path');
      const mergedDev = merged.find((m) => m.name === 'device' && argStr(m) === argStr(n));
      const link = (n.children ?? []).find((c) => c.name === 'link') ?? mergedDev?.children?.find((c) => c.name === 'link');
      const bnodes = b && typeof b.value === 'string' ? boardNodes(b.value, look) : null;
      if (!link) {
        const names = (bnodes ?? []).filter((x) => x.name === 'link').map((x) => argStr(x));
        d.at(n.name_span.start, 'error', `device \`${argStr(n)}\` needs a \`link\` child (the board's links: ${names.join(', ') || 'none'})`);
      } else {
        const has = (k: string) => link.props.some((p) => p.key === k && p.value !== '' && p.value !== false);
        const bl = (bnodes ?? []).find((x) => x.name === 'link' && argStr(x) === argStr(link));
        const kind = bl?.children?.find((c) => ['usb', 'uart', 'can', 'process'].includes(c.name))?.name ?? null;
        if (bnodes && !bl) d.at(link.args[0]?.span.start ?? link.span.start, 'error', `board \`${String(b?.value)}\` has no link \`${argStr(link)}\``);
        else if (!has('sim')) {
          if (kind === 'can' && !(has('interface') && has('id'))) d.at(link.span.start, 'error', `link \`${argStr(link)}\` needs \`interface=\` and \`id=\` (the device id)`);
          if (kind === 'usb' && !has('id') && !has('path')) d.at(link.span.start, 'error', `link \`${argStr(link)}\` needs \`path=\` (the serial device) or \`id=\` (the device id)`, 'e.g. `link "usb" id="q0eysk1s87ex"`, or `sim=#true`');
          if (kind === 'uart' && !has('path')) d.at(link.span.start, 'error', `link \`${argStr(link)}\` needs \`path=\` (the serial device)`);
        }
      }
    }
    const refs: { key: string; value: unknown; at: number }[] = [
      ...n.props.map((p) => ({ key: p.key, value: p.value, at: p.span.start })),
      ...(n.children ?? []).filter((c) => c.name === 'endstop' && c.args.length).map((c) => ({ key: 'endstop', value: c.args[0].value, at: c.args[0].span.start })),
    ];
    for (const r of refs) {
      const kinds = SOCKET_KINDS[r.key];
      if (!kinds || typeof r.value !== 'string') continue;
      const m = /^([^:]+):(.+)$/.exec(r.value);
      if (!m) {
        d.at(r.at, 'error', `\`${r.value}\` is not a socket: write \`device:NAME\``);
        continue;
      }
      const dev = devices.get(m[1]);
      if (!dev) {
        d.at(r.at, 'error', `unknown device \`${m[1]}\` in \`${r.value}\``, devices.size ? `devices: ${[...devices.keys()].join(', ')}` : 'define a device first');
        continue;
      }
      if (!dev.nodes) continue;
      const ofKind = dev.nodes.filter((x) => kinds.includes(x.name));
      if (!ofKind.some((x) => argStr(x) === m[2])) {
        d.at(r.at, 'error', `unknown socket \`${r.value}\``, `\`${dev.board}\` ${kinds[0]}s are: ${ofKind.map((x) => argStr(x)).join(', ') || 'none'}`);
      }
    }
    if (n.name === 'stepper' && !(n.children ?? []).some((c) => c.name === 'run-current')) {
      const m = merged.find((x) => x.name === 'stepper' && argStr(x) === argStr(n));
      if (!(m?.children ?? []).some((c) => c.name === 'run-current')) d.at(n.name_span.start, 'warning', `stepper \`${argStr(n)}\` has no run-current: the driver keeps its power-on current`);
    }
  }
  const kin = merged.find((x) => x.name === 'kinematics');
  const ownKin = own.find((x) => x.name === 'kinematics');
  if (kin) {
    // Cartesian names x, y; corexy names a, b (the belts).
    const want = argStr(kin) === 'corexy' || argStr(kin) === 'corexz' ? ['a', 'b', 'z'] : ['x', 'y', 'z'];
    const missing = want.filter((a) => !(kin.children ?? []).some((c) => c.name === a));
    if (missing.length && ownKin) d.at(ownKin.name_span.start, 'error', `kinematics needs ${missing.join(', ')}: the stepper of each axis`, 'add `x "<stepper>"` and so on');
    for (const c of kin.children ?? []) {
      if (!['x', 'y', 'z', 'a', 'b'].includes(c.name)) continue;
      const s = argStr(c);
      const at = ownKin?.children?.find((k) => k.name === c.name);
      if (s && !merged.some((x) => x.name === 'stepper' && argStr(x) === s) && at) d.at(at.args[0].span.start, 'error', `kinematics ${c.name}: no stepper \`${s}\``);
    }
    const ownE = ownKin?.children?.find((k) => k.name === 'e');
    if (ownE) d.at(ownE.name_span.start, 'error', 'kinematics: role `e` is gone: the extruder belongs to a toolhead', 'write `toolhead "t0" { heater "hotend"; extruder { stepper "extruder" } }` and take `e` out of kinematics');
    // A toolhead extruder's `stepper` line drives the extruder.
    const extruderSteppers = merged
      .filter((x) => x.name === 'toolhead')
      .flatMap((t) => (t.children ?? []).filter((c) => c.name === 'extruder'))
      .flatMap((x) => (x.children ?? []).filter((c) => c.name === 'stepper'))
      .flatMap((c) => c.args.map((a) => a.value));
    const mapped = new Set([...(kin.children ?? []).filter((c) => ['x', 'y', 'z', 'a', 'b'].includes(c.name)).flatMap((c) => c.args.map((a) => a.value)), ...extruderSteppers]);
    for (const n of own) if (n.name === 'stepper' && !mapped.has(argStr(n))) d.at(n.name_span.start, 'error', `stepper \`${argStr(n)}\` drives no role`, 'name it in `kinematics`, or in a toolhead\'s `extruder { stepper "..." }`');
    for (const t of own.filter((x) => x.name === 'toolhead')) {
      const x = (t.children ?? []).find((c) => c.name === 'extruder');
      if (x && !(t.children ?? []).some((c) => c.name === 'heater')) d.at(t.name_span.start, 'error', `toolhead \`${argStr(t)}\` has an extruder but no \`heater\``, 'name the heater that melts its filament: `heater "hotend"` in the toolhead');
    }
    const ext = own.find((x) => x.name === 'extruder');
    if (ext) d.at(ext.name_span.start, 'error', '`extruder` belongs inside a `toolhead` now', 'move this block into `toolhead "t0" { ... }`, add `stepper "extruder"` to it, and name the heater in the toolhead');
  } else if (merged.some((x) => x.name === 'device')) d.at(null, 'error', 'no `kinematics`', 'add `kinematics "cartesian" { max-velocity 300; max-accel 3000 }` (or "corexy")');
  if (merged.some((x) => x.name === 'device')) {
    for (const a of ['x', 'y', 'z']) {
      const ax = merged.find((x) => x.name === 'axis' && argStr(x) === a);
      if (!ax) {
        d.at(null, 'error', `no \`axis "${a}"\``, `add \`axis "${a}" { position-min 0; position-max 200 }\``);
        continue;
      }
      const at = own.find((x) => x.name === 'axis' && argStr(x) === a);
      const kids = ax.children ?? [];
      if (kids.some((c) => c.name === 'homing') && !kids.some((c) => c.name === 'endstop')) d.at(at?.name_span.start ?? null, 'error', `axis ${a} has \`homing\` but no \`endstop\``, `add \`endstop "<device>:<input>" trigger="low"\` to \`axis "${a}"\``);
      if (kids.some((c) => c.name === 'endstop') && !kids.some((c) => c.name === 'homing')) d.at(at?.name_span.start ?? null, 'warning', `axis ${a} has an endstop but no \`homing\``);
    }
  }
}

function summary(nodes: OutlineNode[]): ValidateSummary {
  return {
    devices: nodes
      .filter((n) => n.name === 'device')
      .map((n) => {
        const link = n.children?.find((c) => c.name === 'link');
        return {
          name: argStr(n) ?? '?',
          board: String(n.props.find((p) => p.key === 'board')?.value ?? '?'),
          link: link ? `${argStr(link) ?? ''} ${link.props.map((p) => p.value).join(' ')}`.trim() : 'default',
          options: [],
        };
      }),
    axes: nodes.filter((n) => n.name === 'axis').map((n) => argStr(n) ?? '?'),
    heaters: nodes.filter((n) => n.name === 'heater').map((n) => argStr(n) ?? '?'),
  };
}
