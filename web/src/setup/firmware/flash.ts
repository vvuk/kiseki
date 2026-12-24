// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Flashing from the page (pure, tested in flash.test.ts): what the confirm
// dialog says per method, the job's state and phase in words, the log
// kept from the daemon's polls, and what to do when a flash did not end
// well (`docs/user/05-flashing.md`).
import type { Tone } from '../words';
import { heaterStep } from './logic';
import type { FlashBoard, FlashJob, FlashJobResult, FlashPhase, FlashState, FwDevice } from './types';

/** The methods the daemon runs `ks-fw flash` for (`setup_flash::DRIVEN`). */
export const DRIVEN = ['katapult-usb', 'katapult-can', 'katapult-uart', 'rp2040-rom'];

/** The most log lines the page keeps (the daemon keeps as many). */
export const LOG_LINES = 2000;

/** How often a running job is asked for (ms). */
export const JOB_POLL_MS = 700;

/** What a flash from the page does, in order, for the device's method:
 *  the confirm dialog's list. */
export function flashSteps(d: Pick<FwDevice, 'name' | 'board'>, method: string): string[] {
  const enter: Record<string, string> = {
    'katapult-usb': `ks-fw asks the running firmware of ${d.name} to enter Katapult and waits for Katapult on the same USB port.`,
    'katapult-can': `ks-fw asks the running firmware of ${d.name} to enter Katapult over CAN and finds it by the board's UUID.`,
    'katapult-uart': `ks-fw asks the running firmware of ${d.name} to enter Katapult and waits for Katapult on the same serial port.`,
    'rp2040-rom': `ks-fw asks the running firmware of ${d.name} to reboot into the RP2040's ROM bootloader.`,
  };
  return [
    'The daemon ends the printer session: every board is halted, heaters off, motors released, the devices closed. Nothing else can run until the flash ends.',
    enter[method] ?? `ks-fw flashes ${d.name} (${method}).`,
    heaterStep({ id: method }),
    'It writes the image, reads it back, and waits for the board to come back with the new build.',
    'The daemon then applies the config on disk and opens the devices again.',
  ];
}

/** The confirmation the user types: the device's name. */
export function confirmed(typed: string, device: string): boolean {
  return typed.trim() === device;
}

export function stateText(s: FlashState): { text: string; tone: Tone } {
  switch (s) {
    case 'running':
      return { text: 'running', tone: 'warn' };
    case 'ok':
      return { text: 'flashed', tone: 'ok' };
    case 'refused':
      return { text: 'refused', tone: 'warn' };
    case 'failed':
      return { text: 'failed', tone: 'fault' };
    case 'bootloader':
      return { text: 'left in its bootloader', tone: 'fault' };
    case 'timeout':
      return { text: 'stopped at its time limit', tone: 'fault' };
    case 'cancelled':
      return { text: 'cancelled', tone: '' };
    case 'unknown':
      return { text: 'ended (outcome not known)', tone: 'warn' };
  }
}

/** What an ended job left the board in. An older daemon sends none: then
 *  only a success or a cancel says, and anything else is taken as unknown. */
export function boardOf(j: FlashJob): FlashBoard | null {
  if (j.state === 'running') return null;
  if (j.board) return j.board;
  if (j.state === 'ok') return 'flashed';
  if (j.state === 'cancelled') return 'untouched';
  return 'unknown';
}

/** The board's state after the job, in words. */
export function boardText(b: FlashBoard): { text: string; tone: Tone } {
  switch (b) {
    case 'untouched':
      return { text: 'nothing touched', tone: 'ok' };
    case 'not-written':
      return { text: 'nothing written, may wait in its bootloader', tone: 'warn' };
    case 'partial':
      return { text: 'in its bootloader, may hold a partial image', tone: 'fault' };
    case 'unknown':
      return { text: 'not known how far it got: treat as a partial image', tone: 'fault' };
    case 'flashed':
      return { text: 'new image', tone: 'ok' };
  }
}

export function phaseText(p: FlashPhase): string {
  switch (p) {
    case 'queued':
      return 'waiting for the daemon';
    case 'checking':
      return 'checking the printer and the plan';
    case 'ending-session':
      return 'ending the printer session';
    case 'flashing':
      return 'ks-fw is flashing';
    case 'bringing-up':
      return 'applying the config, opening the devices';
    case 'done':
      return 'done';
  }
}

/** Why Cancel is not offered now. */
export function noCancelReason(j: FlashJob): string {
  if (j.state !== 'running') return 'The job has ended.';
  if (j.phase === 'flashing') return 'ks-fw is starting or running: stopping it could leave the board half written. It ends by itself or at its time limit.';
  if (j.phase === 'bringing-up') return 'The flash has ended; the devices are being opened.';
  return 'A cancel was already asked.';
}

/** While ks-fw runs: what a daemon stop does to it. */
export const DAEMON_STOP_NOTE =
  'Do not stop or restart the daemon now: under the shipped systemd unit that stops ks-fw too, which leaves the board in its bootloader, possibly with a partial image.';

/** The page lost the daemon while ks-fw ran. */
export const LINK_LOST_NOTE =
  'The connection to the daemon was lost while ks-fw ran. If the daemon was stopped or restarted, the flash was most likely interrupted (the shipped systemd unit stops ks-fw with it): once the page reconnects, the job shows what the daemon found.';

/** How to flash the board again by hand when it may hold a partial image
 *  (`05-flashing.md`, "An interrupted flash"). Never a plain power
 *  cycle for Katapult: with a partial image it may not come back to
 *  Katapult by itself. */
function partialWayBack(method: string): string[] {
  switch (method) {
    case 'katapult-can':
      return [
        'Do not power-cycle the board to recover it: Katapult waits by itself only when the application area is empty, so a power cycle may start the partial image instead.',
        'On the printer\'s computer, stop the daemon and run the same flash by hand with --katapult-uuid <uuid> --yes, taking the UUID from the log (or from the list of nodes waiting on the bus that ks-fw prints; "Katapult over CAN").',
      ];
    case 'katapult-uart':
      return [
        'Do not power-cycle the board to recover it: Katapult waits by itself only when the application area is empty, so a power cycle may start the partial image instead.',
        "On the printer's computer, stop the daemon and run the same flash by hand with --port <path> --yes, the path in the config's link line: ks-fw finds the waiting Katapult there.",
      ];
    case 'rp2040-rom':
      return [
        'The RP2040\'s bootloader is in ROM: it cannot be damaged.',
        'Stop the daemon first: it owns the board. If the board waits in BOOTSEL, run the same flash by hand with --usb-path <path> --yes, the path the log gives. If it does not, unplug it, hold BOOT while plugging it back in, and run that command ("RP2040 ROM bootloader").',
      ];
    default:
      return [
        'Do not power-cycle the board to recover it: Katapult waits by itself only when the application area is empty, so a power cycle may start the partial image instead.',
        'On the printer\'s computer, stop the daemon and run the same flash by hand with --port /dev/serial/by-id/usb-katapult_<...> --yes, naming the Katapult port the log gives.',
        'If no Katapult port is there, press the board\'s reset twice within half a second (a Katapult built with double reset then waits), and run that command.',
      ];
  }
}

/** The way back for a board whose old image is intact but that may wait
 *  in its bootloader (nothing was written). */
function notWrittenWayBack(method: string): string[] {
  switch (method) {
    case 'katapult-can':
      return [
        'Nothing was written: the old image is intact. ks-fw had asked the board to reset into Katapult, where it may wait.',
        'Power-cycle the board to start its old image, or stop the daemon and flash it by hand with --katapult-uuid <uuid> --yes (ks-fw lists the nodes waiting on the bus in the log).',
      ];
    case 'katapult-uart':
      return [
        'Nothing was written: the old image is intact. ks-fw had asked the board to enter Katapult, where it may wait.',
        "Power-cycle the board to start its old image, or stop the daemon and flash it by hand with --port <path> --yes, the path in the config's link line.",
      ];
    case 'rp2040-rom':
      return [
        'Nothing was written: the old image is intact. The board may wait in BOOTSEL.',
        'Unplug and replug it to start its old image, or stop the daemon and flash it by hand with --usb-path <path> --yes.',
      ];
    default:
      return [
        'Nothing was written: the old image is intact. ks-fw had asked the board to enter Katapult, where it may wait.',
        'Power-cycle the board to start its old image, or stop the daemon and flash it by hand with --port /dev/serial/by-id/usb-katapult_<...> --yes.',
      ];
  }
}

/** What to do after a job that did not end well: by what it left the
 *  board in, then per method (`05-flashing.md`, "Flashing from the Setup
 *  page"). */
export function afterFailure(j: FlashJob): string[] {
  const b = boardOf(j);
  if (b === null || b === 'flashed') return [];
  if (j.state === 'cancelled') return [];
  const lead: string[] = [];
  if (j.state === 'unknown') {
    lead.push('The daemon stopped or restarted while ks-fw ran (under the shipped systemd unit, that stops ks-fw too). The log above shows how far it got; the device table shows what the board runs now.');
  }
  switch (b) {
    case 'untouched':
      return [
        ...lead,
        j.state === 'refused'
          ? 'Nothing was touched: the board runs what it ran before. The log above says why ks-fw refused.'
          : 'Nothing was touched: ks-fw never ran, and the board runs what it ran before. The message above says why.',
        'A board that runs other firmware, or that ks-fw cannot find, needs a first flash by hand ("First flash from other firmware").',
      ];
    case 'not-written':
      return [...lead, ...notWrittenWayBack(j.method)];
    case 'partial':
      return [...lead, 'The board waits in its bootloader and may hold a partial image: the printer session cannot come up with it until it is flashed.', ...partialWayBack(j.method)];
    case 'unknown':
      return [
        ...lead,
        'How far ks-fw got is not known from its exit status. If the log says nothing was written, the old image is intact; until it says so, treat the board as holding a partial image:',
        ...partialWayBack(j.method),
      ];
  }
}

/** The log as the page keeps it, from the daemon's polls. */
export class JobLog {
  lines: string[] = [];
  /** The line number to ask from next. */
  next = 0;
  /** The job the lines belong to. */
  job: string | null = null;

  /** Take one `setup.flash.job` answer; returns whether anything changed. */
  take(r: FlashJobResult): boolean {
    const id = r.job?.id ?? null;
    let changed = false;
    if (id !== this.job) {
      const askedFrom = this.next;
      this.job = id;
      this.lines = [];
      this.next = 0;
      // Asked from a line of the old job: ask the new one from its start.
      if (askedFrom !== 0) return true;
      changed = true;
    }
    if (r.dropped > 0) {
      this.lines.push(`(… ${r.dropped} line${r.dropped === 1 ? '' : 's'} no longer kept …)`);
      changed = true;
    }
    if (r.lines.length > 0) {
      this.lines.push(...r.lines);
      changed = true;
    }
    if (this.lines.length > LOG_LINES) this.lines.splice(0, this.lines.length - LOG_LINES);
    this.next = r.next;
    return changed;
  }
}

/** Elapsed seconds as `1 min 05 s`. */
export function elapsed(s: number): string {
  const t = Math.max(0, Math.round(s));
  if (t < 60) return `${t} s`;
  return `${Math.floor(t / 60)} min ${String(t % 60).padStart(2, '0')} s`;
}

/** Whether the device row offers "Flash…", and why not. */
export function flashOffer(d: FwDevice, job: FlashJob | null | undefined): { ok: boolean; why: string | null } {
  if (job && job.state === 'running') return { ok: false, why: `A flash job runs (${job.id} of ${job.device}): one at a time.` };
  if (d.flash_refusal) return { ok: false, why: d.flash_refusal };
  if (d.flash_refusal === undefined) return { ok: false, why: 'This daemon cannot flash from the page.' };
  return { ok: true, why: null };
}
