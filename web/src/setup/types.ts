// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The `setup.*` API's types as the Setup page reads them: the contract of
// docs/proposals/config-ui-proposal.md section 10, field names as on the
// wire. When `kiseki-api` carries them, these become re-exports of
// `$lib/api/types` (the page codes against this file only).
import type { ReloadResult, Summary } from '../lib/api/types';

/** `printer` | `include:<rel>` | `board:<id>` | `template:<name>`. */
export type FileId = string;
export type FileKind = 'printer' | 'include' | 'board' | 'template';

export interface FileInfo {
  id: FileId;
  kind: FileKind;
  path: string;
  writable: boolean;
  exists: boolean;
  size: number | null;
  hash: string | null;
  /** A user board that hides a shipped one of the same id. */
  shadows?: FileId;
  /** Board name, template header line. */
  title?: string;
}

export interface Diagnostic {
  severity: 'error' | 'warning';
  file: FileId | null;
  path: string;
  /** 1-based; null for a file-wide problem. */
  line: number | null;
  col: number | null;
  message: string;
  help: string | null;
}

/** Byte offsets (UTF-8) in the text. */
export interface Span {
  start: number;
  end: number;
}

export type KdlValue = string | number | boolean | null;

export interface OutlineEntry {
  value: KdlValue;
  span: Span;
  /** The value as written (`0x2000`, `8_000_000`, `#true`), when the
   *  daemon sends it; else the page formats `value`. */
  raw?: string;
}

export interface OutlineProp extends OutlineEntry {
  key: string;
}

export interface OutlineNode {
  name: string;
  span: Span;
  name_span: Span;
  args: OutlineEntry[];
  props: OutlineProp[];
  children: OutlineNode[] | null;
  children_span: Span | null;
}

export type OutlineResult = { nodes: OutlineNode[] } | { parse_error: Diagnostic };

/** A node path: child indices from the document root. */
export type NodePath = number[];

export type EditValue = KdlValue | { raw: string };

export type Edit =
  | { op: 'set-prop'; node: NodePath; key: string; value: EditValue }
  | { op: 'remove-prop'; node: NodePath; key: string }
  | { op: 'set-arg'; node: NodePath; index: number; value: EditValue }
  | { op: 'set-child-value'; node: NodePath; child: string; value: EditValue }
  | { op: 'add-node'; parent: NodePath; index: number | null; text: string }
  | { op: 'remove-node'; node: NodePath }
  | { op: 'move-node'; node: NodePath; to_parent: NodePath; index: number };

export type ConfigKind = 'missing' | 'empty' | 'errors' | 'ok';

export interface SetupState {
  /** `kind` and `diagnostics` are of the config that runs (the last load
   *  that succeeded, as `state.get` has it; the last load while none
   *  ran); `changed`: the config or a file it includes changed on disk
   *  since (a save not applied yet); `load_errors`: the errors of a later
   *  reload that failed; `named`: the file was named (`--config`), so a
   *  `missing` one may be a mistyped path. */
  config: { kind: ConfigKind; file: FileId; path: string; diagnostics: Diagnostic[]; changed?: boolean; load_errors?: Diagnostic[]; named?: boolean };
  summary: Summary;
  writable: boolean;
  why_not: string | null;
  user_board_dir: string;
  fw_tool: boolean;
  /** The default password opens the daemon's network port (section 9's
   *  warning). Absent: a daemon before it; no warning. */
  default_password?: boolean;
}

export interface ReadResult {
  info: FileInfo;
  text: string;
  hash: string;
}

export interface ValidateSummary {
  devices: { name: string; board: string; link: string; options: { key: string; value: string; from: string }[] }[];
  axes: string[];
  heaters: string[];
}

export interface ValidateResult {
  loads: boolean;
  diagnostics: Diagnostic[];
  summary: ValidateSummary | null;
}

export interface WriteResult {
  info: FileInfo;
  hash: string;
  diagnostics: Diagnostic[];
  backup: string | null;
}

export interface Backup {
  name: string;
  time: string;
  size: number;
}

export type Repeat = 'single' | 'keyed' | 'list';

export interface Field {
  name: string;
  /** `f64`, `u32`, `bool`, `string`, `name`, `enum`, `socket`, `ref`,
   *  `pin`, `path`, `duration`, `gcode`, or a union (`f64|enum`). */
  type: string;
  kind?: string;
  unit?: string;
  default?: KdlValue;
  enum?: string[];
  range?: [number | null, number | null];
  required: boolean;
  help: string;
  /** Values it takes (`xy-position 117.5 117.5`: 2); absent: 1. */
  count?: number;
  /** Takes `count` or more. */
  many?: boolean;
  /** A value child that may repeat (`also-connector`). */
  repeat?: Repeat;
  /** Page-side (`tidySchema`): a field the parser knows only to refuse
   *  it; shown only when the file has it. */
  hidden?: boolean;
}

export interface SchemaNode {
  name: string;
  /** "" = top level; "stepper" = a child of `stepper`; "stepper/driver"
   *  the whole chain. */
  parent: string;
  repeat: Repeat;
  help: string;
  doc: string | null;
  args: Field[];
  props: Field[];
  /** Plain value children (`microsteps 16`). */
  values: Field[];
  children: string[];
  example: string;
  required: boolean;
  /** Takes children the schema does not list (a plugin's settings). */
  open?: boolean;
  /** Page-side (`tidySchema`): not offered to add (saved data a run
   *  writes, as `eddy-probe/calibration`). */
  hidden?: boolean;
}

export interface Schema {
  kind: 'printer' | 'board';
  version: string;
  nodes: SchemaNode[];
}

/** A board resource (`BoardResource` in `kiseki-api`; steppers, inputs
 *  and thermistors carry more). */
export interface Resource {
  name: string;
  kind?: string;
  connector?: string | null;
  pin?: string | null;
  [k: string]: unknown;
}

export interface BoardResources {
  id: string;
  path: string;
  name: string;
  vendor: string;
  revision: string;
  simulated: boolean;
  mcu: { chip: string; target: string | null; family: string | null; bootloader: string; bootloader_offset: number; flash_kib: number };
  links: { name: string; kind: string; connector: string | null }[];
  steppers: Resource[];
  heaters: Resource[];
  pwm_outputs: Resource[];
  thermistors: Resource[];
  rtds: Resource[];
  inputs: Resource[];
  outputs: Resource[];
  leds: Resource[];
  neopixels: Resource[];
  accelerometers: Resource[];
  storage: Resource[];
  buses: { name: string; kind: string }[];
  eddy_probes: Resource[];
  jumpers: { name: string; connects: string; to: string }[];
  headers: { name: string; label: string | null; pins: { number: number; kind: string; label: string | null; pin: string | null }[] }[];
}

/** `config.reload`'s result, with section 10's diagnostics (absent from
 *  a daemon before S1a). */
export type Reload = ReloadResult & { diagnostics?: Diagnostic[] };

/** The `data` of a `conflict` error. */
export interface ConflictData {
  /** The file as it is now ("" when it is gone). */
  text: string;
  /** Its hash; null when the file is gone. */
  hash: string | null;
}
