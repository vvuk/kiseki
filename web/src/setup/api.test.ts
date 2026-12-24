// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { ApiClient, ApiFailure, type SocketLike } from '../lib/api/client';
import { fileLabel, kindOf, SetupError, validateTarget, WsSetupApi } from './api';
import { parseRoute, hrefFor } from './nav.svelte';
import { applyEndsSession, statePill } from './words';
import { basedOnBoard, boardIdProblem, builtPrinter, copiedBoard, includingTemplate } from './start';
import { lineDiff } from './diff';
import { Offsets } from './text';
import { parseKdl } from './mock/kdl';
import type { FileInfo, SetupState } from './types';

/** A fake socket the test answers for the daemon. */
class FakeSocket implements SocketLike {
  readyState = 0;
  sent: { id: number; method: string; params: unknown }[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  send(d: string) {
    this.sent.push(JSON.parse(d));
  }
  close() {
    this.onclose?.();
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
    this.onmessage?.({ data: JSON.stringify({ type: 'hello', api: 0, daemon: 't' }) });
  }
  answer(msg: object) {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }
}

function connected() {
  let sock: FakeSocket | null = null;
  const client = new ApiClient({ hello: () => {}, note: () => {}, change: () => {} }, 'ws://x/api/ws', () => (sock = new FakeSocket()));
  client.start();
  sock!.open();
  return { client, sock: sock!, api: new WsSetupApi(client) };
}

describe('setup API client', () => {
  it('sends the section 10 methods and params', async () => {
    const { sock, api } = connected();
    const calls: [Promise<unknown>, string, unknown][] = [
      [api.read('board:x'), 'setup.read', { id: 'board:x' }],
      [api.read('printer', 'b1'), 'setup.read', { id: 'printer', backup: 'b1' }],
      [api.write('printer', 't', null), 'setup.write', { id: 'printer', text: 't', base_hash: null, allow_errors: false }],
      [api.validate('printer', { printer: 't' }), 'setup.validate', { target: 'printer', drafts: { printer: 't' } }],
      [api.outline('t', 'board'), 'setup.outline', { text: 't', kind: 'board' }],
      [api.edit('t', []), 'setup.edit', { text: 't', edits: [] }],
      [api.remove('board:x', 'h'), 'setup.delete', { id: 'board:x', base_hash: 'h' }],
      [api.backups('printer'), 'setup.backups', { id: 'printer' }],
      [api.schema('board'), 'setup.schema', { kind: 'board' }],
      [api.boardResources('b'), 'setup.board_resources', { board: 'b' }],
      [api.reload(), 'config.reload', {}],
      [api.state(), 'setup.state', {}],
      [api.files(), 'setup.files', {}],
      [api.read('include:b.kdl', undefined, 'include:m/a.kdl'), 'setup.read', { id: 'include:b.kdl', from: 'include:m/a.kdl' }],
    ];
    const reqs = sock.sent.filter((r) => r.method !== 'subscribe');
    expect(reqs.map((r) => [r.method, r.params])).toEqual(calls.map(([, m, p]) => [m, p]));
    // Unwrapped results.
    sock.answer({ id: reqs[5].id, result: { text: 'new' } });
    expect(await calls[5][0]).toBe('new');
    sock.answer({ id: reqs[12].id, result: { files: [{ id: 'printer' }] } });
    expect(await calls[12][0]).toEqual([{ id: 'printer' }]);
  });

  it('gives a conflict its text and hash, and other errors their code', async () => {
    const { sock, api } = connected();
    const w = api.write('printer', 'mine', 'h0');
    const r = api.write('template:x', 'x', null);
    const reqs = sock.sent.filter((x) => x.method === 'setup.write');
    sock.answer({ id: reqs[0].id, error: { code: 'conflict', message: 'changed', summary: null, data: { text: 'theirs', hash: 'h1' } } });
    sock.answer({ id: reqs[1].id, error: { code: 'refused', message: 'read-only', summary: null } });
    const e1 = await w.catch((e) => e);
    expect(e1).toBeInstanceOf(SetupError);
    expect(e1.conflict).toEqual({ text: 'theirs', hash: 'h1' });
    const e2 = await r.catch((e) => e);
    expect([e2.code, e2.conflict, e2.message]).toEqual(['refused', null, 'read-only']);
  });

  it('says when an answer was lost with the connection', async () => {
    const { sock, api } = connected();
    const w = api.write('printer', 't', null);
    sock.close();
    const e = await w.catch((x) => x);
    expect([e.code, e.lost]).toEqual(['io', true]);
    const f = new ApiFailure({ code: 'conflict', message: 'm', summary: null, data: 1 } as never);
    expect(f.data).toBe(1);
  });

  it('reads a conflict over a file that is gone (the daemon sends a null hash)', () => {
    const e = new SetupError('conflict', 'removed', { text: '', hash: null });
    expect(e.conflict).toEqual({ text: '', hash: null });
    expect(new SetupError('conflict', 'x', { text: '' }).conflict).toBeNull();
  });

  it('names files and their check', () => {
    expect(kindOf('board:x')).toBe('board');
    expect(kindOf('include:a/b.kdl')).toBe('include');
    expect(fileLabel('board:x')).toBe('x.board.kdl');
    expect(fileLabel('printer', { path: '/a/b/my.kdl' })).toBe('my.kdl');
    expect(fileLabel('include:printers/a.kdl')).toBe('printers/a.kdl');
    expect(validateTarget('include:a.kdl')).toBe('printer');
    expect(validateTarget('board:x')).toBe('board:x');
  });
});

describe('routes', () => {
  it('reads and writes the hash routes', () => {
    expect(parseRoute('')).toEqual({ page: 'home' });
    expect(parseRoute('#/boards')).toEqual({ page: 'boards' });
    expect(parseRoute('#/printer')).toEqual({ page: 'file', id: 'printer' });
    for (const id of ['printer', 'include:printers/a b.kdl', 'board:my-skr', 'template:sovol-zero']) expect(parseRoute(hrefFor(id))).toEqual({ page: 'file', id });
    expect(hrefFor('board:x')).toBe('#/board/x');
    expect(parseRoute('#/nope').page).toBe('unknown');
  });
});

describe('words', () => {
  const st = (kind: SetupState['config']['kind'], summary: SetupState['summary'] = 'config-error'): SetupState => ({
    config: { kind, file: 'printer', path: '/p', diagnostics: [] },
    summary,
    writable: true,
    why_not: null,
    user_board_dir: '/b',
    fw_tool: false,
  });
  it('puts the link first, then the config, then the summary', () => {
    expect(statePill({ link: 'connecting', state: null, error: null }).text).toBe('Connecting');
    expect(statePill({ link: 'closed', state: st('ok'), error: null }).text).toBe('Disconnected');
    expect(statePill({ link: 'open', state: null, error: 'x' })).toMatchObject({ text: 'State unknown', tone: 'fault' });
    expect(statePill({ link: 'open', state: st('missing'), error: null })).toMatchObject({ text: 'No printer defined', tone: 'warn' });
    expect(statePill({ link: 'open', state: st('errors'), error: null })).toMatchObject({ text: 'Config has errors', tone: 'fault' });
    expect(statePill({ link: 'open', state: st('ok', 'idle'), error: null })).toMatchObject({ text: 'Idle', tone: 'ok' });
  });
  it('says when the saved file is not applied yet', () => {
    const changed = (s: SetupState): SetupState => ({ ...s, config: { ...s.config, changed: true } });
    const p = statePill({ link: 'open', state: changed(st('empty')), error: null });
    expect(p).toMatchObject({ text: 'Saved, not applied', tone: 'warn' });
    expect(p.title).toContain('no printer defined');
    expect(statePill({ link: 'open', state: changed(st('ok', 'idle')), error: null }).title).toContain('running: idle');
    expect(applyEndsSession('config-error')).toBe(false);
    expect(applyEndsSession('idle')).toBe(true);
    expect(applyEndsSession(undefined)).toBe(true);
  });
});

describe('new files', () => {
  const files = [{ id: 'board:mine', writable: true }, { id: 'board:shipped', writable: false }] as FileInfo[];
  it('checks a new board id', () => {
    expect(boardIdProblem('', files)).toMatch(/Give/);
    expect(boardIdProblem('My Board', files)).toMatch(/Lower-case/);
    expect(boardIdProblem('mine', files)).toMatch(/already/);
    expect(boardIdProblem('shipped', files)).toMatch(/cannot be created from this page yet/);
    expect(boardIdProblem('a.b-1', files)).toBeNull();
  });
  it('writes texts that parse', () => {
    for (const t of [builtPrinter({ device: 'main', board: 'btt-skr-mini-e3-v3.0', link: { name: 'usb', how: 'sim' }, kinematics: 'corexy' }), includingTemplate('sovol-zero'), basedOnBoard('btt-ebb36-v1.2'), copiedBoard('x', 'format-version 1\n')]) {
      expect('nodes' in parseKdl(t)).toBe(true);
    }
    const b = builtPrinter({ device: 'main', board: 'b', link: { name: 'can', how: 'can', id: 'tool' }, kinematics: null });
    expect(b).toContain('device "main" board="b" {\n    link "can" interface="can0" id="tool"\n}');
    expect(b).not.toContain('kinematics');
  });
});

describe('text helpers', () => {
  it('maps bytes, lines and columns', () => {
    const o = new Offsets('aé\n😀b\nc');
    expect(o.byte(2)).toBe(3);
    expect(o.index(3)).toBe(2);
    expect(o.index(4)).toBe(3);
    expect(o.byte(6)).toBe(9);
    expect(o.index(8)).toBe(5);
    expect(o.line(4)).toBe(2);
    expect(o.at(2, 3)).toBe(6);
    expect(o.at(3, 99)).toBe(8);
    expect(o.slice({ start: 4, end: 9 })).toBe('😀b');
  });
  it('marks lines only one text has', () => {
    const d = lineDiff('a\nb\nc', 'a\nx\nc');
    expect(d.a.map((l) => l.only)).toEqual([false, true, false]);
    expect(d.b.map((l) => l.only)).toEqual([false, true, false]);
  });
});

describe('session', () => {
  it('says so when the daemon does not know the setup methods', async () => {
    const { Session } = await import('./session.svelte');
    const fail = () => Promise.reject(new SetupError('unknown-method', 'unknown method `setup.state`', undefined, false));
    const s = new Session({ state: fail, files: fail } as never);
    await s.refresh();
    expect(s.error).toMatch(/does not offer Setup/);
    const other = new Session({ state: () => Promise.reject(new SetupError('io', 'disk full', undefined, false)), files: fail } as never);
    await other.refresh();
    expect(other.error).toBe('disk full');
  });
});
