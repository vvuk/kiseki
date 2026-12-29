// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The heater calibration of the Calibrate page. What runs and what came
// out of it are the daemon's (`heaters.<name>.control == "calibration"`,
// `heater.last`), so a reload or another browser lands on the same step;
// only the choices before the start are this page's. One request per
// press, never sent again.
import { NO_OBJECTS, type Objects, type Want } from '../api/objects';
import type { DaemonObj, Event, FanObj, HeaterCalibrateResult, HeaterGains, HeaterLast, HeaterObj, ToolheadObj } from '../api/types';
import { runningWhy, SENDING_WHY, stateWhy } from '../control/controls';
import { parseNum, type NumResult } from '../control/numbers';
import { describe, type App } from '../shell/app.svelte';
import { heaterRunning, runLines } from './tools';

export type HeaterMethod = 'model' | 'pid';

export const HEATER_WANT: Want = {
  daemon: ['summary', 'queue_running'],
  'heaters.*': null,
  'fans.*': null,
  'toolheads.*': ['heater', 'part_fan'],
};

/** The target a kind of heater starts with, °C; none for the others. */
const TARGETS: Record<string, number> = { hotend: 210, bed: 60 };

/** Fans a model calibration can run: only those set by hand, as far as
 *  the objects tell. */
export function handFans(o: Objects): string[] {
  return o
    .members<FanObj>('fans')
    .filter((f) => f.value.rule === null && f.value.heater === null)
    .map((f) => f.name);
}

export class HeaterCalView {
  /** `heater.last`; null until it is read (or from an older daemon). */
  last = $state.raw<HeaterLast[] | null>(null);
  /** The page's own last answer: all there is from an older daemon. */
  answer = $state.raw<{ heater: string; method: HeaterMethod; result: HeaterCalibrateResult } | null>(null);
  /** The heater whose result is on screen, or null (choosing). */
  shown = $state<string | null>(null);
  /** 1: heater and method, 2: target. */
  form = $state<1 | 2>(1);
  picked = $state<string | null>(null);
  method = $state<HeaterMethod>('model');
  /** As typed; null: the heater's starting value. */
  typed = $state<string | null>(null);
  fan = $state('');
  pending = $state<'heater.calibrate' | 'heater.apply' | null>(null);
  failure = $state<string | null>(null);
  private asked = $state.raw<{ heater: string; method: HeaterMethod } | null>(null);
  private objs = $state.raw<Objects>(NO_OBJECTS);
  private was: { heater: string | null; queue: string | null; generation: number | null } = { heater: null, queue: null, generation: null };
  private reads = 0;
  private first = true;
  private detach: (() => void) | null = null;

  constructor(readonly app: App) {}

  start(): void {
    this.detach ??= this.app.attach(
      { hello: () => void this.read(), objects: () => this.onObjects(), event: (e) => this.onEvent(e) },
      HEATER_WANT,
    );
  }
  stop(): void {
    this.detach?.();
    this.detach = null;
  }

  get heaters(): { name: string; value: HeaterObj }[] {
    return this.objs.members<HeaterObj>('heaters');
  }
  get fans(): string[] {
    return handFans(this.objs);
  }
  isPartFan(fan: string): boolean {
    return this.objs.members<ToolheadObj>('toolheads').some((t) => t.value.part_fan === fan);
  }

  /** The heater chosen (the first until one is). */
  get heater(): string | null {
    const names = this.heaters.map((h) => h.name);
    return this.picked !== null && names.includes(this.picked) ? this.picked : (names[0] ?? null);
  }
  obj(name: string | null): HeaterObj | null {
    return this.heaters.find((h) => h.name === name)?.value ?? null;
  }

  get target(): string {
    if (this.typed !== null) return this.typed;
    const h = this.obj(this.heater);
    const t = h?.kind ? TARGETS[h.kind] : undefined;
    return t === undefined ? '' : String(Math.min(t, h?.max_target ?? t));
  }
  get targetNum(): NumResult {
    const max = this.obj(this.heater)?.max_target ?? Infinity;
    return parseNum(this.target, { label: 'Target', unit: '°C', min: 0, minExclusive: true, max, empty: 'required' });
  }

  /** The heater under calibration, from any client; null: none runs. */
  get running(): { heater: string | null; mine: HeaterMethod | null } | null {
    const h = heaterRunning(this.objs);
    if (h === null && this.objs.get<DaemonObj>('daemon')?.queue_running !== 'heater.calibrate') return null;
    const mine = this.asked && (h === null || h === this.asked.heater) ? this.asked : null;
    return { heater: h ?? mine?.heater ?? null, mine: mine?.method ?? null };
  }
  get lines(): string[] {
    return runLines(this.app.events, 'heater-calibrate', /^heater\.calibrate: /);
  }

  /** The result to show for `shown`. */
  get entry(): HeaterLast | null {
    const e = this.last?.find((x) => x.heater === this.shown);
    if (e) return e;
    const a = this.answer;
    return a && a.heater === this.shown ? { heater: a.heater, result: a.result, error: null, gains: null, cleared: false } : null;
  }

  /** Choose (1), target (2), running (3) or the result (4). */
  get step(): 1 | 2 | 3 | 4 {
    if (this.running) return 3;
    if (this.entry) return 4;
    return this.form;
  }

  /** Why nothing can be started now, or null. */
  get blocked(): string | null {
    const s = stateWhy(this.app);
    if (s) return s;
    const d = this.objs.get<DaemonObj>('daemon');
    if (!d) return 'Waiting for the current values';
    if (d.summary !== 'idle') return `The printer is ${d.summary}: calibrating needs it idle`;
    if (d.queue_running) return runningWhy(d.queue_running);
    return this.pending ? SENDING_WHY : null;
  }
  /** Why the other gains cannot be used now, or null. */
  get applyWhy(): string | null {
    if (this.blocked) return this.blocked;
    const t = this.obj(this.shown)?.target;
    return t ? 'The heater is on: turn it off first' : null;
  }

  pick(heater: string): void {
    this.picked = heater;
    this.typed = null;
  }

  /** Leave the result for a new calibration. */
  again(): void {
    if (this.shown !== null) this.pick(this.shown);
    this.shown = null;
    this.answer = null;
    this.failure = null;
    this.form = 1;
  }

  async calibrate(): Promise<void> {
    const heater = this.heater;
    const t = this.targetNum;
    if (this.blocked !== null || heater === null || !t.ok || t.value === null) return;
    const method = this.method;
    const fan = method === 'model' && this.fans.includes(this.fan) ? this.fan : undefined;
    this.pending = 'heater.calibrate';
    this.asked = { heater, method };
    this.answer = null;
    this.failure = null;
    try {
      const result = await this.app.client.call('heater.calibrate', { heater, target: t.value, method, ...(fan ? { fan } : {}) });
      this.answer = { heater, method, result };
      this.shown = heater;
      this.form = 1;
    } catch (e) {
      this.failure = this.app.link === 'open' ? describe(e) : LOST;
    } finally {
      this.pending = null;
      this.asked = null;
    }
    await this.read();
  }

  async apply(gains: HeaterGains): Promise<void> {
    const heater = this.shown;
    if (heater === null || this.applyWhy !== null) return;
    this.pending = 'heater.apply';
    this.failure = null;
    try {
      await this.app.client.call('heater.apply', { heater, gains });
    } catch (e) {
      this.failure = this.app.link === 'open' ? describe(e) : LOST;
    } finally {
      this.pending = null;
    }
    await this.read();
  }

  stopRun(): void {
    void this.app.run('machine.abort', {});
  }

  /** `heater.last`; an answer overtaken by a later read is dropped. The
   *  first one shows the last heater calibrated. */
  async read(): Promise<void> {
    const my = ++this.reads;
    try {
      const l = (await this.app.client.call('heater.last', {})).heaters;
      if (my !== this.reads) return;
      this.last = l;
      if (this.first) {
        this.first = false;
        this.shown ??= l.filter((x) => !x.cleared && (x.result || x.error)).at(-1)?.heater ?? null;
      }
    } catch {
      // An older daemon does not serve it: the page's own answer stays.
    }
  }

  private onEvent(e: Event): void {
    if (/^heater\.(calibrate|apply): /.test(e.message) || /^heater-calibrate: ended: /.test(e.message)) void this.read();
  }

  private onObjects(): void {
    this.objs = this.app.store.view.narrow(HEATER_WANT);
    const now = {
      heater: heaterRunning(this.objs),
      queue: this.objs.get<DaemonObj>('daemon')?.queue_running ?? null,
      generation: this.objs.generation,
    };
    const was = this.was;
    this.was = now;
    // A run that ended, here or elsewhere, shows what came out of it.
    if (was.heater !== null && now.heater === null) this.shown = was.heater;
    if (now.heater !== null && was.heater === null) this.failure = null;
    if (was.heater !== now.heater || (was.queue?.startsWith('heater.') && was.queue !== now.queue) || (was.generation !== null && was.generation !== now.generation)) {
      if (this.app.link === 'open') void this.read();
    }
  }
}

const LOST =
  'The connection was lost before the answer; nothing was sent again. A calibration belongs to the printer and goes on: this page shows it when the connection is back.';
