// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page's connection and what it knows of the daemon: the
// config state, the files, the schemas. One `ApiClient` of its own (the
// printer page's `App` is not loaded here), or the mock in a dev build.
import { ApiClient, apiProblem, type Link } from '../lib/api/client';
import { asSetupError, WsSetupApi, type SetupApi } from './api';
import { tidySchema } from './tree';
import type { BoardResources, ChipInfo, ChipPins, FileId, FileInfo, Schema, SetupState } from './types';

const POLL_MS = 2000;

export class Session {
  api: SetupApi;
  /** The real connection (null with the mock). */
  client: ApiClient | null = null;
  link = $state<Link>('connecting');
  /** Why this page cannot use the daemon (an API version mismatch). */
  problem = $state<string | null>(null);
  state = $state.raw<SetupState | null>(null);
  files = $state.raw<FileInfo[]>([]);
  /** The last failure to read the state or the files. */
  error = $state<string | null>(null);
  /** Why the printer is not up (the daemon's `last_error`), while its
   *  config loads and it is not idle; else null. */
  lastError = $state<string | null>(null);
  private poll: ReturnType<typeof setInterval> | null = null;
  /** Bumped on every (re)connection: open editors read again. */
  epoch = $state(0);
  readonly mock: boolean;
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a cache, not shown
  private schemas = new Map<string, Promise<Schema>>();
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a cache, not shown
  private boards = new Map<string, Promise<BoardResources>>();
  private chipList: Promise<ChipInfo[]> | null = null;
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a cache, not shown
  private pinTables = new Map<string, Promise<ChipPins>>();
  /** Text to open a file's editor with (a new printer, a copied board). */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- read once, not shown
  private seeds = new Map<FileId, string>();

  constructor(api: SetupApi | null, opts: { onClosed?: () => void } = {}) {
    if (api) {
      this.api = api;
      this.mock = true;
      this.link = 'open';
      return;
    }
    this.mock = false;
    this.client = new ApiClient({
      hello: (h) => {
        this.problem = apiProblem(h);
        this.schemas.clear();
        this.boards.clear();
        this.chipList = null;
        this.pinTables.clear();
        this.epoch++;
        void this.refresh();
      },
      note: () => {},
      change: () => {
        this.link = this.client!.link;
      },
      closed: () => opts.onClosed?.(),
    });
    this.api = new WsSetupApi(this.client);
  }

  start(): void {
    if (this.client) this.client.start();
    else {
      this.epoch++;
      void this.refresh();
    }
    // The daemon has no topic for its config state: ask again every few
    // seconds (a printer coming up, a file changed in a terminal).
    this.poll ??= setInterval(() => {
      if (this.link === 'open' && (typeof document === 'undefined' || document.visibilityState !== 'hidden')) void this.refreshState();
    }, POLL_MS);
  }

  stop(): void {
    if (this.poll) clearInterval(this.poll);
    this.poll = null;
    this.client?.stop();
  }

  /** The config state alone (the poll), with why the printer is not up. */
  async refreshState(): Promise<void> {
    try {
      const s = await this.api.state();
      this.state = s;
      this.error = null;
      await this.readLastError(s);
    } catch {
      // The next poll or refresh tries again; a lost link shows in the pill.
    }
  }

  private async readLastError(s: SetupState): Promise<void> {
    const down = s.config.kind === 'ok' && ['no-device', 'faulted', 'shutdown'].includes(s.summary);
    if (!down || !this.client) {
      this.lastError = null;
      return;
    }
    try {
      this.lastError = (await this.client.call('state.get', {})).last_error ?? null;
    } catch {
      this.lastError = null;
    }
  }

  async refresh(): Promise<void> {
    try {
      const [s, f] = await Promise.all([this.api.state(), this.api.files()]);
      this.state = s;
      this.files = f;
      this.error = null;
      await this.readLastError(s);
    } catch (e) {
      const err = asSetupError(e);
      // A daemon older than Setup does not know its methods.
      this.error = err.code === 'unknown-method' ? 'this daemon does not offer Setup (it is older than this page).' : err.message;
    }
  }

  schema(kind: 'printer' | 'board'): Promise<Schema> {
    let p = this.schemas.get(kind);
    if (!p) {
      p = this.api.schema(kind).then(tidySchema);
      p.catch(() => this.schemas.delete(kind));
      this.schemas.set(kind, p);
    }
    return p;
  }

  /** A board's resources (`setup.board_resources`), cached for the
   *  connection. */
  boardResources(board: string): Promise<BoardResources> {
    let p = this.boards.get(board);
    if (!p) {
      p = this.api.boardResources(board);
      p.catch(() => this.boards.delete(board));
      this.boards.set(board, p);
    }
    return p;
  }

  /** The chips a firmware is built for, cached for the connection. */
  chips(): Promise<ChipInfo[]> {
    if (!this.chipList) {
      const p = this.api.chips();
      p.catch(() => {
        if (this.chipList === p) this.chipList = null;
      });
      this.chipList = p;
    }
    return this.chipList;
  }

  /** What the tables know of a chip's pins, cached per chip name. */
  chipPins(chip: string): Promise<ChipPins> {
    const k = chip.toUpperCase();
    let p = this.pinTables.get(k);
    if (!p) {
      p = this.api.chipPins(chip);
      p.catch(() => this.pinTables.delete(k));
      this.pinTables.set(k, p);
    }
    return p;
  }

  /** Forget the cached resources of a board (its file was saved). */
  forgetBoard(board: string): void {
    this.boards.delete(board);
  }

  info(id: FileId): FileInfo | null {
    return this.files.find((f) => f.id === id) ?? null;
  }

  seed(id: FileId, text: string): void {
    this.seeds.set(id, text);
  }

  /** The seed for a file's editor, once. */
  takeSeed(id: FileId): string | undefined {
    const s = this.seeds.get(id);
    this.seeds.delete(id);
    return s;
  }
}
