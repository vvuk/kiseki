<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The Camera panel (stage 5): a picture from an address the user gives
  // in the panel's settings (the daemon serves no camera). An MJPEG
  // stream or a still image refreshed every few seconds in an <img>, or a
  // video file the browser plays itself in a <video>. Without cookies
  // unless the user chose a plain load of this address in this browser
  // (`loadRule`, `choice.svelte.ts`: any address off the page's origin
  // loads with crossorigin="anonymous" and on a failure says whether the
  // camera lacks CORS or does not answer, with the choice; the page's own
  // origin waits for the choice), never with a referrer. Honest states:
  // not set, loading, live, stalled (no new frame for stall_s, or a
  // snapshot that failed after it worked: the last picture stays with its
  // time, tried again with a backoff), failed (the address and Retry; an
  // http camera on an https page is named), paused (the page hidden, the
  // panel off screen or folded: nothing is fetched). Exporting a layout
  // drops a user name and password from the address
  // (`stripCameraSecrets`).
  import { onMount, untrack } from 'svelte';
  import SettingsIcon from '@lucide/svelte/icons/settings-2';
  import RotateCwIcon from '@lucide/svelte/icons/rotate-cw';
  import type { PanelProps } from '../types';
  import { parseNum } from '../../control/numbers';
  import { auth } from '../../auth.svelte';
  import { cameraChoice } from './choice.svelte';
  import Aside from '../Aside.svelte';
  import {
    CAMERA_DEFAULTS,
    LABEL_MAX,
    REFRESH_MAX,
    REFRESH_MIN,
    STALL_MAX,
    STALL_MIN,
    cameraOptions,
    cameraUrl,
    cookieReach,
    hasCredentials,
    kindOf,
    loadRule,
    mixedContent,
    probeCamera,
    RETRY_MAX_S,
    snapshotUrl,
    transformOf,
    type CameraOptions,
  } from './camera';

  let { options, setOptions }: PanelProps = $props();

  const o = $derived(cameraOptions(options));
  const pageHref = typeof location === 'undefined' ? 'http://localhost/' : location.href;
  const parsed = $derived(cameraUrl(o.url, pageHref));
  const url = $derived(parsed.ok ? parsed.url : null);
  const kind = $derived(url ? kindOf(url, o.kind) : null);
  const mixed = $derived(!!url && typeof location !== 'undefined' && mixedContent(url, location.protocol));
  // The user's own choice of a plain load, kept in this browser for this
  // exact address (never in the layout: no file can carry it).
  const plainChosen = $derived(url ? cameraChoice.allowed(url.href) : false);
  const rule = $derived(url ? loadRule(url, new URL(pageHref), auth.status ? auth.status.required : null, plainChosen) : 'plain');
  const reach = $derived(url ? cookieReach(url, new URL(pageHref)) : 'other-host');
  // Why an anonymous load failed (asked without the cookie), or null.
  let why = $state<'answers' | 'unreachable' | 'asking' | null>(null);

  // Seen: the page shown and the panel on screen (an IntersectionObserver
  // sees a folded or scrolled-away body as not intersecting).
  let root = $state<HTMLElement | null>(null);
  let onScreen = $state(true);
  let pageShown = $state(typeof document === 'undefined' || document.visibilityState !== 'hidden');
  const active = $derived(onScreen && pageShown);

  let phase = $state<'loading' | 'live' | 'failed'>('loading');
  let last = $state<number | null>(null);
  let now = $state(Date.now());
  let n = $state(0);
  // A stream's or video's address (null: none loaded).
  let src = $state<string | null>(null);
  // Snapshots: the picture shown (the last that loaded) and the one being
  // fetched, each its own <img>; the fetched one is shown only once it
  // has loaded, so a failed fetch never replaces the last good picture.
  type Frame = { n: number; src: string };
  let shown = $state.raw<Frame | null>(null);
  let next = $state.raw<Frame | null>(null);
  let nextAt = 0;
  // Snapshot fetches failed in a row since the last picture.
  let fails = $state(0);
  // Bumped by every snapshot's end (loaded or failed): the next timer.
  let beat = $state(0);
  let attempt = $state(0);
  // When this attempt began: a first picture that does not come within
  // stall_s fails the attempt (a camera that accepts and never answers).
  let started = 0;
  $effect(() => {
    if (phase === 'loading' && active && (src || next) && now - started > o.stall_s * 1000) untrack(() => (next ? snapFailed(next.n) : failed()));
  });
  // A snapshot fetch that never ends (a camera that accepts and hangs)
  // counts as failed after stall_s; removing its <img> stops it.
  $effect(() => {
    if (shown && next && active && now - nextAt > o.stall_s * 1000) untrack(() => next && snapFailed(next.n));
  });
  const stalled = $derived(phase === 'live' && kind !== 'stream' && last !== null && (fails > 0 || now - last > o.stall_s * 1000));

  onMount(() => {
    const vis = () => (pageShown = document.visibilityState !== 'hidden');
    document.addEventListener('visibilitychange', vis);
    const io =
      typeof IntersectionObserver === 'function' && root
        ? new IntersectionObserver((es) => {
            for (const e of es) onScreen = e.isIntersecting;
          })
        : null;
    if (root) io?.observe(root);
    const clock = setInterval(() => (now = Date.now()), 1000);
    return () => {
      document.removeEventListener('visibilitychange', vis);
      io?.disconnect();
      clearInterval(clock);
    };
  });

  // What is fetched: nothing unless active; a stream's address once per
  // attempt; a snapshot's again every refresh_s after the last one came.
  $effect(() => {
    void attempt;
    const u = url;
    const k = kind;
    void rule;
    if (!u || !active || mixed || rule === 'ask') {
      src = null;
      shown = null;
      next = null;
      return;
    }
    untrack(() => {
      phase = 'loading';
      started = Date.now();
      why = null;
      fails = 0;
      n += 1;
      if (k === 'snapshot') {
        src = null;
        shown = null;
        next = { n, src: snapshotUrl(u, n) };
        nextAt = started;
      } else src = u.href;
    });
  });
  // The next snapshot: refresh_s after the last one loaded; after a
  // failure (the last picture still shown) refresh_s doubled per failure
  // in a row, at most RETRY_MAX_S; only while seen.
  $effect(() => {
    void beat;
    if (kind !== 'snapshot' || !active || !url || !shown || next) return;
    const u = url;
    const wait = fails === 0 ? o.refresh_s : Math.min(RETRY_MAX_S, o.refresh_s * 2 ** fails);
    const t = setTimeout(() => {
      n += 1;
      next = { n, src: snapshotUrl(u, n) };
      nextAt = Date.now();
    }, wait * 1000);
    return () => clearTimeout(t);
  });

  function loaded() {
    phase = 'live';
    last = Date.now();
    now = last;
  }
  function snapLoaded(k: number) {
    if (next?.n !== k) return;
    shown = next;
    next = null;
    fails = 0;
    loaded();
    beat += 1;
  }
  function snapFailed(k: number) {
    if (next?.n !== k) return;
    next = null;
    // Never a picture yet: failed, as a stream (Retry).
    if (!shown) return failed();
    // It worked before: the last picture stays, marked stalled with its
    // time; tried again with a backoff.
    fails += 1;
    beat += 1;
  }
  function failed() {
    phase = 'failed';
    if (rule === 'anonymous' && url) {
      const href = url.href;
      why = 'asking';
      void probeCamera(href).then((r) => {
        if (phase === 'failed' && url?.href === href) why = r;
      });
    }
  }
  function allowCookie(on: boolean) {
    if (url) cameraChoice.set(url.href, on);
    attempt += 1;
  }
  function retry() {
    attempt += 1;
  }

  // The settings form.
  let editing = $state(false);
  type Draft = { url: string; kind: string; refresh_s: string; rotate: string; flip_h: boolean; flip_v: boolean; fit: string; label: string; stall_s: string };
  let draft = $state<Draft>({ url: '', kind: 'auto', refresh_s: '', rotate: '0', flip_h: false, flip_v: false, fit: 'contain', label: '', stall_s: '' });
  function openSettings() {
    const c = o;
    draft = { url: c.url, kind: c.kind, refresh_s: String(c.refresh_s), rotate: String(c.rotate), flip_h: c.flip_h, flip_v: c.flip_v, fit: c.fit, label: c.label, stall_s: String(c.stall_s) };
    ticks = {};
    editing = true;
  }
  const refreshR = $derived(parseNum(String(draft.refresh_s ?? ''), { label: 'Refresh', unit: 's', min: REFRESH_MIN, max: REFRESH_MAX, empty: CAMERA_DEFAULTS.refresh_s }));
  const stallR = $derived(parseNum(String(draft.stall_s ?? ''), { label: 'Stalled after', unit: 's', min: STALL_MIN, max: STALL_MAX, empty: CAMERA_DEFAULTS.stall_s }));
  const urlR = $derived(String(draft.url ?? '').trim() === '' ? { ok: true as const } : cameraUrl(String(draft.url), pageHref));
  // The plain-load choice, for any address (it is this browser's, for
  // exactly this address).
  const draftUrl = $derived(urlR.ok && 'url' in urlR ? urlR.url : null);
  // The box belongs to one address: what the user ticked or unticked in
  // this form for exactly that address, else this browser's choice for
  // it. A changed address shows its own choice (normally none), so a
  // tick never carries over to another address.
  let ticks = $state<Record<string, boolean>>({});
  const plainTick = $derived(draftUrl ? (ticks[draftUrl.href] ?? cameraChoice.allowed(draftUrl.href)) : false);
  const formWhy = $derived(!urlR.ok ? urlR.why : !refreshR.ok ? refreshR.why : !stallR.ok ? stallR.why : null);
  const draftCreds = $derived(urlR.ok && 'url' in urlR && hasCredentials(urlR.url));
  function save() {
    if (formWhy || !refreshR.ok || !stallR.ok) return;
    const next: CameraOptions = cameraOptions({
      url: String(draft.url ?? ''),
      kind: draft.kind,
      refresh_s: refreshR.value ?? CAMERA_DEFAULTS.refresh_s,
      rotate: Number(draft.rotate),
      flip_h: draft.flip_h === true,
      flip_v: draft.flip_v === true,
      fit: draft.fit,
      label: String(draft.label ?? ''),
      stall_s: stallR.value ?? CAMERA_DEFAULTS.stall_s,
    });
    // `allow_cookie`: an earlier build's choice in the layout: dropped.
    const { allow_cookie: _old, ...rest } = options;
    void _old;
    setOptions({ ...rest, ...next });
    if (draftUrl) cameraChoice.set(draftUrl.href, plainTick);
    editing = false;
    attempt += 1;
  }

  const COOKIE_CHOICE = "Load it the plain way, in this browser: the printer's login cookie goes with it to the printer's own host";
  const PLAIN_CHOICE = "Load it the plain way, in this browser: if this camera redirects to the printer's own host, the login cookie goes there";
  const clock = (t: number) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const ago = (ms: number) => (ms < 60_000 ? `${Math.round(ms / 1000)} s` : `${Math.round(ms / 60_000)} min`);
  const where = $derived(url ? `${url.protocol}//${url.host}${url.pathname}` : '');

  // The header's line: the label and the phase in words.
  const words = $derived(
    !url ? 'not set' : mixed ? 'blocked' : rule === 'ask' ? 'not loaded' : !active ? 'paused' : phase === 'failed' ? 'failed' : phase === 'loading' ? 'loading' : stalled ? 'stalled' : kind === 'stream' ? 'stream' : 'live',
  );
  const choiceWords = (u: URL | null) => (u && cookieReach(u, new URL(pageHref)) !== 'other-host' ? COOKIE_CHOICE : PLAIN_CHOICE);
</script>

<Aside><span data-aside-item>{o.label ? `${o.label} · ` : ''}{words}</span></Aside>

<div class="cam" bind:this={root} data-testid="camera" data-state={words}>
  {#if editing || !url}
    <form
      class="form"
      onsubmit={(e) => {
        e.preventDefault();
        if (editing) save();
        else openSettings();
      }}
      data-testid="camera-form"
    >
      {#if !editing}
        <p class="lead" data-testid="camera-unset">No camera address yet. Kiseki shows a camera that serves its own picture (an MJPEG stream, a snapshot image or a video file) at an address on your network.</p>
        {#if o.url && !parsed.ok}<p class="why" role="alert" data-testid="camera-url-why">{parsed.why}</p>{/if}
        <button class="btn primary" type="submit" data-testid="camera-setup">Set the camera's address</button>
      {:else}
        <label class="f">Address <input type="url" inputmode="url" autocomplete="off" spellcheck="false" placeholder="http://192.168.1.20:8080/?action=stream" bind:value={draft.url} data-testid="camera-url" /></label>
        <div class="two">
          <label class="f">Kind
            <select bind:value={draft.kind} data-testid="camera-kind">
              <option value="auto">Automatic</option>
              <option value="stream">Stream (MJPEG)</option>
              <option value="snapshot">Snapshot, refreshed</option>
              <option value="video">Video</option>
            </select>
          </label>
          <label class="f">Refresh, s <input inputmode="decimal" bind:value={draft.refresh_s} data-testid="camera-refresh" /></label>
          <label class="f">Rotate
            <select bind:value={draft.rotate} data-testid="camera-rotate">
              {#each ['0', '90', '180', '270'] as r (r)}<option value={r}>{r}°</option>{/each}
            </select>
          </label>
          <label class="f">Fit
            <select bind:value={draft.fit} data-testid="camera-fit">
              <option value="contain">Whole picture</option>
              <option value="cover">Fill the panel</option>
            </select>
          </label>
          <label class="f">Label <input maxlength={LABEL_MAX} bind:value={draft.label} data-testid="camera-label" /></label>
          <label class="f">Stalled after, s <input inputmode="decimal" bind:value={draft.stall_s} data-testid="camera-stall" /></label>
        </div>
        <div class="checks">
          <label><input type="checkbox" bind:checked={draft.flip_h} data-testid="camera-fliph" /> Mirror</label>
          <label><input type="checkbox" bind:checked={draft.flip_v} data-testid="camera-flipv" /> Upside down</label>
        </div>
        {#if draftUrl}
          <label class="cookie"><input
              type="checkbox"
              checked={plainTick}
              onchange={(e) => {
                if (draftUrl) ticks = { ...ticks, [draftUrl.href]: e.currentTarget.checked };
              }}
              data-testid="camera-cookie"
            /> {choiceWords(draftUrl)}</label>
        {/if}
        {#if formWhy}<p class="why" role="alert" data-testid="camera-form-why">{formWhy}</p>{/if}
        <p class="note">
          The address is kept in this browser's layout. Exporting a layout drops a user name and password from it{draftCreds ? ' (this address has one)' : ''}.
          A camera is loaded without this browser's cookies, which needs CORS (an <code>Access-Control-Allow-Origin</code> header from the camera), unless you choose a plain load of this address above: then the printer's login cookie goes with it if the camera is on the printer's host or redirects there. That choice stays in this browser, never in the layout.
          Only <code>http:</code> and <code>https:</code> addresses; on an https page an http camera is blocked by the browser.
        </p>
        <div class="acts">
          <button class="btn" type="button" onclick={() => (editing = false)} data-testid="camera-cancel">Cancel</button>
          <button class="btn primary" type="submit" disabled={!!formWhy} data-testid="camera-save">Save</button>
        </div>
      {/if}
    </form>
  {:else}
    <div class="view" class:cover={o.fit === 'cover'} class:turned={o.rotate === 90 || o.rotate === 270}>
      {#if mixed}
        <div class="msg" role="alert" data-testid="camera-mixed">
          <p><b>Blocked by the browser:</b> this page is https and the camera is http ({where}). Serve the camera over https, or open this page over http.</p>
        </div>
      {:else if rule === 'ask'}
        <div class="msg" data-testid="camera-ask">
          <p><b>Not loaded:</b> <span class="mono">{where}</span> is on this page's own address, so the browser would send it the printer's login cookie with every picture request; Kiseki cannot hold it back.</p>
          <label class="cookie"><input type="checkbox" checked={false} onchange={(e) => allowCookie(e.currentTarget.checked)} data-testid="camera-allow" /> {COOKIE_CHOICE}</label>
        </div>
      {:else if !active}
        <div class="msg" data-testid="camera-paused"><p>Paused while not seen (the page hidden, the panel off screen or folded): nothing is fetched.</p></div>
      {:else if kind === 'snapshot' && (shown || next)}
        {#each [shown, next].filter((f) => f !== null) as f (f.n)}
          <img
            src={f.src}
            alt={o.label || 'Camera'}
            crossorigin={rule === 'anonymous' ? 'anonymous' : undefined}
            referrerpolicy="no-referrer"
            decoding="async"
            style:transform={transformOf(o)}
            onload={() => snapLoaded(f.n)}
            onerror={() => snapFailed(f.n)}
            class:back={f.n !== shown?.n}
            class:gone={phase === 'failed'}
            data-testid={f.n === shown?.n ? 'camera-img' : 'camera-next'}
          />
        {/each}
      {:else if src && kind === 'video'}
        <video
          {src}
          muted
          autoplay
          playsinline
          crossorigin={rule === 'anonymous' ? 'anonymous' : undefined}
          style:transform={transformOf(o)}
          ontimeupdate={loaded}
          onerror={failed}
          aria-label={o.label || 'Camera'}
          class:gone={phase === 'failed'}
          data-testid="camera-video"
        ></video>
      {:else if src}
        <img
          {src}
          alt={o.label || 'Camera'}
          crossorigin={rule === 'anonymous' ? 'anonymous' : undefined}
          referrerpolicy="no-referrer"
          decoding="async"
          style:transform={transformOf(o)}
          onload={loaded}
          onerror={failed}
          class:gone={phase === 'failed'}
          data-testid="camera-img"
        />
      {/if}
      {#if active && !mixed && phase === 'failed'}
        <div class="msg over" role="alert" data-testid="camera-failed">
          <p><b>No picture from</b> <span class="mono">{where}</span></p>
          {#if why === 'answers'}
            {#if reach === 'other-host'}
              <p class="muted" data-testid="camera-why">The camera answers but does not allow other pages to show it (no CORS header), so it is not loaded without cookies. A plain load is safe unless the camera redirects to the printer's own host (then the browser sends the login cookie there), and the browser does not let a page find that out beforehand.</p>
            {:else}
              <p class="muted" data-testid="camera-why">The camera answers but does not allow other pages to show it (no CORS header). Being on the printer's host, it is loaded without the login cookie, which needs CORS.</p>
            {/if}
            <label class="cookie"><input type="checkbox" checked={false} onchange={(e) => allowCookie(e.currentTarget.checked)} data-testid="camera-allow" /> {choiceWords(url)}</label>
          {:else if why === 'unreachable'}
            <p class="muted" data-testid="camera-why">The camera does not answer at this address (unreachable, refused or timed out).</p>
          {:else if why === 'asking'}
            <p class="muted" data-testid="camera-why">Finding out why…</p>
          {:else}
            <p class="muted" data-testid="camera-why">Unreachable, or not an image or video{rule === 'plain' && plainChosen ? ' (loaded the plain way, as chosen in this browser)' : ''}.</p>
          {/if}
          <button class="btn" onclick={retry} data-testid="camera-retry"><RotateCwIcon aria-hidden="true" />Retry</button>
        </div>
      {:else if active && !mixed && phase === 'loading'}
        <p class="badge" role="status" data-testid="camera-loading">Loading…</p>
      {:else if active && !mixed && fails > 0 && last !== null}
        <p class="badge warn" role="status" data-testid="camera-stalled">No new picture: {fails} {fails === 1 ? 'try' : 'tries'} failed; last picture {clock(last)}, {ago(now - last)} ago; trying again</p>
      {:else if active && !mixed && stalled && last !== null}
        <p class="badge warn" role="status" data-testid="camera-stalled">Stalled: last frame {clock(last)}, {ago(now - last)} ago</p>
      {:else if active && !mixed && last !== null && kind !== 'stream'}
        <p class="badge" data-testid="camera-time">{clock(last)}</p>
      {:else if active && !mixed && kind === 'stream' && last !== null}
        <p class="badge" data-testid="camera-stream" title="The browser does not report a stream's frames: if the picture stops, Retry">Stream since {clock(last)}</p>
      {/if}
      <button class="gear" onclick={openSettings} aria-label="Camera settings" title="Camera settings" data-testid="camera-settings"><SettingsIcon aria-hidden="true" /></button>
    </div>
  {/if}
</div>

<style>
  .cam {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    margin: calc(-1 * var(--s3)) calc(-1 * var(--s4)) calc(-1 * var(--s4));
  }
  .view {
    position: relative;
    flex: 1 1 auto;
    min-height: 160px;
    overflow: hidden;
    background: #000;
    container-type: size;
  }
  .view img,
  .view video {
    position: absolute;
    inset: 0;
    width: 100cqw;
    height: 100cqh;
    object-fit: contain;
  }
  .cover img,
  .cover video {
    object-fit: cover;
  }
  /* The snapshot being fetched: laid out, loaded, not seen until it has
     loaded (then it is the one shown, the same element: no new fetch). */
  .view img.back {
    visibility: hidden;
  }
  /* A quarter turn: the picture is laid out with the box's sides swapped,
     then turned into it. */
  .turned img,
  .turned video {
    width: 100cqh;
    height: 100cqw;
    inset: auto;
    left: calc(50cqw - 50cqh);
    top: calc(50cqh - 50cqw);
  }
  .msg {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    justify-content: center;
    gap: var(--s2);
    padding: var(--s4);
    color: #e6e9ef;
    font-size: var(--f-sm);
    background: color-mix(in srgb, #000 72%, transparent);
  }
  .msg p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .muted {
    color: #b8c0cc;
  }
  .badge {
    position: absolute;
    left: 8px;
    bottom: 8px;
    margin: 0;
    padding: 2px 8px;
    border-radius: 999px;
    font: 500 11.5px var(--mono);
    background: rgb(0 0 0 / 0.6);
    color: #fff;
  }
  .badge.warn {
    background: color-mix(in srgb, var(--warn) 85%, #000);
    color: #111;
  }
  .gear {
    position: absolute;
    top: 8px;
    right: 8px;
    width: 36px;
    height: 36px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 0;
    border-radius: 8px;
    background: rgb(0 0 0 / 0.5);
    color: #fff;
    cursor: pointer;
  }
  .gear :global(svg),
  .btn :global(svg) {
    width: 16px;
    height: 16px;
  }
  @media (pointer: coarse) {
    .gear {
      width: 44px;
      height: 44px;
    }
  }
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    padding: var(--s3) var(--s4) var(--s4);
    overflow: auto;
  }
  .lead,
  .note {
    margin: 0;
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .why {
    margin: 0;
    color: var(--fault);
    font-size: var(--f-sm);
  }
  .f {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--f-sm);
    color: var(--text-2);
    min-width: 0;
  }
  .f input,
  .f select {
    height: var(--control-h);
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: var(--f-md);
    min-width: 0;
  }
  .two {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 1fr));
    gap: var(--s2) var(--s3);
  }
  .checks {
    display: flex;
    gap: var(--s4);
    font-size: var(--f-sm);
  }
  .checks label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
  }
  .cookie {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    font-size: var(--f-sm);
    min-height: 32px;
  }
  .cookie input {
    margin-top: 2px;
    flex: none;
  }
  .acts {
    display: flex;
    gap: var(--s2);
    justify-content: flex-end;
  }
  .btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: var(--control-h);
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    font-weight: 500;
    cursor: pointer;
    align-self: flex-start;
  }
  .btn.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
  }
  .btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .mono {
    font-family: var(--mono);
  }
  /* A failed picture shows no broken-image mark under the reason. */
  .gone {
    visibility: hidden;
  }
</style>
