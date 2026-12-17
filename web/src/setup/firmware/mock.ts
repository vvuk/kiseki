// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Firmware tab against the mock daemon (dev builds, `?mock=1`): one
// device that runs another build with a saved image, one that matches.
// Hashes are made up.
import type { FirmwareApi } from './api';
import type { FirmwareImport, FirmwareStatus, FlashJob, FlashJobResult, FlashPlan } from './types';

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
        flash_refusal: null,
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
        flash_refusal: null,
      },
    ],
  };
}

const MOCK_LOG = [
  'Entering Katapult',
  'Katapult on /dev/ttyACM1',
  'Katapult reports: MCU `stm32g0b1xx`, application at 0x08002000, block 64 bytes',
  'writing 61440 bytes (960 blocks of 64) to 0x08002000:',
  'Done: verified 960 blocks (0 resends, 0 NACKs)',
  'main is back: build 3f2a5c0417ce0e91, image 9d1e04a2',
];

/** A flash that plays out over a few polls (made up). */
export class MockFirmwareApi implements FirmwareApi {
  private flash: { job: FlashJob; polls: number; lines: string[] } | null = null;

  status(): Promise<FirmwareStatus> {
    const s = mockStatus();
    s.flash_job = this.flash?.job ?? null;
    return Promise.resolve(s);
  }
  plan(device: string): Promise<FlashPlan> {
    const plan = `flash plan for ${device}:\n  method        katapult (bootloader katapult, USB link)\n  find          Kiseki USB device in /dev/serial/by-id\n  nothing is touched by --dry-run\n`;
    return Promise.resolve({ device, method: device === 'eddy' ? 'rp2040-rom' : 'katapult-usb', plan, exit: 0, ok: true, plan_hash: 'mock' });
  }
  start(device: string, _planHash: string): Promise<FlashJob> {
    const job: FlashJob = {
      id: `flash-${Date.now() % 1000}`,
      device,
      method: device === 'eddy' ? 'rp2040-rom' : 'katapult-usb',
      state: 'running',
      phase: 'flashing',
      cancellable: false,
      elapsed_s: 0,
      exit: null,
      message: null,
      adopted: false,
      matches: null,
      running: null,
      board: null,
    };
    this.flash = { job, polls: 0, lines: [`$ ks-fw flash --device=${device} --yes`] };
    return Promise.resolve(job);
  }
  job(since: number): Promise<FlashJobResult> {
    const f = this.flash;
    if (!f) return Promise.resolve({ job: null, lines: [], next: 0, dropped: 0 });
    if (f.job.state === 'running') {
      f.polls += 1;
      f.job = { ...f.job, elapsed_s: f.polls * 0.7 };
      if (f.polls <= MOCK_LOG.length) f.lines.push(MOCK_LOG[f.polls - 1]);
      if (f.polls === MOCK_LOG.length + 1) f.job = { ...f.job, phase: 'bringing-up' };
      if (f.polls > MOCK_LOG.length + 2) {
        f.job = { ...f.job, state: 'ok', phase: 'done', exit: 0, matches: true, board: 'flashed', message: 'ks-fw wrote the image, verified it and saw the board come back with it.' };
      }
    }
    return Promise.resolve({ job: f.job, lines: f.lines.slice(since), next: f.lines.length, dropped: 0 });
  }
  cancel(): Promise<FlashJob> {
    return Promise.reject(new Error('not cancelled: ks-fw is starting or running'));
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
