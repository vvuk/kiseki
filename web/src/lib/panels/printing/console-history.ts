// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Console panel's typed-line history (recalled with up and down),
// kept in this browser (`localStorage` `kiseki.console.history`), newest
// last, at most HISTORY_MAX lines, a line repeated right after itself
// kept once; shared by every Console panel (a line is added to what is
// stored, not to the panel's copy). Unreadable stored text reads as no
// history; nothing throws. The settings clear it (`clearHistory`).
export const HISTORY_KEY = 'kiseki.console.history';
export const HISTORY_MAX = 50;

export function readHistory(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(HISTORY_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && x.trim() !== '').slice(-HISTORY_MAX) : [];
  } catch {
    return [];
  }
}

function storageWorks(): boolean {
  try {
    return typeof localStorage !== 'undefined' && localStorage.getItem(HISTORY_KEY) !== undefined;
  } catch {
    return false;
  }
}

/** Forget every typed line (the settings). */
export function clearHistory(): void {
  try {
    localStorage.removeItem(HISTORY_KEY);
  } catch {
    /* storage unavailable */
  }
}

/** `line` added to the stored history (or to `list` without storage):
 *  the new list, returned and stored. */
export function remember(list: string[], line: string): string[] {
  const t = line.trim();
  if (!t) return list;
  // What another Console panel stored meanwhile is kept.
  if (storageWorks()) list = readHistory();
  const next = (list.at(-1) === t ? list : [...list, t]).slice(-HISTORY_MAX);
  try {
    localStorage.setItem(HISTORY_KEY, JSON.stringify(next));
  } catch {
    /* storage unavailable: kept for this page only */
  }
  return next;
}

/** Walks the history from the newest: `up` gives an older line, `down` a
 *  newer one and finally the draft the user had typed. */
export class Recall {
  /** Index into the list; `list.length`: the draft. */
  private at: number;
  private draft = '';
  constructor(private list: string[]) {
    this.at = list.length;
  }
  up(current: string): string | null {
    if (this.at === this.list.length) this.draft = current;
    if (this.at === 0) return null;
    this.at--;
    return this.list[this.at];
  }
  down(): string | null {
    if (this.at >= this.list.length) return null;
    this.at++;
    return this.at === this.list.length ? this.draft : this.list[this.at];
  }
  /** A line of the history is in the field (up or down moved into it). */
  get recalling(): boolean {
    return this.at < this.list.length;
  }
  /** Leave the history: the line that was being typed before it. */
  reset(): string {
    this.at = this.list.length;
    return this.draft;
  }
}

/** Tab completion of the command word (the text before the first space)
 *  from `names` (case folded): the completed text and the candidates
 *  (several: the longest common prefix, listed). Null: nothing matches,
 *  or the cursor is past the first word. */
export function complete(text: string, names: string[]): { text: string; candidates: string[] } | null {
  if (/\s/.test(text.trimStart()) || !text.trim()) return null;
  const word = text.trim().toUpperCase();
  const hits = [...new Set(names.filter((n) => n.toUpperCase().startsWith(word)))].sort();
  if (!hits.length) return null;
  if (hits.length === 1) return { text: `${hits[0]} `, candidates: hits };
  let p = hits[0];
  for (const h of hits) while (!h.toUpperCase().startsWith(p.toUpperCase())) p = p.slice(0, -1);
  return { text: p.length >= word.length ? p : text.trim(), candidates: hits };
}

/** Whether a typed line is `M112`, the emergency stop. */
export function isStop(line: string): boolean {
  return /^\s*(n\d+\s*)?m\s*0*112(?![\d._])/i.test(line);
}
