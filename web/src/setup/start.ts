// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The first text of a new printer config or board file (pure, tested in
// start.test.ts). Nothing is written: the text becomes the editor's
// draft, saved when the user saves it.
import { BOARD_ID } from './api';
import type { FileInfo } from './types';

/** A printer config with one device on a board. */
export function blankPrinter(device: string, board: string): string {
  return [
    '// A new printer. Add kinematics, steppers, axes, heaters and fans:',
    '// the tree\'s "Add" lists what may go here.',
    'format-version 1',
    '',
    '// The board the host drives, and how it reaches it (`usb` by the',
    '// serial id the board reports, or `can`).',
    `device ${JSON.stringify(device)} board=${JSON.stringify(board)} {`,
    '    link "usb"',
    '}',
    '',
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

export function blankBoard(id: string, chip: string): string {
  return [
    'format-version 1',
    '',
    'board {',
    `    name ${JSON.stringify(id)}`,
    '    vendor ""',
    '    revision ""',
    '}',
    '',
    `mcu ${JSON.stringify(chip)} {`,
    '    bootloader "none"',
    '    flash-kib 512',
    '}',
    '',
  ].join('\n');
}

/** Why `id` cannot be a new user board, or null. A shipped board of the
 *  same id may be shadowed (said, not refused). */
export function boardIdProblem(id: string, files: FileInfo[]): string | null {
  if (!id) return 'Give the board an id.';
  if (!BOARD_ID.test(id)) return 'Lower-case letters, digits, `.` and `-`, starting with a letter or digit.';
  const f = files.find((x) => x.id === `board:${id}`);
  if (f?.writable) return 'You have a board with this id already.';
  return null;
}

/** Chips of the shipped boards, offered for a blank board (the field
 *  takes any name; the board parser checks it). */
export const CHIPS = ['GD32F425RE', 'RP2040', 'STM32F103CB', 'STM32F103RE', 'STM32F407ZE', 'STM32F429ZG', 'STM32F446ZE', 'STM32G0B1CB', 'STM32G0B1RE', 'STM32H723ZE', 'STM32H750VB'];
