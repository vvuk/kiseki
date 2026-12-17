// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// An in-memory daemon for the Setup page: the section 10 methods over the
// repository's shipped printers and boards (dev builds only, `?mock=1`;
// tests). Files, backups, hashes, conflicts and refusals behave as the
// proposal says; the validation is `validate.ts`'s stand-in for the real
// loader, the outline and edits `kdl.ts`'s.
import { sha256 } from '@noble/hashes/sha2.js';
import { bytesToHex, utf8ToBytes } from '@noble/hashes/utils.js';
import { SetupError, type SetupApi } from '../api';
import { applyEdits, EditError, parseKdl } from './kdl';
import printerSchema from './fixtures/schema-printer.json';
import boardSchema from './fixtures/schema-board.json';
import skrMini from './fixtures/board-resources-skr-mini.json';
import { validateBoard, validatePrinter, type Lookup, type Source } from './validate';
import { Offsets } from '../text';
import { MAX_FILE } from '../limits';
import type { Backup, BoardResources, Edit, FileId, FileInfo, FileKind, OutlineResult, ReadResult, Reload, Resource, Schema, SetupState, ValidateResult, WriteResult } from '../types';
import type { Summary } from '../../lib/api/types';

export const CONFIG_DIR = '~/.config/kiseki';
export const PACKAGE_DIR = '/usr/share/kiseki/configs';
export const KEPT_BACKUPS = 20;

export type Scenario = 'missing' | 'empty' | 'errors' | 'ok';

interface MockFile {
  id: FileId;
  kind: FileKind;
  path: string;
  writable: boolean;
  text: string | null;
  title?: string;
}

export function hashOf(text: string): string {
  return bytesToHex(sha256(utf8ToBytes(text)));
}

function firstComment(text: string): string | undefined {
  const m = /^\s*\/\/\s*(.+)$/m.exec(text);
  return m ? m[1].trim() : undefined;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export interface MockOptions {
  scenario?: Scenario;
  /** Answer delay, ms (0 in tests). */
  latency?: number;
  /** The daemon's summary (to try refusals: `printing`). */
  summary?: Summary;
}

export class MockSetupApi implements SetupApi {
  store = new Map<FileId, MockFile>();
  backupStore = new Map<FileId, (Backup & { text: string })[]>();
  summary: Summary;
  private schemas: Record<'printer' | 'board', Schema>;
  private latency: number;
  private clock = Date.parse('2026-12-16T21:00:00Z');

  constructor(shipped: Record<string, string>, opts: MockOptions = {}) {
    this.latency = opts.latency ?? 40;
    const printers = Object.entries(shipped).filter(([p]) => p.startsWith('printers/'));
    const boards = Object.entries(shipped).filter(([p]) => p.startsWith('boards/') && p.endsWith('.board.kdl'));
    // The daemon's own schema (`setup.schema` of the S1b branch, saved
    // as JSON): the mock's forms are the real ones.
    this.schemas = { printer: printerSchema as Schema, board: boardSchema as Schema };
    for (const [p, text] of printers) {
      const name = p.slice('printers/'.length).replace(/\.kdl$/, '');
      this.put({ id: `template:${name}`, kind: 'template', path: `${PACKAGE_DIR}/${p}`, writable: false, text, title: firstComment(text) });
    }
    for (const [p, text] of boards) {
      const id = p.slice('boards/'.length).replace(/\.board\.kdl$/, '');
      const name = /^\s*name\s+"([^"]*)"/m.exec(text)?.[1];
      this.put({ id: `board:${id}`, kind: 'board', path: `${PACKAGE_DIR}/${p}`, writable: false, text, title: name });
    }
    const scenario = opts.scenario ?? 'missing';
    const ender = shipped['printers/ender3-skr-mini-eddy.kdl'] ?? 'format-version 1\n';
    let printer: string | null = null;
    if (scenario === 'empty') printer = '';
    if (scenario === 'errors') printer = withErrors(ender);
    if (scenario === 'ok') {
      printer = OK_PRINTER;
      const inc = 'printers/ender3-skr-mini-eddy.kdl';
      this.put({ id: `include:${inc}`, kind: 'include', path: `${PACKAGE_DIR}/${inc}`, writable: false, text: ender });
      this.put({ id: 'board:my-skr-mini-e3', kind: 'board', path: `${CONFIG_DIR}/boards/my-skr-mini-e3.board.kdl`, writable: true, text: USER_BOARD, title: 'SKR Mini E3 V3.0, BLTouch on PROBE' });
    }
    this.put({ id: 'printer', kind: 'printer', path: `${CONFIG_DIR}/printer.kdl`, writable: true, text: printer });
    this.summary = opts.summary ?? (scenario === 'ok' ? 'idle' : 'config-error');
    if (scenario === 'ok' || scenario === 'errors') this.backup('printer', printer!);
  }

  private put(f: MockFile) {
    this.store.set(f.id, f);
  }

  private async wait<T>(f: () => T): Promise<T> {
    if (this.latency) await sleep(this.latency * (0.5 + Math.random()));
    return f();
  }

  private info(f: MockFile): FileInfo {
    const exists = f.text !== null;
    return {
      id: f.id,
      kind: f.kind,
      path: f.path,
      writable: f.writable,
      exists,
      size: exists ? utf8ToBytes(f.text!).length : null,
      hash: exists ? hashOf(f.text!) : null,
      ...(f.title ? { title: f.title } : {}),
    };
  }

  private file(id: FileId): MockFile {
    const f = this.store.get(id);
    if (f) return f;
    // A new user board or include may be written; reading one is `not-found`.
    if (/^board:[a-z0-9][a-z0-9.-]*$/.test(id)) return { id, kind: 'board', path: `${CONFIG_DIR}/boards/${id.slice(6)}.board.kdl`, writable: true, text: null };
    throw new SetupError('not-found', `no file \`${id}\``);
  }

  private lookup(drafts: Record<FileId, string>): Lookup {
    const textOf = (id: FileId): string | null => drafts[id] ?? this.store.get(id)?.text ?? null;
    const src = (id: FileId): Source | null => {
      const t = textOf(id);
      return t === null ? null : { id, path: this.store.get(id)?.path ?? id, text: t };
    };
    return {
      include: (name) => {
        const k = `include:${name}`;
        if (this.store.has(k) || drafts[k] !== undefined) return src(k);
        const t = this.store.get(`template:${name.replace(/^printers\//, '').replace(/\.kdl$/, '')}`);
        return t?.text != null ? { id: k, path: `${PACKAGE_DIR}/${name}`, text: t.text } : null;
      },
      board: (id) => src(`board:${id}`),
      schema: (k) => this.schemas[k],
    };
  }

  state(): Promise<SetupState> {
    return this.wait(() => {
      const p = this.store.get('printer')!;
      const v = p.text === null ? null : validatePrinter({ id: 'printer', path: p.path, text: p.text }, this.lookup({}));
      const kind = p.text === null ? 'missing' : !p.text.trim() || /^\s*(format-version\s+\d+\s*)?$/.test(stripComments(p.text)) ? 'empty' : v!.loads ? 'ok' : 'errors';
      if (kind !== 'ok' && this.summary !== 'printing' && this.summary !== 'paused') this.summary = 'config-error';
      return {
        config: { kind, file: 'printer', path: p.path, diagnostics: kind === 'errors' ? v!.diagnostics : [] },
        summary: this.summary,
        writable: !['printing', 'paused'].includes(this.summary),
        why_not: ['printing', 'paused'].includes(this.summary) ? `the printer is ${this.summary}` : null,
        user_board_dir: `${CONFIG_DIR}/boards`,
        fw_tool: false,
        default_password: kind !== 'ok',
      };
    });
  }

  files_(): FileInfo[] {
    return [...this.store.values()].filter((f) => f.kind !== 'include' || this.included(f.id)).map((f) => this.info(f));
  }

  private included(id: FileId): boolean {
    const t = this.store.get('printer')?.text ?? '';
    return t.includes(`"${id.slice('include:'.length)}"`);
  }

  files(): Promise<FileInfo[]> {
    return this.wait(() => this.files_());
  }

  read(id: FileId, backup?: string): Promise<ReadResult> {
    return this.wait(() => {
      const f = this.file(id);
      if (backup !== undefined) {
        const b = (this.backupStore.get(id) ?? []).find((x) => x.name === backup);
        if (!b) throw new SetupError('not-found', `no backup \`${backup}\` of \`${id}\``);
        return { info: this.info(f), text: b.text, hash: hashOf(b.text) };
      }
      if (f.text === null) throw new SetupError('not-found', `\`${f.path}\` does not exist`);
      return { info: this.info(f), text: f.text, hash: hashOf(f.text) };
    });
  }

  validate(target: FileId, drafts: Record<FileId, string>): Promise<ValidateResult> {
    return this.wait(() => this.validateNow(target, drafts));
  }

  private validateNow(target: FileId, drafts: Record<FileId, string>): ValidateResult {
    const look = this.lookup(drafts);
    if (target.startsWith('board:')) {
      const text = drafts[target] ?? this.store.get(target)?.text;
      if (text == null) throw new SetupError('bad-request', `no file \`${target}\``);
      return validateBoard({ id: target, path: this.file(target).path, text }, look);
    }
    if (target !== 'printer') throw new SetupError('bad-request', `\`${target}\` is not validated alone: validate \`printer\``);
    const text = drafts.printer ?? this.store.get('printer')?.text ?? '';
    return validatePrinter({ id: 'printer', path: this.store.get('printer')!.path, text }, look);
  }

  write(id: FileId, text: string, baseHash: string | null, allowErrors = false): Promise<WriteResult> {
    return this.wait(() => {
      const f = this.file(id);
      if (['printing', 'paused'].includes(this.summary)) throw new SetupError('state', `refused while ${this.summary}: a file changed under a print would be loaded by the next reload`);
      if (!f.writable) throw new SetupError('refused', `\`${f.path}\` is read-only (shipped with Kiseki)`);
      if (utf8ToBytes(text).length > MAX_FILE) throw new SetupError('too-large', `the file is over ${MAX_FILE / 1024} KiB`);
      const cur = f.text === null ? null : hashOf(f.text);
      if (cur !== baseHash) {
        throw new SetupError('conflict', f.text === null ? `\`${f.path}\` was removed since it was read` : `\`${f.path}\` changed since it was read`, { text: f.text ?? '', hash: cur });
      }
      const v = this.validateNow(id.startsWith('board:') ? id : 'printer', { [id]: text });
      const errors = v.diagnostics.filter((d) => d.severity === 'error');
      if (errors.length && !allowErrors) throw new SetupError('bad-request', `the draft has ${errors.length} error${errors.length === 1 ? '' : 's'}: write it with allow_errors`, { diagnostics: v.diagnostics });
      const backup = f.text !== null ? this.backup(id, f.text) : null;
      f.text = text;
      this.store.set(id, f);
      return { info: this.info(f), hash: hashOf(text), diagnostics: v.diagnostics, backup };
    });
  }

  private backup(id: FileId, text: string): string {
    this.clock += 60_000;
    const time = new Date(this.clock).toISOString();
    const name = time.replace(/[:.]/g, '-');
    const list = this.backupStore.get(id) ?? [];
    list.unshift({ name, time, size: utf8ToBytes(text).length, text });
    this.backupStore.set(id, list.slice(0, KEPT_BACKUPS));
    return name;
  }

  remove(id: FileId, baseHash: string | null): Promise<void> {
    return this.wait(() => {
      const f = this.file(id);
      if (!f.writable || f.kind === 'printer') throw new SetupError('refused', 'only your own boards and includes can be deleted');
      if (f.text !== null && hashOf(f.text) !== baseHash) throw new SetupError('conflict', 'changed since it was read', { text: f.text, hash: hashOf(f.text) });
      if (f.text !== null) this.backup(id, f.text);
      this.store.delete(id);
    });
  }

  backups(id: FileId): Promise<Backup[]> {
    return this.wait(() => (this.backupStore.get(id) ?? []).map(({ name, time, size }) => ({ name, time, size })));
  }

  outline(text: string, _kind: FileKind): Promise<OutlineResult> {
    return this.wait(() => {
      const r = parseKdl(text);
      if ('nodes' in r) return { nodes: r.nodes };
      const o = new Offsets(text);
      const line = o.line(r.error.index);
      return { parse_error: { severity: 'error', file: null, path: '', line, col: o.col(r.error.index), message: r.error.message, help: null } };
    });
  }

  edit(text: string, edits: Edit[]): Promise<string> {
    return this.wait(() => {
      try {
        return applyEdits(text, edits);
      } catch (e) {
        if (e instanceof EditError) throw new SetupError('bad-request', e.message);
        throw e;
      }
    });
  }

  schema(kind: 'printer' | 'board'): Promise<Schema> {
    return this.wait(() => this.schemas[kind]);
  }

  boardResources(board: string, drafts: Record<FileId, string> = {}): Promise<BoardResources> {
    return this.wait(() => {
      const t = drafts[`board:${board}`] ?? this.store.get(`board:${board}`)?.text;
      if (t == null) throw new SetupError('not-found', `no board \`${board}\``);
      if (board === skrMini.id && !drafts[`board:${board}`]) return skrMini as BoardResources;
      return resources(board, t, this.store.get(`board:${board}`)?.path ?? '');
    });
  }

  reload(): Promise<Reload> {
    return this.wait(() => {
      if (['printing', 'paused'].includes(this.summary)) throw new SetupError('state', `refused while ${this.summary}`);
      const p = this.store.get('printer')!;
      if (p.text === null) return { outcome: 'invalid', errors: ['no config file'], output: [], machine: null, diagnostics: [] };
      const v = validatePrinter({ id: 'printer', path: p.path, text: p.text }, this.lookup({}));
      if (!v.loads) return { outcome: 'invalid', errors: v.diagnostics.map(fmt), output: [], machine: null, diagnostics: v.diagnostics };
      this.summary = 'idle';
      return { outcome: 'reloaded', errors: v.diagnostics.map(fmt), output: [], machine: 'idle', diagnostics: v.diagnostics };
    });
  }

  /** Change a file behind the page's back (to try the conflict view). */
  touch(id: FileId): void {
    const f = this.store.get(id);
    if (f && f.text !== null) f.text += `\n// changed elsewhere at ${new Date().toISOString()}\n`;
  }
}

function fmt(d: { path: string; line: number | null; col: number | null; message: string }): string {
  return `${d.path}${d.line ? `:${d.line}:${d.col ?? 1}` : ''}: ${d.message}`;
}

function stripComments(t: string): string {
  return t.replace(/\/\/.*$/gm, '').replace(/\/\*[\s\S]*?\*\//g, '');
}

/** A board's resources read from its own nodes (not its `based-on`
 *  base): enough for the mock. */
function resources(id: string, text: string, path: string): BoardResources {
  const r = parseKdl(text);
  const nodes = 'nodes' in r ? r.nodes : [];
  const str = (v: unknown) => (v === undefined || v === null ? null : String(v));
  const of = (k: string): Resource[] =>
    nodes
      .filter((n) => n.name === k)
      .map((n) => ({ name: String(n.args[0]?.value ?? ''), kind: k, connector: str(n.props.find((p) => p.key === 'connector')?.value), pin: str(n.props.find((p) => p.key === 'pin')?.value) }));
  const mcu = nodes.find((n) => n.name === 'mcu');
  const board = nodes.find((n) => n.name === 'board')?.children ?? [];
  const val = (k: string) => str(board.find((c) => c.name === k)?.args[0]?.value) ?? '';
  return {
    id,
    path,
    name: val('name') || id,
    vendor: val('vendor'),
    revision: val('revision'),
    simulated: false,
    mcu: { chip: String(mcu?.args[0]?.value ?? ''), target: null, family: null, bootloader: String(mcu?.children?.find((c) => c.name === 'bootloader')?.args[0]?.value ?? 'none'), bootloader_offset: 0, flash_kib: Number(mcu?.children?.find((c) => c.name === 'flash-kib')?.args[0]?.value ?? 0) },
    links: nodes.filter((n) => n.name === 'link').map((n) => ({ name: String(n.args[0]?.value), kind: String(n.children?.[0]?.name ?? ''), connector: null })),
    steppers: of('stepper'),
    heaters: of('heater'),
    pwm_outputs: of('pwm-output'),
    thermistors: of('thermistor'),
    rtds: of('rtd'),
    inputs: of('input'),
    outputs: of('output'),
    leds: of('led'),
    neopixels: of('neopixel'),
    accelerometers: of('accelerometer'),
    storage: [...of('eeprom'), ...of('sd-card')],
    buses: nodes.filter((n) => n.name.endsWith('-bus')).map((n) => ({ name: String(n.args[0]?.value), kind: n.name })),
    eddy_probes: of('eddy-probe'),
    jumpers: nodes.filter((n) => n.name === 'jumper').map((n) => ({ name: String(n.args[0]?.value), connects: String(n.props.find((p) => p.key === 'connects')?.value ?? ''), to: String(n.props.find((p) => p.key === 'to')?.value ?? '') })),
    headers: nodes.filter((n) => n.name === 'header').map((n) => ({ name: String(n.args[0]?.value), label: null, pins: [] })),
  };
}

/** The shipped Ender 3 config with two mistakes (a socket typo, the Z
 *  axis left out): the "config has errors" state. */
function withErrors(text: string): string {
  let t = text.replace('motor="main:Z"', 'motor="main:Z2"');
  const r = parseKdl(t);
  if ('nodes' in r) {
    const k = r.nodes.findIndex((n) => n.name === 'axis' && n.args[0]?.value === 'z');
    if (k >= 0) t = applyEdits(t, [{ op: 'remove-node', node: [k] }]);
  }
  return t;
}

const OK_PRINTER = `// The Ender 3 in the workshop: the shipped config, with this printer's
// own values over it.
format-version 1
include "printers/ender3-skr-mini-eddy.kdl"

device "main" {
    link "usb" id="jv4d97r6md1r"
}

device "eddy" {
    link "usb" id="eddy"
}

axis "z" {
    homing {
        xy-position 117.5 117.5
    }
}

eddy-probe "probe" {
    offset x=-40 y=-10
    calibration-xy 117.5 117.5
}
`;

const USER_BOARD = `// The SKR Mini E3 V3.0 with a BLTouch on the PROBE header.
format-version 1
based-on "btt-skr-mini-e3-v3.0"

board {
    name "SKR Mini E3 V3.0, BLTouch on PROBE"
}

remove input "Z-STOP"
input "PROBE-IN" pin="PC14" external-pull="up" connector="PROBE"
output "PROBE-SERVO" pin="PA1"
`;
