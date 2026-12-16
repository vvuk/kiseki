// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The one parser of every number field of the printing panels. Plain
// decimal only: an optional `-` where a sign means something, digits, at
// most one `.` (`5`, `0.5`, `.5`, `5.`). No `+`, no hex, no exponent, no
// `Infinity`, no trailing letters, no thousands separator; a decimal
// comma is refused with a message saying to use a point (it is never
// read as a point: `210,5` might be meant as two numbers). Each field
// has its range; a value outside it is refused with the range in the
// message. Nothing is ever replaced by a default: a field whose text does
// not parse disables its action and says why (`why`).

/** One field: its name in messages, unit, range and what empty means. */
export interface NumSpec {
  /** In messages: "<label> is …". */
  label: string;
  /** Shown after the numbers in messages (`mm`, `°C`, `s`). */
  unit: string;
  min: number;
  max: number;
  /** The minimum itself is not allowed (a length above 0). */
  minExclusive?: boolean;
  /** A leading `-` is allowed (an offset). */
  signed?: boolean;
  /** Empty text: `null` leaves the value out (the field is optional),
   *  a number is that value (a heater target: off), `'required'`
   *  refuses. */
  empty: null | number | 'required';
}

export type NumResult = { ok: true; value: number | null } | { ok: false; why: string };

const PLAIN = /^-?(\d+\.?\d*|\.\d+)$/;

const show = (v: number) => (Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(6))));

/** The range of `s` in words (`above 0 up to 100 mm`). */
export function rangeText(s: NumSpec): string {
  const unit = s.unit ? ` ${s.unit}` : '';
  if (!Number.isFinite(s.min) && !Number.isFinite(s.max)) return 'any number';
  if (!Number.isFinite(s.max)) return s.minExclusive ? `above ${show(s.min)}${unit}` : `at least ${show(s.min)}${unit}`;
  if (!Number.isFinite(s.min)) return `at most ${show(s.max)}${unit}`;
  const lo = s.minExclusive ? `above ${show(s.min)}` : `${show(s.min)}`;
  return s.minExclusive ? `${lo} up to ${show(s.max)}${unit}` : `${lo} to ${show(s.max)}${unit}`;
}

/** `raw` read by `s`. */
export function parseNum(raw: string, s: NumSpec): NumResult {
  const t = raw.trim();
  if (t === '') {
    if (s.empty === 'required') return { ok: false, why: `${s.label}: type a number (${rangeText(s)})` };
    return { ok: true, value: s.empty };
  }
  if (/^-?\d*,\d*$/.test(t) && /\d/.test(t)) return { ok: false, why: `${s.label}: use a point for decimals (${t.replace(',', '.')}), not a comma` };
  if (!PLAIN.test(t)) return { ok: false, why: `${s.label}: "${t}" is not a plain number (${rangeText(s)})` };
  if (t.startsWith('-') && !s.signed) return { ok: false, why: `${s.label}: no minus sign here (${rangeText(s)})` };
  const v = Number(t);
  if (!Number.isFinite(v)) return { ok: false, why: `${s.label}: "${t}" is not a plain number (${rangeText(s)})` };
  const low = s.minExclusive ? v <= s.min : v < s.min;
  if (low || v > s.max) return { ok: false, why: `${s.label}: ${show(v)} is ${Number.isFinite(s.min) && Number.isFinite(s.max) ? 'outside' : 'not'} ${rangeText(s)}` };
  // `-0` is 0.
  return { ok: true, value: v === 0 ? 0 : v };
}

/** The first refusal of several results (null: all parse). */
export function firstWhy(...rs: NumResult[]): string | null {
  for (const r of rs) if (!r.ok) return r.why;
  return null;
}

/** The value of a result that parsed (null: empty, or refused). */
export const numValue = (r: NumResult): number | null => (r.ok ? r.value : null);

// The page's limits for fields the daemon does not bound (or bounds only
// by the config): stated here, in web/README.md and in the panels' titles.

/** Extrude or retract length, filament mm: above 0, at most this. The
 *  daemon has no cap on an extrude-only move (K-856); a longer load or
 *  unload is several presses or a macro. */
export const EXTRUDE_MAX_MM = 100;
/** Filament speed for extrude and retract, mm/s. */
export const EXTRUDE_SPEED_MAX = 50;
/** Jog speed, mm/s (also at most the config's max velocity when known). */
export const JOG_SPEED_MAX = 500;
/** A heater target when the heater's own limit is not served, °C. */
export const TARGET_MAX_UNKNOWN = 500;
/** The X and Y G-code offsets, mm either way. */
export const OFFSET_XY_MAX = 100;
/** Pressure advance, s. */
export const PA_MAX = 2;
/** Pressure advance smooth time, s. */
export const SMOOTH_MAX = 0.5;
/** The speed limits when the config's are not known. */
export const VELOCITY_MAX_UNKNOWN = 10_000;
export const ACCEL_MAX_UNKNOWN = 1_000_000;
export const SCV_MAX_UNKNOWN = 1_000;

/** A heater's target field (`max`: the heater's `max_target`). Empty is
 *  0 (off) in the panel's row, required in the presets' editor. */
export const targetSpec = (heater: string, max: number | null | undefined, empty: NumSpec['empty'] = 0): NumSpec => ({
  label: `${heater} target`,
  unit: '°C',
  min: 0,
  max: max != null && Number.isFinite(max) ? max : TARGET_MAX_UNKNOWN,
  empty,
});

/** A macro parameter of type number (`min`, `max`: the config's, as
 *  text; absent or not a number: unbounded). Signed: a macro decides
 *  what a negative value means. */
export function macroSpec(name: string, min: string | null, max: string | null): NumSpec {
  const n = (v: string | null, d: number) => (v != null && v.trim() !== '' && Number.isFinite(Number(v)) ? Number(v) : d);
  return { label: name, unit: '', min: n(min, -Infinity), max: n(max, Infinity), signed: true, empty: null };
}
