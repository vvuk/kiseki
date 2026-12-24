// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Save and Save-and-apply, with every question in
// order (tested in save.test.ts):
//
// 1. Apply while a session runs: "Applying ends the session: heaters turn
//    off and motors are released" (not asked in the config-error state,
//    where nothing runs).
// 2. A draft with errors: save it anyway? It is then not applied (a reload
//    of a config that does not load leaves the running session as it is).
// 3. `setup.write` with the draft's base hash. A `conflict` shows both
//    texts: write the draft over the file, or take the file's text. A
//    `bad-request` for errors the page had not seen yet asks as in 2.
// 4. Apply: `config.reload`, its outcome reported.
import { asSetupError, SetupError } from './api';
import { applyEndsSession, count } from './words';
import type { Question } from './ask.svelte';
import type { Diagnostic, Reload, WriteResult } from './types';
import type { Summary } from '../lib/api/types';

export interface SaveDraft {
  readonly text: string;
  readonly diagnostics: Diagnostic[];
  readonly validatedText: string | null;
  readonly id: string;
  save(allowErrors: boolean, overHash?: string | null): Promise<WriteResult>;
  replace(text: string, hash?: string | null): void;
}

export interface SaveDeps {
  draft: SaveDraft;
  summary: Summary | undefined;
  ask: (q: Question<string>) => Promise<string>;
  conflict: (mine: string, theirs: string) => Promise<'mine' | 'theirs' | 'cancel'>;
  reload: () => Promise<Reload>;
}

export type SaveOutcome =
  | { kind: 'cancelled' }
  | { kind: 'saved'; errors: number; result: WriteResult; notApplied?: boolean }
  | { kind: 'applied'; result: WriteResult; reload: Reload }
  | { kind: 'apply-failed'; result: WriteResult; error: SetupError }
  | { kind: 'took-theirs' }
  | { kind: 'failed'; error: SetupError };

export const APPLY_WARNING = 'Applying ends the session: heaters turn off and motors are released. The daemon then brings the printer up with the saved config.';

function errorsOf(diags: Diagnostic[], id: string): Diagnostic[] {
  return diags.filter((d) => d.severity === 'error' && (d.file === id || d.file === null));
}

const line = (d: Diagnostic) => `${d.line ? `${d.line}:${d.col ?? 1} ` : ''}${d.message}`;

async function askErrors(deps: SaveDeps, errs: Diagnostic[], apply: boolean, fromDaemon: boolean): Promise<boolean> {
  const a = await deps.ask({
    title: `Save with ${count(errs.length, 'error')}?`,
    body:
      (fromDaemon ? 'The daemon found errors in the draft. ' : '') +
      'A file with errors is kept as you wrote it, but the daemon cannot load it' +
      (apply ? ': it is saved and not applied (the running session stays as it is).' : '.'),
    items: errs.slice(0, 8).map(line),
    choices: [
      { label: 'Cancel', value: 'no' },
      { label: 'Save with errors', value: 'yes', tone: 'danger' },
    ],
    cancel: 'no',
  });
  return a === 'yes';
}

export async function saveFlow(deps: SaveDeps, apply: boolean): Promise<SaveOutcome> {
  const { draft } = deps;
  if (apply && applyEndsSession(deps.summary)) {
    const a = await deps.ask({
      title: 'Save and apply?',
      body: APPLY_WARNING,
      choices: [
        { label: 'Cancel', value: 'no' },
        { label: 'Save and apply', value: 'yes', tone: 'primary' },
      ],
      cancel: 'no',
    });
    if (a !== 'yes') return { kind: 'cancelled' };
  }
  // The errors known for this text (a check still running counts none:
  // the daemon checks again on write).
  let errs = draft.validatedText === draft.text ? errorsOf(draft.diagnostics, draft.id) : [];
  let allow = false;
  if (errs.length) {
    if (!(await askErrors(deps, errs, apply, false))) return { kind: 'cancelled' };
    allow = true;
  }
  let over: string | null | undefined;
  let result: WriteResult | null = null;
  for (let tries = 0; tries < 4 && !result; tries++) {
    try {
      result = await draft.save(allow, over);
    } catch (e) {
      const err = asSetupError(e);
      const c = err.conflict;
      if (c) {
        const choice = await deps.conflict(draft.text, c.text);
        if (choice === 'cancel') return { kind: 'cancelled' };
        if (choice === 'theirs') {
          draft.replace(c.text, c.hash);
          return { kind: 'took-theirs' };
        }
        over = c.hash;
        continue;
      }
      if (err.code === 'bad-request' && !allow && err.diagnostics.some((d) => d.severity === 'error')) {
        errs = errorsOf(err.diagnostics, draft.id);
        if (!(await askErrors(deps, errs.length ? errs : err.diagnostics, apply, true))) return { kind: 'cancelled' };
        allow = true;
        continue;
      }
      return { kind: 'failed', error: err };
    }
  }
  if (!result) return { kind: 'failed', error: new SetupError('conflict', 'the file kept changing while saving: try again') };
  const written = errorsOf(result.diagnostics, draft.id).length || (allow ? errs.length : 0);
  if (!apply) return { kind: 'saved', errors: written, result };
  if (written) return { kind: 'saved', errors: written, result, notApplied: true };
  try {
    return { kind: 'applied', result, reload: await deps.reload() };
  } catch (e) {
    return { kind: 'apply-failed', result, error: asSetupError(e) };
  }
}

/** One line for an outcome. */
export function outcomeText(o: SaveOutcome): { text: string; tone: 'ok' | 'warn' | 'fault' } | null {
  switch (o.kind) {
    case 'cancelled':
      return null;
    case 'took-theirs':
      return { text: "Took the file's current text: your draft was dropped.", tone: 'warn' };
    case 'failed':
      return { text: `Not saved: ${o.error.message}${o.error.lost ? ' (the answer was lost: read the file again to see whether it was written)' : ''}`, tone: 'fault' };
    case 'saved':
      if (o.notApplied) return { text: `Saved with ${count(o.errors, 'error')}; not applied: the running session stays as it is.`, tone: 'warn' };
      return o.errors ? { text: `Saved with ${count(o.errors, 'error')}: the daemon cannot load it until they are fixed.`, tone: 'warn' } : { text: 'Saved.', tone: 'ok' };
    case 'apply-failed':
      return { text: `Saved, not applied: ${o.error.message}`, tone: 'fault' };
    case 'applied': {
      const r = o.reload;
      // What the saved data overrides: the edit may have had no effect.
      const notes = r.output.filter((l) => l.startsWith('note: '));
      if (notes.length && r.outcome !== 'invalid')
        return {
          text: `Saved${r.outcome === 'reloaded' ? ' and applied: the printer is coming up with the new config' : '; the config is unchanged, so nothing was reloaded'}. ${notes.join('; ')}`,
          tone: 'warn',
        };
      if (r.outcome === 'reloaded') return { text: 'Saved and applied: the printer is coming up with the new config.', tone: 'ok' };
      if (r.outcome === 'unchanged') return { text: 'Saved; the config is unchanged, so nothing was reloaded.', tone: 'ok' };
      return { text: `Saved, but the config does not load: the old session runs on. ${r.errors.slice(0, 3).join('; ')}`, tone: 'fault' };
    }
  }
}
