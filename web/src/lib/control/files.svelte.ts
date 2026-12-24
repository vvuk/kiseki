// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The state of the Files panel and of the Job panel's upload: the
// daemon's G-code files (the `files` object while the panel's
// subscription serves it, else `files.list` on every hello, after an
// upload or delete and on Refresh), the upload (`PUT /api/files/NAME`,
// with its progress) and delete, on the app's connection.
import { FILES_PATH, MAX_UPLOAD, type ApiError, type FileInfo, type UploadResult } from '../api/types';
import { auth } from '../auth.svelte';
import { jobStatus, type Want } from '../api/objects';
import type { FilesObj, JobObj } from '../api/types';
import { describe, type App } from '../shell/app.svelte';

/** What the files model reads: the job's file and the file list. */
export const FILES_WANT: Want = { job: ['state', 'name'], files: null };

/** What an upload sends: an `XMLHttpRequest` in the page (it reports
 *  the bytes sent; `fetch` does not), a fake in tests. */
export type Put = (url: string, body: Blob, progress?: (sent: number, total: number) => void, signal?: AbortSignal) => Promise<{ ok: boolean; status: number; text(): Promise<string> }>;

const xhrPut: Put = (url, body, progress, signal) =>
  new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    signal?.addEventListener('abort', () => x.abort());
    x.open('PUT', url);
    x.upload.onprogress = (e) => progress?.(e.loaded, e.lengthComputable ? e.total : body.size);
    x.onload = () => resolve({ ok: x.status >= 200 && x.status < 300, status: x.status, text: async () => String(x.responseText ?? '') });
    x.onerror = () => reject(new Error('the upload failed: no answer (connection lost?)'));
    x.onabort = () => reject(new Error('the upload was stopped'));
    x.send(body);
  });

/** How the panel's model uploads (tests replace `put`). */
export const transport: { put: Put } = { put: xhrPut };
const put: Put = (url, body, progress, signal) => transport.put(url, body, progress, signal);

const ENDED = new Set(['done', 'cancelled', 'failed']);

export class FilesModel {
  files = $state.raw<FileInfo[]>([]);
  dir = $state('');
  /** The file being uploaded, if any. */
  uploading = $state<string | null>(null);
  /** The upload's bytes sent and total (null: none running). */
  progress = $state<{ sent: number; total: number } | null>(null);
  /** The name of this model's last upload (its failure is the one the
   *  panel shows), null before the first. */
  lastUpload = $state<string | null>(null);
  /** The last upload was stopped by the user (not a failure). */
  stopped = $state<string | null>(null);
  private ctl: AbortController | null = null;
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

  /** The `files` object while the subscription serves it (with a list):
   *  the list follows the daemon, no Refresh needed. */
  get served(): FilesObj | null {
    const f = this.app.objs.narrow(FILES_WANT).get<FilesObj>('files');
    return f && Array.isArray(f.files) ? f : null;
  }

  /** The list shown: the object's while served, else the last read. */
  get list(): FileInfo[] {
    return this.served?.files ?? this.files;
  }

  /** The directory shown. */
  get where(): string {
    return this.served?.dir ?? this.dir;
  }

  /** The file of the job that has not ended (the daemon refuses an
   *  upload over it and its deletion): not deletable, not replaceable.
   *  A finished job's file is free again. */
  get jobFile(): string | null {
    const j = jobStatus(this.app.objs.narrow(FILES_WANT).get<JobObj>('job'));
    return j && !ENDED.has(j.state) ? j.name : null;
  }

  /** The job's state in a word for its file's mark ("printing" while
   *  running, else the state: "paused", "pausing", "cancelling"). */
  get jobWord(): string {
    const st = jobStatus(this.app.objs.narrow(FILES_WANT).get<JobObj>('job'))?.state ?? 'running';
    return st === 'running' ? 'printing' : st;
  }

  /** Upload `file` as `name` (`PUT /api/files/NAME` on the daemon's
   *  port); the list follows. A refusal lands in the app's `failure`. */
  async upload(file: Blob, name: string): Promise<UploadResult | null> {
    const what = `upload ${name}`;
    // A new upload supersedes every earlier upload's failure (they are
    // about other files or an older try of this one).
    for (const f of this.app.failures) if (f.method.startsWith('upload ')) this.app.clearFailure(f.method);
    this.lastUpload = name;
    this.stopped = null;
    if (file.size > MAX_UPLOAD) {
      this.app.refuse(what, `too-large: ${file.size} bytes (at most ${MAX_UPLOAD})`);
      return null;
    }
    this.uploading = name;
    this.progress = { sent: 0, total: file.size };
    const ctl = new AbortController();
    this.ctl = ctl;
    try {
      const r = await this.putFile(FILES_PATH + encodeURIComponent(name), file, (sent, total) => (this.progress = { sent, total }), ctl.signal);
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
      // Not awaited: the upload is over, Stop must not outlive it.
      void this.load();
      return u;
    } catch (e) {
      // Stopped by the user: not a failure (the daemon keeps nothing of a
      // partial upload).
      if (ctl.signal.aborted) this.stopped = name;
      else this.app.refuse(what, describe(e), 'unanswered');
      return null;
    } finally {
      this.uploading = null;
      this.progress = null;
      this.ctl = null;
    }
  }

  /** Stop the upload under way (nothing when none runs). */
  stopUpload(): void {
    this.ctl?.abort();
  }

  /** Forget how the last upload ended (nothing while one runs). */
  forget(): void {
    if (this.uploading) return;
    this.lastUpload = null;
    this.stopped = null;
  }

  /** Delete `name` from the daemon's G-code directory; the list follows. */
  async remove(name: string): Promise<boolean> {
    const r = await this.app.run('files.delete', { name });
    if (r) await this.load();
    return r !== null;
  }
}
