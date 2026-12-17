// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The board editor's MCU and pin guidance (pure, tested in
// boardpins.test.ts): who uses each pin in the draft, the pin picker's
// choices with those uses and what the chip tables say of each pin, how
// well a pin suits the field, the chip picker, and the first text of a
// blank board from the schema's required nodes. The picker advises; the
// daemon's validation stays the judge (a choice is never refused here).
import type { PickOption, Picker } from './pickers';
import { schemaNodeFor } from './tree';
import type { BoardSummary, ChipInfo, ChipPin, ChipPins, Field, OutlineNode, PinFunction, Schema, SchemaNode } from './types';

/** Who uses a pin: on-board users, and header pins wired to it. */
export interface PinUsers {
  users: string[];
  aliases: string[];
}

const str = (v: unknown): string | null => (typeof v === 'string' ? v : null);

const BUSES = new Set(['uart-bus', 'spi-bus', 'i2c-bus']);

/** What the board's conflict check calls the use of pin field `field` on
 *  the node `chain` ends with (`X.step`, ``link `usb` dp``, `HE0`), and
 *  whether it is a header pin (an alias, never a conflict). The names
 *  are the daemon's (`setup.validate`'s pin users), so the two agree. */
export function useLabel(chain: OutlineNode[], field: string): { label: string; alias: boolean } {
  const top = chain[0];
  const tn = top.name;
  const ta = str(top.args[0]?.value) ?? tn;
  const last = chain[chain.length - 1];
  if (tn === 'header')
    return {
      label: `${ta}.${String(last.args[0]?.value ?? '?')}`,
      alias: true,
    };
  if (tn === 'mcu') return { label: `mcu ${field}`, alias: false };
  if (tn === 'link') return { label: `link \`${ta}\` ${field}`, alias: false };
  if (BUSES.has(tn)) return { label: `${tn} \`${ta}\` ${field}`, alias: false };
  if (tn === 'stepper' && chain.length > 1) {
    if (last.name === 'comm-pin') return { label: `${ta}.comm`, alias: false };
    if (field === 'cs') return { label: `${ta} cs`, alias: false };
    return { label: `${ta}.${last.name}`, alias: false };
  }
  if (field === 'cs') return { label: `${ta} cs`, alias: false };
  return { label: ta, alias: false };
}

/** The pin values of one node, by the schema's `pin` fields. */
function pinsOf(n: OutlineNode, s: SchemaNode | null): { field: string; pin: string }[] {
  if (!s) return [];
  const out: { field: string; pin: string }[] = [];
  const isPin = (f: Field) => f.type.split('|').includes('pin');
  s.args.forEach((f, i) => {
    const v = str(n.args[i]?.value);
    if (isPin(f) && v) out.push({ field: f.name, pin: v });
  });
  for (const f of s.props) {
    const v = str(n.props.find((p) => p.key === f.name)?.value);
    if (isPin(f) && v) out.push({ field: f.name, pin: v });
  }
  return out;
}

/** Every pin the draft names, with its users and header aliases, from
 *  the outline (so it works while the draft does not load). `remove`
 *  and `based-on` are not uses. */
export function draftPinUses(nodes: OutlineNode[] | null, schema: Schema | null): Map<string, PinUsers> {
  const m = new Map<string, PinUsers>();
  const walk = (chain: OutlineNode[]) => {
    const names = chain.map((c) => c.name);
    const n = chain[chain.length - 1];
    for (const { field, pin } of pinsOf(n, schemaNodeFor(schema, names))) {
      const u = useLabel(chain, field);
      const e = m.get(pin) ?? { users: [], aliases: [] };
      (u.alias ? e.aliases : e.users).push(u.label);
      m.set(pin, e);
    }
    for (const c of n.children ?? []) walk([...chain, c]);
  };
  for (const n of nodes ?? []) {
    if (n.name === 'remove' || n.name === 'based-on') continue;
    walk([n]);
  }
  return m;
}

/** The pin uses the picker shows, and how far they are known. */
export interface PinUseView {
  uses: Map<string, PinUsers>;
  /** Null: the daemon's users of the current text (base boards
   *  included). Else what the list lacks, in words, for the picker. */
  partial: string | null;
}

/** Marks a user taken from an earlier check of the draft. */
export const LAST_CHECK = ' (last check)';

/** The pin uses the picker shows: the daemon's (base included) when its
 *  summary is of the current text. Otherwise the draft's own, from the
 *  outline; for a file `based-on` another board, plus the users of the
 *  last summary that loaded (`last`) that this file does not write,
 *  marked as from the last check, since the base's users are not in the
 *  outline. */
export function pinUses(
  draft: Map<string, PinUsers>,
  summary: BoardSummary | null | undefined,
  opts: { basedOn?: boolean; last?: BoardSummary | null } = {},
): PinUseView {
  if (summary) {
    const m = new Map<string, PinUsers>();
    for (const p of summary.pins) m.set(p.pin, { users: [...p.users], aliases: [...p.aliases] });
    return { uses: m, partial: null };
  }
  if (!opts.basedOn)
    return {
      uses: draft,
      partial: 'Pin users are this file’s own until the draft loads.',
    };
  if (!opts.last)
    return {
      uses: draft,
      partial:
        'Pin users are this file’s own until the draft loads: the base board’s users are not known yet, so a pin listed with no user may be used by the base.',
    };
  const own = new Set<string>();
  for (const u of draft.values()) for (const x of u.users) own.add(x);
  const m = new Map<string, PinUsers>();
  for (const [k, v] of draft) m.set(k, { users: [...v.users], aliases: [...v.aliases] });
  for (const p of opts.last.pins) {
    const e = m.get(p.pin) ?? { users: [], aliases: [] };
    for (const x of p.users) if (!own.has(x)) e.users.push(`${x}${LAST_CHECK}`);
    for (const a of p.aliases) if (!e.aliases.includes(a)) e.aliases.push(a);
    m.set(p.pin, e);
  }
  return {
    uses: m,
    partial: 'Pin users are this file’s own until the draft loads, plus the base board’s from the last check that loaded (marked “last check”).',
  };
}

/** Whether an outline is a board file `based-on` another. */
export function isBasedOn(nodes: OutlineNode[] | null): boolean {
  return (nodes ?? []).some((n) => n.name === 'based-on');
}

/** What a field needs of its pin, as far as the chip tables can say. */
export interface Need {
  /** The function names that suit (`TIM3_CH2`); empty with `kinds`. */
  names: string[];
  /** Function kinds that suit (`timer`, `timer-n`, `pwm-slice`). */
  kinds: string[];
  /** In words, for the picker's note. */
  what: string;
  /** What the firmware is to drive from it: a `pwm-output`'s hardware
   *  PWM or a `neopixel` line (`PinFunction.pwm_refused`,
   *  `led_refused`). */
  use: 'pwm' | 'led';
}

/** What the pin field `field` of the node `chain` ends with needs:
 *  a hardware PWM output its timer channel (`pwm=`), a neopixel line
 *  driven by a timer its output (`timer=`). Null: any pin (or nothing
 *  the tables could tell, said by `tableGap`). */
export function needOf(chain: OutlineNode[], field: string): Need | null {
  const n = chain[chain.length - 1];
  if (chain.length !== 1 || field !== 'pin') return null;
  const prop = (k: string) => str(n.props.find((p) => p.key === k)?.value);
  if (n.name === 'pwm-output') {
    const pwm = prop('pwm');
    if (!pwm) return null;
    if (/^PWM\d_[AB]$/.test(pwm))
      return {
        names: [pwm],
        kinds: [],
        what: `the PWM slice channel ${pwm}`,
        use: 'pwm',
      };
    return {
      names: [pwm],
      kinds: [],
      what: `the timer channel ${pwm} (\`pwm=\`)`,
      use: 'pwm',
    };
  }
  if (n.name === 'neopixel') {
    const t = prop('timer');
    if (!t) return null;
    return {
      names: [t],
      kinds: [],
      what: `the timer output ${t} (\`timer=\`)`,
      use: 'led',
    };
  }
  return null;
}

/** What the tables cannot say about a pin for this field, or null. */
export function tableGap(chain: OutlineNode[], field: string, chip: ChipPins | null): string | null {
  if (!chip) return null;
  const tn = chain[0].name;
  const say = (w: string) => (chip.unknown.some((u) => u.includes(w)) ? w : null);
  if (tn === 'thermistor' && field === 'pin' && say('ADC'))
    return 'Kiseki’s chip tables do not list ADC inputs: check that this pin is one in the chip’s datasheet.';
  if ((tn === 'link' || BUSES.has(tn)) && (say('UART') || say('USB')))
    return `Kiseki’s chip tables do not list which pins the ${tn === 'link' ? 'link’s' : 'bus’s'} peripheral can use: check the chip’s datasheet. The firmware build checks it.`;
  if (tn === 'pwm-output' && field === 'pin' && !chainProp(chain, 'pwm')) return 'Without `pwm=` the output is software PWM: any pin works.';
  return null;
}

const chainProp = (chain: OutlineNode[], k: string) => str(chain[chain.length - 1].props.find((p) => p.key === k)?.value);

/** Why the firmware does not drive function `f` for `use`, or null. */
export function refusal(f: PinFunction, use: 'pwm' | 'led' | null): string | null {
  if (use === 'pwm') return f.pwm_refused ?? null;
  if (use === 'led') return f.led_refused ?? null;
  // No use asked: a timer output the firmware drives for neither.
  return f.pwm_refused && f.led_refused ? f.pwm_refused : null;
}

/** The functions of a pin of the tables that `need` asks for. */
function matching(p: ChipPin | undefined, need: Need): PinFunction[] {
  return (p?.functions ?? []).filter((f) => need.names.includes(f.name) || need.kinds.includes(f.kind));
}

/** Whether a pin of the tables has what `need` asks for, and the
 *  firmware drives it for that use (a channel the firmware keeps for
 *  itself does not suit, though the chip has it). */
export function suits(p: ChipPin | undefined, need: Need): boolean {
  return matching(p, need).some((f) => !refusal(f, need.use));
}

/** The functions of a pin as the picker shows them; one the firmware does
 *  not drive (for the field's use) is marked. */
function fnText(p: ChipPin | undefined, need: Need | null): string | null {
  if (!p?.functions.length) return null;
  return p.functions.map((f) => (refusal(f, need?.use ?? null) ? `${f.name} (not driven by the firmware)` : f.name)).join(' ');
}

/** Natural order of pin names: PA2 before PA10, GPIO2 before GPIO10. */
export function pinOrder(a: string, b: string): number {
  const ka = /^(\D*)(\d+)$/.exec(a);
  const kb = /^(\D*)(\d+)$/.exec(b);
  if (ka && kb && ka[1] === kb[1]) return Number(ka[2]) - Number(kb[2]);
  return a < b ? -1 : a > b ? 1 : 0;
}

export interface PinPickInput {
  /** The node chain of the form and the pin field's name. */
  chain: OutlineNode[];
  field: string;
  /** The field's value now. */
  value: string;
  chip: ChipPins | null;
  uses: Map<string, PinUsers>;
  /** What the users lack ([`PinUseView.partial`]); null: complete. */
  partial?: string | null;
}

/** The pin picker of a field: the pins the chip tables know (all of an
 *  RP2040's, the tabled ones of an STM32) and the pins the board names,
 *  each with its users (the field's own use left out) and functions;
 *  pins that suit the field's need first. Every pin stays pickable, and
 *  the input beside it takes any name. */
export function pinPicker(i: PinPickInput): Picker {
  const self = useLabel(i.chain, i.field).label;
  const need = needOf(i.chain, i.field);
  const table = new Map((i.chip?.pins ?? []).map((p) => [p.name, p]));
  const names = new Set<string>([...table.keys(), ...i.uses.keys()]);
  if (i.value) names.add(i.value);
  const options: (PickOption & { order: number })[] = [];
  for (const name of [...names].sort(pinOrder)) {
    const u = i.uses.get(name);
    const others = (u?.users ?? []).filter((x) => !(x === self && name === i.value));
    const tp = table.get(name);
    const detail = [fnText(tp, need), u?.aliases.length ? u.aliases.join(' ') : null].filter(Boolean).join(' · ') || null;
    let group: string;
    let fit: PickOption['fit'] = null;
    if (need && suits(tp, need)) {
      group = `Has ${need.what}`;
      fit = 'yes';
    } else if (others.length) group = 'Used on this board';
    else if (i.partial)
      // Users not fully known: never call a pin free.
      group = tp && !u ? 'Pins the chip tables know' : 'Pins this board names';
    else if (tp && !u) group = i.chip?.pins_exact ? 'Free pins of the chip' : 'Free pins the chip tables know';
    else group = 'Free pins this board names';
    if (need && fit !== 'yes' && (i.chip?.pins_exact || table.size)) fit = 'no';
    const order = fit === 'yes' ? 0 : group.startsWith('Used') ? 2 : 1;
    options.push({
      value: name,
      label: name,
      group,
      used: others.length ? others.join(', ') : null,
      detail,
      fit,
      order,
    });
  }
  options.sort((a, b) => a.order - b.order);
  const notes: string[] = [];
  if (!i.chip) notes.push('No chip facts (no `mcu` chip yet, or the daemon did not answer): type the pin.');
  else if (!i.chip.known) notes.push(`Kiseki builds no firmware for ${i.chip.chip}: type the pin.`);
  else if (!i.chip.pins_exact)
    notes.push(`Which pins the ${i.chip.chip} package has is not in Kiseki’s tables: any ${i.chip.notation.split(':')[0]} name can be typed.`);
  if (need) {
    const kept = [...table.values()]
      .flatMap((p) => matching(p, need))
      .map((f) => refusal(f, need.use))
      .find((r): r is string => !!r);
    if (kept)
      notes.push(`The firmware does not drive ${need.names.join(', ')} for this: ${kept}. The build refuses it; choose another channel or leave it out.`);
    else if (!options.some((o) => o.fit === 'yes')) notes.push(`The chip tables list no pin with ${need.what}.`);
  }
  if (i.partial) notes.push(i.partial);
  const gap = tableGap(i.chain, i.field, i.chip);
  if (gap) notes.push(gap);
  return {
    kind: 'pin',
    multi: false,
    options: options.map(({ order: _o, ...o }) => o),
    note: notes.join(' ') || null,
    fold: ['Used on this board'],
  };
}

/** Advice on a chip change: what the check does not catch. */
export const CHIP_CHANGE =
  'Changing the chip keeps the board’s pins and `flash-kib`: Kiseki does not check them against the chip’s package or flash size, so check them in its datasheet.';

/** The chip picker of an `mcu`'s chip argument. */
export function chipPicker(chips: ChipInfo[]): Picker {
  return {
    kind: 'ref',
    multi: false,
    options: chips.map((c) => ({
      value: c.chip,
      label: c.chip,
      group: 'Chips Kiseki builds firmware for',
      used: null,
      detail: `${c.family} · ${c.rust_target}`,
    })),
    note: chips.length ? CHIP_CHANGE : `The daemon did not list its chips: type the chip name. ${CHIP_CHANGE}`,
  };
}

/** The chip an outline's `mcu` names, or null. */
export function chipOf(nodes: OutlineNode[] | null): string | null {
  const m = (nodes ?? []).find((n) => n.name === 'mcu');
  return str(m?.args[0]?.value) || null;
}

/** Facts about a chip for the read-only panel of the `mcu` node:
 *  label and text lines. */
export function chipFacts(chip: string, info: ChipInfo | null, pins: ChipPins | null, sum: BoardSummary | null | undefined): { label: string; text: string }[] {
  const out: { label: string; text: string }[] = [];
  if (!info) {
    out.push({
      label: 'Firmware',
      text: `Kiseki builds no firmware for ${chip || 'this chip'}. The chips it builds for are in the list above.`,
    });
  } else {
    out.push({
      label: 'Build target',
      text: `${info.rust_target}, crate ${info.crate_name}, feature ${info.build_feature}`,
    });
    out.push({
      label: 'Profile',
      text: sum?.profile ? `${sum.profile} (${info.profile})` : info.profile,
    });
    out.push({
      label: 'USB-to-CAN bridge',
      text: info.can_bridge ?? 'possible',
    });
    if (info.usb_and_can) out.push({ label: 'USB and CAN', text: info.usb_and_can });
  }
  if (sum) {
    out.push({ label: 'Flash', text: `${sum.flash_kib} KiB` });
    out.push({
      label: 'Bootloader',
      text: sum.bootloader === 'none' ? 'none: the image starts at the flash start' : `${sum.bootloader}, the image at offset 0x${sum.app_offset.toString(16)}`,
    });
    out.push({
      label: 'Links',
      text: sum.links.map((l) => `${l.name} (${l.kind})`).join(', ') || 'none',
    });
  }
  out.push({ label: 'RAM', text: 'not in Kiseki’s tables' });
  out.push({
    label: 'Not checked',
    text: 'the board’s pin names and `flash-kib` against this chip’s package and flash size (advice: check them in its datasheet, above all after changing the chip)',
  });
  if (pins) {
    out.push({ label: 'Pin names', text: pins.notation });
    if (pins.pins.length)
      out.push({
        label: 'Pin tables',
        text: `${pins.pins.length} pins listed in Kiseki’s timer tables${pins.known ? '' : ', from the tables of the chip’s die, not of this package'}${pins.sources.length ? ` (${pins.sources.join('; ')})` : ''}`,
      });
    const ft = pins.firmware_timers ?? [];
    if (ft.length)
      out.push({
        label: 'Firmware timers',
        text: `${ft.map((t) => `TIM${t.timer}${t.when ? ` with ${t.when}` : ''}: ${t.what}`).join('; ')}. Their channels are not offered for \`pwm=\` or \`timer=\` (the build refuses them).`,
      });
    if (pins.unknown.length)
      out.push({
        label: 'Not known',
        text: `${pins.unknown.join(', ')}: the pin fields take free text for these`,
      });
  }
  return out;
}

const q = JSON.stringify;

const isRp2040 = (chip: string) => chip.toUpperCase() === 'RP2040';

/** Starting values of required fields the schema gives none for; null:
 *  none, the node is left out for the check to ask. The bootloader is a
 *  fact of the board as it ships (Katapult at an offset, a vendor
 *  bootloader, or none), which the page cannot know: left out, except on
 *  an RP2040, whose bootloader is in its ROM and whose image always starts
 *  at the flash start. */
const START: Record<string, (id: string, chip: string) => string | null> = {
  'board/name': (id) => q(id),
  'mcu/chip': (_id, chip) => q(chip),
  'mcu/bootloader/kind': (_id, chip) => (isRp2040(chip) ? q('none') : null),
};

/** A comment written above a required node's text. */
const NOTE: Record<string, (chip: string) => string | null> = {
  'mcu/bootloader': (chip) => (isRp2040(chip) ? "the RP2040's bootloader is in its ROM (BOOTSEL): the image starts at the flash start" : null),
};

/** The text of one required node: its required arguments, properties and
 *  value children, and its required child nodes, with the values of
 *  `START` or a field's default. What has neither (a number, a string
 *  only the user knows: the vendor, the flash size, the bootloader) is
 *  left out, so the first check names it; a node whose required argument
 *  is left out is left out whole. */
function requiredNode(schema: Schema, s: SchemaNode, path: string, indent: string, id: string, chip: string): string[] {
  const val = (f: Field, key: string): string | null => {
    const st = START[`${path}/${key}`];
    if (st) return st(id, chip);
    if (f.required && (f.type === 'string' || f.type === 'name')) return null;
    if (f.default !== undefined && f.default !== null)
      return typeof f.default === 'string' ? q(f.default) : f.default === true ? '#true' : f.default === false ? '#false' : String(f.default);
    if (f.type === 'string' || f.type === 'name') return q('');
    return null;
  };
  let head = s.name;
  for (const a of s.args) {
    if (!a.required) continue;
    const v = val(a, a.name);
    if (v === null) return [];
    head += ` ${v}`;
  }
  for (const p of s.props) {
    if (!p.required) continue;
    const v = val(p, p.name);
    if (v !== null) head += ` ${p.name}=${v}`;
  }
  const body: string[] = [];
  for (const f of s.values) {
    if (!f.required) continue;
    const v = val(f, f.name);
    if (v !== null) body.push(`${indent}    ${f.name} ${v}`);
  }
  for (const c of s.children) {
    const cs = schema.nodes.find((n) => n.parent === path && n.name === c);
    if (cs?.required && !s.values.some((v) => v.name === c)) body.push(...requiredNode(schema, cs, `${path}/${c}`, `${indent}    `, id, chip));
  }
  const note = NOTE[path]?.(chip);
  return [...(note ? [`${indent}// ${note}`] : []), ...(body.length ? [`${indent}${head} {`, ...body, `${indent}}`] : [`${indent}${head}`])];
}

/** A blank board: `format-version 1` and every top-level node the board
 *  schema marks required, with what it requires. Values Kiseki cannot
 *  know (the vendor, the revision, the flash size, the bootloader but an
 *  RP2040's) are left for the first check to name. */
export function blankBoardText(schema: Schema, id: string, chip: string): string {
  const lines = [`// A new board: ${id}. The check lists what it still needs.`, 'format-version 1', ''];
  for (const s of schema.nodes) {
    if (s.parent !== '' || !s.required || s.name === 'format-version') continue;
    lines.push(...requiredNode(schema, s, s.name, '', id, chip), '');
  }
  return lines.join('\n');
}
