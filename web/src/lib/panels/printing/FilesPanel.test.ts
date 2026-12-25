// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Files panel on a fake socket: the list from the `files` object (no
// Refresh) or from `files.list` (Refresh), the running file marked and
// not deletable, Print (one `job.start`, idle only, the reason shown),
// Delete (asks first, the setting), the upload (progress, the size limit
// checked before sending, the daemon's refusal shown, a replace asked
// first, a file dropped on the panel), and the advanced sort and search.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { ALL } from '../../api/objects-testkit';
import { MAX_UPLOAD } from '../../api/types';
import { transport, type Put } from '../../control/files.svelte';
import { prefs } from '../../shell/prefs.svelte';
import { cleanup, panel, type, type Rig } from './testkit.svelte';

const realPut = transport.put;
let puts: { url: string; size: number; progress?: (s: number, t: number) => void; done: (r: { ok: boolean; status: number; body: string }) => void }[] = [];
beforeEach(() => {
  puts = [];
  transport.put = ((url, body, progress, signal) =>
    new Promise((resolve, reject) => {
      signal?.addEventListener('abort', () => reject(new Error('the upload was stopped')));
      puts.push({ url, size: body.size, progress, done: (r) => resolve({ ok: r.ok, status: r.status, text: async () => r.body }) });
    })) as Put;
});
afterEach(() => {
  transport.put = realPut;
  prefs.setConfirm('delete', true);
  cleanup();
});

const idleD = { ...(ALL.daemon as object), summary: 'idle', queue_running: null } as never;
const noJob = { ...(ALL.job as object), state: 'none', name: null } as never;
const FILES = { dir: '/gcode', files: [{ name: 'b.gcode', size: 2048 }, { name: 'a.gcode', size: 5 * 1024 * 1024 }, { name: 'c.gcode', size: 10 }] } as never;
const idle = { daemon: idleD, job: noJob, files: FILES };
const names = (p: Rig) => [...p.target.querySelectorAll<HTMLElement>('[data-testid="file-row"]')].map((r) => r.dataset.name);
const row = (p: Rig, name: string) => p.target.querySelector<HTMLElement>(`[data-testid="file-row"][data-name="${name}"]`)!;
const inRow = (p: Rig, name: string, id: string) => row(p, name).querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!;
function drop(p: Rig, file: { name: string; size: number }) {
  const e = new Event('drop', { bubbles: true, cancelable: true });
  Object.defineProperty(e, 'dataTransfer', { value: { types: ['Files'], files: [file] } });
  p.q('files-panel')!.dispatchEvent(e);
}
/** A file-like object of a given size (the panel reads name and size). */
const fake = (name: string, size: number) => ({ name, size }) as unknown as File;

describe('files panel', () => {
  it('lists the files object, sizes in words, no Refresh while it is served', async () => {
    const p = await panel('files', idle);
    expect(names(p)).toEqual(['b.gcode', 'a.gcode', 'c.gcode']);
    expect(row(p, 'a.gcode').textContent).toContain('5.0 MiB');
    expect(row(p, 'b.gcode').textContent).toContain('2 KiB');
    expect(row(p, 'c.gcode').textContent).toContain('10 B');
    expect(p.q('files-refresh')).toBeNull();
  });

  it('falls back to files.list with a Refresh button when the object is absent', async () => {
    const p = await panel('files', { daemon: idleD, job: noJob, files: null });
    p.s.answer('files.list', { dir: '/g', files: [{ name: 'x.gcode', size: 1 }] });
    await p.flush();
    expect(names(p)).toEqual(['x.gcode']);
    const before = p.sent('files.list').length;
    p.click(p.q('files-refresh'));
    expect(p.sent('files.list')).toHaveLength(before + 1);
  });

  it('prints with one job.start while idle; locked with the reason during a job', async () => {
    const p = await panel('files', idle);
    p.click(inRow(p, 'a.gcode', 'file-print'));
    expect(p.actions()).toEqual([{ method: 'job.start', params: { file: 'a.gcode' } }]);
    const q = await panel('files', { files: FILES, daemon: { ...(ALL.daemon as object), summary: 'printing' } as never, job: { ...(ALL.job as object), state: 'running', name: 'b.gcode' } as never });
    expect(q.text('files-print-why')).toBe('Unavailable while a job is running.');
    const pr = inRow(q, 'a.gcode', 'file-print');
    expect(pr.disabled).toBe(true);
    expect(pr.getAttribute('aria-describedby')).toBe(q.q('files-print-why')!.id);
    // The running file: marked, no Print, Delete disabled pointing at the mark.
    expect(row(q, 'b.gcode').querySelector('[data-testid="file-running"]')).not.toBeNull();
    expect(row(q, 'b.gcode').querySelector('[data-testid="file-print"]')).toBeNull();
    const del = inRow(q, 'b.gcode', 'file-delete');
    expect(del.disabled).toBe(true);
    expect(del.getAttribute('aria-describedby')).toBe(row(q, 'b.gcode').querySelector('[data-testid="file-running"]')!.id);
  });

  it("marks a paused job's file as paused, and frees a finished job's file", async () => {
    const p = await panel('files', { files: FILES, daemon: { ...(ALL.daemon as object), summary: 'paused' } as never, job: { ...(ALL.job as object), state: 'paused', name: 'b.gcode' } as never });
    expect(row(p, 'b.gcode').querySelector('[data-testid="file-running"]')!.textContent).toBe('paused');
    const q = await panel('files', { files: FILES, daemon: idleD, job: { ...(ALL.job as object), state: 'done', name: 'b.gcode' } as never });
    expect(row(q, 'b.gcode').querySelector('[data-testid="file-running"]')).toBeNull();
    expect(inRow(q, 'b.gcode', 'file-delete').disabled).toBe(false);
  });

  it('deletes after asking, naming the file; Keep sends nothing; the setting skips the question', async () => {
    const p = await panel('files', idle);
    p.click(inRow(p, 'c.gcode', 'file-delete'));
    expect(p.actions()).toEqual([]);
    expect(p.text('files-delete-ask-text')).toMatch(/Delete c\.gcode/);
    p.click(p.q('files-delete-ask-no'));
    expect(p.q('files-delete-ask')).toBeNull();
    expect(p.actions()).toEqual([]);
    p.click(inRow(p, 'c.gcode', 'file-delete'));
    p.click(p.q('files-delete-ask-yes'));
    expect(p.actions()).toEqual([{ method: 'files.delete', params: { name: 'c.gcode' } }]);
    // One at a time: answered before the next.
    p.s.answer('files.delete', { name: 'c.gcode' });
    await p.flush();
    prefs.setConfirm('delete', false);
    p.click(inRow(p, 'b.gcode', 'file-delete'));
    expect(p.actions().at(-1)).toEqual({ method: 'files.delete', params: { name: 'b.gcode' } });
    expect(p.q('files-delete-ask')).toBeNull();
  });

  it('uploads a dropped file with its progress, and shows the daemon refusal', async () => {
    const p = await panel('files', idle);
    drop(p, fake('new.gcode', 1000));
    await p.flush();
    expect(puts).toHaveLength(1);
    expect(puts[0].url).toBe('/api/files/new.gcode');
    puts[0].progress!(250, 1000);
    await p.flush();
    expect(p.text('files-progress')).toMatch(/Uploading new\.gcode\s*25%/);
    expect(p.q<HTMLButtonElement>('files-upload')!.disabled).toBe(true);
    puts[0].done({ ok: false, status: 409, body: JSON.stringify({ code: 'state', message: 'in use' }) });
    await p.flush();
    expect(p.q('files-progress')).toBeNull();
    expect(p.text('files-refused')).toBe('upload new.gcode: state: in use');
  });

  // Review finding 4: a refusal stays only until a later upload.
  it("a later upload clears an earlier upload's refusal; the line names the file", async () => {
    const p = await panel('files', idle);
    drop(p, fake('.hidden.gcode', 10));
    await p.flush();
    puts[0].done({ ok: false, status: 400, body: JSON.stringify({ code: 'bad-request', message: 'a name may not start with a dot' }) });
    await p.flush();
    expect(p.text('files-refused')).toBe('upload .hidden.gcode: bad-request: a name may not start with a dot');
    drop(p, fake('good.gcode', 10));
    await p.flush();
    expect(p.q('files-refused')).toBeNull();
    puts[1].done({ ok: true, status: 200, body: JSON.stringify({ name: 'good.gcode', size: 10 }) });
    await p.flush();
    expect(p.q('files-refused')).toBeNull();
    expect(p.app.failures.filter((f) => f.method.startsWith('upload '))).toEqual([]);
  });

  // Review finding 5: several files or a folder dropped; an upload stopped.
  it('refuses several dropped files and a dropped folder, saying so; an upload can be stopped', async () => {
    const p = await panel('files', idle);
    const many = new Event('drop', { bubbles: true, cancelable: true });
    Object.defineProperty(many, 'dataTransfer', { value: { types: ['Files'], files: [fake('x.gcode', 1), fake('y.gcode', 1)] } });
    p.q('files-panel')!.dispatchEvent(many);
    await p.flush();
    expect(puts).toHaveLength(0);
    expect(p.text('files-toobig')).toBe('2 files were dropped: drop one G-code file at a time. Nothing was sent.');
    const dir = new Event('drop', { bubbles: true, cancelable: true });
    Object.defineProperty(dir, 'dataTransfer', { value: { types: ['Files'], files: [fake('prints', 0)], items: [{ webkitGetAsEntry: () => ({ isDirectory: true, name: 'prints' }) }] } });
    p.q('files-panel')!.dispatchEvent(dir);
    await p.flush();
    expect(puts).toHaveLength(0);
    expect(p.text('files-toobig')).toBe('prints is a folder: drop a G-code file. Nothing was sent.');
    drop(p, fake('long.gcode', 1000));
    await p.flush();
    expect(puts).toHaveLength(1);
    p.click(p.q('files-stop'));
    await p.flush();
    await p.flush();
    expect(p.q('files-progress')).toBeNull();
    expect(p.text('files-stopped')).toBe('The upload of long.gcode was stopped; nothing was kept.');
    expect(p.q('files-refused')).toBeNull();
  });

  it('refuses a file over MAX_UPLOAD before sending anything', async () => {
    const p = await panel('files', idle);
    drop(p, fake('huge.gcode', MAX_UPLOAD + 1));
    await p.flush();
    expect(puts).toHaveLength(0);
    expect(p.text('files-toobig')).toMatch(/huge\.gcode is 256\.0 MiB: the daemon takes at most 256\.0 MiB\. Nothing was sent/);
    drop(p, fake('edge.gcode', MAX_UPLOAD));
    await p.flush();
    expect(puts).toHaveLength(1);
  });

  it('asks before replacing a file of that name; never the running one', async () => {
    const p = await panel('files', idle);
    drop(p, fake('a.gcode', 10));
    await p.flush();
    expect(puts).toHaveLength(0);
    expect(p.text('files-replace-text')).toMatch(/Replace a\.gcode/);
    p.click(p.q('files-replace-yes'));
    await p.flush();
    expect(puts).toHaveLength(1);
    const q = await panel('files', { files: FILES, daemon: { ...(ALL.daemon as object), summary: 'printing' } as never, job: { ...(ALL.job as object), state: 'running', name: 'b.gcode' } as never });
    drop(q, fake('b.gcode', 10));
    await q.flush();
    expect(puts).toHaveLength(1);
    expect(q.text('files-toobig')).toMatch(/the file the job prints/);
  });

  it('uploads nothing while the state is not live', async () => {
    const p = await panel('files', {}, 'basic', false);
    expect(p.q<HTMLButtonElement>('files-upload')!.disabled).toBe(true);
    expect(p.text('files-lock')).toMatch(/State not live/);
    drop(p, fake('n.gcode', 1));
    await p.flush();
    expect(puts).toHaveLength(0);
  });

  it('advanced: sorts by name or size (again: reversed) and searches', async () => {
    const p = await panel('files', idle, 'advanced');
    expect(names(p)).toEqual(['a.gcode', 'b.gcode', 'c.gcode']);
    p.click(p.q('files-sort-size'));
    expect(p.options.at(-1)).toMatchObject({ sort: 'size', desc: false });
    expect(names(p)).toEqual(['c.gcode', 'b.gcode', 'a.gcode']);
    p.click(p.q('files-sort-size'));
    expect(names(p)).toEqual(['a.gcode', 'b.gcode', 'c.gcode']);
    type(p.q<HTMLInputElement>('files-search'), 'B.G');
    expect(names(p)).toEqual(['b.gcode']);
    type(p.q<HTMLInputElement>('files-search'), 'zzz');
    expect(p.text('files-nomatch')).toMatch(/No file matches/);
  });
});
