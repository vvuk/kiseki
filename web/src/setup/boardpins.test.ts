// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { parseKdl } from './mock/kdl';
import boardSchema from './mock/fixtures/schema-board.json';
import chipFacts from './mock/fixtures/chips.json';
import {
  blankBoardText,
  chipFacts as factsOf,
  chipOf,
  chipPicker,
  CHIP_CHANGE,
  draftPinUses,
  isBasedOn,
  LAST_CHECK,
  needOf,
  pinOrder,
  pinPicker,
  pinUses,
  tableGap,
  useLabel,
} from './boardpins';
import { blankBoard } from './start';
import type { BoardSummary, ChipInfo, ChipPins, OutlineNode, Schema } from './types';

const schema = boardSchema as Schema;
const chips = chipFacts.chips as ChipInfo[];
const pinsOf = (chip: string) => (chipFacts.pins as ChipPins[]).find((p) => p.chip === chip)!;

function outline(t: string): OutlineNode[] {
  const r = parseKdl(t);
  if ('error' in r) throw r.error;
  return r.nodes;
}

const BOARD = `format-version 1
board { name "b"; vendor "v"; revision "1"; }
mcu "STM32G0B1RE" { flash-kib 512; bootloader "none"; swd swdio="PA13" swclk="PA14"; }
link "usb" { usb dp="PA12" dm="PA11"; }
uart-bus "X-BUS" peripheral="USART2" tx="PA2" rx="PA3"
stepper "X" connector="XM" {
    step "PB13"
    dir "PB12"
    enable "PB14"
    driver "tmc2209" { uart-bus "X-BUS" address=0; diag "PC0"; }
}
pwm-output "FAN0" pin="PC6" active-low=#false pwm="TIM3_CH1" pwm-hz=25000
pwm-output "FAN1" pin="PC7" active-low=#false
thermistor "TH0" pin="PA0" pullup-ohm=4700
input "X-STOP" pin="PC0" external-pull="up"
neopixel "RGB" pin="PA8" timer="TIM1_CH1"
header "PROBE" { pin 1 "PC14" label="PROBE"; pin 2 gnd=#true; }
`;

describe('pin uses from the draft', () => {
  const nodes = outline(BOARD);
  const m = draftPinUses(nodes, schema);

  it('names each use as the daemon does', () => {
    expect(m.get('PA13')?.users).toEqual(['mcu swdio']);
    expect(m.get('PA12')?.users).toEqual(['link `usb` dp']);
    expect(m.get('PA2')?.users).toEqual(['uart-bus `X-BUS` tx']);
    expect(m.get('PB13')?.users).toEqual(['X.step']);
    expect(m.get('PC0')?.users).toEqual(['X.diag', 'X-STOP']);
    expect(m.get('PC6')?.users).toEqual(['FAN0']);
    expect(m.get('PC14')).toEqual({ users: [], aliases: ['PROBE.1'] });
  });

  it('skips remove and based-on', () => {
    const d = draftPinUses(outline('based-on "x"\nremove input "Z-STOP"\ninput "P" pin="PC1" external-pull="up"\n'), schema);
    expect([...d.keys()]).toEqual(['PC1']);
  });

  it('takes the daemon summary when there is one', () => {
    const sum = {
      pins: [{ pin: 'PB0', users: ['A'], aliases: [] }],
    } as unknown as BoardSummary;
    expect([...pinUses(m, sum).uses.keys()]).toEqual(['PB0']);
    expect(pinUses(m, sum).partial).toBeNull();
    const own = pinUses(m, null);
    expect(own.uses).toBe(m);
    expect(own.partial).toContain('this file’s own');
  });

  // Minor 3 of the S4 review: a based-on file's base users while the
  // draft does not load.
  it("a based-on draft that does not load says its base users are unknown, or keeps the last check's", () => {
    const n = outline('based-on "base"\ninput "P" pin="PC1" external-pull="up"\n');
    expect(isBasedOn(n)).toBe(true);
    expect(isBasedOn(outline(BOARD))).toBe(false);
    const d = draftPinUses(n, schema);
    const none = pinUses(d, null, { basedOn: true, last: null });
    expect(none.uses).toBe(d);
    expect(none.partial).toContain('base board’s users are not known');
    const last = {
      pins: [
        { pin: 'PC1', users: ['P'], aliases: [] },
        { pin: 'PB13', users: ['X.step'], aliases: ['EXP1.3'] },
      ],
    } as unknown as BoardSummary;
    const v = pinUses(d, null, { basedOn: true, last });
    // This file's own use is not doubled; the base's is kept, marked.
    expect(v.uses.get('PC1')?.users).toEqual(['P']);
    expect(v.uses.get('PB13')).toEqual({ users: [`X.step${LAST_CHECK}`], aliases: ['EXP1.3'] });
    expect(v.partial).toContain('last check');
    // The picker never calls a pin free while users are partial.
    const g0 = pinsOf('STM32G0B1RE');
    const p = pinPicker({ chain: [n[1]], field: 'pin', value: 'PC1', chip: g0, uses: none.uses, partial: none.partial });
    expect(p.options.some((o) => o.group.startsWith('Free'))).toBe(false);
    expect(p.options.find((o) => o.value === 'PA8')?.group).toBe('Pins the chip tables know');
    expect(p.note).toContain('not known');
    const q = pinPicker({ chain: [n[1]], field: 'pin', value: 'PC1', chip: g0, uses: v.uses, partial: v.partial });
    expect(q.options.find((o) => o.value === 'PB13')).toMatchObject({ group: 'Used on this board', used: `X.step${LAST_CHECK}` });
  });

  it('labels uses', () => {
    const [, , , , , st] = nodes;
    expect(useLabel([st, st.children![3], st.children![3].children![1]], 'pin')).toEqual({ label: 'X.diag', alias: false });
  });
});

describe('pin picker', () => {
  const nodes = outline(BOARD);
  const uses = draftPinUses(nodes, schema);
  const g0 = pinsOf('STM32G0B1RE');
  const chain = (i: number) => [nodes[i]];

  it('puts the pins with the needed timer channel first and keeps the rest', () => {
    const p = pinPicker({
      chain: chain(6),
      field: 'pin',
      value: 'PC6',
      chip: g0,
      uses,
    });
    expect(p.options[0]).toMatchObject({
      value: 'PC6',
      fit: 'yes',
      used: null,
    });
    expect(p.options[0].group).toContain('TIM3_CH1');
    // Every other pin is still offered, marked as not listed for it.
    const pa0 = p.options.find((o) => o.value === 'PA0')!;
    expect(pa0.fit).toBe('no');
    expect(pa0.used).toBe('TH0');
    expect(p.options.some((o) => o.value === 'PB8' && o.detail === 'TIM16_CH1 (not driven by the firmware) TIM4_CH3 (not driven by the firmware)')).toBe(true);
    expect(p.note).toContain('package');
  });

  it('shows who uses a pin, the field’s own use left out', () => {
    const p = pinPicker({
      chain: chain(9),
      field: 'pin',
      value: 'PC0',
      chip: g0,
      uses,
    });
    const pc0 = p.options.find((o) => o.value === 'PC0')!;
    expect(pc0.used).toBe('X.diag');
    const pc14 = p.options.find((o) => o.value === 'PC14')!;
    expect(pc14.used).toBeNull();
    expect(pc14.detail).toBe('PROBE.1');
    expect(pc14.group).toBe('Free pins this board names');
    const pb13 = p.options.find((o) => o.value === 'PB13')!;
    expect(pb13.group).toBe('Used on this board');
    expect(p.fold).toEqual(['Used on this board']);
    // No need: nothing is marked as unsuitable.
    expect(p.options.every((o) => o.fit !== 'no')).toBe(true);
  });

  it('a software PWM output and a thermistor say what the tables cannot', () => {
    expect(needOf(chain(7), 'pin')).toBeNull();
    expect(tableGap(chain(7), 'pin', g0)).toContain('software PWM');
    expect(tableGap(chain(8), 'pin', g0)).toContain('ADC');
    expect(tableGap(chain(3), 'dp', g0)).toContain('datasheet');
  });

  it('a neopixel with a timer needs that output', () => {
    expect(needOf(chain(10), 'pin')?.names).toEqual(['TIM1_CH1']);
    const p = pinPicker({
      chain: chain(10),
      field: 'pin',
      value: 'PA8',
      chip: g0,
      uses,
    });
    expect(p.options[0]).toMatchObject({ value: 'PA8', fit: 'yes' });
  });

  // Should-fix 1 of the S4 review: a channel the firmware keeps for
  // itself is never offered as fitting.
  it('never offers a timer channel the firmware does not drive as fitting', () => {
    const n = outline(
      'pwm-output "F" pin="PA0" active-low=#false pwm="TIM2_CH1"\nneopixel "N" pin="PB8" timer="TIM16_CH1"\nneopixel "M" pin="PB9" timer="TIM17_CH1"\n',
    );
    const pwm = pinPicker({ chain: [n[0]], field: 'pin', value: 'PA0', chip: g0, uses: new Map() });
    expect(pwm.options.some((o) => o.fit === 'yes')).toBe(false);
    expect(pwm.options.find((o) => o.value === 'PA0')).toMatchObject({ fit: 'no', detail: 'TIM2_CH1 (not driven by the firmware)' });
    expect(pwm.options.find((o) => o.value === 'PA0')?.group).not.toContain('Has');
    expect(pwm.note).toContain('does not drive TIM2_CH1');
    expect(pwm.note).toContain('device tick');
    const led = pinPicker({ chain: [n[1]], field: 'pin', value: 'PB8', chip: g0, uses: new Map() });
    expect(led.options.some((o) => o.fit === 'yes')).toBe(false);
    expect(led.note).toContain('entropy');
    // TIM17 drives the LED line: it fits.
    const ok = pinPicker({ chain: [n[2]], field: 'pin', value: 'PB9', chip: g0, uses: new Map() });
    expect(ok.options[0]).toMatchObject({ value: 'PB9', fit: 'yes' });
    // Every channel the fixture marks is one of the firmware's timers.
    const kept = new Set((g0.firmware_timers ?? []).map((t) => `TIM${t.timer}_`));
    for (const p of g0.pins)
      for (const f of p.functions) if (f.kind === 'timer' && [...kept].some((k) => f.name.startsWith(k))) expect(f.pwm_refused).toBeTruthy();
  });

  it('lists every RP2040 pin with its PWM slice', () => {
    const rp = pinsOf('RP2040');
    const n = outline('pwm-output "F" pin="GPIO3" active-low=#false pwm="PWM1_B"\n');
    const p = pinPicker({
      chain: [n[0]],
      field: 'pin',
      value: 'GPIO3',
      chip: rp,
      uses: new Map(),
    });
    expect(p.options.length).toBe(32);
    expect(p.options[0]).toMatchObject({ value: 'GPIO3', fit: 'yes' });
    expect(p.options.find((o) => o.value === 'GPIO2')?.fit).toBe('no');
    expect(p.note).toBeNull();
  });

  it('with no chip facts the field is free text', () => {
    const p = pinPicker({
      chain: chain(9),
      field: 'pin',
      value: 'PC0',
      chip: null,
      uses,
    });
    expect(p.note).toContain('type the pin');
    const unknown: ChipPins = {
      chip: 'NRF52',
      known: false,
      info: null,
      pins_exact: false,
      notation: 'unknown',
      pins: [],
      sources: [],
      unknown: ['every pin fact'],
    };
    expect(
      pinPicker({
        chain: chain(9),
        field: 'pin',
        value: 'P0.1',
        chip: unknown,
        uses: new Map(),
      }).options.map((o) => o.value),
    ).toEqual(['P0.1']);
  });

  it('orders pin names naturally', () => {
    expect(['PA10', 'PA2', 'GPIO10', 'GPIO9', 'PB1'].sort(pinOrder)).toEqual(['GPIO9', 'GPIO10', 'PA2', 'PA10', 'PB1']);
  });
});

describe('chip', () => {
  it('picker lists the build table', () => {
    const p = chipPicker(chips);
    expect(p.options.map((o) => o.value)).toContain('STM32H723ZE');
    expect(p.options.find((o) => o.value === 'RP2040')?.detail).toBe('rp2040 · thumbv6m-none-eabi');
    expect(chipPicker([]).note).toContain('type the chip');
    // Minor 4: a chip change is said not to be checked against the package.
    expect(p.note).toBe(CHIP_CHANGE);
    expect(CHIP_CHANGE).toContain('flash-kib');
  });

  it('is read from the outline', () => {
    expect(chipOf(outline(BOARD))).toBe('STM32G0B1RE');
    expect(chipOf(outline('board { name "x"; }'))).toBeNull();
  });

  it('facts say what is and is not known', () => {
    const f = factsOf(
      'STM32F103CB',
      chips.find((c) => c.chip === 'STM32F103CB')!,
      pinsOf('STM32F103CB'),
      null,
    );
    const get = (l: string) => f.find((x) => x.label === l)?.text ?? '';
    expect(get('Build target')).toBe('thumbv7m-none-eabi, crate kiseki-fw-stm32, feature stm32f103cb');
    expect(get('USB and CAN')).toContain('never both');
    expect(get('RAM')).toContain('not in');
    expect(get('Not known')).toContain('ADC');
    expect(get('Not checked')).toContain('flash-kib');
    expect(factsOf('X1', null, null, null)[0].text).toContain('no firmware');
    // Should-fix 1 and minor 5: the firmware's timers, what the tables hold.
    const g = factsOf('STM32G0B1RE', chips[0], pinsOf('STM32G0B1RE'), null);
    const gg = (l: string) => g.find((x) => x.label === l)?.text ?? '';
    expect(gg('Firmware timers')).toContain('TIM2: device tick');
    expect(gg('Firmware timers')).toContain('TIM16');
    expect(gg('Pin tables')).toContain('10 pins listed in Kiseki’s timer tables');
    expect(gg('Pin names')).toContain('the names Kiseki accepts');
    const h = factsOf('STM32H723ZE', null, pinsOf('STM32H723ZE'), null);
    expect(h.find((x) => x.label === 'Firmware timers')?.text).toContain('TIM8 with step-output "precise-dma"');
    const unbuilt = { ...pinsOf('STM32G0B1RE'), chip: 'STM32G0B1KB', known: false, info: null };
    expect(factsOf('STM32G0B1KB', null, unbuilt, null).find((x) => x.label === 'Pin tables')?.text).toContain('not of this package');
  });
});

describe('blank board', () => {
  it('has the schema’s required nodes and leaves out what the user must state', () => {
    const t = blankBoardText(schema, 'my-board', 'RP2040');
    expect(t).toContain('format-version 1');
    expect(t).toContain('board {\n    name "my-board"\n}');
    expect(t).not.toContain('vendor');
    // An RP2040's bootloader is in ROM: `none`, with the reason.
    expect(t).toContain('bootloader is in its ROM');
    expect(t).toMatch(/mcu "RP2040" \{\n {4}\/\/ [^\n]*\n {4}bootloader "none"\n\}/);
    expect(t).not.toContain('flash-kib');
    const n = outline(t);
    expect(n.map((x) => x.name)).toEqual(['format-version', 'board', 'mcu']);
  });

  // Should-fix 2 of the S4 review: no bootloader the user never chose.
  it("leaves an STM32's bootloader and flash size for the check to ask", () => {
    for (const t of [blankBoardText(schema, 'b', 'STM32G0B1RE'), blankBoard('b', 'STM32G0B1RE')]) {
      expect(t).not.toContain('bootloader');
      expect(t).not.toContain('flash-kib');
      expect(t).not.toContain('vendor ""');
      expect(outline(t).map((x) => x.name)).toEqual(['format-version', 'board', 'mcu']);
    }
    const rp = blankBoard('b', 'RP2040');
    expect(rp).toContain('bootloader "none"');
    expect(rp).not.toContain('flash-kib');
    expect(outline(rp).map((x) => x.name)).toEqual(['format-version', 'board', 'mcu']);
  });
});
