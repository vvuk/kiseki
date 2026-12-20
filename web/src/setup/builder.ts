// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The printer builder's view of a printer config (pure, tested in
// builder.test.ts): the top-level nodes as components in groups, with a
// one-line summary and their diagnostics; the config merged with the
// files it includes (what the loader sees); the catalogue of components
// to add, and the KDL text a new one starts as.
import { Offsets } from './text';
import { renameFirstArg, schemaNodeFor, showValue } from './tree';
import type { BoardResources, KdlValue, NodePath, OutlineNode, Resource, Schema } from './types';

export type GroupId = 'file' | 'machine' | 'motion' | 'toolhead' | 'thermal' | 'probing' | 'extras' | 'macros';

export const GROUPS: { id: GroupId; title: string }[] = [
  { id: 'machine', title: 'Machine' },
  { id: 'motion', title: 'Motion' },
  { id: 'toolhead', title: 'Toolhead' },
  { id: 'thermal', title: 'Thermal' },
  { id: 'probing', title: 'Probing' },
  { id: 'extras', title: 'Buses and extras' },
  { id: 'macros', title: 'Macros and plugins' },
  { id: 'file', title: 'File' },
];

const GROUP_OF: Record<string, GroupId> = {
  'format-version': 'file',
  include: 'file',
  remove: 'file',
  machine: 'machine',
  device: 'machine',
  kinematics: 'motion',
  stepper: 'motion',
  axis: 'motion',
  toolhead: 'toolhead',
  'stepper-mirror': 'extras',
  heater: 'thermal',
  'temperature-sensor': 'thermal',
  fan: 'thermal',
  'eddy-probe': 'probing',
  probing: 'probing',
  'z-tilt': 'probing',
  'bed-mesh': 'probing',
  'gcode-offset': 'probing',
  'i2c-bus': 'extras',
  'spi-bus': 'extras',
  accelerometer: 'extras',
  'resonance-test': 'extras',
  led: 'extras',
  neopixel: 'extras',
  'exclude-object': 'extras',
  'gcode-macro': 'macros',
  plugin: 'macros',
};

export function groupOf(name: string): GroupId {
  return GROUP_OF[name] ?? 'extras';
}

/** Components with a guided page (board-aware form with its parts);
 *  the others open in the tree. */
export const GUIDED = new Set(['device', 'kinematics', 'stepper', 'axis', 'toolhead', 'heater', 'fan', 'temperature-sensor', 'eddy-probe', 'led', 'neopixel', 'probing', 'bed-mesh', 'z-tilt', 'machine', 'i2c-bus', 'spi-bus', 'accelerometer']);

export const str = (v: KdlValue | undefined): string | null => (typeof v === 'string' ? v : null);
export const argOf = (n: OutlineNode, i = 0): string | null => str(n.args[i]?.value);
export const propOf = (n: OutlineNode, k: string): KdlValue | undefined => n.props.find((p) => p.key === k)?.value;
export const childOf = (n: OutlineNode, k: string): OutlineNode | undefined => (n.children ?? []).find((c) => c.name === k);
/** The first argument of a value child (`rotation-distance 40`). */
export const valueOf = (n: OutlineNode, k: string): KdlValue | undefined => childOf(n, k)?.args[0]?.value;

/** One layer of the config: this file (`from` null) or an included one. */
export interface Layer {
  from: string | null;
  nodes: OutlineNode[];
}

/** A top-level node of the merged config. */
export interface Merged {
  name: string;
  arg: string | null;
  /** The node as the loader sees it (layers merged). */
  node: OutlineNode;
  /** Its place in this file, if this file has it. */
  path: NodePath | null;
  /** The first include that defines it, if any. */
  from: string | null;
}

/** Does a child merge by its name alone (a value or a single node), or by
 *  name and first argument (a keyed node)? */
function byNameOnly(schema: Schema | null, chain: string[], child: OutlineNode): boolean {
  const parent = schemaNodeFor(schema, chain);
  if (parent?.values.some((v) => v.name === child.name && v.repeat !== 'keyed' && v.repeat !== 'list')) return true;
  const s = schemaNodeFor(schema, [...chain, child.name]);
  if (s) return s.repeat === 'single';
  // Unknown: a plain value merges by name.
  return !child.children && !child.props.length;
}

function mergeChildren(schema: Schema | null, chain: string[], base: OutlineNode[], over: OutlineNode[]): OutlineNode[] {
  const out = [...base];
  for (const n of over) {
    if (n.name === 'remove') {
      const t = argOf(n, 0);
      const k = out.findIndex((x) => x.name === t && (n.args.length < 2 || argOf(x) === argOf(n, 1)));
      if (k >= 0) out.splice(k, 1);
      continue;
    }
    const single = byNameOnly(schema, chain, n);
    const s = schemaNodeFor(schema, [...chain, n.name]);
    const listy = s?.repeat === 'list' || n.name === 'gcode-macro';
    const k = listy ? -1 : out.findIndex((x) => x.name === n.name && (single || argOf(x) === argOf(n)));
    if (k >= 0) out[k] = mergeNode(schema, [...chain, n.name], out[k], n);
    else out.push(n);
  }
  return out;
}

function mergeNode(schema: Schema | null, chain: string[], b: OutlineNode, n: OutlineNode): OutlineNode {
  // A value line is replaced whole (`z "z1" "z2"` over `z "z1"`).
  const args = n.args.length ? n.args : b.args;
  return {
    ...n,
    args,
    props: [...b.props.filter((p) => !n.props.some((q) => q.key === p.key)), ...n.props],
    children: n.children || b.children ? mergeChildren(schema, chain, b.children ?? [], n.children ?? []) : null,
  };
}

/** The top-level nodes the loader sees: the includes in order, then this
 *  file over them. */
export function mergeLayers(schema: Schema | null, layers: Layer[]): Merged[] {
  const out: Merged[] = [];
  for (const layer of layers) {
    layer.nodes.forEach((n, i) => {
      if (n.name === 'include') {
        if (layer.from === null) out.push({ name: n.name, arg: argOf(n), node: n, path: [i], from: null });
        return;
      }
      if (n.name === 'remove') {
        const t = argOf(n, 0);
        const k = out.findIndex((x) => x.name === t && (n.args.length < 2 || x.arg === argOf(n, 1)));
        if (k >= 0) out.splice(k, 1);
        if (layer.from === null) out.push({ name: n.name, arg: argOf(n), node: n, path: [i], from: null });
        return;
      }
      const s = schemaNodeFor(schema, [n.name]);
      const single = s ? s.repeat === 'single' : false;
      const listy = s?.repeat === 'list' || n.name === 'gcode-macro';
      const k = listy ? -1 : out.findIndex((x) => x.name === n.name && x.name !== 'remove' && x.name !== 'include' && (single || x.arg === argOf(n)));
      if (k >= 0) {
        const m = out[k];
        out[k] = { ...m, node: mergeNode(schema, [n.name], m.node, n), path: layer.from === null ? [i] : m.path };
      } else out.push({ name: n.name, arg: argOf(n), node: n, path: layer.from === null ? [i] : null, from: layer.from });
    });
  }
  return out;
}

/** The names of each kind of node in the merged config (`stepper` ->
 *  `stepper-x`, ...). */
export function namesOf(merged: Merged[]): Map<string, string[]> {
  const m = new Map<string, string[]>();
  for (const x of merged) {
    if (x.arg === null || x.name === 'include' || x.name === 'remove') continue;
    m.set(x.name, [...(m.get(x.name) ?? []), x.arg]);
  }
  return m;
}

export const fmt = (v: KdlValue | undefined): string => (v === undefined ? '' : typeof v === 'string' ? v : showValue(v));

/** The roles a kinematics kind needs (its motion roles; the extruder's
 *  stepper is in a `toolhead`). */
export function rolesOf(kind: string | null): string[] | null {
  if (kind === 'cartesian') return ['x', 'y', 'z'];
  if (kind === 'corexy') return ['a', 'b', 'z'];
  return null;
}

/** One line on what a component is; `partFans`: the fans a toolhead
 *  names as its `part-fan`. */
export function summaryOf(n: OutlineNode, partFans: ReadonlySet<string> = new Set()): string {
  const parts: string[] = [];
  const add = (s: string | null | undefined) => {
    if (s) parts.push(s);
  };
  const unit = (k: string, u: string) => {
    const v = valueOf(n, k);
    return v === undefined ? null : `${fmt(v)} ${u}`;
  };
  switch (n.name) {
    case 'device': {
      add(str(propOf(n, 'board')) ?? 'no board');
      const l = childOf(n, 'link');
      if (l) add(['link', argOf(l), ...l.props.map((p) => (p.key === 'sim' ? 'simulated' : `${p.key}=${fmt(p.value)}`))].filter(Boolean).join(' '));
      else add('no link');
      break;
    }
    case 'kinematics': {
      const roles = (n.children ?? []).filter((c) => ['x', 'y', 'z', 'a', 'b'].includes(c.name));
      add(roles.length ? roles.map((c) => `${c.name} ${c.args.map((a) => fmt(a.value)).join('+')}`).join(', ') : 'no steppers named');
      const v = valueOf(n, 'max-velocity');
      const a = valueOf(n, 'max-accel');
      if (v !== undefined || a !== undefined) add(`${fmt(v) || '?'} mm/s, ${fmt(a) || '?'} mm/s²`);
      break;
    }
    case 'stepper':
      add(str(propOf(n, 'motor')) ?? 'no motor');
      add(unit('rotation-distance', 'mm/rev'));
      add(unit('run-current', 'A'));
      break;
    case 'axis': {
      const lo = valueOf(n, 'position-min');
      const hi = valueOf(n, 'position-max');
      add(lo !== undefined || hi !== undefined ? `${fmt(lo) || '?'} to ${fmt(hi) || '?'}` : 'no limits');
      const e = childOf(n, 'endstop');
      if (e) add(e.args[0] ? fmt(e.args[0].value) : propOf(e, 'stall') !== undefined ? `sensorless ${fmt(propOf(e, 'stall'))}` : propOf(e, 'eddy-probe') !== undefined ? `probe ${fmt(propOf(e, 'eddy-probe'))}` : 'endstop');
      else add('no endstop');
      const h = childOf(n, 'homing');
      add(h ? `home ${fmt(valueOf(h, 'direction')) || '?'}` : 'no homing');
      break;
    }
    case 'toolhead': {
      add(valueOf(n, 'heater') !== undefined ? `heater ${fmt(valueOf(n, 'heater'))}` : 'no heater');
      add(valueOf(n, 'part-fan') !== undefined ? `part fan ${fmt(valueOf(n, 'part-fan'))}` : null);
      const x = childOf(n, 'extruder');
      const st = x ? childOf(x, 'stepper') : undefined;
      add(x ? (st?.args.length ? `extruder ${st.args.map((a) => fmt(a.value)).join('+')}` : 'extruder without a stepper') : 'no extruder');
      break;
    }
    case 'heater':
      add(str(propOf(n, 'output')));
      add(str(propOf(n, 'sensor')));
      add(valueOf(n, 'max-temp') !== undefined ? `max ${fmt(valueOf(n, 'max-temp'))} °C` : null);
      break;
    case 'temperature-sensor':
      add(str(propOf(n, 'sensor')));
      add(childOf(n, 'sensor-type') ? fmt(childOf(n, 'sensor-type')!.args[0]?.value) : null);
      break;
    case 'fan': {
      add(str(propOf(n, 'output')));
      const h = valueOf(n, 'heater');
      if (h !== undefined) add(`follows ${fmt(h)}${valueOf(n, 'on-above') !== undefined ? ` above ${fmt(valueOf(n, 'on-above'))} °C` : ''}`);
      else if (partFans.has(argOf(n) ?? '')) add('part cooling (M106)');
      else if (childOf(n, 'with-motors')) add('runs with the motors');
      else if (childOf(n, 'cool')) add('cools on a sensor');
      else add('manual');
      break;
    }
    case 'eddy-probe': {
      add(str(propOf(n, 'from')) ?? (propOf(n, 'bus') !== undefined ? `on ${fmt(propOf(n, 'bus'))}` : null));
      const o = childOf(n, 'offset');
      if (o) add(`offset ${o.props.map((p) => fmt(p.value)).join(', ')}`);
      break;
    }
    case 'format-version':
      add(`format ${fmt(n.args[0]?.value)}`);
      break;
    case 'include':
    case 'remove':
      add(n.args.map((a) => fmt(a.value)).join(' '));
      break;
    default: {
      const own = [...n.args.slice(n.args.length && typeof n.args[0].value === 'string' ? 1 : 0).map((a) => fmt(a.value)), ...n.props.map((p) => `${p.key}=${fmt(p.value)}`)];
      add(own.join(' '));
      const kids = (n.children ?? []).length;
      if (kids) add(`${kids} setting${kids === 1 ? '' : 's'}`);
    }
  }
  const s = parts.join(' · ');
  return s.length > 90 ? `${s.slice(0, 89)}…` : s;
}

export interface Component {
  key: string;
  name: string;
  arg: string | null;
  title: string;
  summary: string;
  group: GroupId;
  path: NodePath | null;
  /** Defined by an include only (this file has no node of it). */
  from: string | null;
  /** This file's node merges into one an include defines. */
  overrides: string | null;
  guided: boolean;
  errors: number;
  warnings: number;
  /** The first error (else warning) message on it. */
  message: string | null;
}

export const componentKey = (name: string, arg: string | null) => (arg === null ? name : `${name}:${arg}`);

/** The components of the merged config, with the diagnostics placed on
 *  this file's nodes (`marks`: per top-level index). */
export function components(merged: Merged[], marks: Map<number, { errors: number; warnings: number; message: string | null }>): Component[] {
  const partFans = new Set(merged.filter((m) => m.name === 'toolhead').map((m) => str(valueOf(m.node, 'part-fan')) ?? ''));
  return merged.map((m) => {
    const k = m.path ? marks.get(m.path[0]) : undefined;
    const showArg = m.arg !== null && m.name !== 'include' && m.name !== 'remove';
    return {
      key: componentKey(m.name, m.arg) + (m.name === 'include' || m.name === 'remove' ? `@${m.path?.[0] ?? ''}` : ''),
      name: m.name,
      arg: m.arg,
      title: showArg ? `${m.name} ${m.arg}` : m.name,
      summary: summaryOf(m.node, partFans),
      group: groupOf(m.name),
      path: m.path,
      from: m.path ? null : m.from,
      overrides: m.path ? m.from : null,
      guided: GUIDED.has(m.name),
      errors: k?.errors ?? 0,
      warnings: k?.warnings ?? 0,
      message: k?.message ?? null,
    };
  });
}

// ---------------------------------------------------------------------
// The catalogue of components to add.

export interface CatalogueEntry {
  /** Unique: the node name, or a preset (`heater:bed`). */
  id: string;
  name: string;
  label: string;
  help: string;
  key: boolean;
}

/** The key components, in the order a printer is usually built. */
const KEY: { id: string; name: string; label: string; help?: string }[] = [
  { id: 'device', name: 'device', label: 'Device (a board and its link)' },
  { id: 'kinematics', name: 'kinematics', label: 'Kinematics' },
  { id: 'stepper', name: 'stepper', label: 'Stepper motor' },
  { id: 'axis', name: 'axis', label: 'Axis (limits, endstop, homing)' },
  { id: 'toolhead', name: 'toolhead', label: 'Toolhead (heater, part fan, extruder)' },
  { id: 'heater:hotend', name: 'heater', label: 'Hotend heater', help: 'The heater that melts the filament, with its thermistor and limits.' },
  { id: 'heater:bed', name: 'heater', label: 'Bed heater', help: 'The heated bed: its output, thermistor and limits.' },
  { id: 'fan', name: 'fan', label: 'Fan' },
  { id: 'temperature-sensor', name: 'temperature-sensor', label: 'Temperature sensor' },
  { id: 'eddy-probe', name: 'eddy-probe', label: 'Eddy probe' },
  { id: 'probing', name: 'probing', label: 'Probing' },
  { id: 'bed-mesh', name: 'bed-mesh', label: 'Bed mesh' },
  { id: 'z-tilt', name: 'z-tilt', label: 'Z tilt' },
];

/** The entries that may be added, key ones first, filtered by `query`
 *  (every word in the name, label or help). A single component already
 *  in the config is left out. */
export function catalogue(schema: Schema | null, merged: Merged[], query = ''): CatalogueEntry[] {
  if (!schema) return [];
  const top = schema.nodes.filter((n) => n.parent === '');
  const present = new Set(merged.map((m) => m.name));
  const ok = (name: string) => {
    const s = top.find((n) => n.name === name);
    return !!s && !s.hidden && !(s.repeat === 'single' && present.has(name));
  };
  const out: CatalogueEntry[] = [];
  for (const k of KEY) {
    if (!ok(k.name)) continue;
    out.push({ id: k.id, name: k.name, label: k.label, help: k.help ?? top.find((n) => n.name === k.name)!.help, key: true });
  }
  for (const s of [...top].sort((a, b) => a.name.localeCompare(b.name))) {
    if (KEY.some((k) => k.name === s.name) || s.name === 'format-version' || !ok(s.name)) continue;
    out.push({ id: s.name, name: s.name, label: s.name, help: s.help, key: false });
  }
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return out;
  return out.filter((e) => {
    const hay = `${e.name} ${e.label} ${e.help}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

// ---------------------------------------------------------------------
// The text of a new component.

/** What a new component is placed against: the devices and their boards. */
export interface BuildContext {
  merged: Merged[];
  /** Per device name, its board resources (null: not read). */
  boards: Map<string, BoardResources | null>;
}

export interface DeviceRef {
  name: string;
  board: string | null;
}

export function devicesOf(merged: Merged[]): DeviceRef[] {
  return merged.filter((m) => m.name === 'device' && m.arg !== null).map((m) => ({ name: m.arg!, board: str(propOf(m.node, 'board')) }));
}

/** Socket values (`main:X`) used by the config, with who uses them. */
export function socketUses(merged: Merged[]): Map<string, string> {
  const m = new Map<string, string>();
  const put = (v: KdlValue | undefined, who: string) => {
    if (typeof v === 'string' && v.includes(':') && !m.has(v)) m.set(v, who);
  };
  for (const x of merged) {
    const who = x.arg !== null ? `${x.name} ${x.arg}` : x.name;
    for (const k of ['motor', 'output', 'sensor', 'from', 'scl', 'sda', 'sck', 'miso', 'mosi']) put(propOf(x.node, k), who);
    const e = childOf(x.node, 'endstop');
    if (e) put(e.args[0]?.value, `${who} endstop`);
  }
  return m;
}

/** Resource lists of a board, by the socket kind the schema names. */
export function resourcesOfKind(r: BoardResources, kind: string): Resource[] {
  switch (kind) {
    case 'stepper':
      return r.steppers;
    case 'heater':
      return r.heaters;
    case 'thermistor':
      return [...r.thermistors, ...r.rtds];
    case 'pwm-output':
      return r.pwm_outputs;
    case 'neopixel':
      return r.neopixels;
    case 'led':
      return r.leds;
    case 'eddy-probe':
      return r.eddy_probes;
    case 'accelerometer':
      return r.accelerometers;
    case 'i2c-bus':
    case 'spi-bus':
      return r.buses.filter((b) => b.kind === kind).map((b) => ({ name: b.name, kind: b.kind }));
    case 'input':
      return r.inputs;
    case 'output':
      return r.outputs;
    default:
      return [];
  }
}

/** The first free socket of a kind on the config's devices, preferring
 *  names that match `prefer` (in order). `main:X`, or null. */
export function freeSocket(ctx: BuildContext, kind: string, prefer: RegExp[] = [], taken: Set<string> = new Set()): string | null {
  const uses = socketUses(ctx.merged);
  const cands: string[] = [];
  for (const d of devicesOf(ctx.merged)) {
    const r = ctx.boards.get(d.name);
    if (!r) continue;
    for (const x of resourcesOfKind(r, kind)) cands.push(`${d.name}:${x.name}`);
  }
  const free = cands.filter((c) => !uses.has(c) && !taken.has(c));
  for (const p of prefer) {
    const hit = free.find((c) => p.test(c.slice(c.indexOf(':') + 1)));
    if (hit) return hit;
  }
  return free[0] ?? null;
}

/** A name not yet used by a node of `type`: `base`, `base-2`, ... */
export function uniqueName(merged: Merged[], type: string, base: string): string {
  const taken = new Set(merged.filter((m) => m.name === type).map((m) => m.arg));
  let c = base;
  for (let k = 2; taken.has(c); k++) c = `${base}-${k}`;
  return c;
}

const q = (s: string) => JSON.stringify(s);

/** A stepper for a role: its socket chosen by the role's letter. */
export function stepperText(ctx: BuildContext, name: string, role: string | null, taken: Set<string> = new Set()): string {
  return stepperNodes(ctx, name, role, taken).at(-1)!;
}

/** A stepper for a role, after the nodes it needs first: the `spi-bus`
 *  its driver talks on when the board's driver is on an SPI bus the
 *  config does not declare yet (a device opens a bus only when the config
 *  declares it). `taken` carries sockets and buses already handed out by
 *  the same change. */
export function stepperNodes(ctx: BuildContext, name: string, role: string | null, taken: Set<string> = new Set()): string[] {
  const R = role ? role.toUpperCase() : '';
  const prefer = role === 'e' ? [/^E0?$/, /^E/] : role ? [new RegExp(`^${R}$`), new RegExp(`^${R}`), new RegExp(R)] : [];
  // No free socket left (a toolhead board not added yet): no `motor=`,
  // the checklist then asks for one.
  const motor = freeSocket(ctx, 'stepper', prefer, taken);
  if (motor) taken.add(motor);
  const dev = motor ? motor.slice(0, motor.indexOf(':')) : '';
  const res = motor ? ctx.boards.get(dev)?.steppers.find((s) => s.name === motor.slice(dev.length + 1)) : undefined;
  const tmc = typeof res?.driver === 'string' && res.driver.startsWith('tmc');
  const rd = role === 'z' ? 8 : role === 'e' ? 33.5 : 40;
  const out: string[] = [];
  let bus: string | null = null;
  if (typeof res?.spi_bus === 'string' && res.spi_bus) {
    const from = `${dev}:${res.spi_bus}`;
    const declared = ctx.merged.find((m) => m.name === 'spi-bus' && str(propOf(m.node, 'from')) === from)?.arg;
    const handed = [...taken].find((t) => t.startsWith(`spi:${from}=`))?.slice(`spi:${from}=`.length);
    bus = declared ?? handed ?? null;
    if (!bus) {
      const used = new Set([...ctx.merged.filter((m) => m.name === 'spi-bus').map((m) => m.arg), ...[...taken].filter((t) => t.startsWith('spi:')).map((t) => t.slice(t.indexOf('=') + 1))]);
      bus = 'drivers';
      for (let k = 2; used.has(bus); k++) bus = `drivers-${k}`;
      taken.add(`spi:${from}=${bus}`);
      out.push(`spi-bus ${q(bus)} from=${q(from)}`);
    }
  }
  out.push(
    [
      `stepper ${q(name)}${motor ? ` motor=${q(motor)}` : ''} {`,
      `    rotation-distance ${rd} ${SETUP_CHECK} the millimetres per motor turn of your drive`,
      '    microsteps 16',
      ...(tmc ? [`    run-current 0.5 ${SETUP_CHECK} at most your motor's rated current (RMS)`] : []),
      ...(bus ? [`    driver bus=${q(bus)}`] : []),
      '}',
    ].join('\n'),
  );
  return out;
}

/** The comment the presets put on a value the page cannot know: the
 *  checklist asks for the values marked so to be checked
 *  ([`verifyMarks`]). A wording of Setup's own, used by no shipped
 *  config, so that [`clearVerify`] takes out only what Setup wrote, never
 *  a `// VERIFY` note of the user's or a shipped config's. */
export const SETUP_CHECK = '// SETUP CHECK:';

/** Setup's marks on `node` (a top-level node of this file, from the
 *  outline of `text`) and its children: a [`SETUP_CHECK`] comment right after
 *  a child's last token on the same line, with only spaces between. The
 *  outline's token positions say where a value ends, so a mark is never
 *  read inside a string or a block comment. `start`/`end` are string
 *  indices of the comment and the spaces before it; `line` the line,
 *  trimmed. */
export function verifyMarkSpans(text: string, node: OutlineNode): { start: number; end: number; line: string }[] {
  const o = new Offsets(text);
  const out: { start: number; end: number; line: string }[] = [];
  const walk = (n: OutlineNode) => {
    const last = Math.max(n.name_span.end, ...n.args.map((a) => a.span.end), ...n.props.map((p) => p.span.end));
    const at = o.index(last);
    let eol = at;
    while (eol < text.length && text[eol] !== '\n' && text[eol] !== '\r') eol++;
    const m = /^[ \t]*/.exec(text.slice(at, eol))!;
    if (text.startsWith(SETUP_CHECK, at + m[0].length)) {
      const ls = text.lastIndexOf('\n', at - 1) + 1;
      out.push({ start: at, end: eol, line: text.slice(ls, eol).trim() });
    }
    for (const c of n.children ?? []) walk(c);
  };
  for (const c of node.children ?? []) walk(c);
  return out;
}

/** The lines Setup marked [`SETUP_CHECK`] in `node` (see [`verifyMarkSpans`]),
 *  trimmed. */
export function verifyMarks(text: string, node: OutlineNode): string[] {
  return verifyMarkSpans(text, node).map((m) => m.line);
}

/** `text` with Setup's [`SETUP_CHECK`] comments in `node` taken out (the user
 *  checked the values); every value, and every other comment, kept. */
export function clearVerify(text: string, node: OutlineNode): string {
  let t = text;
  for (const m of verifyMarkSpans(text, node).reverse()) t = t.slice(0, m.start) + t.slice(m.end);
  return t;
}

/** An axis with limits, an endstop on a free input and homing. */
export function axisText(ctx: BuildContext, name: string): string {
  const A = name.toUpperCase();
  const input = freeSocket(ctx, 'input', [new RegExp(`^${A}-?STOP$`), new RegExp(`^${A}`)]);
  return [
    `axis ${q(name)} {`,
    '    position-min 0',
    `    position-max ${name === 'z' ? 200 : 220} ${SETUP_CHECK} the travel of your printer`,
    // A leadscrew Z: the kinematics' max-velocity would ask more steps
    // per second of it than a device emits.
    ...(name === 'z' ? ['    max-velocity 10', '    max-accel 100'] : []),
    ...(input ? [`    endstop ${q(input)} trigger="low" pull="up" ${SETUP_CHECK} your switch's wiring`] : []),
    '    homing {',
    `        direction "min" ${SETUP_CHECK} the end the endstop is at`,
    `        speed ${name === 'z' ? 10 : 50}`,
    '    }',
    '}',
  ].join('\n');
}

export function heaterText(ctx: BuildContext, kind: 'hotend' | 'bed', name?: string): string {
  const n = name ?? uniqueName(ctx.merged, 'heater', kind);
  const hot = kind === 'hotend';
  // No free output or sensor input: left out, the checklist asks for it.
  const output = freeSocket(ctx, 'heater', hot ? [/^HE?0$/, /^HE/, /^E/] : [/^H?B(ED)?$/, /BED/]);
  const sensor = freeSocket(ctx, 'thermistor', hot ? [/^T(H)?0$/, /^TH?E?0/, /^T0/] : [/^THB$/, /^TB$/, /B/]);
  return [
    `heater ${q(n)}${output ? ` output=${q(output)}` : ''}${sensor ? ` sensor=${q(sensor)}` : ''} {`,
    `    kind ${q(kind)}`,
    // Limits no higher than the shipped configs' first-run values.
    `    sensor-type "epcos-b57560g104f" ${SETUP_CHECK} your thermistor: a wrong type reads low when hot`,
    `    max-temp ${hot ? 275 : 120} ${SETUP_CHECK} what your ${hot ? 'hotend (a PTFE-lined one: lower)' : 'bed'} takes`,
    `    max-target ${hot ? 220 : 70} ${SETUP_CHECK} the hottest you print at, below max-temp`,
    '    control "bang-bang" { hysteresis 2; }',
    '}',
  ].join('\n');
}

/** A toolhead from the config's parts: its hotend heater (a heater of
 *  kind hotend, or named `hotend`), the fan named `part` if there is one,
 *  and the extruder's stepper (a stepper in no kinematics role whose name
 *  says extruder, else `extruder`). */
export function toolheadText(ctx: BuildContext, name?: string): string {
  const n = name ?? uniqueName(ctx.merged, 'toolhead', 't0');
  const heater = ctx.merged.find((m) => m.name === 'heater' && (str(valueOf(m.node, 'kind')) === 'hotend' || m.arg === 'hotend'))?.arg ?? 'hotend';
  const part = ctx.merged.find((m) => m.name === 'fan' && m.arg === 'part')?.arg;
  const kin = ctx.merged.find((m) => m.name === 'kinematics');
  const mapped = new Set((kin?.node.children ?? []).flatMap((c) => c.args.map((a) => a.value)));
  const stepper = ctx.merged.find((m) => m.name === 'stepper' && m.arg && !mapped.has(m.arg) && /extru|^e\d*$/.test(m.arg))?.arg ?? 'extruder';
  return [
    `toolhead ${q(n)} {`,
    `    heater ${q(heater)}`,
    ...(part ? [`    part-fan ${q(part)}`] : []),
    '    extruder {',
    `        stepper ${q(stepper)}`,
    '        min-extrude-temp 170',
    '    }',
    '}',
  ].join('\n');
}

/** The KDL of a new component from the catalogue: a preset for the key
 *  ones, placed on free sockets of the config's boards; else the schema's
 *  example with its name made unique and its sockets moved to the
 *  config's first device. */
export function newComponentText(schema: Schema | null, entry: CatalogueEntry, ctx: BuildContext): string {
  const s = schemaNodeFor(schema, [entry.name]);
  const devs = devicesOf(ctx.merged);
  const dev = devs[0]?.name ?? 'main';
  switch (entry.id) {
    case 'device': {
      const name = uniqueName(ctx.merged, 'device', devs.length ? 'toolhead' : 'main');
      return `device ${q(name)} board=${q(devs[0]?.board ?? 'btt-skr-mini-e3-v3.0')} {\n    link "usb" id=""\n}`;
    }
    case 'stepper':
      return stepperText(ctx, uniqueName(ctx.merged, 'stepper', 'stepper'), null);
    case 'axis': {
      const have = new Set(ctx.merged.filter((m) => m.name === 'axis').map((m) => m.arg));
      const next = ['x', 'y', 'z'].find((a) => !have.has(a)) ?? 'x';
      return axisText(ctx, next);
    }
    case 'heater:hotend':
      return heaterText(ctx, 'hotend');
    case 'heater:bed':
      return heaterText(ctx, 'bed');
    case 'toolhead':
      return toolheadText(ctx);
    case 'fan': {
      const hasPart = ctx.merged.some((m) => m.name === 'fan' && m.arg === 'part');
      const out = freeSocket(ctx, 'pwm-output') ?? `${dev}:FAN0`;
      return `fan ${q(uniqueName(ctx.merged, 'fan', hasPart ? 'fan' : 'part'))} output=${q(out)}`;
    }
    case 'temperature-sensor': {
      const th = freeSocket(ctx, 'thermistor') ?? `${dev}:TH0`;
      return `temperature-sensor ${q(uniqueName(ctx.merged, 'temperature-sensor', 'chamber'))} sensor=${q(th)} {\n    sensor-type "ntc-100k-3950"\n}`;
    }
  }
  let text = s?.example || entry.name;
  if (s?.repeat === 'keyed') {
    const siblings = ctx.merged.filter((m) => m.name === entry.name).map((m) => m.node);
    text = renameFirstArg(text, siblings, entry.name);
  }
  // Sockets of the example (`"main:FAN0"`) onto this config's device.
  if (devs.length) text = text.replace(/"main:([^"]*)"/g, `"${dev}:$1"`);
  return text;
}
