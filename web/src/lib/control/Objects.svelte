<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The running job's labelled objects: a plate in bed coordinates and a
  // plain list with the same select and confirm (exclude-object proposal,
  // sections 7 and 16). The Objects panel's content; while no job with
  // labelled objects exists it says so.
  import Aside from '../panels/Aside.svelte';
  import { area, bedUsable, dotRadius, pointsAttr, shapeOf, toSvg, viewBox } from './plate';
  import type { ExcludeModel } from './exclude.svelte';

  let { view }: { view: ExcludeModel } = $props();

  // What the panel reads of the status, as primitives: a push that changes
  // none of them re-renders nothing here.
  const job = $derived(view.job);
  const jobId = $derived(job?.id ?? null);
  const count = $derived(job?.object_count ?? 0);
  const jobState = $derived(job?.state ?? null);
  const current = $derived(job?.current_object ?? null);
  const exclKey = $derived(JSON.stringify(job?.excluded_objects ?? []));
  const excl = $derived(new Set<string>(JSON.parse(exclKey)));

  const list = $derived(view.objects);
  // The list is only drawn for the job the status names.
  const shown = $derived(count > 0 && !!list && list.objects.length > 0 && list.job === jobId);
  let zoom = $state(false);
  const box = $derived(viewBox(list?.bed, list?.objects ?? [], zoom));
  const w = $derived(box.x1 - box.x0);
  const h = $derived(box.y1 - box.y0);
  const r = $derived(dotRadius(box));
  const bedRect = $derived(
    list && bedUsable(list.bed) ? { x: list.bed.x[0] - box.x0, y: box.y1 - list.bed.y[1], w: list.bed.x[1] - list.bed.x[0], h: list.bed.y[1] - list.bed.y[0] } : null,
  );
  // The plate geometry depends on the list and the view box only. Larger
  // outlines are drawn first, so the smaller shape is above where they
  // overlap and takes the click; dots come last.
  const shapes = $derived(
    (list?.objects ?? [])
      .map((o) => ({ name: o.name, kind: shapeOf(o), a: area(o), o }))
      .filter((x) => x.kind !== 'none')
      .sort((p, q) => q.a - p.a)
      .map(({ o, kind }) => ({
        name: o.name,
        kind,
        points: kind === 'outline' ? pointsAttr(box, o.polygon) : '',
        c: kind === 'dot' && o.center ? toSvg(box, o.center[0], o.center[1]) : ([0, 0] as [number, number]),
      })),
  );
  const names = $derived((list?.objects ?? []).map((o) => o.name));
  const none = $derived((list?.objects ?? []).filter((o) => shapeOf(o) === 'none').length);
  const live = $derived(names.filter((n) => !excl.has(n)).length);
  const skipping = $derived(current !== null && excl.has(current) ? current : null);
  const FINAL = ['running', 'pausing', 'paused'];
  // Every reason the Exclude button is disabled, each said.
  const reasons = $derived.by(() => {
    const out: string[] = [];
    if (view.link !== 'open') out.push('Not connected to the daemon.');
    if (jobState !== null && !FINAL.includes(jobState)) out.push(`The job is ${jobState}: only a running, pausing or paused job takes exclusions.`);
    if (view.excluding) out.push('A request is in flight.');
    if (live <= 1) out.push('It is the last object left: it cannot be excluded.');
    return out;
  });
  const sel = $derived(view.selected);

  // Focus: into the confirm when it opens (on Cancel, the safe default),
  // back to what opened it when it closes (the panel when that is gone or
  // is no longer selectable, and after an Exclude).
  let wrapEl: HTMLElement | undefined = $state();
  let cancelEl: HTMLElement | undefined = $state();
  let opener: Element | null = null;
  let wasOpen = false;
  let toPanel = false;
  function pick(name: string, e: Event) {
    opener = e.currentTarget as Element;
    view.selectObject(name);
  }
  $effect(() => {
    if (sel !== null) {
      wasOpen = true;
      cancelEl?.focus();
    } else if (wasOpen) {
      wasOpen = false;
      const o = opener;
      const usable = !toPanel && o && o.isConnected && !o.matches(':disabled, [aria-disabled="true"], [tabindex="-1"]');
      toPanel = false;
      opener = null;
      if (usable) (o as HTMLElement).focus();
      else wrapEl?.focus();
    }
  });

  function key(e: KeyboardEvent, name: string) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      // A held key repeats: one pick, the confirm takes the focus.
      if (e.repeat) return;
      pick(name, e);
    }
  }
  function escape(e: KeyboardEvent) {
    if (e.key === 'Escape' && view.selected !== null) {
      e.preventDefault();
      e.stopPropagation();
      view.selectObject(null);
    }
  }
  function exclude() {
    toPanel = true;
    void view.confirmExclude();
  }
</script>

{#if shown}
  <Aside><span>{names.length} objects, {names.length - live} excluded</span></Aside>
    {#if skipping}
      <p class="skip" role="status" data-testid="skipping">Skipping {skipping} now: it is excluded, and the print is at its moves.</p>
    {/if}
    {#if view.objectsNotice}<p class="skip" role="status" data-testid="objects-notice">{view.objectsNotice}</p>{/if}
    {#if view.objectsError}<p class="err" role="alert" data-testid="objects-error">{view.objectsError}</p>{/if}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="wrap" role="group" aria-label="Objects of the job" tabindex="-1" bind:this={wrapEl} onkeydown={escape} data-testid="wrap">
      <div class="plate">
        <svg viewBox="0 0 {w} {h}" role="group" aria-label="Plate: the bed seen from above, X to the right, Y up" data-testid="plate">
          <defs>
            <pattern id="hatch" width="3" height="3" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
              <line x1="0" y1="0" x2="0" y2="3" class="hatch" />
            </pattern>
          </defs>
          {#if bedRect}<rect class="bed" x={bedRect.x} y={bedRect.y} width={bedRect.w} height={bedRect.h} data-testid="bed" />{/if}
          {#each shapes as s (s.name)}
            {@const ex = excl.has(s.name)}
            <g
              class="obj"
              class:current={current === s.name}
              class:excluded={ex}
              class:selected={sel === s.name}
              data-name={s.name}
              data-testid="shape"
              role="button"
              tabindex={ex ? -1 : 0}
              aria-disabled={ex}
              aria-pressed={sel === s.name}
              aria-label={s.name + (ex ? ', excluded' : '') + (current === s.name ? ', current' : '')}
              onclick={(e) => pick(s.name, e)}
              onkeydown={(e) => !ex && key(e, s.name)}
            >
              {#if s.kind === 'outline'}
                <polygon points={s.points} class="fill" />
                {#if ex}<polygon points={s.points} fill="url(#hatch)" class="hatched" />{/if}
              {:else}
                <circle cx={s.c[0]} cy={s.c[1]} r={r} class="fill" />
                {#if ex}<circle cx={s.c[0]} cy={s.c[1]} r={r} fill="url(#hatch)" class="hatched" />{/if}
              {/if}
              <title>{s.name}</title>
            </g>
          {/each}
        </svg>
        <label class="zoom"><input type="checkbox" bind:checked={zoom} /> Zoom to the objects</label>
        {#if none}<p class="muted">{none} object{none === 1 ? ' has' : 's have'} no outline or centre: listed only.</p>{/if}
      </div>
      <div class="side">
        <ul class="list" aria-label="Objects">
          {#each names as n (n)}
            {@const ex = excl.has(n)}
            <li class:excluded={ex} class:current={current === n} class:selected={sel === n} data-testid="item">
              <button class="pick" title={n} disabled={ex || view.link !== 'open'} aria-pressed={sel === n} onclick={(e) => pick(n, e)}>
                {n}
              </button>
              {#if current === n}<span class="chip">current</span>{/if}
              {#if ex}<span class="chip fault">excluded</span>{/if}
            </li>
          {/each}
        </ul>
        {#if sel}
          <div class="confirm" role="group" aria-label="Confirm" data-testid="confirm">
            <p>Exclude <b>{sel}</b>? The rest of the plate keeps printing; this cannot be undone for this job.</p>
            <div class="row">
              <button class="danger" data-testid="confirm-yes" title={'Exclude ' + sel} disabled={reasons.length > 0} onclick={exclude}>Exclude</button>
              <button data-testid="confirm-no" bind:this={cancelEl} onclick={() => view.selectObject(null)}>Cancel</button>
            </div>
            {#each reasons as why (why)}<p class="muted" data-testid="why">{why}</p>{/each}
          </div>
        {:else}
          <p class="muted">Pick an object on the plate or in the list to exclude it.</p>
        {/if}
      </div>
    </div>
{:else}
  <p class="none" data-testid="objects-none">No labelled objects: a job whose file labels its objects shows them here, to exclude one.</p>
{/if}

<style>
  .none {
    margin: 0;
    color: var(--text-3);
    font-size: var(--f-sm);
  }
  .wrap {
    outline: none;
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(0, 2fr);
    gap: var(--s4);
  }
  @media (max-width: 800px) {
    .wrap {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  svg {
    width: 100%;
    max-height: 60vh;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: 6px;
    display: block;
  }
  .bed {
    fill: var(--surface);
    stroke: var(--border);
    stroke-width: 1;
    vector-effect: non-scaling-stroke;
  }
  .obj {
    cursor: pointer;
    outline: none;
  }
  .obj .fill {
    fill: color-mix(in srgb, var(--accent) 35%, transparent);
    stroke: var(--accent);
    stroke-width: 1.5;
    vector-effect: non-scaling-stroke;
  }
  .obj.current .fill {
    fill: color-mix(in srgb, var(--ok) 45%, transparent);
    stroke: var(--ok);
    stroke-width: 3;
  }
  .obj.selected .fill,
  .obj:focus-visible .fill {
    stroke: var(--warn);
    stroke-width: 3;
  }
  .obj.excluded {
    cursor: not-allowed;
    /* An excluded shape never takes the pointer: the live shape beneath it
       does (the list is the unambiguous route). */
    pointer-events: none;
  }
  .obj.excluded .fill {
    fill: transparent;
    stroke: var(--text-3);
  }
  .hatch {
    stroke: var(--text-3);
    stroke-width: 1;
  }
  .hatched {
    stroke: none;
  }
  .zoom {
    display: block;
    margin-top: var(--s2);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .list {
    list-style: none;
    margin: 0 0 var(--s3);
    padding: 0;
    max-height: 18rem;
    overflow-y: auto;
  }
  .list li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 2px 0;
    border-bottom: 1px solid var(--grid);
  }
  .list li.excluded .pick {
    text-decoration: line-through;
  }
  .list li.selected .pick {
    border-color: var(--warn);
  }
  .pick {
    flex: 1;
    text-align: left;
    white-space: normal;
    overflow-wrap: anywhere;
    font: inherit;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 4px var(--s3);
    min-height: 34px;
    cursor: pointer;
  }
  .pick:disabled {
    color: var(--text-3);
    cursor: not-allowed;
  }
  .chip {
    font-size: var(--f-sm);
    padding: 2px var(--s2);
    border-radius: 999px;
    border: 1px solid var(--border);
    color: var(--text-2);
  }
  .chip.fault {
    color: var(--fault);
    border-color: var(--fault);
  }
  .confirm {
    border: 1px solid var(--warn);
    border-radius: 6px;
    padding: var(--s3);
  }
  .confirm p {
    margin: 0 0 var(--s2);
    overflow-wrap: anywhere;
  }
  .row {
    display: flex;
    gap: var(--s2);
    flex-wrap: wrap;
  }
  .danger:not(:disabled) {
    background: var(--fault);
    border-color: var(--fault);
    color: #fff;
  }
  button:not(.pick) {
    overflow-wrap: anywhere;
    font: inherit;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s3);
    min-height: 34px;
    cursor: pointer;
  }
  button:disabled {
    cursor: not-allowed;
    color: var(--text-3);
  }
  .skip {
    margin: 0 0 var(--s2);
    color: var(--warn);
  }
  .err {
    margin: 0 0 var(--s2);
    color: var(--fault);
    overflow-wrap: anywhere;
  }
  .muted {
    margin: var(--s2) 0 0;
    color: var(--text-3);
    font-size: var(--f-sm);
  }
</style>
