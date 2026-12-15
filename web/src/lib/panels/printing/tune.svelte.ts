// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Live tune's lines through the console and what this page last set.
// The pressure advance in force is not an object field (the daemon does
// not serve it; docs/proposals/web-ui-proposal.md section 9, item 3), so
// the panel shows what was last set from this page, honestly labelled,
// and the daemon's own answer to a bare `SET_PRESSURE_ADVANCE` when
// asked.

/** `SET_PRESSURE_ADVANCE` with the values given (null: left out). */
export function paLine(advance: number | null, smooth: number | null): string | null {
  const parts = ['SET_PRESSURE_ADVANCE'];
  if (advance != null) parts.push(`ADVANCE=${advance}`);
  if (smooth != null) parts.push(`SMOOTH_TIME=${smooth}`);
  return parts.length > 1 ? parts.join(' ') : null;
}

/** `SET_VELOCITY_LIMIT` with the values given (null: left out). */
export function limitLine(v: { velocity?: number | null; accel?: number | null; scv?: number | null }): string | null {
  const parts = ['SET_VELOCITY_LIMIT'];
  if (v.velocity != null) parts.push(`VELOCITY=${v.velocity}`);
  if (v.accel != null) parts.push(`ACCEL=${v.accel}`);
  if (v.scv != null) parts.push(`SQUARE_CORNER_VELOCITY=${v.scv}`);
  return parts.length > 1 ? parts.join(' ') : null;
}

/** What a value set from this page depends on: the connection (each
 *  hello is a new one; a restarted daemon is a new instance and a new
 *  hello), the objects' generation (a config reload), the job (its id and
 *  state: a job start or end). Any change: the value may no longer be in
 *  force (the daemon resets it, or a job's G-code sets its own), and the
 *  page forgets it. */
export interface TuneContext {
  hello: object | null;
  generation: number | null;
  job: string;
}

export const sameContext = (a: TuneContext, b: TuneContext) => a.hello === b.hello && a.generation === b.generation && a.job === b.job;

export interface LastSet {
  advance: number | null;
  smooth: number | null;
  /** Wall-clock ms. */
  at: number;
  ctx: TuneContext;
}

class TuneMemory {
  /** The pressure advance this page last set (accepted by the daemon). */
  pa = $state.raw<LastSet | null>(null);
  /** The daemon's answer to a bare `SET_PRESSURE_ADVANCE`. */
  paReport = $state.raw<{ lines: string[]; at: number; ctx: TuneContext } | null>(null);

  /** Forget what no longer holds in `ctx` (the panel calls it whenever
   *  the context changes, and before showing). */
  check(ctx: TuneContext): void {
    if (this.pa && !sameContext(this.pa.ctx, ctx)) this.pa = null;
    if (this.paReport && !sameContext(this.paReport.ctx, ctx)) this.paReport = null;
  }
}

/** Kept for the page's life (a panel remounted keeps it). */
export const tuneMemory = new TuneMemory();
