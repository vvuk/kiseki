// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Files panel's state: the daemon's G-code files (`files.list`), the
// upload (`PUT /api/files/NAME`) and delete, on the app's connection.
import { FILES_PATH, MAX_UPLOAD, type ApiError, type FileInfo, type UploadResult } from '../api/types';
import { auth } from '../auth.svelte';
import { jobStatus, type Want } from '../api/objects';
import type { JobObj } from '../api/types';
import { describe, type App } from '../shell/app.svelte';

/** What the files model reads: the job's file. */
export const FILES_WANT: Want = { job: ['state', 'name'] };

/** What an upload sends: `fetch` in the page, a fake in tests. */
export type Put = (url: string, body: Blob) => Promise<{ ok: boolean; status: number; text(): Promise<string> }>;

const put: Put = (url, body) => fetch(url, { method: 'PUT', body });

export class FilesModel {
  files = $state.raw<FileInfo[]>([]);
  dir = $state('');
  /** The file being uploaded, if any. */
  uploading = $state<string | null>(null);
  private detach: (() => void) | null = null;

  constructor(
    readonly app: App,
    private putFile: Put = put,
    private authLost: () => void = () => auth.lost(),
  ) {}

  start(): void {
    if (this.detach) return;
    this.detach = this.app.attach({
      hello: () => void this.load(),
      // Another client uploaded or deleted a file: list again.
      event: (e) => {
        if (/^file .* (uploaded|deleted)/.test(e.message) && this.app.hello) void this.load();
      },
    }, FILES_WANT);
  }

  stop(): void {
    this.detach?.();
    this.detach = null;
  }

  async load(): Promise<void> {
    try {
      const f = await this.app.client.call('files.list', {});
      this.files = f.files;
      this.dir = f.dir;
    } catch {
      // Shown as an empty list; the next hello or a click loads again.
    }
  }

  /** Where the browser downloads file `name` from (the same port; the
   *  login cookie goes with it). */
  downloadUrl(name: string): string {
    return FILES_PATH + encodeURIComponent(name);
  }

  /** The running (or queued) job's file: not deletable, not replaceable. */
  get jobFile(): string | null {
    return jobStatus(this.app.objs.narrow(FILES_WANT).get<JobObj>('job'))?.name ?? null;
  }

  /** Upload `file` as `name` (`PUT /api/files/NAME` on the daemon's
   *  port); the list follows. A refusal lands in the app's `failure`. */
  async upload(file: Blob, name: string): Promise<UploadResult | null> {
    const what = `upload ${name}`;
    this.app.clearFailure(what);
    if (file.size > MAX_UPLOAD) {
      this.app.refuse(what, `too-large: ${file.size} bytes (at most ${MAX_UPLOAD})`);
      return null;
    }
    this.uploading = name;
    try {
      const r = await this.putFile(FILES_PATH + encodeURIComponent(name), file);
      const text = await r.text();
      if (!r.ok) {
        // The token was removed or the cookie is gone: the login follows.
        if (r.status === 401) this.authLost();
        let why = `HTTP ${r.status}`;
        try {
          const e = JSON.parse(text) as ApiError;
          why = `${e.code}: ${e.message}`;
        } catch {
          // Not an API error body.
        }
        this.app.refuse(what, why, 'refused');
        return null;
      }
      const u = JSON.parse(text) as UploadResult;
      await this.load();
      return u;
    } catch (e) {
      this.app.refuse(what, describe(e), 'unanswered');
      return null;
    } finally {
      this.uploading = null;
    }
  }

  /** Delete `name` from the daemon's G-code directory; the list follows. */
  async remove(name: string): Promise<boolean> {
    const r = await this.app.run('files.delete', { name });
    if (r) await this.load();
    return r !== null;
  }
}
