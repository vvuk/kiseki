// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Firmware tab's words (pure, tested in logic.test.ts): the state tags
// of a device, the flash methods with the commands for flashing by hand
// (as `docs/user/05-flashing.md` gives them), the outcome of an import.
import type { Tone } from '../words';
import type { FirmwareImport, FirmwareStatus, FlashMethod, FwDevice } from './types';

export interface Tag {
  text: string;
  tone: Tone;
  title: string;
}

/** A build hash shortened as `3f2a…0e64`. */
export function shortHash(h: string | null): string {
  if (!h) return '';
  return h.length > 10 ? `${h.slice(0, 4)}…${h.slice(-4)}` : h;
}

/** The device is this computer itself (`mcu "linux"`): ks-printer starts it as
 *  a process, and like a simulated device it has no image. */
export function isHost(d: Pick<FwDevice, 'chip'>): boolean {
  return d.chip === 'linux';
}

/** What the device runs, against what the config needs. */
export function runsTag(d: FwDevice, s: Pick<FirmwareStatus, 'session' | 'sim'>): Tag {
  if (isHost(d)) return { text: 'host process', tone: '', title: 'A process on this computer that ks-printer starts: nothing to build or flash' };
  if (d.simulated) return { text: 'simulated', tone: '', title: 'A simulated board or a sim link: nothing to build or flash' };
  if (d.matches === true) {
    return s.sim
      ? { text: 'matches', tone: 'ok', title: 'A simulated device: it reports the build its config implies' }
      : { text: 'matches', tone: 'ok', title: 'The device reported the build this config needs' };
  }
  if (d.matches === false) {
    const why = d.why ? ` (${d.why})` : '';
    const title = !s.session
      ? `The device runs build ${d.running}, not the ${d.expected} this config needs: the daemon refused to bring it up${why}`
      : d.mismatch_allowed
        ? `The device runs build ${d.running}, not the ${d.expected} this config needs: the session came up anyway, because the daemon was started with --allow-firmware-mismatch. Applying the config changes nothing: flash the new build`
        : `The device reported build ${d.running} when the session came up; the config file now needs ${d.expected}: apply the config, or flash the new build${why}`;
    return { text: 'other build', tone: 'warn', title };
  }
  return {
    text: 'not known',
    tone: '',
    title: s.session ? 'The running session does not have this device: apply the config' : 'No device session is up: the device has not been reached',
  };
}

/** Whether a saved image for the needed build is there. */
export function imageTag(d: FwDevice, s: Pick<FirmwareStatus, 'package' | 'deploy'>): Tag | null {
  if (d.simulated) return null;
  if (s.deploy) {
    return d.deployed_image
      ? { text: 'deployed', tone: 'ok', title: `${d.deployed_image}: found by name; ks-fw compares its build with the config before it flashes it` }
      : { text: 'not found', tone: '', title: `No ELF file in ${s.deploy}/fw/ is named for this device` };
  }
  if (d.saved_image) {
    return { text: 'saved', tone: 'ok', title: `${d.saved_path ?? ''}: ks-fw flash uses it when its key matches this build` };
  }
  if (!s.package) return null;
  return { text: 'not saved', tone: '', title: 'No image of this build is saved: build it here, or on another machine (the zips above)' };
}

/** The options worth showing beside the hash (board and link are in the
 *  row already). */
export function optionLine(d: FwDevice): string {
  return d.options
    .filter((o) => o.key !== 'board' && o.key !== 'link' && o.key !== 'device-id')
    .map((o) => `${o.key} ${o.value}`)
    .join(', ');
}

/** The header line: what this computer has for firmware. */
export function toolLine(s: FirmwareStatus): string {
  if (s.deploy && s.fw_tool_from === 'deploy') return 'ks-fw beside the daemon · a deploy: prebuilt images only';
  const tool =
    s.fw_tool === null
      ? 'no ks-fw for the daemon (not a release package; serve --fw-tool names one)'
      : s.fw_tool_from === 'option'
        ? `ks-fw from --fw-tool (${s.fw_tool})`
        : 'ks-fw beside the daemon';
  const tc = s.toolchain ? 'a Rust toolchain on this computer' : 'no Rust toolchain on this computer';
  return `${tool} · ${tc}`;
}

/** A path for a POSIX shell: quoted when it needs it. */
export function shellWord(w: string): string {
  return /^[A-Za-z0-9_./:=@%+,-]+$/.test(w) ? w : `'${w.replace(/'/g, `'\\''`)}'`;
}

/** Whether the daemon's `ks-fw` makes build requests and imports images: a
 *  deploy's does not (no firmware source). */
export function zips(s: Pick<FirmwareStatus, 'fw_tool' | 'fw_tool_from'> | null): boolean {
  return !!s?.fw_tool && s.fw_tool_from !== 'deploy';
}

/** `ks-fw flash` for this device as the daemon reads its config (`cargo fw
 *  flash` with the same arguments in a checkout). In a release package it
 *  names the daemon's data directory (`KISEKI_DATA`), so that it finds the
 *  saved images the page shows, whoever runs it. In a deploy it is the
 *  deploy's own `ks-fw` with the device's image. */
export function flashBase(s: FirmwareStatus, d: Pick<FwDevice, 'name' | 'deployed_image'>): string {
  const env = s.package && s.data_dir ? [`KISEKI_DATA=${shellWord(s.data_dir)}`] : [];
  const parts = [...env, s.deploy ? shellWord(`${s.deploy}/bin/ks-fw`) : s.package ? 'ks-fw' : 'cargo fw', 'flash', '--config', shellWord(s.config_path)];
  for (const b of s.board_dirs) parts.push('--board-dir', shellWord(b));
  for (const i of s.include_dirs) parts.push('--include-dir', shellWord(i));
  parts.push('--device', shellWord(d.name));
  if (s.deploy) parts.push('--elf', d.deployed_image ? shellWord(d.deployed_image) : '<image.elf>');
  return parts.join(' ');
}

export interface MethodGuide {
  id: string;
  title: string;
  auto: boolean;
  /** `docs/user/05-flashing.md` section. */
  doc: string;
  /** What is needed first. */
  needs: string[];
  /** The command. */
  command: string;
  /** Further cases, each with a command where the chapter gives one. */
  more: { text: string; command?: string }[];
}

const DOC = 'user/05-flashing.md';

/** A CAN bit rate in words: `1 Mbit/s`, `500 kbit/s`. */
export function bitRate(b: number): string {
  if (b % 1_000_000 === 0) return `${b / 1_000_000} Mbit/s`;
  if (b % 1000 === 0) return `${b / 1000} kbit/s`;
  return `${b} bit/s`;
}

/** What a CAN device needs: Katapult built for the config's bit rate and
 *  the host's interface up at it (the config's interface and rate). */
function canNeeds(d: FwDevice): string {
  if (d.can_interface && d.can_bitrate) {
    return `Katapult installed on the board, built for the config's CAN bit rate (${bitRate(d.can_bitrate)}), and the host's CAN interface ${d.can_interface} up at that rate: sudo ip link set ${shellWord(d.can_interface)} up type can bitrate ${d.can_bitrate}`;
  }
  return "Katapult installed on the board, built for the config's CAN bit rate, and the host's CAN interface named in the config up at that rate.";
}

/** How to flash `d` by hand with method `m` (the chapter's words). */
export function methodGuide(s: FirmwareStatus, d: FwDevice, m: FlashMethod): MethodGuide {
  const base = flashBase(s, d);
  const g = (x: Omit<MethodGuide, 'id' | 'auto'>): MethodGuide => ({ id: m.id, auto: m.auto, ...x });
  switch (m.id) {
    case 'katapult-usb':
      return g({
        title: 'Katapult over USB',
        doc: `${DOC}#katapult-over-usb`,
        needs: ['Katapult installed on the board, and the board on USB.'],
        command: base,
        more: [
          {
            text: 'A board already waiting in Katapult, after a double press of reset or because it has no application, is written only when you name its port:',
            command: `${base} --port /dev/serial/by-id/usb-katapult_<...> --yes`,
          },
          { text: 'If a flash fails part way, the board stays in Katapult: run the same command again with --port ... --yes, naming the Katapult port the error gives.' },
        ],
      });
    case 'katapult-can':
      return g({
        title: 'Katapult over CAN',
        doc: `${DOC}#katapult-over-can`,
        needs: [canNeeds(d)],
        command: base,
        more: [{ text: 'A board already waiting in Katapult is named by its Katapult UUID:', command: `${base} --katapult-uuid <uuid> --yes` }],
      });
    case 'katapult-uart':
      return g({
        title: 'Katapult over a UART',
        doc: `${DOC}#katapult-over-a-uart`,
        needs: ["Katapult installed on the board, and the board on the serial port of the config's link line."],
        command: base,
        more: [{ text: "A board already waiting in Katapult is found by itself; naming the port of the config's link line answers the question:", command: `${base} --port <path> --yes` }],
      });
    case 'rp2040-rom':
      return g({
        title: 'RP2040 ROM bootloader',
        doc: `${DOC}#rp2040-rom-bootloader`,
        needs: ['The udev rule for the ROM bootloader, once per computer ("Access to the boards").'],
        command: base,
        more: [{ text: 'A blank board, or one left in its bootloader (BOOTSEL): hold BOOT while plugging it in, then flash it by its USB port path, as the chapter shows.' }],
      });
    case 'uf2-copy':
      return g({
        title: 'Copying a UF2 file',
        doc: `${DOC}#rp2040-rom-bootloader`,
        needs: ['The board in BOOTSEL, its RPI-RP2 drive mounted.'],
        command: `${base} --uf2-dir /media/you/RPI-RP2`,
        more: [{ text: 'There is no read-back; the come-back check decides. The drive disappearing at the end is normal.' }],
      });
    case 'probe-rs':
      return g({
        title: 'Debug probe',
        doc: `${DOC}#debug-probe`,
        needs: ['The board on USB, a probe that probe-rs supports wired to its debug header, and probe-rs installed. Not yet tested on a board.'],
        command: m.auto ? base : `${base} --flash-method probe-rs`,
        more: [],
      });
    default:
      return g({ title: m.id, doc: DOC, needs: [], command: base, more: [] });
  }
}

/** What the flash does to the board's heaters, per method
 *  (`docs/user/05-flashing.md`, "What a flash does" and "Debug probe"). */
export function heaterStep(m: Pick<FlashMethod, 'id'>): string {
  switch (m.id) {
    case 'probe-rs':
      return 'A debug probe halts the chip and leaves the heater outputs as they are: a heater that is on stays on, unregulated, while the probe writes. Turn the heaters of this board off first.';
    case 'uf2-copy':
      return 'The board waits in its bootloader (BOOTSEL), which turned its heaters off when it entered it.';
    default:
      return 'The board resets into its bootloader, which turns its heaters off.';
  }
}

/** The steps before a flash with method `m`. */
export function commonSteps(s: FirmwareStatus, d: FwDevice, m: Pick<FlashMethod, 'id'>): { text: string; command?: string }[] {
  return [
    { text: heaterStep(m) },
    { text: 'ks-fw refuses a board that ks-printer owns: stop the daemon first, flash, then start it again.' },
    { text: 'Show the plan first; nothing is touched:', command: `${flashBase(s, d)} --dry-run` },
  ];
}

/** One line on an import's outcome. */
export function importLine(r: FirmwareImport): string {
  const n = r.stored.length + r.refused.length;
  if (n === 0) return 'ks-fw stored no image.';
  if (r.refused.length === 0) return `${r.stored.length} of ${n} image${n === 1 ? '' : 's'} stored.`;
  return `${r.stored.length} of ${n} image${n === 1 ? '' : 's'} stored, ${r.refused.length} refused.`;
}

/** The message of a failed firmware HTTP request: the daemon's JSON error
 *  (`ApiError` or `FirmwareToolError`), else the status line. */
export function httpProblem(status: number, statusText: string, body: string): string {
  try {
    const j = JSON.parse(body) as { code?: string; message?: string };
    if (typeof j.message === 'string') return j.code ? `${j.message} (${j.code})` : j.message;
  } catch {
    // not JSON
  }
  return `${status} ${statusText}`.trim();
}

/** A poll that runs `run` now and then `ms` after each run ends: at most
 *  one run at a time, and none while `active()` is false (a hidden tab, a
 *  link that is down). `kick()` runs it at once when it becomes active
 *  again; a kick during a run runs it once more after. */
export class Poller {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private busy = false;
  private again = false;
  private stopped = false;

  constructor(
    private readonly run: () => Promise<void>,
    private readonly ms: number,
    private readonly active: () => boolean,
  ) {}

  kick(): void {
    if (this.stopped) return;
    this.clear();
    if (!this.active()) return;
    if (this.busy) {
      this.again = true;
      return;
    }
    this.busy = true;
    void this.run()
      .catch(() => {})
      .finally(() => {
        this.busy = false;
        if (this.again) {
          this.again = false;
          this.kick();
        } else if (!this.stopped && this.active()) {
          this.timer = setTimeout(() => {
            this.timer = null;
            this.kick();
          }, this.ms);
        }
      });
  }

  stop(): void {
    this.stopped = true;
    this.clear();
  }

  private clear(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }
}
