// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Firmware tab against the mock daemon (dev builds, `?mock=1`): one
// device that runs another build with a saved image, one that matches.
// Hashes are made up.
import type { FirmwareApi } from './api';
import type { FirmwareImport, FirmwareStatus } from './types';

export function mockStatus(): FirmwareStatus {
  return {
    config: 'ok',
    config_path: '/home/you/.config/kiseki/printer.kdl',
    problem: null,
    board_dirs: [],
    include_dirs: [],
    fw_tool: '/opt/kiseki/bin/ks-fw',
    fw_tool_from: 'package',
    package: true,
    release: '20261215-v0.9.0',
    saved_dir: '/home/you/.local/share/kiseki/firmware-builds/20261215-v0.9.0',
    data_dir: '/home/you/.local/share/kiseki',
    toolchain: false,
    toolchain_note: "no cargo on the daemon's PATH: build on another machine",
    sim: false,
    session: false,
    devices: [
      {
        name: 'main',
        board: 'btt-skr-mini-e3-v3.0',
        board_file: '/opt/kiseki/configs/boards/btt-skr-mini-e3-v3.0.board.kdl',
        chip: 'STM32G0B1RE',
        bootloader: 'katapult',
        link: 'usb',
        transport: 'USB device `jv4d97r6md1r`',
        can_interface: null,
        can_bitrate: null,
        simulated: false,
        methods: [
          { id: 'katapult-usb', auto: true },
          { id: 'probe-rs', auto: false },
        ],
        no_method: null,
        expected: '3f2a5c0417ce0e91',
        options: [
          { key: 'board', value: 'btt-skr-mini-e3-v3.0', from: 'device "main" board=' },
          { key: 'link', value: 'usb', from: 'link "usb"' },
          { key: 'log', value: 'on', from: 'default for a 504 KiB writable window' },
        ],
        unbuildable: null,
        running: '8b0711aa90d321c2',
        image_id: null,
        matches: false,
        mismatch_allowed: false,
        why: 'other firmware options',
        saved_image: true,
        saved_path: 'firmware-builds/20261215-v0.9.0/btt-skr-mini-e3-v3.0-main-3f2a5c0417ce0e91.elf',
        imported: '2026-12-15T21:04:00Z',
      },
      {
        name: 'eddy',
        board: 'btt-eddy-usb',
        board_file: '/opt/kiseki/configs/boards/btt-eddy-usb.board.kdl',
        chip: 'RP2040',
        bootloader: 'none',
        link: 'usb',
        transport: 'USB device `eddy`',
        can_interface: null,
        can_bitrate: null,
        simulated: false,
        methods: [
          { id: 'rp2040-rom', auto: true },
          { id: 'uf2-copy', auto: false },
        ],
        no_method: null,
        expected: '77d0aa13b2c4e10a',
        options: [{ key: 'log', value: 'on', from: 'default' }],
        unbuildable: null,
        running: '77d0aa13b2c4e10a',
        image_id: '1c5d71ff',
        matches: true,
        mismatch_allowed: false,
        why: null,
        saved_image: true,
        saved_path: 'firmware-builds/20261215-v0.9.0/btt-eddy-usb-eddy-77d0aa13b2c4e10a.elf',
        imported: null,
      },
    ],
  };
}

export class MockFirmwareApi implements FirmwareApi {
  status(): Promise<FirmwareStatus> {
    return Promise.resolve(mockStatus());
  }
  request(): Promise<Blob> {
    return Promise.resolve(new Blob(['mock request zip'], { type: 'application/zip' }));
  }
  upload(): Promise<FirmwareImport> {
    return Promise.resolve({
      stored: ['btt-skr-mini-e3-v3.0-main-3f2a5c0417ce0e91'],
      refused: [{ stem: 'btt-eddy-usb-eddy-77d0aa13b2c4e10a', reason: 'built from firmware source 1234 (this release has 5678)' }],
      tool: { exit: 1, stderr: '1 of 2 images refused\n' },
    });
  }
}
