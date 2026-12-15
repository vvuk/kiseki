// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Objects panel's state: the running job's labelled objects
// (`job.objects`), the pick and its exclusion (`job.exclude_object`), on
// the app's connection. The excluded set and the current object come
// from the `job` object, not from here.
import type { Link } from '../api/client';
import { jobStatus, type Want } from '../api/objects';
import type { JobObj, JobObjectsResult, JobStatus } from '../api/types';
import { describe, type App } from '../shell/app.svelte';

/** The objects the Objects panel follows. */
export const EXCLUDE_WANT: Want = { job: null };

export class ExcludeModel {
  /** The connection's link (mirrored as state). */
  link = $state<Link>('connecting');
  /** The running job's objects (outlines, bed) as `job.objects` last
   *  answered; null with no job or no labels. */
  objects = $state.raw<JobObjectsResult | null>(null);
  /** The object picked on the plate or in the list, with the job
   *  identifier of the `job.objects` reply it was picked from: the pair
   *  the exclusion request carries, and nothing else. */
  private pick = $state.raw<{ name: string; job: string | null } | null>(null);
  /** The last refusal of an exclusion or of the list read. */
  objectsError = $state<string | null>(null);
  /** A pick dropped because of what happened meanwhile (shown briefly). */
  objectsNotice = $state<string | null>(null);
  /** An exclusion request is in flight. */
  excluding = $state(false);
  /** What the list was last fetched for: job id and object count. */
  private objectsKey: string | null = null;
  private objectsSeq = 0;
  /** The pick of the request in flight. */
  private inflight: object | null = null;
  private seen: unknown = null;
  private detach: (() => void) | null = null;

  constructor(readonly app: App) {}

  start(): void {
    if (this.detach) return;
    this.detach = this.app.attach(
      {
        hello: () => {
          // The objects that follow say what to fetch again.
          this.objectsKey = null;
        },
        change: () => {
          this.link = this.app.link;
        },
        objects: () => this.onObjects(),
      },
      EXCLUDE_WANT,
    );
  }

  stop(): void {
    this.detach?.();
    this.detach = null;
  }

  /** The job as the pages show it (null: no job). */
  get job(): JobStatus | null {
    return jobStatus(this.app.objs.narrow(EXCLUDE_WANT).get<JobObj>('job'));
  }

  private onObjects(): void {
    const v = this.app.objs;
    if (v === this.seen) return;
    this.seen = v;
    this.followObjects(this.job);
    this.dropExcludedPick(this.job);
  }

  /** The picked name, only while it belongs to the displayed list: a pick
   *  whose job identifier is not the list's can never be confirmed. */
  get selected(): string | null {
    const p = this.pick;
    return p && this.objects && p.job === this.objects.job ? p.name : null;
  }

  /** The job identifier of the pushed status (null without one). */
  private get stateJob(): string | null {
    return this.job?.id ?? null;
  }

  /** Fetch `job.objects` when a job with labels starts or its job
   *  identifier or object count changes; drop it when there is none. No
   *  timer: the excluded set and the current object follow the state.
   *  A change of job identifier clears the list, the pick and the notices
   *  at once, before the new reply: the old plate is never shown with the
   *  new job's flags. */
  private followObjects(j: JobStatus | null): void {
    const key = j && j.object_count > 0 ? `${j.id ?? ''}|${j.object_count}` : null;
    if (key === this.objectsKey) return;
    const jobChanged = key === null || this.objectsKey === null || key.split('|')[0] !== this.objectsKey.split('|')[0];
    this.objectsKey = key;
    if (jobChanged) {
      this.pick = null;
      this.objects = null;
      this.objectsError = null;
      this.objectsNotice = null;
      this.objectsSeq++;
    }
    if (key === null) {
      this.objectsSeq++;
      this.objects = null;
      return;
    }
    void this.loadObjects();
  }

  /** Another client excluded the picked object: drop the pick. */
  private dropExcludedPick(j: JobStatus | null): void {
    const p = this.pick;
    if (!p || p === this.inflight) return;
    if (j?.excluded_objects.includes(p.name)) {
      this.pick = null;
      this.objectsNotice = `${p.name} was excluded meanwhile: nothing to confirm.`;
    }
  }

  async loadObjects(): Promise<void> {
    const seq = ++this.objectsSeq;
    try {
      const r = await this.app.client.call('job.objects', {});
      if (seq !== this.objectsSeq) return;
      // A reply for another job than the pushed status's is never shown.
      if (r.job !== this.stateJob) return;
      this.objects = r;
      const p = this.pick;
      if (p && p !== this.inflight) {
        const gone = p.job !== r.job || !r.objects.some((o) => o.name === p.name);
        const out = this.job?.excluded_objects.includes(p.name);
        if (gone || out) {
          this.pick = null;
          this.objectsNotice = `${p.name} is no longer on the plate: nothing to confirm.`;
        }
      }
    } catch (e) {
      if (seq !== this.objectsSeq) return;
      // The job ended between the state and the read: nothing to show.
      this.objects = null;
      this.pick = null;
      this.objectsError = `job.objects: ${describe(e)}`;
    }
  }

  /** Pick `name` (an object of the displayed list that is not excluded)
   *  for the confirm step; null cancels. */
  selectObject(name: string | null): void {
    if (name === null) {
      this.pick = null;
      return;
    }
    const list = this.objects;
    if (!list || list.job !== this.stateJob) return;
    if (!list.objects.some((o) => o.name === name)) return;
    if (this.job?.excluded_objects.includes(name)) return;
    this.objectsNotice = null;
    this.pick = { name, job: list.job };
  }

  /** Exclude the picked object: one request carrying the pick's name and
   *  the job identifier of the list it was picked from; never re-sent. A
   *  refusal goes to the shell's banner (so it is shown even when the
   *  panel is gone by then) and the list is read again. */
  async confirmExclude(): Promise<void> {
    const p = this.pick;
    const list = this.objects;
    if (!p || !list || p.job !== list.job || list.job !== this.stateJob || this.excluding) return;
    this.excluding = true;
    this.inflight = p;
    try {
      await this.app.run('job.exclude_object', p.job === null ? { name: p.name } : { name: p.name, job: p.job });
    } finally {
      this.excluding = false;
      this.inflight = null;
      // Only this request's pick: a pick made for a later job stays.
      if (this.pick === p) this.pick = null;
    }
    void this.loadObjects();
  }
}
