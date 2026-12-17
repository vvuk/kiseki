// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Firmware tab's door to the daemon: `setup.firmware.status` over the
// WebSocket, the request zip (`GET /api/firmware/request`) and the images
// upload (`PUT /api/firmware/images`) over plain HTTP with the session
// cookie. The mock (dev builds, `?mock=1`) answers in memory.
import type { ApiClient } from '../../lib/api/client';
import { asSetupError } from '../api';
import { httpProblem } from './logic';
import type { FirmwareImport, FirmwareStatus, FlashJob, FlashJobResult, FlashPlan } from './types';

export const REQUEST_PATH = '/api/firmware/request';
export const IMAGES_PATH = '/api/firmware/images';

export interface FirmwareApi {
  status(): Promise<FirmwareStatus>;
  /** The request zip's bytes. */
  request(): Promise<Blob>;
  /** Upload an images zip: what `ks-fw import` stored and refused. */
  upload(file: Blob): Promise<FirmwareImport>;
  /** `ks-fw flash --dry-run` for one device, run by the daemon. */
  plan(device: string): Promise<FlashPlan>;
  /** Flash one device as a job (answered once the tool runs). */
  start(device: string, planHash: string): Promise<FlashJob>;
  /** The job and its log from line `since` on. */
  job(since: number): Promise<FlashJobResult>;
  /** Cancel a job before its tool runs. */
  cancel(jobId: string): Promise<FlashJob>;
}

type Fetch = (url: string, init?: RequestInit) => Promise<Response>;

/** The daemon's firmware API. */
export class DaemonFirmwareApi implements FirmwareApi {
  constructor(
    private client: Pick<ApiClient, 'call'>,
    private fetchFn: Fetch = (u, i) => fetch(u, i),
  ) {}

  private async send<T>(method: string, params: unknown): Promise<T> {
    // `setup.*` methods are not in `$lib/api/types`' `Methods`.
    const call = this.client.call.bind(this.client) as unknown as (m: string, p: unknown) => Promise<unknown>;
    try {
      return (await call(method, params)) as T;
    } catch (e) {
      throw asSetupError(e);
    }
  }

  status(): Promise<FirmwareStatus> {
    return this.send('setup.firmware.status', {});
  }

  plan(device: string): Promise<FlashPlan> {
    return this.send('setup.flash.plan', { device });
  }

  start(device: string, planHash: string): Promise<FlashJob> {
    return this.send('setup.flash.start', { device, plan_hash: planHash });
  }

  job(since: number): Promise<FlashJobResult> {
    return this.send('setup.flash.job', { since });
  }

  cancel(jobId: string): Promise<FlashJob> {
    return this.send('setup.flash.cancel', { job_id: jobId });
  }

  async request(): Promise<Blob> {
    const r = await this.fetchFn(REQUEST_PATH, { credentials: 'same-origin' });
    if (!r.ok) throw new Error(httpProblem(r.status, r.statusText, await r.text()));
    return r.blob();
  }

  async upload(file: Blob): Promise<FirmwareImport> {
    const r = await this.fetchFn(IMAGES_PATH, {
      method: 'PUT',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/zip' },
      body: file,
    });
    const text = await r.text();
    // 200: every image stored; 422: some refused (the same body).
    if (r.status === 200 || r.status === 422) {
      try {
        return JSON.parse(text) as FirmwareImport;
      } catch {
        // fall through to the problem
      }
    }
    throw new Error(httpProblem(r.status, r.statusText, text));
  }
}

/** Save `blob` as a download named `name`. */
export function saveBlob(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}
