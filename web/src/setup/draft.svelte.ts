// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// One file's draft: the text the editor holds, the file it came from, the
// daemon's outline of the text and its diagnostics. The tree, the form and
// the raw view are views of this one draft. Every structured change goes
// through `setup.edit` (the daemon rewrites the text, keeping comments and
// formatting); a typed change sets the text. The outline follows the text
// after `OUTLINE_MS`, the validation after `VALIDATE_MS` (the newest
// answer wins). An unsaved draft is kept in this tab's `sessionStorage`
// (keyed by file id) and offered back when the file is opened again.
import { schemaKindOf, SetupError, validateTarget, type SetupApi } from './api';
import { placeDiagnostics, type Placed } from './tree';
import type { Diagnostic, Edit, FileId, FileInfo, OutlineNode, ValidateSummary, WriteResult } from './types';

export const OUTLINE_MS = 150;
export const VALIDATE_MS = 400;
export const STORE_PREFIX = 'kiseki.setup.draft:';

export interface Stored {
  /** The hash of the file the draft was made from (null: a new file). */
  base_hash: string | null;
  text: string;
}

export type Storage = Pick<globalThis.Storage, 'getItem' | 'setItem' | 'removeItem'>;

function session(): Storage | null {
  try {
    return typeof sessionStorage === 'undefined' ? null : sessionStorage;
  } catch {
    return null;
  }
}

export function readStored(id: FileId, store: Storage | null = session()): Stored | null {
  try {
    const v = store?.getItem(STORE_PREFIX + id);
    if (!v) return null;
    const o = JSON.parse(v) as Stored;
    return typeof o.text === 'string' ? o : null;
  } catch {
    return null;
  }
}

export function writeStored(id: FileId, s: Stored | null, store: Storage | null = session()): void {
  try {
    if (s) store?.setItem(STORE_PREFIX + id, JSON.stringify(s));
    else store?.removeItem(STORE_PREFIX + id);
  } catch {
    // A full or missing storage: the draft lives only in this page.
  }
}

export class Draft {
  info = $state.raw<FileInfo | null>(null);
  /** The file's text and hash as last read or written (hash null: the
   *  file does not exist yet). */
  baseText = $state('');
  baseHash = $state<string | null>(null);
  text = $state('');
  loaded = $state(false);
  loadError = $state<string | null>(null);
  /** Opened with an unsaved draft from earlier in this tab. */
  restored = $state(false);
  /** The outline of `outlineText`; null while the text does not parse. */
  nodes = $state.raw<OutlineNode[] | null>(null);
  parseError = $state.raw<Diagnostic | null>(null);
  outlineText = $state('');
  diagnostics = $state.raw<Diagnostic[]>([]);
  summary = $state.raw<ValidateSummary | null>(null);
  loads = $state<boolean | null>(null);
  /** The text the diagnostics are for. */
  validatedText = $state<string | null>(null);
  validateError = $state<string | null>(null);
  /** An edit or save in flight. */
  busy = $state(false);

  private outlineTimer: ReturnType<typeof setTimeout> | null = null;
  private validateTimer: ReturnType<typeof setTimeout> | null = null;
  private outlineSeq = 0;
  private validateSeq = 0;

  constructor(
    private api: SetupApi,
    readonly id: FileId,
    private store: Storage | null = session(),
  ) {}

  get dirty(): boolean {
    return this.text !== this.baseText;
  }
  get writable(): boolean {
    return this.info?.writable ?? false;
  }
  /** The outline is of the current text (no change waiting). */
  get current(): boolean {
    return this.outlineText === this.text;
  }
  get validating(): boolean {
    return this.validatedText !== this.text;
  }
  get errors(): number {
    return this.diagnostics.filter((d) => d.severity === 'error').length;
  }
  get warnings(): number {
    return this.diagnostics.filter((d) => d.severity === 'warning').length;
  }
  /** The diagnostics placed on this draft's nodes. */
  get placed(): Placed[] {
    return placeDiagnostics(this.diagnostics, this.id, this.outlineText, this.nodes);
  }

  /** Read the file (a missing one is an empty new file) and take back a
   *  draft kept from before, or `seed` (a new printer, a copied board). */
  async open(seed?: string): Promise<void> {
    try {
      const r = await this.api.read(this.id);
      this.info = r.info;
      this.baseText = r.text;
      this.baseHash = r.info.exists ? r.hash : null;
    } catch (e) {
      const err = e instanceof SetupError ? e : null;
      if (err?.code !== 'not-found') {
        this.loadError = err?.message ?? String(e);
        return;
      }
      this.info = null;
      this.baseText = '';
      this.baseHash = null;
    }
    const kept = readStored(this.id, this.store);
    if (seed !== undefined) {
      this.text = seed;
      this.persist();
    } else if (kept && kept.text !== this.baseText) {
      this.text = kept.text;
      // Saving a draft made on an older file conflicts (the page shows both).
      this.baseHash = kept.base_hash;
      this.restored = true;
    } else {
      this.text = this.baseText;
      writeStored(this.id, null, this.store);
    }
    this.loaded = true;
    await this.refreshOutline();
    this.scheduleValidate(0);
  }

  /** A typed change (the raw view). */
  setText(t: string): void {
    if (t === this.text) return;
    this.text = t;
    this.persist();
    this.scheduleOutline();
    this.scheduleValidate();
  }

  /** Structured edits through the daemon. Throws a `SetupError`. */
  async edit(edits: Edit[]): Promise<void> {
    if (!edits.length) return;
    this.busy = true;
    try {
      const t = await this.api.edit(this.text, edits);
      this.text = t;
      this.persist();
      await this.refreshOutline();
      this.scheduleValidate();
    } finally {
      this.busy = false;
    }
  }

  revert(): void {
    this.text = this.baseText;
    this.baseHash = this.info?.exists ? (this.info.hash ?? this.baseHash) : this.baseHash;
    this.restored = false;
    writeStored(this.id, null, this.store);
    this.scheduleOutline(0);
    this.scheduleValidate(0);
  }

  /** Take another text as the draft (a backup, the file's current text
   *  after a conflict). `hash` given: that is now the file's text. */
  replace(text: string, hash?: string | null): void {
    if (hash !== undefined) {
      this.baseText = text;
      this.baseHash = hash;
    }
    this.text = text;
    this.persist();
    this.scheduleOutline(0);
    this.scheduleValidate(0);
  }

  /** Write the draft. `overHash`: write over the file with that hash (the
   *  user chose their draft after a conflict). Throws a `SetupError`. */
  async save(allowErrors: boolean, overHash?: string | null): Promise<WriteResult> {
    this.busy = true;
    try {
      const text = this.text;
      const r = await this.api.write(this.id, text, overHash !== undefined ? overHash : this.baseHash, allowErrors);
      this.info = r.info;
      this.baseText = text;
      this.baseHash = r.hash;
      this.restored = false;
      if (this.text === text) writeStored(this.id, null, this.store);
      if (r.diagnostics.length || this.validatedText !== text) {
        this.diagnostics = r.diagnostics;
        this.validatedText = text;
      }
      return r;
    } finally {
      this.busy = false;
    }
  }

  stop(): void {
    if (this.outlineTimer) clearTimeout(this.outlineTimer);
    if (this.validateTimer) clearTimeout(this.validateTimer);
    this.outlineSeq++;
    this.validateSeq++;
  }

  private persist(): void {
    writeStored(this.id, this.dirty ? { base_hash: this.baseHash, text: this.text } : null, this.store);
  }

  private scheduleOutline(ms = OUTLINE_MS): void {
    if (this.outlineTimer) clearTimeout(this.outlineTimer);
    this.outlineTimer = setTimeout(() => void this.refreshOutline(), ms);
  }

  scheduleValidate(ms = VALIDATE_MS): void {
    if (this.validateTimer) clearTimeout(this.validateTimer);
    this.validateTimer = setTimeout(() => void this.validate(), ms);
  }

  async refreshOutline(): Promise<void> {
    if (this.outlineTimer) clearTimeout(this.outlineTimer);
    this.outlineTimer = null;
    const seq = ++this.outlineSeq;
    const text = this.text;
    try {
      const r = await this.api.outline(text, this.info?.kind ?? (schemaKindOf(this.id) === 'board' ? 'board' : 'printer'));
      if (seq !== this.outlineSeq) return;
      if ('parse_error' in r) {
        this.nodes = null;
        this.parseError = r.parse_error;
      } else {
        this.nodes = r.nodes;
        this.parseError = null;
      }
      this.outlineText = text;
    } catch (e) {
      if (seq !== this.outlineSeq) return;
      this.nodes = null;
      this.parseError = { severity: 'error', file: this.id, path: '', line: null, col: null, message: `No outline: ${e instanceof Error ? e.message : String(e)}`, help: null };
      this.outlineText = text;
    }
  }

  async validate(): Promise<void> {
    if (this.validateTimer) clearTimeout(this.validateTimer);
    this.validateTimer = null;
    const seq = ++this.validateSeq;
    const text = this.text;
    try {
      const r = await this.api.validate(validateTarget(this.id), { [this.id]: text });
      if (seq !== this.validateSeq) return;
      this.diagnostics = r.diagnostics;
      this.summary = r.summary;
      this.loads = r.loads;
      this.validateError = null;
      this.validatedText = text;
    } catch (e) {
      if (seq !== this.validateSeq) return;
      this.validateError = e instanceof Error ? e.message : String(e);
      this.validatedText = text;
    }
  }
}
