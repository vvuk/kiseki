// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import fixture from '../api/fixture.json';
import { ApiClient, type SocketLike } from '../api/client';
import { ALL, delta, LIST, serve } from '../api/objects-testkit';
import type { DaemonObj, GcodeOffsetObj, ToolheadObj } from '../api/types';
import { ControlView, CONTROL_WANT, type Put } from './view.svelte';

class FakeSocket implements SocketLike {
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  sent: { id: number; method: string; params: unknown }[] = [];
  send(data: string): void {
    this.sent.push(JSON.parse(data));
  }
  close(): void {
    this.onclose?.();
  }
  push(v: unknown): void {
    this.onmessage?.({ data: JSON.stringify(v) });
  }
  /** The request of `method` sent last. */
  last(method: string) {
    return this.sent.filter((r) => r.method === method).at(-1)!;
  }
}

function rig(putFile?: Put) {
  const s = new FakeSocket();
  const view = new ControlView((h) => new ApiClient(h, 'ws://test/api/ws', () => s), putFile);
  view.start();
  s.onopen?.();
  s.push(fixture.hello);
  return { view, s };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

describe('control view', () => {
  it('subscribes, loads the files and follows the objects', async () => {
    const { view, s } = rig();
    expect(view.link).toBe('open');
    expect(view.hello?.printer).toBe('trident');
    expect(view.problem).toBeNull();
    // The state topic is not used: the objects come from objects.subscribe.
    expect(s.last('subscribe').params).toEqual({ topics: ['event', 'console'] });
    s.push({ id: s.last('files.list').id, result: fixture.results['files.list'] });
    await tick();
    expect(view.files.map((f) => f.name)).toEqual(['benchy.gcode']);
    expect(view.objs.generation).toBeNull();
    await serve(s);
    expect((s.last('objects.subscribe').params as { select: unknown }).select).toEqual({
      daemon: null,
      config: null,
      machine: null,
      toolhead: null,
      'heaters.bed': null,
      'fans.part': null,
      job: null,
      last_job: null,
      gcode_offset: null,
      factors: null,
    });
    expect(Object.keys(CONTROL_WANT)).toContain('heaters.*');
    expect(view.objs.get<DaemonObj>('daemon')?.summary).toBe('printing');
    expect(view.objs.get<ToolheadObj>('toolhead')?.live_position).toEqual((ALL.toolhead as unknown as ToolheadObj).live_position);
    expect(view.job?.name).toBe('benchy.gcode');
    s.push(delta({ daemon: { summary: 'idle' } }));
    expect(view.objs.get<DaemonObj>('daemon')?.summary).toBe('idle');
    // The event log is replayed on every connection: no duplicates.
    s.push(fixture.notifications.event);
    s.push(fixture.notifications.event);
    expect(view.events.map((e) => e.seq)).toEqual([3]);
    view.stop();
  });

  it('shows one console for every client', async () => {
    const { view, s } = rig();
    const entry = (seq: number, line: string, error: unknown = null) => ({
      topic: 'console',
      data: { seq, t_s: seq, client: 9, line, output: ['ok'], error },
    });
    // Another client's line.
    s.push(entry(1, 'G28'));
    // This page's line: its outcome arrives on the topic.
    const sent = view.send(' M114 ');
    expect(s.last('gcode.run').params).toEqual({ line: 'M114' });
    s.push(entry(2, 'M114'));
    s.push({ id: s.last('gcode.run').id, result: fixture.results['gcode.run'] });
    await sent;
    // A line the machine refused ran: it is on the topic, shown once.
    const refused = view.send('G1 X9999');
    s.push(entry(3, 'G1 X9999', { code: 'refused', message: 'outside the travel', summary: null }));
    s.push({ id: s.last('gcode.run').id, error: { code: 'refused', message: 'outside the travel', summary: null } });
    await refused;
    // A line refused before it ran (a job is printing) is shown locally.
    const early = view.send('G28');
    s.push({ id: s.last('gcode.run').id, error: { code: 'state', message: 'not while printing', summary: 'printing' } });
    await early;
    expect(view.console.map((r) => [r.line, r.mine, r.error])).toEqual([
      ['G28', false, null],
      ['M114', true, null],
      ['G1 X9999', true, 'refused: outside the travel'],
      ['G28', true, 'state: not while printing'],
    ]);
    // An empty line sends nothing.
    const n = s.sent.length;
    await view.send('   ');
    expect(s.sent.length).toBe(n);
    // A restarted daemon (new instance) has a new console.
    s.push({ ...fixture.hello, instance: 'another' });
    expect(view.console).toEqual([]);
    view.stop();
  });

  it('sends the typed control methods, one request per click', async () => {
    const { view, s } = rig();
    // The macros are read at hello.
    s.push({ id: s.last('macros.list').id, result: fixture.results['macros.list'] });
    await tick();
    expect(view.macros.map((m) => m.name)).toEqual(['PA_TOWER']);
    const answer = async (method: string, p: Promise<unknown>) => {
      s.push({ id: s.last(method).id, result: fixture.results['machine.jog'] });
      return p;
    };
    await answer('machine.jog', view.jog('x', -10));
    expect(s.last('machine.jog').params).toEqual({ x: -10 });
    await answer('machine.jog', view.jog('e', 5));
    expect(s.last('machine.jog').params).toEqual({ e: 5 });
    // One jog at a time: a click while one runs sends nothing.
    const first = view.jog('y', 1);
    const jogs = s.sent.filter((r) => r.method === 'machine.jog').length;
    expect(view.isBusy('machine.jog')).toBe(true);
    expect(await view.jog('y', 1)).toBeNull();
    expect(s.sent.filter((r) => r.method === 'machine.jog').length).toBe(jogs);
    await answer('machine.jog', first);
    expect(view.isBusy('machine.jog')).toBe(false);
    await answer('machine.home', view.home(['z']));
    expect(s.last('machine.home').params).toEqual({ axes: ['z'] });
    await answer('heater.set_target', view.setTarget('bed', 60));
    expect(s.last('heater.set_target').params).toEqual({ heater: 'bed', target: 60 });
    await answer('fan.set', view.setFan('part', 0.35));
    expect(s.last('fan.set').params).toEqual({ fan: 'part', duty: 0.35 });
    // A refusal is shown until the next action.
    const off = view.allHeatersOff();
    s.push({ id: s.last('heater.off_all').id, error: { code: 'state', message: 'heater.off_all: only while the printer is idle: `machine.home` is running', summary: 'idle' } });
    expect(await off).toBeNull();
    expect(view.failure).toContain('only while the printer is idle');
    // Not a number: nothing sent.
    const n = s.sent.length;
    await view.setTarget('bed', Number.NaN);
    expect(s.sent.length).toBe(n);
    // A macro is a console line; a missing value sends nothing.
    const pa = view.macros[0];
    const run = view.runMacro(pa, { START: '0.02' });
    expect(s.last('gcode.run').params).toEqual({ line: 'PA_TOWER START=0.02' });
    s.push({ id: s.last('gcode.run').id, result: fixture.results['gcode.run'] });
    await run;
    expect(view.downloadUrl('my part.gcode')).toBe('/api/files/my%20part.gcode');
    view.stop();
  });

  it('sorts a local refusal before a later live entry', async () => {
    const { view, s } = rig();
    // A line refused before it ran is shown locally (no daemon seq).
    const refused = view.send('G28');
    s.push({ id: s.last('gcode.run').id, error: { code: 'state', message: 'not while printing', summary: 'printing' } });
    await refused;
    // A later live entry sorts after it, not above it forever.
    s.push({ topic: 'console', data: { seq: 1, t_s: 1, client: 9, line: 'M105', output: ['ok'], error: null, truncated: false } });
    expect(view.console.map((r) => [r.line, r.mine])).toEqual([
      ['G28', true],
      ['M105', false],
    ]);
    view.stop();
  });

  it('marks the values as not live while a re-subscribe is refused', async () => {
    const { view, s } = rig();
    await serve(s);
    expect(view.live).toBe(true);
    expect(view.staleWhy).toBeNull();
    // A reload changes the generation: the store lists and re-subscribes.
    s.push(delta({ 'heaters.bed': { target: 0 } }, { generation: LIST.generation + 1 }));
    await tick();
    s.push({ id: s.last('objects.list').id, result: { ...LIST, generation: LIST.generation + 1 } });
    await tick();
    expect(view.live).toBe(false);
    expect(view.staleWhy).toBe('waiting for the current values');
    // The subscribe is refused (the id went away in a second reload).
    s.push({ id: s.last('objects.subscribe').id, error: { code: 'bad-request', message: 'unknown object', summary: null } });
    await tick();
    expect(view.live).toBe(false);
    expect(view.staleWhy).toMatch(/unknown object/);
    view.stop();
  });

  it('reports a refused button and a newer API', async () => {
    const { view, s } = rig();
    const r = view.run('job.start', { file: 'benchy.gcode' });
    expect(view.isBusy('job.start')).toBe(true);
    s.push({ id: s.last('job.start').id, error: { code: 'not-found', message: 'no file', summary: null } });
    expect(await r).toBeNull();
    expect(view.isBusy('job.start')).toBe(false);
    expect(view.failure).toBe('job.start: not-found: no file');
    const ok = view.run('estop', {});
    s.push({ id: s.last('estop').id, result: fixture.results.estop });
    expect(await ok).toEqual({ halted: true, pending: false, dropped: 2 });
    expect(view.failure).toBeNull();
    s.push({ ...fixture.hello, api: 5 });
    expect(view.problem).toMatch(/version 5/);
    view.stop();
  });

  it('sends one offset request per click, never re-sent', async () => {
    const { view, s } = rig();
    const r = view.adjustOffset('z', -0.01);
    expect(s.sent.filter((m) => m.method === 'gcode_offset.adjust')).toHaveLength(1);
    expect(s.last('gcode_offset.adjust').params).toEqual({ z: -0.01 });
    s.push({ id: s.last('gcode_offset.adjust').id, result: fixture.results['gcode_offset.adjust'] });
    expect(await r).toEqual({ x: 0.1, y: -0.2, z: 0.04 });
    const f = view.adjustOffset('z', 1);
    s.push({ id: s.last('gcode_offset.adjust').id, error: { code: 'refused', message: 'max-change', summary: null } });
    expect(await f).toBeNull();
    expect(view.failure).toMatch(/gcode_offset.adjust: refused/);
    expect(s.sent.filter((m) => m.method === 'gcode_offset.adjust')).toHaveLength(2);
    expect(await view.setOffsetXY(null, null)).toBeNull();
    const x = view.setOffsetXY(0.2, null);
    expect(s.last('gcode_offset.set').params).toEqual({ x: 0.2 });
    s.push({ id: s.last('gcode_offset.set').id, result: fixture.results['gcode_offset.set'] });
    await x;
    await serve(s);
    s.push(delta({ gcode_offset: { x: 0.2 } }));
    expect(view.objs.get<GcodeOffsetObj>('gcode_offset')).toEqual({ ...(ALL.gcode_offset as unknown as GcodeOffsetObj), x: 0.2 });
    view.stop();
  });

  it('sends one factors request per call and nothing for no value', async () => {
    const { view, s } = rig();
    expect(await view.setFactors({})).toBeNull();
    expect(await view.setFactors({ speed: NaN })).toBeNull();
    expect(s.sent.filter((m) => m.method === 'factors.set')).toHaveLength(0);
    const r = view.setFactors({ speed: 90 });
    expect(view.isBusy('factors.set')).toBe(true);
    expect(s.last('factors.set').params).toEqual({ speed: 90 });
    s.push({ id: s.last('factors.set').id, result: fixture.results['factors.set'] });
    await r;
    expect(view.isBusy('factors.set')).toBe(false);
    const f = view.setFactors({ flow: 2000 });
    s.push({ id: s.last('factors.set').id, error: { code: 'bad-request', message: 'range', summary: null } });
    expect(await f).toBeNull();
    expect(view.failure).toMatch(/factors.set: bad-request/);
    view.stop();
  });

  it('uploads, deletes and lists again', async () => {
    const puts: string[] = [];
    let answer = { ok: true, status: 201, body: JSON.stringify(fixture.upload) };
    const { view, s } = rig(async (url) => {
      puts.push(url);
      return { ok: answer.ok, status: answer.status, text: async () => answer.body };
    });
    const lists = () => s.sent.filter((r) => r.method === 'files.list').length;
    const before = lists();
    const up = view.upload(new Blob(['G28\n']), 'my part.gcode');
    await tick();
    expect(puts).toEqual(['/api/files/my%20part.gcode']);
    expect(lists()).toBe(before + 1);
    s.push({ id: s.last('files.list').id, result: fixture.results['files.list'] });
    expect((await up)?.replaced).toBe(true);
    // A refusal: the API error body is shown.
    answer = { ok: false, status: 409, body: JSON.stringify({ code: 'state', message: 'in use', summary: 'printing' }) };
    expect(await view.upload(new Blob(['x']), 'benchy.gcode')).toBeNull();
    expect(view.failure).toBe('upload benchy.gcode: state: in use');
    // Delete: the method, then the list again.
    const del = view.deleteFile('benchy.gcode');
    expect(s.last('files.delete').params).toEqual({ name: 'benchy.gcode' });
    s.push({ id: s.last('files.delete').id, result: fixture.results['files.delete'] });
    await tick();
    s.push({ id: s.last('files.list').id, result: { dir: '/d', files: [] } });
    expect(await del).toBe(true);
    expect(view.files).toEqual([]);
    // Another client's upload (an event) lists again.
    const n = lists();
    s.push({ topic: 'event', data: { seq: 50, t_s: 1, level: 'info', message: 'file x.gcode uploaded (4 bytes)', progress: null } });
    expect(lists()).toBe(n + 1);
    view.stop();
  });

  it('asks about the login after a 401 upload and a lost socket', async () => {
    let lost = 0;
    const s = new FakeSocket();
    const body = JSON.stringify({ code: 'unauthorized', message: 'an API token is needed', summary: null });
    const view = new ControlView(
      (h) => new ApiClient(h, 'ws://test/api/ws', () => s),
      async () => ({ ok: false, status: 401, text: async () => body }),
      () => lost++,
    );
    view.start();
    s.onopen?.();
    s.push(fixture.hello);
    expect(await view.upload(new Blob(['x']), 'a.gcode')).toBeNull();
    expect(view.failure).toBe('upload a.gcode: unauthorized: an API token is needed');
    expect(lost).toBe(1);
    // A refused handshake looks like a lost connection to a page.
    s.close();
    expect(lost).toBe(2);
    view.stop();
  });
});
