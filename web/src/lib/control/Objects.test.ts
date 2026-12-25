// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Objects panel: plate, list, select and confirm, refusals, refresh.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import fixture from '../api/fixture.json';
import { delta, jobObj, serve } from '../api/objects-testkit';
import type { JobObject, JobObjectsResult, JobStatus, StateDoc } from '../api/types';
import { FakeSocket } from '../calibration/testkit';
import Objects from './Objects.svelte';
import { openApp } from '../shell/app-testkit';
import { ExcludeModel } from './exclude.svelte';
import { prefs } from '../shell/prefs.svelte';
import { ASK_GUARD_MS, askGuard } from './ask.svelte';

// What the question sends is tested without its guard time (the guard
// has its own tests below and in confirm.test.ts).
askGuard.ms = 0;

/** What the panel says with no labelled objects to show. */
const NONE = 'No labelled objects in job.';
const tick = () => new Promise((r) => setTimeout(r, 0));
const base = fixture.results['state.get'] as unknown as StateDoc;
const jobBase = fixture.notifications.job.data;

const mounted: { c: object; view: { stop(): void } }[] = [];
afterEach(() => {
  vi.useRealTimers();
  askGuard.ms = 0;
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.view.stop();
  }
  document.body.innerHTML = '';
});

async function page() {
  const s = new FakeSocket();
  const app = openApp(s);
  const view = new ExcludeModel(app);
  view.start();
  await serve(s, { job: jobObj(null) });
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(Objects, { target, props: { view } });
  mounted.push({ c, view: { stop: () => (view.stop(), app.stop()) } });
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const qa = (id: string) => [...target.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`)];
  return { s, view, target, q, qa };
}

type P = Awaited<ReturnType<typeof page>>;

const ob = (name: string, polygon: [number, number][], center: [number, number] | null): JobObject => ({ name, polygon, center, excluded: false, current: false });
const SQUARE: [number, number][] = [[10, 10], [30, 10], [30, 30], [10, 30]];
const list = (job = 'i-1', objects: JobObject[] = [ob('a', SQUARE, [20, 20]), ob('b', [], [100, 50]), ob('c', [], null)]): JobObjectsResult => ({
  job,
  objects,
  bed: { x: [0, 200], y: [0, 100] },
});
const stateWith = (over: Record<string, unknown> | null): StateDoc =>
  ({ ...base, job: over === null ? null : { ...jobBase, id: 'i-1', object_count: 3, current_object: 'b', excluded_objects: [], state: 'running', ...over } }) as unknown as StateDoc;

/** The `job` object of `stateWith(over)`. */
const jobWith = (over: Record<string, unknown> | null) => jobObj(stateWith(over).job as JobStatus | null);

/** Push a state with a job; answer the `job.objects` it asks for. */
async function show(p: P, over: Record<string, unknown> = {}, l: JobObjectsResult = list()) {
  p.s.push(delta({ job: jobWith(over) }));
  await tick();
  p.s.push({ id: p.s.last('job.objects').id, result: l });
  await tick();
  flushSync();
}
const click = (e: Element | null | undefined) => {
  (e as HTMLElement).dispatchEvent(new MouseEvent('click', { bubbles: true }));
  flushSync();
};
const items = (p: P) => p.qa('item');
const pickBtn = (p: P, name: string) => items(p).map((i) => i.querySelector<HTMLButtonElement>('.pick')!).find((b) => b.textContent?.trim() === name)!;
const shape = (p: P, name: string) => p.qa('shape').find((g) => g.dataset.name === name)!;

describe('objects panel: when it shows', () => {
  it('is absent with no job, with no labels, and asks for nothing', async () => {
    const p = await page();
    p.s.push(delta({ job: jobWith(null) }));
    await tick();
    flushSync();
    expect(p.s.sent.filter((r) => r.method === 'job.objects')).toEqual([]);
    expect(p.target.textContent!.trim()).toBe(NONE);
    p.s.push(delta({ job: jobWith({ object_count: 0, current_object: null }) }));
    await tick();
    flushSync();
    expect(p.s.sent.filter((r) => r.method === 'job.objects')).toEqual([]);
    expect(p.target.textContent!.trim()).toBe(NONE);
    expect(p.view.objectsError).toBeNull();
  });

  it('shows with labelled objects and hides again when the job ends', async () => {
    const p = await page();
    await show(p);
    expect(p.q('plate')).not.toBeNull();
    expect(items(p).length).toBe(3);
    p.s.push(delta({ job: jobWith(null) }));
    flushSync();
    expect(p.target.textContent!.trim()).toBe(NONE);
    expect(p.view.objects).toBeNull();
  });
});

describe('objects panel: the plate', () => {
  it('draws an outline, a dot, and lists the bare object only', async () => {
    const p = await page();
    await show(p);
    expect(p.qa('shape').map((g) => g.dataset.name)).toEqual(['a', 'b']);
    expect(shape(p, 'a').querySelector('polygon')).not.toBeNull();
    expect(shape(p, 'b').querySelector('circle')).not.toBeNull();
    expect(items(p).map((i) => i.textContent?.replace(/\s+/g, ' ').trim().split(' ')[0])).toEqual(['a', 'b', 'c']);
    expect(p.target.textContent).toContain('1 object has no outline or centre');
  });

  it('puts the bed corner at the SVG corner with Y up', async () => {
    const p = await page();
    await show(p);
    const svg = p.q('plate')!;
    // The objects cover less than half the bed each way: zoomed at first.
    expect(svg.getAttribute('viewBox')).not.toBe('0 0 200 100');
    const zoomBox = p.target.querySelector<HTMLInputElement>('.zoom input')!;
    expect(zoomBox.checked).toBe(true);
    zoomBox.checked = false;
    zoomBox.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();
    expect(svg.getAttribute('viewBox')).toBe('0 0 200 100');
    const bed = p.q('bed')!;
    expect(bed.getAttribute('x')).toBe('0');
    expect(bed.getAttribute('y')).toBe('0');
    // (10,10) is near the front-left: low on the page.
    expect(shape(p, 'a').querySelector('polygon')!.getAttribute('points')).toBe('10,90 30,90 30,70 10,70');
    const c = shape(p, 'b').querySelector('circle')!;
    expect([c.getAttribute('cx'), c.getAttribute('cy')]).toEqual(['100', '50']);
  });

  it('marks the current object and hatches the excluded ones from the job status', async () => {
    const p = await page();
    await show(p, { excluded_objects: ['a'], current_object: 'b' });
    expect(shape(p, 'b').classList.contains('current')).toBe(true);
    expect(shape(p, 'a').classList.contains('excluded')).toBe(true);
    // Excluded: crossed (two lines) and dashed, not only another colour.
    expect(shape(p, 'a').querySelectorAll('line.x').length).toBe(2);
    expect(shape(p, 'b').querySelectorAll('line.x').length).toBe(0);
    // A later state moves them without another job.objects.
    const n = p.s.sent.filter((r) => r.method === 'job.objects').length;
    p.s.push(delta({ job: jobWith({ excluded_objects: ['a', 'b'], current_object: 'b' }) }));
    flushSync();
    expect(shape(p, 'b').classList.contains('excluded')).toBe(true);
    expect(p.s.sent.filter((r) => r.method === 'job.objects').length).toBe(n);
    // Skipping now.
    expect(p.q('skipping')!.textContent).toContain('Skipping b');
  });

  it('says nothing about skipping when the current object is not excluded', async () => {
    const p = await page();
    await show(p, { excluded_objects: ['a'], current_object: 'b' });
    expect(p.q('skipping')).toBeNull();
  });

  it('copes with 100 objects', async () => {
    const p = await page();
    const many = Array.from({ length: 100 }, (_, i) => ob(`o${i}`, [], [5 + (i % 10) * 19, 5 + Math.floor(i / 10) * 9]));
    await show(p, { object_count: 100, current_object: 'o3' }, list('i-1', many));
    expect(p.qa('shape').length).toBe(100);
    expect(items(p).length).toBe(100);
  });
});

describe('objects panel: select and confirm', () => {
  it('select then confirm sends one call with the name and the job of the list', async () => {
    const p = await page();
    await show(p, { id: 'i-9' }, list('i-9'));
    click(shape(p, 'a'));
    expect(p.q('confirm')!.textContent).toContain('Exclude a?');
    expect(p.s.of('job.exclude_object')).toEqual([]);
    click(p.q('confirm-yes'));
    click(p.q('confirm-yes')); // a second click while in flight is ignored
    expect(p.s.of('job.exclude_object').map((r) => r.params)).toEqual([{ name: 'a', job: 'i-9' }]);
    p.s.answer('job.exclude_object', {});
    await tick();
    // The list is read again after the answer.
    expect(p.s.of('job.objects').length).toBe(2);
    expect(p.q('confirm')).toBeNull();
  });

  it('works from the list and the keyboard', async () => {
    const p = await page();
    await show(p);
    click(pickBtn(p, 'b'));
    expect(p.q('confirm')!.textContent).toContain('Exclude b?');
    click(p.q('confirm-no'));
    shape(p, 'a').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    flushSync();
    expect(p.q('confirm')!.textContent).toContain('Exclude a?');
    expect(p.s.of('job.exclude_object')).toEqual([]);
  });

  it('with the exclude question turned off, a pick by mouse or keyboard sends at once', async () => {
    prefs.setConfirm('exclude', false);
    try {
      const p = await page();
      await show(p);
      click(shape(p, 'a'));
      expect(p.s.of('job.exclude_object').map((r) => r.params)).toEqual([{ name: 'a', job: 'i-1' }]);
      p.s.answer('job.exclude_object', {});
      await tick();
      expect(p.q('confirm')).toBeNull();
      shape(p, 'b').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      flushSync();
      expect(p.s.of('job.exclude_object').map((r) => (r.params as { name: string }).name)).toEqual(['a', 'b']);
    } finally {
      prefs.setConfirm('exclude', true);
    }
  });

  it('names the object under the pointer or focus', async () => {
    const p = await page();
    await show(p);
    shape(p, 'b').dispatchEvent(new FocusEvent('focus'));
    flushSync();
    expect(p.q('plate-name')!.textContent).toContain('b');
    shape(p, 'a').dispatchEvent(new MouseEvent('mouseenter'));
    flushSync();
    expect(p.q('plate-name')!.textContent).toContain('a');
  });

  it('cancel sends nothing', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'b'));
    click(p.q('confirm-no'));
    expect(p.q('confirm')).toBeNull();
    expect(p.s.of('job.exclude_object')).toEqual([]);
  });

  it('an excluded object cannot be selected', async () => {
    const p = await page();
    await show(p, { excluded_objects: ['a'] });
    click(shape(p, 'a'));
    shape(p, 'a').dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }));
    flushSync();
    expect(pickBtn(p, 'a').disabled).toBe(true);
    expect(shape(p, 'a').getAttribute('tabindex')).toBe('-1');
    expect(p.q('confirm')).toBeNull();
    expect(p.view.selected).toBeNull();
  });

  it('the last object cannot be confirmed', async () => {
    const p = await page();
    await show(p, { excluded_objects: ['a', 'b'] });
    click(pickBtn(p, 'c'));
    expect((p.q('confirm-yes') as HTMLButtonElement).disabled).toBe(true);
    (p.q('confirm-yes') as HTMLButtonElement).click(); // a disabled button does not act
    expect(p.s.of('job.exclude_object')).toEqual([]);
  });

  it('shows the daemon refusal and reads the list again', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    click(p.q('confirm-yes'));
    p.s.refuse('job.exclude_object', 'state', 'the job has changed since the object list was read');
    await tick();
    flushSync();
    // In the shell's banner (the app's failures), not the panel: it is
    // shown even if the panel is gone by then.
    expect(p.view.app.failure).toMatchObject({ kind: 'refused', method: 'job.exclude_object' });
    expect(p.view.app.failure?.message).toContain('the job has changed since the object list was read');
    expect(p.s.of('job.objects').length).toBe(2);
    expect(p.q('confirm')).toBeNull();
    expect(p.s.of('job.exclude_object').length).toBe(1);
  });
});

describe('objects panel: refresh', () => {
  it('fetches the list again for a new job identifier and clears a pick', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    p.s.push(delta({ job: jobWith({ id: 'i-2' }) }));
    await tick();
    expect(p.s.of('job.objects').length).toBe(2);
    expect(p.view.selected).toBeNull();
    p.s.push({ id: p.s.last('job.objects').id, result: list('i-2', [ob('z', [], [1, 1]), ob('y', [], [2, 2])]) });
    await tick();
    flushSync();
    expect(p.qa('item').map((i) => i.textContent?.trim().split(/\s/)[0])).toEqual(['z', 'y']);
  });

  it('fetches again when the object count grows, keeping a pick', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    p.s.push(delta({ job: jobWith({ object_count: 4 }) }));
    await tick();
    expect(p.s.of('job.objects').length).toBe(2);
    expect(p.view.selected).toBe('a');
    // The same state again does not fetch.
    p.s.push(delta({ job: jobWith({ object_count: 4 }) }));
    await tick();
    expect(p.s.of('job.objects').length).toBe(2);
  });

  it('a job.objects refused after the job ended shows an error, not a panel', async () => {
    const p = await page();
    p.s.push(delta({ job: jobWith({}) }));
    await tick();
    p.s.refuse('job.objects', 'state', 'no job');
    await tick();
    flushSync();
    expect(p.target.textContent!.trim()).toBe(NONE);
  });
});

const key = (e: Element, k: string, repeat = false) => {
  e.dispatchEvent(new KeyboardEvent('keydown', { key: k, repeat, bubbles: true, cancelable: true }));
  flushSync();
};
const answerList = async (p: P, l: JobObjectsResult) => {
  p.s.push({ id: p.s.last('job.objects').id, result: l });
  await tick();
  flushSync();
};
const sentExclusions = (p: P) => p.s.of('job.exclude_object').map((r) => r.params);
const plate2 = (job: string, at: [number, number]) => list(job, [ob('part', [[at[0], at[1]], [at[0] + 20, at[1]], [at[0] + 20, at[1] + 20]], null), ob('other', [], [50, 50])]);

describe('objects panel: a pick is bound to the list it was made on', () => {
  it('a pick made on the old plate in the gap after a job change cannot go out with the new id', async () => {
    const p = await page();
    await show(p, {}, plate2('i-1', [10, 10]));
    click(shape(p, 'part'));
    expect(p.q('confirm')).not.toBeNull();
    // The next job starts: same object names. Everything is gone at once.
    p.s.push(delta({ job: jobWith({ id: 'i-2', object_count: 2, current_object: null }) }));
    flushSync();
    expect(p.view.objects).toBeNull();
    expect(p.view.selected).toBeNull();
    expect(p.q('confirm')).toBeNull();
    expect(p.q('plate')).toBeNull();
    // A pick in the gap (through the view: there is no plate to click) is refused.
    p.view.selectObject('part');
    expect(p.view.selected).toBeNull();
    await p.view.confirmExclude();
    // The new list arrives with a different `part`: nothing is picked.
    await answerList(p, plate2('i-2', [150, 60]));
    expect(p.view.selected).toBeNull();
    expect(p.q('confirm')).toBeNull();
    expect(sentExclusions(p)).toEqual([]);
    // A pick made on the new plate goes out with the new identifier.
    click(shape(p, 'part'));
    click(p.q('confirm-yes'));
    expect(sentExclusions(p)).toEqual([{ name: 'part', job: 'i-2' }]);
  });

  it('a late job.objects reply for the old job is never shown', async () => {
    const p = await page();
    p.s.push(delta({ job: jobWith({}) }));
    await tick();
    const old = p.s.last('job.objects').id;
    p.s.push(delta({ job: jobWith({ id: 'i-2' }) }));
    await tick();
    p.s.push({ id: old, result: plate2('i-1', [10, 10]) });
    await tick();
    flushSync();
    expect(p.view.objects).toBeNull();
    expect(p.target.textContent!.trim()).toBe(NONE);
    await answerList(p, plate2('i-2', [150, 60]));
    expect(p.view.objects?.job).toBe('i-2');
    // A reply for a job the status no longer names is dropped even when it is the newest read.
    p.s.push(delta({ job: jobWith({ id: 'i-3' }) }));
    await tick();
    p.s.push({ id: p.s.last('job.objects').id, result: plate2('i-2', [1, 1]) });
    await tick();
    expect(p.view.objects).toBeNull();
  });

  it('an old request answered after the next job started does not clear the next job pick', async () => {
    const p = await page();
    await show(p, {}, plate2('i-1', [10, 10]));
    click(shape(p, 'part'));
    click(p.q('confirm-yes'));
    expect(sentExclusions(p)).toEqual([{ name: 'part', job: 'i-1' }]);
    p.s.push(delta({ job: jobWith({ id: 'i-2', object_count: 2 }) }));
    await tick();
    await answerList(p, plate2('i-2', [150, 60]));
    click(shape(p, 'other'));
    p.s.answer('job.exclude_object', {});
    await tick();
    flushSync();
    expect(p.view.selected).toBe('other');
    // Its own list read after the answer keeps the pick too.
    await answerList(p, plate2('i-2', [150, 60]));
    expect(p.view.selected).toBe('other');
  });

  it('a reconnect reads the list again', async () => {
    const p = await page();
    await show(p);
    const n = p.s.of('job.objects').length;
    p.s.push(fixture.hello);
    p.s.push(delta({ job: jobWith({}) }));
    await tick();
    expect(p.s.of('job.objects').length).toBe(n + 1);
  });

  it('a late reply to a superseded read is ignored', async () => {
    const p = await page();
    p.s.push(delta({ job: jobWith({}) }));
    await tick();
    const first = p.s.last('job.objects').id;
    p.s.push(delta({ job: jobWith({ object_count: 4 }) }));
    await tick();
    await answerList(p, list('i-1', [ob('n1', [], [1, 1]), ob('n2', [], [2, 2])]));
    p.s.push({ id: first, result: list('i-1', [ob('old', [], [1, 1]), ob('old2', [], [2, 2])]) });
    await tick();
    expect(p.view.objects?.objects.map((o) => o.name)).toEqual(['n1', 'n2']);
  });
});

describe('objects panel: excluded elsewhere', () => {
  it('drops the pick and the confirm, with a notice', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    p.s.push(delta({ job: jobWith({ excluded_objects: ['a'] }) }));
    flushSync();
    expect(p.view.selected).toBeNull();
    expect(p.q('confirm')).toBeNull();
    expect(p.q('objects-notice')!.textContent).toContain('a was excluded meanwhile');
    expect(sentExclusions(p)).toEqual([]);
    // A new pick clears the notice.
    click(pickBtn(p, 'b'));
    expect(p.q('objects-notice')).toBeNull();
  });

  it('is not a notice when this page excluded it', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    click(p.q('confirm-yes'));
    p.s.push(delta({ job: jobWith({ excluded_objects: ['a'] }) }));
    flushSync();
    expect(p.q('objects-notice')).toBeNull();
    p.s.answer('job.exclude_object', {});
    await tick();
    flushSync();
    expect(p.q('objects-notice')).toBeNull();
  });

  it('a pick whose object is gone from a re-read list is dropped', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    p.s.push(delta({ job: jobWith({ object_count: 4 }) }));
    await tick();
    await answerList(p, list('i-1', [ob('b', [], [100, 50]), ob('c', [], null)]));
    expect(p.view.selected).toBeNull();
    expect(p.q('objects-notice')!.textContent).toContain('a is no longer on the plate');
  });
});

describe('objects panel: keyboard and focus', () => {
  it('the focus stays on what armed it, Escape and the X cancel', async () => {
    const p = await page();
    await show(p);
    const opener = pickBtn(p, 'b');
    opener.focus();
    click(opener);
    expect(document.activeElement).toBe(p.q('confirm-yes'));
    key(p.q('confirm-yes')!, 'Escape');
    expect(p.q('confirm')).toBeNull();
    expect(document.activeElement).toBe(opener);
    // From a shape, with the keyboard.
    const g = shape(p, 'a');
    g.focus();
    key(g, 'Enter');
    expect(document.activeElement).toBe(g);
    click(p.q('plate-cancel'));
    expect(p.q('confirm')).toBeNull();
    expect(document.activeElement).toBe(g);
    expect(sentExclusions(p)).toEqual([]);
  });

  it('returns focus to the panel when the opener is gone or after an Exclude', async () => {
    const p = await page();
    await show(p);
    const g = shape(p, 'a');
    g.focus();
    key(g, 'Enter');
    // Another client excludes it: the shape can no longer take focus.
    p.s.push(delta({ job: jobWith({ excluded_objects: ['a'] }) }));
    flushSync();
    expect(p.q('confirm')).toBeNull();
    expect(document.activeElement).toBe(p.q('wrap'));
    // Exclude: focus goes to the panel, not to <body>.
    pickBtn(p, 'b').focus();
    click(pickBtn(p, 'b'));
    click(p.q('confirm-yes'));
    p.s.answer('job.exclude_object', {});
    await tick();
    flushSync();
    expect(document.activeElement).toBe(p.q('wrap'));
  });

  it('a held Enter picks once and sends nothing', async () => {
    const p = await page();
    await show(p);
    const g = shape(p, 'a');
    key(g, 'Enter');
    key(p.q('confirm-no')!, 'Escape');
    key(g, 'Enter', true);
    key(g, ' ', true);
    expect(p.q('confirm')).toBeNull();
    expect(sentExclusions(p)).toEqual([]);
  });

  it('Exclude is one request however often it is pressed', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    for (let i = 0; i < 5; i++) click(p.q('confirm-yes'));
    expect(sentExclusions(p).length).toBe(1);
  });
});

describe('objects panel: when Exclude is refused up front', () => {
  it('is disabled in a job that is done, and says why', async () => {
    const p = await page();
    await show(p, { state: 'done' });
    click(shape(p, 'a'));
    expect((p.q('confirm-yes') as HTMLButtonElement).disabled).toBe(true);
    expect(p.q('why')!.textContent).toContain('The job is done');
  });

  it('is enabled while running, pausing and paused', async () => {
    for (const state of ['running', 'pausing', 'paused']) {
      const p = await page();
      await show(p, { state });
      click(shape(p, 'a'));
      expect((p.q('confirm-yes') as HTMLButtonElement).disabled, state).toBe(false);
      expect(p.qa('why')).toEqual([]);
    }
  });

  it('names every reason at once', async () => {
    const p = await page();
    await show(p, { state: 'cancelling', excluded_objects: ['a', 'b'] });
    click(pickBtn(p, 'c'));
    const why = p.qa('why').map((e) => e.textContent);
    expect(why.length).toBe(2);
    expect(why.join(' ')).toMatch(/cancelling/);
    expect(why.join(' ')).toMatch(/last object/);
  });

  // Review finding 3: gated by "state not live" (`stateWhy`) as every
  // control, not only by the link.
  it('the state not live: the question is withdrawn and nothing can be picked', async () => {
    const p = await page();
    await show(p);
    click(pickBtn(p, 'a'));
    expect(p.q('confirm')).not.toBeNull();
    // Reconnected and greeted, the state not served yet: the link is open
    // (the old gate passed) but the state is not live.
    p.s.close();
    await new Promise((r) => setTimeout(r, 1100));
    p.s.onopen?.();
    p.s.push(fixture.hello);
    await tick();
    flushSync();
    expect(p.view.app.link).toBe('open');
    expect(p.view.app.panelsLive).toBe(false);
    expect(p.q('confirm')).toBeNull();
    expect(pickBtn(p, 'b').disabled).toBe(true);
    expect(shape(p, 'a').getAttribute('aria-disabled')).toBe('true');
    click(shape(p, 'a'));
    expect(p.q('confirm')).toBeNull();
    expect(p.s.of('job.exclude_object')).toEqual([]);
  });

  it('names a request in flight', async () => {
    const p = await page();
    await show(p);
    click(shape(p, 'a'));
    click(p.q('confirm-yes'));
    expect(p.q('why')!.textContent).toContain('in flight');
  });
});

describe('objects panel: overlap, names and view', () => {
  it('draws larger outlines first, so the smaller shape is above and takes the click', async () => {
    const p = await page();
    const big: [number, number][] = [[0, 0], [100, 0], [100, 80], [0, 80]];
    await show(p, { object_count: 3 }, list('i-1', [ob('small', SQUARE, null), ob('big', big, null), ob('dot', [], [20, 20])]));
    expect(p.qa('shape').map((g) => g.dataset.name)).toEqual(['big', 'small', 'dot']);
    // The list keeps the file order.
    expect(items(p).map((i) => i.querySelector('.pick')!.textContent!.trim())).toEqual(['small', 'big', 'dot']);
  });

  it('an excluded shape is marked so it takes no pointer events, and cannot be picked', async () => {
    const p = await page();
    await show(p, { excluded_objects: ['a'] });
    expect(shape(p, 'a').classList.contains('excluded')).toBe(true);
    click(shape(p, 'a'));
    expect(p.view.selected).toBeNull();
  });

  it('a long name is in full in its list button and in the confirm', async () => {
    const p = await page();
    const name = 'x'.repeat(128);
    await show(p, { object_count: 2 }, list('i-1', [ob(name, [], [10, 10]), ob('y', [], [20, 20])]));
    click(pickBtn(p, name));
    expect(p.q('confirm-yes')!.textContent!.trim()).toBe('Confirm: exclude ' + name);
    expect(p.q('confirm-yes')!.title).toContain('Exclude ' + name);
  });

  it('shows objects outside the bed in the default view', async () => {
    const p = await page();
    await show(p, { object_count: 2 }, list('i-1', [ob('in', [], [100, 50]), ob('out', [], [250, 120])]));
    const vb = p.q('plate')!.getAttribute('viewBox')!.split(' ').map(Number);
    expect(vb[2]).toBeGreaterThanOrEqual(250);
    expect(vb[3]).toBeGreaterThanOrEqual(120);
  });

  it('falls back to the objects when the bed has no size', async () => {
    const p = await page();
    await show(p, {}, { ...list(), bed: { x: [0, 0], y: [0, 0] } });
    const vb = p.q('plate')!.getAttribute('viewBox')!.split(' ').map(Number);
    expect(vb[2]).toBeGreaterThan(1);
    expect(vb[3]).toBeGreaterThan(1);
    expect(p.q('bed')).toBeNull();
  });
});

describe('objects panel: what a state push touches', () => {
  const watch = (p: P) => {
    const mo = new MutationObserver(() => {});
    mo.observe(p.target, { subtree: true, childList: true, attributes: true, characterData: true });
    return mo;
  };

  it('a push that changes nothing the panel shows touches no DOM node', async () => {
    const p = await page();
    await show(p, { excluded_objects: ['a'], current_object: 'b' });
    const mo = watch(p);
    p.s.push(delta({ job: jobWith({ excluded_objects: ['a'], current_object: 'b', line: 77, read_line: 80 }) }));
    flushSync();
    expect(mo.takeRecords().length).toBe(0);
  });

  it('an exclusion changes that object only: no shape geometry is rewritten', async () => {
    const p = await page();
    await show(p);
    const mo = watch(p);
    p.s.push(delta({ job: jobWith({ excluded_objects: ['a'] }) }));
    flushSync();
    const rec = mo.takeRecords();
    expect(rec.length).toBeGreaterThan(0);
    expect(rec.filter((r) => r.attributeName === 'points')).toEqual([]);
    const inB = (n: Node | null) => !!n && (shape(p, 'b').contains(n) || items(p)[1].contains(n));
    expect(rec.filter((r) => inB(r.target) && !(r.type === 'attributes' && r.attributeName === 'class'))).toEqual([]);
  });

  it('cost of a push with 1024 objects of 64 points (logged, not asserted)', async () => {
    const p = await page();
    const poly = (i: number): [number, number][] => Array.from({ length: 64 }, (_, k) => [(i % 32) * 6 + 2 + 2 * Math.cos(k / 10), Math.floor(i / 32) * 3 + 1 + Math.sin(k / 10)] as [number, number]);
    const many = Array.from({ length: 1024 }, (_, i) => ob(`o${i}`, poly(i), null));
    let t = performance.now();
    await show(p, { object_count: 1024, current_object: 'o0' }, list('i-1', many));
    const first = performance.now() - t;
    const ms: number[] = [];
    for (let k = 1; k < 6; k++) {
      t = performance.now();
      p.s.push(delta({ job: jobWith({ object_count: 1024, current_object: 'o0', line: k }) }));
      flushSync();
      ms.push(performance.now() - t);
    }
    console.log(`cost: first render ${first.toFixed(0)} ms; pushes ${ms.map((x) => x.toFixed(0)).join(',')} ms`);
    expect(p.qa('shape').length).toBe(1024);
  });
});

// Review finding 1 at Objects: the shared confirmation. A pick only arms
// it (the row's button, or the shape, confirms), Confirm waits 500 ms, it
// is withdrawn after 10 s. Literal times.
describe('objects panel: the shared question', () => {
  it('a double click on a row or a shape sends nothing; the act waits 500 ms; withdrawn after 10 s', async () => {
    const p = await page();
    await show(p);
    askGuard.ms = ASK_GUARD_MS;
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const at = pickBtn(p, 'a');
    const rows = items(p).length;
    click(at);
    click(at);
    // The same button, in its row: nothing was added.
    expect(p.q('confirm-yes')).toBe(at);
    expect(p.target.querySelectorAll('.list li')).toHaveLength(rows);
    expect(p.q('confirm-text')!.textContent).toMatch(/^Exclude a\?/);
    click(p.q('confirm-yes'));
    click(shape(p, 'a'));
    vi.advanceTimersByTime(490);
    click(p.q('confirm-yes'));
    click(shape(p, 'a'));
    expect(p.s.of('job.exclude_object')).toEqual([]);
    vi.advanceTimersByTime(9490);
    flushSync();
    expect(p.q('confirm')).not.toBeNull();
    vi.advanceTimersByTime(20);
    flushSync();
    expect(p.q('confirm')).toBeNull();
    expect(p.s.of('job.exclude_object')).toEqual([]);
    click(pickBtn(p, 'b'));
    vi.advanceTimersByTime(510);
    click(p.q('confirm-yes'));
    expect(p.s.of('job.exclude_object').map((r) => r.params)).toEqual([{ name: 'b', job: 'i-1' }]);
  });

  it('a second press of the shape confirms once the guard is over; another shape only moves the pick', async () => {
    const p = await page();
    await show(p);
    askGuard.ms = ASK_GUARD_MS;
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    click(shape(p, 'a'));
    vi.advanceTimersByTime(510);
    click(shape(p, 'b'));
    click(shape(p, 'b'));
    expect(p.q('plate-name')!.textContent).toContain('Press b again');
    expect(p.s.of('job.exclude_object')).toEqual([]);
    vi.advanceTimersByTime(510);
    click(shape(p, 'b'));
    expect(p.s.of('job.exclude_object').map((r) => r.params)).toEqual([{ name: 'b', job: 'i-1' }]);
  });
});
