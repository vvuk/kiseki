// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Preheat presets of the Temperatures panel: a few named sets of heater
// targets, stored in this browser (`localStorage` `kiseki.presets`; a
// daemon store is a later step, docs/proposals/web-ui-proposal.md
// section 9). A preset names heaters by their config name; a target of 0
// turns that heater off, a heater the preset does not name is left as it
// is. Until the user saves their own, the shipped presets are made for
// the heaters this printer has (each toolhead's heater, and the bed by
// its name).
import { heaterRole, type HeaterKinds } from '../../shell/status';

export const PRESETS_KEY = 'kiseki.presets';
/** At most this many presets. */
export const PRESETS_MAX = 8;

export interface Preset {
  name: string;
  /** Heater name -> target °C (0: off). */
  targets: Record<string, number>;
}

/** The shipped presets for `heaters` (by role: a toolhead's heater, in
 *  `hotends`; the bed). */
export function shippedPresets(heaters: string[], hotends: ReadonlySet<string>, kinds?: HeaterKinds): Preset[] {
  const rows: [string, number, number][] = [
    ['PLA', 210, 60],
    ['PETG', 240, 80],
    ['ABS', 250, 100],
  ];
  return rows.map(([name, hot, bed]) => {
    const targets: Record<string, number> = {};
    for (const h of heaters) {
      const r = heaterRole(h, hotends, kinds);
      if (r === 'extruder') targets[h] = hot;
      else if (r === 'bed') targets[h] = bed;
    }
    return { name, targets };
  });
}

/** A preset name's longest form, characters. */
export const PRESET_NAME_MAX = 24;

/** Two names are the same preset when they match trimmed and case-folded. */
export const nameKey = (n: string) => n.trim().toLocaleLowerCase();

/** What a stored text holds: the presets read from it (null: none
 *  stored, or nothing usable: the shipped ones show) and what was wrong
 *  with it (null: nothing). A damaged list is repaired as it is read,
 *  never thrown on: an entry that is not a preset or has no name is
 *  dropped, a name is trimmed and cut to `PRESET_NAME_MAX`, a name used
 *  twice gets a number (`PLA (2)`), a target that is not a number of 0
 *  or more is dropped, the list is cut to `PRESETS_MAX`. The stored text
 *  is left as it is until the user saves. */
export interface ReadPresets {
  list: Preset[] | null;
  notice: string | null;
}

export function parsePresets(text: string | null): ReadPresets {
  if (text == null) return { list: null, notice: null };
  const unreadable = { list: null, notice: "This browser's stored presets could not be read: the shipped ones are shown (save to replace them)" };
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return unreadable;
  }
  if (!Array.isArray(v)) return unreadable;
  const out: Preset[] = [];
  const fixed: string[] = [];
  for (const p of v) {
    if (typeof p !== 'object' || p === null || Array.isArray(p)) {
      fixed.push('an entry that is not a preset was dropped');
      continue;
    }
    const o = p as Record<string, unknown>;
    if (typeof o.name !== 'string' || !o.name.trim()) {
      fixed.push('a preset without a name was dropped');
      continue;
    }
    if (out.length >= PRESETS_MAX) {
      fixed.push(`only the first ${PRESETS_MAX} are kept`);
      break;
    }
    let name = o.name.trim();
    if (name.length > PRESET_NAME_MAX) {
      name = name.slice(0, PRESET_NAME_MAX).trim();
      fixed.push(`a name was cut to ${PRESET_NAME_MAX} characters`);
    }
    if (out.some((q) => nameKey(q.name) === nameKey(name))) {
      const base = name.slice(0, PRESET_NAME_MAX - 4).trim();
      let n = 2;
      while (out.some((q) => nameKey(q.name) === nameKey(`${base} (${n})`))) n++;
      fixed.push(`"${name}" was used twice: renamed "${base} (${n})"`);
      name = `${base} (${n})`;
    }
    const readable = typeof o.targets === 'object' && o.targets !== null && !Array.isArray(o.targets);
    if (!readable && o.targets !== undefined) fixed.push(`${name}: its targets were not readable and were dropped`);
    const t = readable ? (o.targets as Record<string, unknown>) : {};
    const targets: Record<string, number> = {};
    for (const [k, x] of Object.entries(t)) {
      if (typeof x === 'number' && Number.isFinite(x) && x >= 0) targets[k] = Math.round(x);
      else fixed.push(`${name}: a target that is not a number was dropped`);
    }
    out.push({ name, targets });
  }
  const notice = fixed.length ? `This browser's stored presets were damaged and are shown repaired: ${fixed.filter((x, i) => fixed.indexOf(x) === i).join('; ')}. Save them to keep the repair.` : null;
  return { list: out, notice };
}

/** Why `list` cannot be saved (null: it can): every name given, at most
 *  `PRESET_NAME_MAX` characters and used once (trimmed, case-folded);
 *  every target a number from 0 to its heater's limit (`limit`: the
 *  heater's `max_target`; null or unknown heater: not checked here). */
export function presetsWhy(list: Preset[], limit: (heater: string) => number | null = () => null): string | null {
  if (list.length > PRESETS_MAX) return `At most ${PRESETS_MAX} presets`;
  const seen: Record<string, number> = Object.create(null) as Record<string, number>;
  for (const [i, p] of list.entries()) {
    const name = p.name.trim();
    if (!name) return `Preset ${i + 1}: give it a name`;
    if (name.length > PRESET_NAME_MAX) return `Preset ${i + 1}: at most ${PRESET_NAME_MAX} characters`;
    const k = nameKey(name);
    if (k in seen) return `Preset ${i + 1}: "${name}" is already preset ${seen[k] + 1}'s name (names are compared without case or spaces around)`;
    seen[k] = i;
    for (const [h, t] of Object.entries(p.targets)) {
      const max = limit(h);
      if (!Number.isFinite(t) || t < 0) return `${name}: ${h}: a target is 0 (off) or more`;
      if (max != null && t > max) return `${name}: ${h} ${t} °C is above its limit of ${max} °C`;
    }
  }
  return null;
}

export class Presets {
  /** The user's saved presets (null: none saved; the shipped ones show). */
  saved = $state.raw<Preset[] | null>(null);
  /** What was wrong with the stored presets when read (null: nothing). */
  notice = $state.raw<string | null>(null);

  constructor() {
    const r = parsePresets(read());
    this.saved = r.list;
    this.notice = r.notice;
  }

  /** The presets in force for a printer with `heaters`, of which
   *  `hotends` are toolheads' heaters. */
  list(heaters: string[], hotends: ReadonlySet<string>, kinds?: HeaterKinds): Preset[] {
    return this.saved ?? shippedPresets(heaters, hotends, kinds);
  }

  /** Store `presets` (an empty list stores no preset). Returns why it
   *  could not be stored (`presetsWhy`, or the storage's error), or null. */
  save(presets: Preset[], limit?: (heater: string) => number | null): string | null {
    const clean = presets.map((p) => ({ name: p.name.trim(), targets: Object.fromEntries(Object.entries(p.targets).map(([k, v]) => [k, Math.round(v)])) }));
    const why = presetsWhy(clean, limit);
    if (why) return why;
    try {
      localStorage.setItem(PRESETS_KEY, JSON.stringify(clean));
    } catch (e) {
      return `Not saved: ${e instanceof Error ? e.message : String(e)}`;
    }
    this.saved = clean;
    this.notice = null;
    return null;
  }

  /** Back to the shipped presets. */
  reset(): void {
    try {
      localStorage.removeItem(PRESETS_KEY);
    } catch {
      /* storage unavailable */
    }
    this.saved = null;
    this.notice = null;
  }
}

function read(): string | null {
  try {
    return localStorage.getItem(PRESETS_KEY);
  } catch {
    return null;
  }
}

let shared: Presets | null = null;
/** The page's presets (made on first use, so a test's storage is read). */
export function presets(): Presets {
  return (shared ??= new Presets());
}
