// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the shell's top bar shows, as pure functions of the daemon's
// objects and the link: the state pill, the heater chips, the devices.
import type { Objects } from '../api/objects';
import type { DaemonObj, DeviceObj, HeaterObj, JobObj, MachineObj, Summary, ToolheadObj } from '../api/types';
import type { Link } from '../socket';
import { dash } from '../monitor/format';
import type { MonitorStatus } from '../telemetry/types';

/** A state's colour: `ok` green, `busy` accent, `warn` amber, `fault`
 *  red, `off` grey. */
export type Tone = 'ok' | 'busy' | 'warn' | 'fault' | 'off';

export interface Pill {
  /** The state in words (`Printing`). */
  label: string;
  /** What goes with it (`42% · 1h 38m left`, a fault's reason), or null. */
  detail: string | null;
  tone: Tone;
}

const WORDS: Record<Summary, [string, Tone]> = {
  idle: ['Idle', 'ok'],
  printing: ['Printing', 'ok'],
  paused: ['Paused', 'warn'],
  connecting: ['Bringing up', 'busy'],
  'no-device': ['No device', 'warn'],
  'config-error': ['Config error', 'fault'],
  faulted: ['Faulted', 'fault'],
  shutdown: ['Shut down', 'off'],
};

/** The daemon's summary in words and its tone. */
export function summaryWords(s: Summary): [string, Tone] {
  return WORDS[s];
}

/** Seconds as `1h 38m`, `12m`, `40s` (null: unknown). */
export function timeLeft(s: number | null | undefined): string | null {
  if (s == null || !Number.isFinite(s) || s < 0) return null;
  const x = Math.round(s);
  if (x < 60) return `${x}s`;
  const h = Math.floor(x / 3600);
  const m = Math.floor((x - h * 3600) / 60);
  return h > 0 ? `${h}h ${m}m` : `${m}m`;
}

/** A job's progress as `42% · 1h 38m left` (the parts it has). */
export function jobDetail(j: JobObj | null): string | null {
  if (!j || j.state === 'none') return null;
  const parts: string[] = [];
  if (j.progress != null && Number.isFinite(j.progress)) parts.push(`${Math.floor(j.progress * 100)}%`);
  const left = timeLeft(j.remaining_s);
  if (left) parts.push(`${left} left`);
  return parts.length ? parts.join(' · ') : null;
}

/** A recording (`ks-printer replay`): the monitor feed's own `monitor`
 *  record said `mode: "replay"` and no printer API answered since
 *  (`FeedStatus.recording`). Its pill, the banner's sentence and the
 *  stop's title: nothing claims a printer. */
export interface NoPrinter {
  pill: Pill;
  banner: string;
  stop: string;
}

export function noPrinter(status: MonitorStatus | null): NoPrinter {
  return {
    pill: { label: 'Recording', detail: status?.ended ? 'played to its end' : 'playing', tone: 'off' },
    banner:
      'A recording, played by ks-printer replay: no printer is connected. The Monitor tab plays it; nothing on this page acts on a printer.',
    stop: 'A recording: there is no printer to stop',
  };
}

/** The emergency stop is disabled exactly when the page knows it cannot
 *  reach a printer: a recording said so itself, or a login is needed
 *  (the page closed its link). Nothing else disables it: not a missing
 *  or failing API, not a closed or reconnecting link. */
export function stopOff(recording: boolean, loginNeeded: boolean): boolean {
  return recording || loginNeeded;
}

/** The state pill. Only a live view (the link open and this
 *  connection's snapshot applied) shows the printer's state; otherwise
 *  the pill says why there is none: the page closed the link (`closed`,
 *  a log out), connecting, cannot connect (never open since the start),
 *  disconnected, the snapshot not here yet
 *  (`Updating`), or refused (`State unknown`, with the reason). The
 *  objects held from an earlier connection are never shown as current. */
export function pill(link: Link, objs: Objects, live: boolean, error: string | null = null, everOpen = true): Pill {
  if (link === 'closed') return { label: 'Not connected', detail: null, tone: 'off' };
  // Never open since the page started connecting: nothing was lost.
  if (link === 'reconnecting' && !everOpen) return { label: 'Cannot connect', detail: 'retrying', tone: 'fault' };
  if (link === 'reconnecting') return { label: 'Disconnected', detail: 'reconnecting', tone: 'fault' };
  if (link !== 'open') return { label: 'Connecting', detail: null, tone: 'off' };
  if (error !== null) return { label: 'State unknown', detail: error, tone: 'warn' };
  const d = live ? objs.get<DaemonObj>('daemon') : null;
  if (!d) return { label: 'Updating', detail: null, tone: 'off' };
  const [label, tone] = WORDS[d.summary] ?? [d.summary, 'off'];
  let detail: string | null = null;
  switch (d.summary) {
    case 'printing':
    case 'paused':
      detail = jobDetail(objs.get<JobObj>('job'));
      break;
    case 'faulted':
      detail = objs.get<MachineObj>('machine')?.reason ?? null;
      break;
    case 'idle':
      detail = d.queue_running ? `running ${d.queue_running}` : null;
      break;
  }
  return { label, detail, tone };
}

export interface HeaterChip {
  name: string;
  /** `244.8` (or a dash). */
  now: string;
  /** `245°` when a target is set, null when the heater is off. */
  target: string | null;
  /** The CSS custom property of its colour. */
  color: string;
}

/** The heaters (config names) that melt a toolhead's filament: each
 *  toolhead's `heater` relation. */
export function toolheadHeaters(objs: Objects): Set<string> {
  const out = new Set<string>();
  for (const { value: t } of objs.members<ToolheadObj>('toolheads')) {
    if (t.heater?.startsWith('heaters.')) out.add(t.heater.slice('heaters.'.length));
  }
  return out;
}

/** The colour token of heater `name` (`index` in the daemon's order;
 *  `hotends` from `toolheadHeaters`): the extruder, bed and chamber
 *  colours by role, others a series colour. */
export function heaterColor(name: string, index: number, hotends: ReadonlySet<string>, kinds?: HeaterKinds): string {
  const r = heaterRole(name, hotends, kinds);
  return r ? `var(--heater-${r})` : `var(--ser-${(index + 2) % 8})`;
}

/** The heaters' kinds the daemon states (`heaters.<name>.kind`); a heater
 *  without a kind (one the config does not hold, or a test fixture) is
 *  absent. */
export type HeaterKinds = ReadonlyMap<string, string>;

export function heaterKinds(objs: Objects): HeaterKinds {
  const out = new Map<string, string>();
  for (const { name, value: h } of objs.members<HeaterObj>('heaters')) if (h.kind) out.set(name, h.kind);
  return out;
}

/** What a heater (or sensor) is: by the daemon's `kind` when it states one
 *  (`hotend` the extruder, `bed`, `chamber`; `other` none of these);
 *  otherwise a toolhead's heater (in `hotends`, from `toolheadHeaters`)
 *  the extruder; by its name, `bed` or `plate` the bed, `chamber` or
 *  `enclosure` the chamber; null: none of these. */
export function heaterRole(name: string, hotends: ReadonlySet<string>, kinds?: HeaterKinds): 'extruder' | 'bed' | 'chamber' | null {
  const k = kinds?.get(name);
  if (k === 'hotend') return 'extruder';
  if (k === 'bed' || k === 'chamber') return k;
  if (k === 'other') return null;
  if (hotends.has(name)) return 'extruder';
  const n = name.toLowerCase();
  if (/bed|plate/.test(n)) return 'bed';
  if (/chamber|enclosure/.test(n)) return 'chamber';
  return null;
}

/** Every heater, in the daemon's order. */
export function heaterChips(objs: Objects): HeaterChip[] {
  const hot = toolheadHeaters(objs);
  const kinds = heaterKinds(objs);
  return objs.members<HeaterObj>('heaters').map(({ name, value: h }, i) => ({
    name,
    now: h.temp != null && Number.isFinite(h.temp) ? h.temp.toFixed(1) : dash,
    target: h.target != null && h.target > 0 ? `${Math.round(h.target)}°` : null,
    color: heaterColor(name, i, hot, kinds),
  }));
}

export interface Devices {
  up: number;
  total: number;
  /** `main: timeout` for each device whose link failed. */
  down: string[];
}

/** The devices and how many have a working link (null: none known). */
export function devices(objs: Objects): Devices | null {
  const all = objs.members<DeviceObj>('devices');
  if (all.length === 0) return null;
  const down = all.filter((d) => d.value.link_failed != null).map((d) => `${d.name}: ${d.value.link_failed}`);
  return { up: all.length - down.length, total: all.length, down };
}
