// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The first text of a new printer config or board file (pure, tested in
// start.test.ts). Nothing is written: the text becomes the editor's
// draft, saved when the user saves it.
import { BOARD_ID } from './api';
import type { FileInfo } from './types';

/** How a new printer's device is reached: a board link by device id,
 *  serial path or CAN interface, or simulated. */
export interface LinkChoice {
  /** The board's link name (`usb`, `can`, `tft-uart`). */
  name: string;
  how: 'id' | 'path' | 'can' | 'sim';
  id?: string;
  path?: string;
  iface?: string;
}

export function linkLine(l: LinkChoice): string {
  const q = JSON.stringify;
  switch (l.how) {
    case 'sim':
      return `link ${q(l.name)} sim=#true`;
    case 'path':
      return `link ${q(l.name)} path=${q(l.path ?? '')}${l.id ? ` id=${q(l.id)}` : ''}`;
    case 'can':
      return `link ${q(l.name)} interface=${q(l.iface || 'can0')} id=${q(l.id ?? '')}`;
    default:
      return `link ${q(l.name)} id=${q(l.id ?? '')}`;
  }
}

/** A new printer from the builder's first questions: its main board, the
 *  link and the kinematics. The rest is added from the Components view
 *  (its checklist lists what is left). */
export function builtPrinter(o: { device: string; board: string; boardTitle?: string | null; link: LinkChoice; kinematics: 'cartesian' | 'corexy' | null }): string {
  const q = JSON.stringify;
  return [
    `// A new printer on ${o.boardTitle ?? o.board}. The Setup page's`,
    '// Components view lists what it still needs before it can print.',
    'format-version 1',
    '',
    `device ${q(o.device)} board=${q(o.board)} {`,
    `    ${linkLine(o.link)}`,
    '}',
    '',
    ...(o.kinematics ? [`kinematics ${q(o.kinematics)} {`, '    max-velocity 300', '    max-accel 3000', '}', ''] : []),
  ].join('\n');
}

/** A printer config that includes a template and overrides it. */
export function includingTemplate(name: string): string {
  return [
    'format-version 1',
    `include "printers/${name}.kdl"`,
    '',
    "// This printer's own values over the template: a node of the same",
    "// type and name merges into the template's (device links, offsets,",
    '// calibrations).',
    '',
  ].join('\n');
}

/** A board file copied from another under a new id: the text as it is,
 *  with a first line saying where it came from. */
export function copiedBoard(from: string, text: string): string {
  return `// Copied from the shipped board \`${from}\`.\n${text}`;
}

export function basedOnBoard(base: string): string {
  return [
    'format-version 1',
    `based-on ${JSON.stringify(base)}`,
    '',
    `// Only what differs from \`${base}\` goes here: a node of the same type`,
    '// and name merges into the base\'s, `remove <type> "<name>"` takes one out.',
    '',
  ].join('\n');
}

/** A blank board when the daemon gave no schema: what the page can know.
 *  The vendor, the revision, the flash size and the bootloader (as the
 *  board ships: Katapult at an offset, a vendor bootloader, or none) are
 *  left out for the check to ask; only an RP2040 gets `bootloader "none"`,
 *  its bootloader being in ROM. */
export function blankBoard(id: string, chip: string): string {
  const rp = chip.toUpperCase() === 'RP2040';
  return [
    `// A new board: ${id}. The check lists what it still needs.`,
    'format-version 1',
    '',
    'board {',
    `    name ${JSON.stringify(id)}`,
    '}',
    '',
    `mcu ${JSON.stringify(chip)}${rp ? ' {' : ''}`,
    ...(rp ? ['    // the RP2040\'s bootloader is in its ROM (BOOTSEL): the image starts at the flash start', '    bootloader "none"', '}'] : []),
    '',
  ].join('\n');
}

/** Why `id` cannot be a new user board, or null. A shipped board's id is
 *  refused: the daemon does not write a board of a shipped id yet, so the
 *  page does not offer to make one. */
export function boardIdProblem(id: string, files: FileInfo[]): string | null {
  if (!id) return 'Give the board an id.';
  if (!BOARD_ID.test(id)) return 'Lower-case letters, digits, `.` and `-`, starting with a letter or digit.';
  const f = files.find((x) => x.id === `board:${id}`);
  if (f?.writable) return 'You have a board with this id already.';
  if (f) return 'A shipped board has this id, and a board of the same id cannot be created from this page yet. Give yours a name of its own.';
  return null;
}

/** Chips the firmware builds for, offered for a blank board (the field
 *  takes any name; the board parser checks it). */
export const CHIPS = ['GD32F425RE', 'RP2040', 'STM32F103CB', 'STM32F103RE', 'STM32F103VE', 'STM32F407ZE', 'STM32F429ZG', 'STM32F446ZE', 'STM32G0B1CB', 'STM32G0B1RE', 'STM32H723ZE', 'STM32H743VI', 'STM32H750VB'];
