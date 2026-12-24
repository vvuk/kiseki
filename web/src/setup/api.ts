// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page's one door to the daemon: every `setup.*` method (and
// `config.reload`) goes through `SetupApi`. `WsSetupApi` sends them over
// the shared `ApiClient`; `mock.ts` answers the same methods in memory
// (dev builds, `?mock=1`). A difference between this and the daemon
// builders' API is adapted here and in `types.ts` only.
import { ApiFailure, type ApiClient } from '../lib/api/client';
import type {
  Backup,
  BoardResources,
  ChipInfo,
  ChipPins,
  ConflictData,
  Diagnostic,
  Edit,
  FileId,
  FileInfo,
  FileKind,
  OutlineResult,
  ReadResult,
  Reload,
  Schema,
  SetupState,
  ValidateResult,
  WriteResult,
} from './types';

export interface SetupApi {
  state(): Promise<SetupState>;
  files(): Promise<FileInfo[]>;
  /** A file, or one of its backups (`backup`: a name from `backups`).
   *  `from`: the file whose `include` names `id` (`include:<as written>`). */
  read(id: FileId, backup?: string, from?: FileId): Promise<ReadResult>;
  validate(target: FileId, drafts: Record<FileId, string>): Promise<ValidateResult>;
  write(id: FileId, text: string, baseHash: string | null, allowErrors?: boolean): Promise<WriteResult>;
  remove(id: FileId, baseHash: string | null): Promise<void>;
  backups(id: FileId): Promise<Backup[]>;
  outline(text: string, kind: FileKind): Promise<OutlineResult>;
  edit(text: string, edits: Edit[]): Promise<string>;
  schema(kind: 'printer' | 'board'): Promise<Schema>;
  boardResources(board: string, drafts?: Record<FileId, string>): Promise<BoardResources>;
  /** The chips a firmware is built for. */
  chips(): Promise<ChipInfo[]>;
  /** What Kiseki's tables know of a chip's pins. */
  chipPins(chip: string): Promise<ChipPins>;
  reload(): Promise<Reload>;
}

/** A refused or failed request, by code (`conflict`, `refused`, `state`,
 *  `too-large`, `bad-request`, `not-found`, `io`, ...). */
export class SetupError extends Error {
  constructor(
    public code: string,
    message: string,
    public data: unknown = undefined,
    /** Sent, but the answer was lost: the daemon may have acted. */
    public lost = false,
  ) {
    super(message);
    this.name = 'SetupError';
  }

  /** The current text and hash a `conflict` carries, or null. */
  get conflict(): ConflictData | null {
    if (this.code !== 'conflict') return null;
    const d = this.data as Partial<ConflictData> | undefined;
    // `hash` null: the file is gone (deleted since it was read).
    return d && typeof d.text === 'string' && (typeof d.hash === 'string' || d.hash === null) ? { text: d.text, hash: d.hash } : null;
  }

  /** The diagnostics a refused write carries in `data`, if any. */
  get diagnostics(): Diagnostic[] {
    const d = this.data as { diagnostics?: Diagnostic[] } | undefined;
    return Array.isArray(d?.diagnostics) ? d.diagnostics : [];
  }
}

export function asSetupError(e: unknown): SetupError {
  if (e instanceof SetupError) return e;
  if (e instanceof ApiFailure) return new SetupError(e.code, e.message, e.data, e.delivery === 'lost');
  return new SetupError('io', e instanceof Error ? e.message : String(e));
}

type Call = (method: string, params: unknown) => Promise<unknown>;

/** `SetupApi` over the daemon's WebSocket. */
export class WsSetupApi implements SetupApi {
  private send: Call;

  constructor(client: Pick<ApiClient, 'call'>) {
    // The `setup.*` methods are not in `$lib/api/types`' `Methods` yet.
    const call = client.call.bind(client) as unknown as Call;
    this.send = async (method, params) => {
      try {
        return await call(method, params);
      } catch (e) {
        throw asSetupError(e);
      }
    };
  }

  private async c<T>(method: string, params: unknown): Promise<T> {
    return (await this.send(method, params)) as T;
  }

  state(): Promise<SetupState> {
    return this.c('setup.state', {});
  }
  async files(): Promise<FileInfo[]> {
    return (await this.c<{ files: FileInfo[] }>('setup.files', {})).files;
  }
  read(id: FileId, backup?: string, from?: FileId): Promise<ReadResult> {
    return this.c('setup.read', { id, ...(backup === undefined ? {} : { backup }), ...(from === undefined ? {} : { from }) });
  }
  validate(target: FileId, drafts: Record<FileId, string>): Promise<ValidateResult> {
    return this.c('setup.validate', { target, drafts });
  }
  write(id: FileId, text: string, baseHash: string | null, allowErrors = false): Promise<WriteResult> {
    return this.c('setup.write', { id, text, base_hash: baseHash, allow_errors: allowErrors });
  }
  async remove(id: FileId, baseHash: string | null): Promise<void> {
    await this.c('setup.delete', { id, base_hash: baseHash });
  }
  async backups(id: FileId): Promise<Backup[]> {
    return (await this.c<{ backups: Backup[] }>('setup.backups', { id })).backups;
  }
  outline(text: string, kind: FileKind): Promise<OutlineResult> {
    return this.c('setup.outline', { text, kind });
  }
  async edit(text: string, edits: Edit[]): Promise<string> {
    return (await this.c<{ text: string }>('setup.edit', { text, edits })).text;
  }
  schema(kind: 'printer' | 'board'): Promise<Schema> {
    return this.c('setup.schema', { kind });
  }
  boardResources(board: string, drafts?: Record<FileId, string>): Promise<BoardResources> {
    return this.c('setup.board_resources', drafts ? { board, drafts } : { board });
  }
  async chips(): Promise<ChipInfo[]> {
    return (await this.c<{ chips: ChipInfo[] }>('setup.chips', {})).chips;
  }
  chipPins(chip: string): Promise<ChipPins> {
    return this.c('setup.chip_pins', { chip });
  }
  reload(): Promise<Reload> {
    return this.c('config.reload', {});
  }
}

/** The kind of file an id names. */
export function kindOf(id: FileId): FileKind {
  if (id === 'printer') return 'printer';
  const k = id.slice(0, id.indexOf(':'));
  return k === 'include' || k === 'board' || k === 'template' ? k : 'printer';
}

/** The schema a file is edited with. */
export function schemaKindOf(id: FileId): 'printer' | 'board' {
  return kindOf(id) === 'board' ? 'board' : 'printer';
}

/** A board id the daemon accepts for a new user board. */
export const BOARD_ID = /^[a-z0-9][a-z0-9.-]*$/;

/** What a file id is called on the page: `printer.kdl`, a board's id. */
export function fileLabel(id: FileId, info?: Pick<FileInfo, 'path'> | null): string {
  if (id === 'printer') return info?.path ? (info.path.split('/').pop() ?? 'printer.kdl') : 'printer.kdl';
  const rest = id.slice(id.indexOf(':') + 1);
  return kindOf(id) === 'board' ? `${rest}.board.kdl` : rest;
}

/** The validation a draft of `id` asks for: a board file alone, any other
 *  file through the printer config that includes it. */
export function validateTarget(id: FileId): FileId {
  return kindOf(id) === 'board' ? id : 'printer';
}
