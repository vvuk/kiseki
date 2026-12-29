// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Machine and the Fans and outputs panels on a fake socket: the
// devices, the summary and the homed axes from the objects and with them
// absent; each action one typed request, the disruptive ones asked first
// (and the setting that skips the question), the reasons shown; the
// advanced view's config, daemon, clock and stepper details; the fans'
// sliders and rules, the LEDs, and when the type is offered.
import { afterEach, describe, expect, it } from 'vitest';
import { ALL } from '../../api/objects-testkit';
import { NO_OBJECTS } from '../../api/objects';
import { prefs } from '../../shell/prefs.svelte';
import { panelDef } from '../registry';
import { cleanup, panel, type Rig } from './testkit.svelte';

afterEach(() => {
  prefs.setConfirm('machine', true);
  cleanup();
});

const D = ALL.daemon as Record<string, unknown>;
const daemon = (summary: string, more: Record<string, unknown> = {}) => ({ daemon: { ...D, summary, queue_running: null, queue_pending: 0, ...more } as never });

describe('machine panel', () => {
  it('shows the session, the devices and the homed axes', async () => {
    const p = await panel('machine', daemon('idle'));
    expect(p.text('machine-session')).toBe('session up');
    // The printer's state is the top bar's pill, not here again.
    expect(p.target.querySelector('.pp-chip')).toBeNull();
    expect(p.text('device-main')).toMatch(/main\s*btt-manta-m8p-v2\.0\s*link failed: timeout/);
    expect(p.q('device-main')!.classList.contains('down')).toBe(true);
    expect([...p.q('machine-homed')!.querySelectorAll('.ax.on')].map((a) => a.textContent)).toEqual(['X', 'Y']);
    // No position, home, motor or fan controls here (Toolhead's and the others').
    for (const t of ['Home all', 'Enable motors', 'Release motors']) expect(p.btn(t)).toBeNull();
    expect(p.target.querySelector('input[type="range"]')).toBeNull();
  });

  // Review finding 11: during an operation the homed axes and the
  // devices are from before it, and say so.
  it('marks the homed axes and devices as from before the operation under way', async () => {
    const p = await panel('machine', { ...daemon('printing'), machine: { ...(ALL.machine as object), age_s: 16 } as never });
    for (const id of ['machine-homed', 'machine-devices']) expect(p.q(id)!.title).toMatch(/are from before it$/);
    expect(p.q('machine-homed')!.querySelector<HTMLElement>('.ax')!.title).toMatch(/homed\n.*from before it$/);
    expect(p.q('machine-homed')!.classList.contains('old')).toBe(true);
    expect(p.q('machine-devices')!.classList.contains('old')).toBe(true);
    const q = await panel('machine', daemon('idle'));
    expect(q.q('machine-homed')!.title).toBe('');
    expect(q.q('machine-homed')!.classList.contains('old')).toBe(false);
  });

  it('renders with every object absent', async () => {
    const p = await panel('machine', {}, 'advanced', false);
    expect(p.q('machine-session')).toBeNull();
    expect(p.text('machine-lock')).toMatch(/State not live/);
    expect(p.q<HTMLButtonElement>('machine-recover')!.disabled).toBe(true);
    const q = await panel('machine', { daemon: null, machine: null, toolhead: null, 'devices.main': null, 'steppers.stepper_x': null, config: null }, 'advanced');
    expect(q.q('panel-error')).toBeNull();
    expect(q.target.textContent).toContain('No devices reported');
  });

  it('Recover: one machine.recover, the main action while faulted, no question', async () => {
    const p = await panel('machine', daemon('faulted'));
    const r = p.q<HTMLButtonElement>('machine-recover')!;
    expect(r.classList.contains('primary')).toBe(true);
    p.click(r);
    expect(p.actions()).toEqual([{ method: 'machine.recover', params: {} }]);
    const q = await panel('machine', daemon('printing'));
    expect(q.q<HTMLButtonElement>('machine-recover')!.disabled).toBe(true);
    expect(q.q<HTMLButtonElement>('machine-recover')!.classList.contains('primary')).toBe(false);
    expect(q.q('machine-recover')!.title).toBe('Nothing to recover: the printer is printing');
  });

  it('Reconnect and Reload config ask first, saying what happens; Keep sends nothing', async () => {
    const p = await panel('machine', daemon('idle'));
    p.click(p.q('machine-reconnect'));
    expect(p.actions()).toEqual([]);
    expect(p.text('ask-reconnect-text')).toMatch(/heaters off, motors released, homing lost/);
    p.click(p.q('ask-reconnect-no'));
    expect(p.q('ask-reconnect')).toBeNull();
    p.click(p.q('machine-reconnect'));
    p.click(p.q('ask-reconnect-yes'));
    expect(p.actions()).toEqual([{ method: 'session.reconnect', params: {} }]);
    p.click(p.q('machine-reload'));
    expect(p.text('ask-reload-text')).toMatch(/heaters off, motors released/);
    p.click(p.q('ask-reload-yes'));
    expect(p.actions().at(-1)).toEqual({ method: 'config.reload', params: {} });
    expect(p.actions()).toHaveLength(2);
  });

  it('what an action does is its tooltip, not text on the panel; nor is the running command', async () => {
    const p = await panel('machine', daemon('idle', { queue_running: 'gcode.run', queue_pending: 2 }));
    expect(p.q('machine-reconnect')!.title).toMatch(/^Ends the session/);
    expect(p.q('machine-reload')!.title).toMatch(/^Reads the config file again/);
    expect(p.target.textContent).not.toMatch(/Ends the session|Reads the config file|gcode\.run/);
    expect(p.target.textContent).toContain('2 waiting');
  });

  it('the setting sends Reconnect at once', async () => {
    prefs.setConfirm('machine', false);
    const p = await panel('machine', daemon('faulted'));
    p.click(p.q('machine-reconnect'));
    expect(p.actions()).toEqual([{ method: 'session.reconnect', params: {} }]);
    expect(p.q('ask-reconnect')).toBeNull();
  });

  it('More: abort and clear the queue ask first; skip dwell does not; each by the queue', async () => {
    const idle = await panel('machine', daemon('idle'));
    expect(idle.q('machine-abort')!.title).toBe('No command is running');
    expect(idle.q('machine-clear')!.title).toBe('No command is waiting');
    idle.click(idle.q('machine-skip'));
    // A double click skips one dwell, not two (review note 17), even
    // when the first is answered before the second click.
    idle.s.answer('machine.skip_dwell', {});
    await idle.flush();
    expect(idle.q<HTMLButtonElement>('machine-skip')!.disabled).toBe(false);
    idle.click(idle.q('machine-skip'));
    expect(idle.actions()).toEqual([{ method: 'machine.skip_dwell', params: {} }]);
    const p = await panel('machine', daemon('idle', { queue_running: 'G28', queue_pending: 3 }));
    p.click(p.q('machine-abort'));
    expect(p.text('ask-abort-text')).toMatch(/emergency stop is the reliable stop/);
    // Everything an abort ends (review finding 7; `Machine::abort`).
    expect(p.text('ask-abort-text')).toMatch(/heat wait \(M109\/M190\) ends with every heater set to 0/);
    expect(p.text('ask-abort-text')).toMatch(/heater calibration ends with its heater off/);
    expect(p.text('ask-abort-text')).toMatch(/dwell with nothing moving ends/);
    p.click(p.q('ask-abort-yes'));
    p.click(p.q('machine-clear'));
    p.click(p.q('ask-clear-yes'));
    expect(p.actions()).toEqual([
      { method: 'machine.abort', params: {} },
      { method: 'queue.clear', params: {} },
    ]);
    const job = await panel('machine', daemon('printing', { queue_running: 'job.start' }));
    expect(job.q<HTMLButtonElement>('machine-abort')!.disabled).toBe(true);
    expect(job.q('machine-abort')!.title).toMatch(/Not during a job/);
    expect(job.q<HTMLButtonElement>('machine-reconnect')!.disabled).toBe(true);
    expect(job.q('machine-reconnect')!.title).toMatch(/Not during a job/);
  });

  it('withdraws a question when the action is no longer possible', async () => {
    const p = await panel('machine', daemon('idle'));
    p.click(p.q('machine-reconnect'));
    expect(p.q('ask-reconnect')).not.toBeNull();
    p.s.push({ topic: 'objects', data: { seq: 50, generation: p.app.objs.generation ?? 0, changed: { daemon: { summary: 'printing' } }, added: [], removed: [] } });
    await p.flush();
    expect(p.q('ask-reconnect')).toBeNull();
  });

  it('advanced: config messages, daemon, clocks and links, steppers', async () => {
    const p = await panel('machine', { ...daemon('idle'), config: { ...(ALL.config as object), ok: false, errors: ['line 3: bad'] } as never }, 'advanced');
    expect(p.text('machine-config-errors')).toBe('line 3: bad');
    expect(p.target.textContent).toContain('5f1c0a9e3b7d2468');
    expect(p.text('machine-device-table')).toMatch(/main\s*1a2b3c4d\s*-12\.50\s*3\.5\s*40\s*120 · 4 KiB\s*130 · 2 KiB/);
    expect(p.text('machine-steppers')).toContain('stepper_x');
    p.props.view = 'basic';
    await p.flush();
    expect(p.q('machine-steppers')).toBeNull();
  });

  it('as the popover: Recover and Reconnect only', async () => {
    const p = await panel('machine', daemon('idle'));
    p.props.options = { popover: true };
    await p.flush();
    expect(p.q('machine-recover')).not.toBeNull();
    expect(p.q('machine-reconnect')).not.toBeNull();
    expect(p.q('machine-reload')).toBeNull();
    expect(p.q('machine-more')).toBeNull();
  });
});

describe('fans and outputs panel', () => {
  const free = { 'fans.part': { ...(ALL['fans.part'] as object), rule: null, duty: 0.4, heater: null, forced: false } as never };
  it('a slider for a fan set by hand (fan.set on release), the rule for one set by its config', async () => {
    const p = await panel('fans', { ...daemon('idle'), ...free });
    const s = p.q<HTMLInputElement>('fan-part-slider')!;
    expect(s.value).toBe('40');
    s.dispatchEvent(new Event('pointerdown', { bubbles: true }));
    s.value = '75';
    s.dispatchEvent(new Event('input', { bubbles: true }));
    expect(p.actions()).toEqual([]);
    s.dispatchEvent(new Event('change', { bubbles: true }));
    expect(p.actions()).toEqual([{ method: 'fan.set', params: { fan: 'part', duty: 0.75 } }]);
    const q = await panel('fans', { ...daemon('idle'), 'fans.part': { ...(ALL['fans.part'] as object), forced: true } as never });
    expect(q.q('fan-part-slider')).toBeNull();
    expect(q.text('fan-part-rule')).toBe('rule: with-motors');
    expect(q.text('fan-part-forced')).toMatch(/Held on by heater extruder/);
  });

  it('disables the sliders with the reason; shows the LEDs read only', async () => {
    const p = await panel('fans', { ...daemon('faulted'), ...free });
    const s = p.q<HTMLInputElement>('fan-part-slider')!;
    expect(s.disabled).toBe(true);
    expect(s.getAttribute('aria-describedby')).toBe(p.q('fans-lock')!.id);
    expect(p.text('led-status')).toMatch(/status\s*neopixel/);
    expect(p.q('led-status')!.querySelector('.swc')!.getAttribute('style')).toContain('rgb(255, 0, 0)');
    expect(p.target.querySelectorAll('[data-testid="led-status"] button, [data-testid="led-status"] input')).toHaveLength(0);
  });

  it('is offered only where the printer has a fan or an LED', async () => {
    const def = panelDef('fans')!;
    expect(def.available(NO_OBJECTS)).toBe(false);
    const p: Rig = await panel('fans', daemon('idle'));
    expect(def.available(p.app.objs.narrow(def.probe!))).toBe(true);
  });
});
