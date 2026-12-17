// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Pickers for the form's fields (pure, tested in pickers.test.ts): a
// socket or pin field picks from the boards of the config's devices
// (`setup.board_resources`), grouped by kind, with the ones used elsewhere
// in the config marked; a reference to another node picks from the names
// in the config; a board reference from the board files. The fixed facts
// of a picked socket (driver, sense resistor, pins) come from the board.
import { devicesOf, resourcesOfKind, socketUses, type Merged } from './builder';
import type { BoardResources, Field, Resource } from './types';

export interface PickOption {
  value: string;
  label: string;
  /** The heading it is listed under (`main: steppers`). */
  group: string;
  /** Who uses it already, or null. */
  used: string | null;
  /** A short fact (`XM`, `PC0`). */
  detail: string | null;
  /** How it suits the field, as far as the tables say (pins): `yes`,
   *  `no`, or null (nothing known). Never refuses a choice. */
  fit?: 'yes' | 'no' | null;
}

export interface Picker {
  /** `socket`/`pin`: tiles; `ref`, `board`: a list. */
  kind: 'socket' | 'ref' | 'board' | 'pin';
  /** Several values (`x "a" "b"`). */
  multi: boolean;
  options: PickOption[];
  /** Why the list is empty or short. */
  note: string | null;
  /** Groups shown folded unless they hold the current value. */
  fold?: string[];
}

export interface PickContext {
  merged: Merged[];
  /** Per device name, its board's resources (null: not read, or none). */
  boards: Map<string, BoardResources | null>;
  /** The board files there are (`btt-skr-mini-e3-v3.0` -> its title). */
  boardFiles: { id: string; title: string | null }[];
  /** The node the form is of (`stepper stepper-x`): its own uses are not
   *  "used elsewhere". */
  self: string | null;
}

const KIND_WORDS: Record<string, string> = {
  stepper: 'stepper sockets',
  heater: 'heater outputs',
  thermistor: 'thermistors',
  'pwm-output': 'PWM outputs',
  neopixel: 'neopixel pins',
  led: 'LED outputs',
  'eddy-probe': 'eddy probes',
  accelerometer: 'accelerometers',
  'i2c-bus': 'I2C buses',
  'spi-bus': 'SPI buses',
  input: 'inputs',
  output: 'outputs',
  header: 'header pins',
};

function detailOf(r: Resource): string | null {
  const bits = [r.connector, r.pin].filter((x): x is string => typeof x === 'string' && !!x);
  return bits.length ? bits.join(' · ') : null;
}

/** The options of a socket of `kinds` on every device. */
function socketOptions(ctx: PickContext, kinds: string[], withHeaders: boolean): { options: PickOption[]; note: string | null } {
  const uses = socketUses(ctx.merged);
  const options: PickOption[] = [];
  const devs = devicesOf(ctx.merged);
  let unread = 0;
  const other = (u: string | null) => (u && u !== ctx.self && u !== `${ctx.self} endstop` ? u : null);
  for (const d of devs) {
    const r = ctx.boards.get(d.name);
    if (!r) {
      unread++;
      continue;
    }
    for (const k of kinds) {
      for (const x of resourcesOfKind(r, k)) {
        const value = `${d.name}:${x.name}`;
        const u = uses.get(value) ?? null;
        options.push({ value, label: x.name, group: `${d.name}: ${KIND_WORDS[k] ?? k}`, used: other(u), detail: detailOf(x) });
      }
    }
    if (withHeaders) {
      for (const h of r.headers) {
        for (const p of h.pins) {
          if (p.kind !== 'signal' || !p.pin) continue;
          const value = `${d.name}:${h.name}.${p.number}`;
          const u = uses.get(value) ?? null;
          options.push({ value, label: `${h.name}.${p.number}`, group: `${d.name}: header ${h.name}`, used: other(u), detail: [p.label, p.pin].filter(Boolean).join(' · ') || null });
        }
      }
    }
  }
  let note: string | null = null;
  if (!devs.length) note = 'No device yet: add a device with its board first.';
  else if (unread === devs.length) note = 'The boards of the devices could not be read: type the socket as `device:NAME`.';
  else if (!options.length) note = `The boards have no ${kinds.map((k) => KIND_WORDS[k] ?? k).join(' or ')}.`;
  return { options, note };
}

/** Node types a `ref` field of `kind` names. */
const REF_NODE: Record<string, string> = {
  stepper: 'stepper',
  heater: 'heater',
  fan: 'fan',
  'temperature-sensor': 'temperature-sensor',
  'eddy-probe': 'eddy-probe',
  'i2c-bus': 'i2c-bus',
  'spi-bus': 'spi-bus',
  accelerometer: 'accelerometer',
};

/** The picker of a field in the form of a node whose chain is `chain`
 *  (`["axis", "endstop"]`), or null (a plain input). */
export function pickerFor(field: Field, chain: string[], ctx: PickContext): Picker | null {
  const multi = (field.count ?? 1) > 1 || !!field.many;
  const types = field.type.split('|');
  if (types.includes('socket') && field.kind) {
    // An I2C/SPI bus's pins are header pins (or raw MCU pins).
    if (field.kind === 'pin') {
      const { options, note } = socketOptions(ctx, [], true);
      return { kind: 'socket', multi, options, note };
    }
    const { options, note } = socketOptions(ctx, [field.kind], false);
    return { kind: 'socket', multi, options, note };
  }
  // An endstop input: a board input or a header pin.
  if (types.includes('pin') && chain[chain.length - 1] === 'endstop') {
    const { options, note } = socketOptions(ctx, ['input'], true);
    return { kind: 'socket', multi, options, note };
  }
  if (types.includes('ref') && field.kind === 'board') {
    return { kind: 'board', multi, options: ctx.boardFiles.map((b) => ({ value: b.id, label: b.id, group: 'Boards', used: null, detail: b.title })), note: ctx.boardFiles.length ? null : 'No board files found.' };
  }
  if (types.includes('ref') && field.kind && REF_NODE[field.kind]) {
    const t = REF_NODE[field.kind];
    const names = ctx.merged.filter((m) => m.name === t && m.arg !== null).map((m) => m.arg!);
    return {
      kind: 'ref',
      multi,
      options: names.map((n) => ({ value: n, label: n, group: `${t} names`, used: null, detail: null })),
      note: names.length ? null : `No ${t} in the config yet.`,
    };
  }
  return null;
}

/** The options under their headings, in order. */
export function grouped(options: PickOption[]): { group: string; options: PickOption[] }[] {
  const out: { group: string; options: PickOption[] }[] = [];
  for (const o of options) {
    const g = out.find((x) => x.group === o.group);
    if (g) g.options.push(o);
    else out.push({ group: o.group, options: [o] });
  }
  return out;
}

/** Several string values as one raw field (`"a" "b"`), and back. */
export function joinValues(vs: string[]): string {
  return vs.map((v) => JSON.stringify(v)).join(' ');
}

export function splitValues(raw: string): string[] {
  const out: string[] = [];
  const re = /"((?:[^"\\]|\\.)*)"|(\S+)/g;
  for (let m = re.exec(raw); m; m = re.exec(raw)) out.push(m[1] !== undefined ? (JSON.parse(`"${m[1]}"`) as string) : m[2]);
  return out;
}

/** The fixed facts the board states about a socket value (`main:X`),
 *  one line each; empty when unknown. */
export function socketFacts(ctx: Pick<PickContext, 'merged' | 'boards'>, value: string): { title: string; lines: string[] } | null {
  const i = value.indexOf(':');
  if (i < 0) return null;
  const dev = value.slice(0, i);
  const name = value.slice(i + 1);
  const r = ctx.boards.get(dev);
  if (!r) return null;
  const st = r.steppers.find((s) => s.name === name);
  if (st) {
    const lines: string[] = [];
    const conn = [st.connector, ...((st.also_connectors as string[] | undefined) ?? [])].filter(Boolean).join(' + ');
    if (conn) lines.push(`Connector ${conn}`);
    const drv = typeof st.driver === 'string' ? st.driver : null;
    if (drv) {
      const bus = (st.uart_bus as string | null) ?? (st.spi_bus as string | null);
      lines.push(`Driver ${drv}${bus ? ` on ${bus}` : ''}${typeof st.address === 'number' ? `, address ${st.address}` : ''}`);
    } else lines.push('Driver: as the board file says (socket or plain)');
    if (typeof st.sense_ohm === 'number') lines.push(`Sense resistor ${st.sense_ohm} ohm`);
    if (st.diag) lines.push(`DIAG ${String(st.diag)}${st.diag_jumper ? ` (jumper ${String(st.diag_jumper)})` : ''}`);
    return { title: `Stepper socket ${name} on ${r.id}`, lines };
  }
  for (const [kind, list] of [
    ['heater output', r.heaters],
    ['thermistor', r.thermistors],
    ['RTD', r.rtds],
    ['PWM output', r.pwm_outputs],
    ['input', r.inputs],
    ['output', r.outputs],
    ['neopixel pin', r.neopixels],
    ['LED', r.leds],
    ['eddy probe', r.eddy_probes],
    ['accelerometer', r.accelerometers],
  ] as const) {
    const x = list.find((y) => y.name === name);
    if (!x) continue;
    const lines: string[] = [];
    if (x.connector) lines.push(`Connector ${x.connector}`);
    if (x.pin) lines.push(`MCU pin ${x.pin}`);
    if (typeof x.pullup_ohm === 'number') lines.push(`Pull-up ${x.pullup_ohm} ohm`);
    if (typeof x.external_pull === 'string') lines.push(`External pull ${x.external_pull}`);
    if (typeof x.pull === 'string' && x.pull !== 'none') lines.push(`MCU pull ${x.pull}`);
    return { title: `${kind[0].toUpperCase()}${kind.slice(1)} ${name} on ${r.id}`, lines };
  }
  const m = /^([^.]+)\.(\d+)$/.exec(name);
  const h = m ? r.headers.find((x) => x.name === m[1]) : null;
  const p = h?.pins.find((x) => x.number === Number(m![2]));
  if (h && p) return { title: `Header ${h.name} pin ${p.number} on ${r.id}`, lines: [p.label ? `Label ${p.label}` : '', p.pin ? `MCU pin ${p.pin}` : ''].filter(Boolean) };
  return null;
}
