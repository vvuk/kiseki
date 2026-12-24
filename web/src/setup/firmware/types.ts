// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Firmware tab's daemon types, written by hand against
// `kiseki_api::setup_firmware` (`setup.firmware.status`) and
// `kiseki_api::FirmwareImport` (`PUT /api/firmware/images`).
import type { ConfigKind } from '../types';

export interface OptionSummary {
  key: string;
  value: string;
  from: string;
}

export type MethodId = 'katapult-usb' | 'katapult-can' | 'katapult-uart' | 'rp2040-rom' | 'uf2-copy' | 'probe-rs';

export interface FlashMethod {
  id: MethodId | string;
  /** `ks-fw`'s own choice for the board and link. */
  auto: boolean;
}

export interface FwDevice {
  name: string;
  board: string;
  board_file: string;
  chip: string;
  bootloader: string;
  link: string;
  transport: string;
  /** A CAN device's interface and bit rate (bit/s), from the config. */
  can_interface: string | null;
  can_bitrate: number | null;
  simulated: boolean;
  methods: FlashMethod[];
  no_method: string | null;
  expected: string;
  options: OptionSummary[];
  unbuildable: string | null;
  running: string | null;
  image_id: string | null;
  matches: boolean | null;
  /** The session came up with this device although it runs another build
   *  (`serve --allow-firmware-mismatch`). */
  mismatch_allowed: boolean;
  why: string | null;
  saved_image: boolean;
  saved_path: string | null;
  imported: string | null;
  /** The device's image in the deploy tree's `fw/`, found by name. */
  deployed_image?: string | null;
  /** Why the daemon cannot flash this device itself; `null`: it can (the
   *  printer's state is checked at the start). */
  flash_refusal?: string | null;
}

export interface FirmwareStatus {
  config: ConfigKind;
  config_path: string;
  problem: string | null;
  board_dirs: string[];
  include_dirs: string[];
  fw_tool: string | null;
  fw_tool_from: 'package' | 'deploy' | 'option' | string | null;
  package: boolean;
  /** The deploy tree (`scripts/deploy.sh`) the daemon runs from. */
  deploy?: string | null;
  release: string | null;
  saved_dir: string | null;
  /** The daemon's data directory: `KISEKI_DATA` for a hand-run `ks-fw`. */
  data_dir: string | null;
  toolchain: boolean;
  toolchain_note: string;
  sim: boolean;
  session: boolean;
  devices: FwDevice[];
  /** The flash job running now, or the last one since the daemon started. */
  flash_job?: FlashJob | null;
}

// `kiseki_api::setup_flash`: `setup.flash.plan`, `.start`, `.job`, `.cancel`.

export interface FlashPlan {
  device: string;
  method: string;
  /** What `ks-fw flash --dry-run` printed. */
  plan: string;
  exit: number | null;
  ok: boolean;
  plan_hash: string;
}

export type FlashState = 'running' | 'ok' | 'refused' | 'failed' | 'bootloader' | 'timeout' | 'cancelled' | 'unknown';
export type FlashPhase = 'queued' | 'checking' | 'ending-session' | 'flashing' | 'bringing-up' | 'done';
/** What an ended job left the board in (`kiseki_api::setup_flash::FlashBoard`). */
export type FlashBoard = 'untouched' | 'not-written' | 'partial' | 'unknown' | 'flashed';

export interface FlashJob {
  id: string;
  device: string;
  method: string;
  state: FlashState;
  phase: FlashPhase;
  cancellable: boolean;
  elapsed_s: number;
  exit: number | null;
  message: string | null;
  /** Started by an earlier run of the daemon. */
  adopted: boolean;
  matches: boolean | null;
  running: string | null;
  /** Once ended: what it left the board in (absent from an older daemon). */
  board?: FlashBoard | null;
}

export interface FlashJobResult {
  job: FlashJob | null;
  lines: string[];
  /** The next line number to ask from. */
  next: number;
  /** Lines from the asked number on that are no longer kept. */
  dropped: number;
}

export interface ToolRun {
  exit: number | null;
  stderr: string;
}

export interface FirmwareImport {
  stored: string[];
  refused: { stem: string; reason: string }[];
  tool: ToolRun;
}
