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
  import { untrack } from 'svelte';
  import XIcon from '@lucide/svelte/icons/x';
  import Aside from '../panels/Aside.svelte';
  import { area, autoZoom, bedUsable, dotRadius, pointsAttr, shapeOf, toSvg, viewBox } from './plate';
  import type { ExcludeModel } from './exclude.svelte';
  import { prefs } from '../shell/prefs.svelte';
  import { Ask } from './ask.svelte';
  import { excludeReasons, stateWhy } from './controls';
  import AskButton from './AskButton.svelte';

  let { view, mode = 'advanced' }: { view: ExcludeModel; mode?: 'basic' | 'advanced' } = $props();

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
  // Zoomed to the objects by default when they cover less than half the
  // bed each way (a small print on a large bed); the box overrides it.
  let zoomSet = $state<boolean | null>(null);
  const zoom = $derived(zoomSet ?? autoZoom(list?.bed, list?.objects ?? []));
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
  // The state not live (or no connection) gates it as every control.
  const blocked = $derived(stateWhy(view.app));
  // Every reason the Exclude button is disabled, each said.
  const reasons = $derived(excludeReasons(blocked, jobState, view.excluding, live));
  const sel = $derived(view.selected);

  // The confirmation (the shared one, `Ask`): armed by a pick, its target
  // the picked object of the listed job (the model drops the pick when
  // the job or the list changes, or the object is excluded elsewhere);
  // withdrawn too when the state stops being live. The object's button in
  // the list becomes Confirm; on the plate a second press of the shape
  // confirms, and the line under the plate says so (the list may be
  // hidden or scrolled). Focus: it stays where it was; back to what armed
  // it on the X, to the panel when that is gone or after an Exclude.
  const ask = new Ask<string>(undefined, () => view.selectObject(null));
  $effect(() => {
    const n = view.selected;
    untrack(() => (n === null ? ask.withdraw() : ask.arm(n, n)));
  });
  let wrapEl: HTMLElement | undefined = $state();
  let opener: Element | null = null;
  let wasOpen = false;
  let toPanel = false;
  $effect(() => {
    if (blocked && view.selected !== null) view.selectObject(null);
  });
  function pick(name: string, e: Event) {
    if (blocked) return;
    // The second press on the shape: it confirms.
    if (sel === name) {
      if (ask.ready) exclude();
      return;
    }
    opener = e.currentTarget as Element;
    view.selectObject(name);
    // Without the confirmation (the settings), a pick is the exclusion
    // (unless it is refused: then the line under the plate says why).
    if (!prefs.confirm('exclude') && view.selected === name && reasons.length === 0) exclude();
  }
  /** The object under the pointer or the focus, named under the plate. */
  let hovered = $state<string | null>(null);
  /** Lines of a cross over a shape (an excluded one), SVG units. */
  function cross(s: { kind: string; points: string; c: [number, number] }): [number, number, number, number][] {
    let x0: number, y0: number, x1: number, y1: number;
    if (s.kind === 'outline') {
      const pts = s.points.split(' ').map((p) => p.split(',').map(Number));
      x0 = Math.min(...pts.map((p) => p[0]));
      x1 = Math.max(...pts.map((p) => p[0]));
      y0 = Math.min(...pts.map((p) => p[1]));
      y1 = Math.max(...pts.map((p) => p[1]));
      const ix = (x1 - x0) * 0.22;
      const iy = (y1 - y0) * 0.22;
      x0 += ix;
      x1 -= ix;
      y0 += iy;
      y1 -= iy;
    } else {
      const d = r * 0.7;
      [x0, y0, x1, y1] = [s.c[0] - d, s.c[1] - d, s.c[0] + d, s.c[1] + d];
    }
    return [
      [x0, y0, x1, y1],
      [x0, y1, x1, y0],
    ];
  }
  /** Grid lines every 50 mm over the bed (SVG units). */
  const gridLines = $derived.by(() => {
    if (!bedRect || !list) return [] as [number, number, number, number][];
    const out: [number, number, number, number][] = [];
    const b = list.bed;
    for (let x = Math.ceil(b.x[0] / 50) * 50; x <= b.x[1]; x += 50) if (x > b.x[0] && x < b.x[1]) out.push([x - box.x0, bedRect.y, x - box.x0, bedRect.y + bedRect.h]);
    for (let y = Math.ceil(b.y[0] / 50) * 50; y <= b.y[1]; y += 50) if (y > b.y[0] && y < b.y[1]) out.push([bedRect.x, box.y1 - y, bedRect.x + bedRect.w, box.y1 - y]);
    return out;
  });
  $effect(() => {
    if (sel !== null) {
      wasOpen = true;
    } else if (wasOpen) {
      wasOpen = false;
      const o = opener;
      const usable = !toPanel && o && o.isConnected && !o.matches(':disabled, [aria-disabled="true"], [tabindex="-1"]');
      toPanel = false;
      opener = null;
      // Not away from where the user went meanwhile.
      const at = document.activeElement;
      if (at && at !== document.body && !wrapEl?.contains(at)) return;
      if (usable) (o as HTMLElement).focus();
      else wrapEl?.focus();
    }
  });

  function key(e: KeyboardEvent, name: string) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      // A held key repeats: one pick, never the confirmation.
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
  const excludeText = (n: string) => `Exclude ${n}? Its remaining moves are skipped; the rest of the plate keeps printing. It cannot be undone for this job.`;
  function exclude() {
    if (reasons.length > 0) return;
    toPanel = true;
    void view.confirmExclude();
  }
</script>

{#if shown}
  <Aside><span>{live} of {names.length} printing{names.length - live ? ` · ${names.length - live} excluded` : ''}</span></Aside>
  {#if skipping}
    <p class="skip" role="status" data-testid="skipping">Skipping {skipping} now: it is excluded, and the print is at its moves.</p>
  {/if}
  {#if view.objectsNotice}<p class="skip" role="status" data-testid="objects-notice">{view.objectsNotice}</p>{/if}
  {#if view.objectsError}<p class="err" role="alert" data-testid="objects-error">{view.objectsError}</p>{/if}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="wrap {mode}" role="group" aria-label="Objects of the job" tabindex="-1" bind:this={wrapEl} onkeydown={escape} data-testid="wrap">
    <div class="plate">
      <svg viewBox="0 0 {w} {h}" role="group" aria-label="Plate: the bed seen from above, X to the right, Y up" data-testid="plate">
        {#if bedRect}<rect class="bed" x={bedRect.x} y={bedRect.y} width={bedRect.w} height={bedRect.h} data-testid="bed" />{/if}
        {#each gridLines as [x1, y1, x2, y2], i (i)}<line class="gl" {x1} {y1} {x2} {y2} />{/each}
        {#each shapes as s (s.name)}
          {@const ex = excl.has(s.name)}
          {@const cur = current === s.name}
          <g
            class="obj"
            class:current={cur}
            class:excluded={ex}
            class:selected={sel === s.name}
            data-name={s.name}
            data-testid="shape"
            role="button"
            tabindex={ex ? -1 : 0}
            aria-disabled={ex || blocked !== null}
            aria-pressed={sel === s.name}
            aria-label={s.name + (ex ? ', excluded' : '') + (cur ? ', printing now' : '') + (sel === s.name ? ', press again to exclude it' : '')}
            onclick={(e) => pick(s.name, e)}
            onkeydown={(e) => !ex && key(e, s.name)}
            onmouseenter={() => (hovered = s.name)}
            onmouseleave={() => hovered === s.name && (hovered = null)}
            onfocus={() => (hovered = s.name)}
            onblur={() => hovered === s.name && (hovered = null)}
          >
            {#if s.kind === 'outline'}
              <polygon points={s.points} class="fill" />
            {:else}
              <circle cx={s.c[0]} cy={s.c[1]} r={r} class="fill" />
            {/if}
            {#if ex}
              {#each cross(s) as [x1, y1, x2, y2], i (i)}<line class="x" {x1} {y1} {x2} {y2} />{/each}
            {:else if cur && s.kind === 'outline'}
              {@const c = cross(s)[0]}
              <circle class="curdot" cx={(c[0] + c[2]) / 2} cy={(c[1] + c[3]) / 2} r={r * 0.45} />
            {/if}
            <title>{s.name}{ex ? ' (excluded)' : cur ? ' (printing now)' : ''}</title>
          </g>
        {/each}
      </svg>
      <div class="legend">
        <span class="lg cur"><i></i>printing now</span>
        <span class="lg ex"><i></i>excluded</span>
        <span class="grow"></span>
        <label class="zoom"><input type="checkbox" checked={zoom} onchange={(e) => (zoomSet = (e.currentTarget as HTMLInputElement).checked)} /> Zoom</label>
      </div>
      <div class="name" aria-live="polite" data-testid="plate-name">
        {#if sel !== null}
          <button class="cancel" title="Cancel" aria-label={`Cancel: keep ${sel}`} onclick={() => view.selectObject(null)} data-testid="plate-cancel"><XIcon aria-hidden="true" /></button>
          {#if reasons.length}
            <span>{#each reasons as why (why)}<span data-testid="why">{why}</span> {/each}</span>
          {:else}
            <span>Press {sel} again to exclude it. It cannot be undone for this job.</span>
          {/if}
        {:else}
          {hovered ? `${hovered}${excl.has(hovered) ? ' · excluded' : current === hovered ? ' · printing now' : ' · tap, click or Enter to exclude it'}` : 'Tap or click an object (or Tab to it, Enter) to stop printing it.'}
        {/if}
      </div>
      {#if none}<p class="muted">{none} object{none === 1 ? ' has' : 's have'} no outline or centre: listed only.</p>{/if}
    </div>
    <div class="side">
      <ul class="list" aria-label="Objects">
        {#each names as n (n)}
          {@const ex = excl.has(n)}
          <li class:excluded={ex} class:current={current === n} class:selected={sel === n} data-testid="item">
            <i class="sw" aria-hidden="true"></i>
            <AskButton {ask} key={n} text={excludeText(n)} onyes={exclude} onno={() => view.selectObject(null)} askid="confirm" label={`Confirm: exclude ${n}`} blocked={reasons.length > 0} class="pick" title={n} disabled={ex || blocked !== null} onclick={(e) => pick(n, e)}>
              {n}
            </AskButton>
            {#if ask.is(n)}<!-- Confirm has the row. -->{:else if current === n}<span class="chip cur">printing</span>{/if}
            {#if ask.is(n)}<!-- As above. -->{:else if ex}<span class="chip fault">excluded</span>{:else if mode === 'advanced' && current !== n}<span class="chip">queued</span>{/if}
          </li>
        {/each}
      </ul>
    </div>
  </div>
{:else}
  <div class="none" data-testid="objects-none">
    <svg viewBox="0 0 40 28" aria-hidden="true"><rect x="1" y="1" width="38" height="26" rx="3" /><rect x="7" y="7" width="9" height="7" rx="1.5" /><rect x="22" y="12" width="10" height="9" rx="1.5" /></svg>
    <p>No labelled objects in job.</p>
  </div>
{/if}

<style>
  .none {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    flex: 1 1 auto;
    text-align: center;
    color: var(--text-3);
    font-size: var(--f-sm);
    padding: 8px;
  }
  .none p {
    margin: 0;
    max-width: 30ch;
  }
  .none svg {
    width: 54px;
    fill: none;
    stroke: var(--text-3);
    stroke-width: 1.2;
    opacity: 0.7;
  }
  .wrap {
    outline: none;
    display: grid;
    grid-template-columns: minmax(0, 3fr) minmax(0, 2fr);
    gap: var(--s3);
    min-height: 0;
    flex: 1 1 auto;
  }
  .wrap.basic {
    grid-template-columns: minmax(0, 1fr) minmax(0, 11rem);
  }
  .plate {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    min-height: 0;
  }
  svg {
    width: 100%;
    max-height: 60vh;
    display: block;
    border-radius: var(--radius-control);
    background: var(--bg);
    border: 1px solid var(--grid);
  }
  :root:not([data-theme='dark']) svg {
    background: var(--surface-2);
  }
  .bed {
    fill: color-mix(in srgb, var(--text-3) 6%, transparent);
    stroke: var(--border);
    stroke-width: 1;
    vector-effect: non-scaling-stroke;
  }
  .gl {
    stroke: var(--grid);
    stroke-width: 1;
    vector-effect: non-scaling-stroke;
  }
  .obj {
    cursor: pointer;
    outline: none;
  }
  .obj .fill {
    fill: color-mix(in srgb, var(--accent) 22%, transparent);
    stroke: var(--accent);
    stroke-width: 1.8;
    stroke-linejoin: round;
    vector-effect: non-scaling-stroke;
  }
  .obj:hover .fill {
    fill: color-mix(in srgb, var(--accent) 38%, transparent);
  }
  /* Printing now: the extruder's orange, a thick outline and a dot. */
  .obj.current .fill {
    fill: color-mix(in srgb, var(--heater-extruder) 30%, transparent);
    stroke: var(--heater-extruder);
    stroke-width: 3.5;
  }
  .curdot {
    fill: var(--heater-extruder);
  }
  .obj.selected .fill,
  .obj:focus-visible .fill {
    stroke: var(--warn);
    stroke-width: 3.5;
    fill: color-mix(in srgb, var(--warn) 25%, transparent);
  }
  .obj:focus-visible .fill {
    stroke-dasharray: 6 3;
  }
  /* Excluded: no fill, a dashed grey outline and a cross. */
  .obj.excluded {
    cursor: not-allowed;
    /* An excluded shape never takes the pointer: the live shape beneath
       it does (the list is the unambiguous route). */
    pointer-events: none;
  }
  .obj.excluded .fill {
    fill: transparent;
    stroke: var(--text-3);
    stroke-dasharray: 5 4;
    stroke-width: 1.5;
  }
  .x {
    stroke: var(--text-3);
    stroke-width: 1.8;
    stroke-linecap: round;
    vector-effect: non-scaling-stroke;
  }
  .legend {
    display: flex;
    align-items: center;
    gap: 14px;
    font-size: var(--f-sm);
    color: var(--text-2);
    flex-wrap: wrap;
  }
  .lg {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .lg i {
    width: 11px;
    height: 9px;
    border-radius: 2px;
  }
  .lg.cur i {
    border: 2px solid var(--heater-extruder);
  }
  .lg.ex i {
    border: 1.5px dashed var(--text-3);
  }
  .grow {
    flex: 1 1 auto;
  }
  .zoom {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .name {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text-2);
    /* Room for the X and two lines: arming moves nothing. */
    min-height: 2.6em;
    overflow-wrap: anywhere;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .cancel {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 28px;
    height: 24px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface-2);
    color: var(--text);
    cursor: pointer;
  }
  .cancel :global(svg) {
    width: 14px;
    height: 14px;
  }
  @media (pointer: coarse) {
    .name {
      min-height: 40px;
    }
    .cancel {
      width: 44px;
      height: 40px;
    }
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    min-width: 0;
    min-height: 0;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    min-height: 0;
    flex: 1 1 auto;
  }
  .list li {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 0;
    border-bottom: 1px solid var(--grid);
  }
  .list li:last-child {
    border-bottom: 0;
  }
  .sw {
    width: 9px;
    height: 9px;
    flex: none;
    border-radius: 2px;
    border: 1.5px solid var(--accent);
    background: color-mix(in srgb, var(--accent) 22%, transparent);
  }
  .list li.current .sw {
    border: 2.5px solid var(--heater-extruder);
    background: color-mix(in srgb, var(--heater-extruder) 30%, transparent);
  }
  .list li.excluded .sw {
    border: 1.5px dashed var(--text-3);
    background: transparent;
  }
  .list li.excluded :global(.pick) {
    text-decoration: line-through;
  }
  /* Confirm and its X take the row (its chips give way), no more. */
  .list li :global(.askbtn.armed:not(.pad)) {
    flex: 1 1 0;
  }
  .list li.selected :global(.pick:not(.confirm, .no)) {
    border-color: var(--warn);
    color: var(--text);
  }
  /* Fingers: a row 44 px on a coarse pointer; a long name wraps there
     rather than being cut (no hover to show its title). */
  @media (pointer: coarse) {
    .list :global(.pick) {
      min-height: 44px;
      white-space: normal !important;
      overflow-wrap: anywhere;
    }
  }
  .list :global(.pick) {
    flex: 1;
    min-width: 0;
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font: 13px var(--font);
    color: var(--text);
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius-control);
    padding: 3px 6px;
    cursor: pointer;
  }
  .list :global(.pick:hover:not(:disabled)) {
    border-color: var(--border);
    background: var(--surface-2);
  }
  .list :global(.pick:disabled) {
    color: var(--text-3);
    cursor: not-allowed;
  }
  .chip {
    flex: none;
    font-size: 11px;
    font-weight: 600;
    padding: 0 7px;
    border-radius: 999px;
    border: 1px solid var(--border);
    color: var(--text-3);
  }
  .chip.cur {
    color: var(--heater-extruder);
    border-color: color-mix(in srgb, var(--heater-extruder) 55%, transparent);
    background: color-mix(in srgb, var(--heater-extruder) 12%, transparent);
  }
  .chip.fault {
    color: var(--text-2);
    border-style: dashed;
  }
  .skip {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--warn);
  }
  .err {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--fault);
    overflow-wrap: anywhere;
  }
  .muted {
    margin: 0;
    color: var(--text-3);
    font-size: var(--f-sm);
  }
  /* Narrow: the list goes under the plate; in the basic view a narrow
     panel shows the plate alone (it confirms there). */
  @container panel (max-width: 520px) {
    .wrap,
    .wrap.basic {
      grid-template-columns: minmax(0, 1fr);
    }
    .wrap.basic .side {
      display: none;
    }
  }
</style>
