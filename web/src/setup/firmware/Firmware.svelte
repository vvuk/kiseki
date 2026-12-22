<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The Firmware tab: per device of the config on disk, the build it needs,
     what it runs and whether an image is saved; the build request and the
     images upload (zips); flashing a device from the page as a daemon job
     (`FlashDialog`, `FlashJobPanel`) where the daemon can drive its method,
     and how to flash each device by hand. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import type { Session } from '../session.svelte';
  import { DaemonFirmwareApi, saveBlob, type FirmwareApi } from './api';
  import { MockFirmwareApi } from './mock';
  import { commonSteps, imageTag, importLine, isHost, methodGuide, optionLine, Poller, runsTag, shortHash, toolLine, zips } from './logic';
  import { flashOffer, JOB_POLL_MS, JobLog } from './flash';
  import FlashDialog from './FlashDialog.svelte';
  import FlashJobPanel from './FlashJobPanel.svelte';
  import { asSetupError } from '../api';
  import type { FirmwareImport, FirmwareStatus, FlashJob, FwDevice } from './types';

  let { session }: { session: Session } = $props();

  // svelte-ignore state_referenced_locally
  const api: FirmwareApi = session.client ? new DaemonFirmwareApi(session.client) : new MockFirmwareApi();

  let st = $state.raw<FirmwareStatus | null>(null);
  let error = $state<string | null>(null);
  let chosen = $state<string | null>(null);
  let method = $state<string | null>(null);
  let busy = $state<'request' | 'upload' | null>(null);
  let transfer = $state<{ ok: boolean; text: string } | null>(null);
  let imported = $state.raw<FirmwareImport | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);

  // Flashing from the page: the dialog's device, the job followed (the
  // daemon's current or last one) and its log.
  let flashing = $state<string | null>(null);
  let job = $state.raw<FlashJob | null>(null);
  let lines = $state.raw<string[]>([]);
  let cancelling = $state(false);
  let jobError = $state<string | null>(null);
  let dismissed = $state<string | null>(null);
  const log = new JobLog();

  async function follow(): Promise<void> {
    try {
      const r = await api.job(log.next);
      if (log.take(r)) lines = [...log.lines];
      const was = job?.state;
      job = r.job;
      jobError = null;
      // The job ended: the devices were opened again.
      if (was === 'running' && r.job && r.job.state !== 'running') poll.kick();
    } catch (e) {
      jobError = asSetupError(e).message;
    }
  }
  const jobPoll = new Poller(follow, JOB_POLL_MS, () => !hidden && session.link === 'open' && job?.state === 'running');

  async function cancel(): Promise<void> {
    if (!job) return;
    cancelling = true;
    try {
      job = await api.cancel(job.id);
    } catch (e) {
      jobError = asSetupError(e).message;
    } finally {
      cancelling = false;
      jobPoll.kick();
    }
  }

  function started(j: FlashJob | null): void {
    flashing = null;
    dismissed = null;
    if (!j) {
      // The answer was lost: the status says whether a job runs.
      poll.kick();
      return;
    }
    job = j;
    void follow().then(() => jobPoll.kick());
  }

  async function refresh(): Promise<void> {
    try {
      st = await api.status();
      error = null;
      // A job seen in the status (another client's, or one from before a
      // reload of the page): follow it.
      const fj = st.flash_job ?? null;
      if (fj && fj.id !== job?.id && fj.id !== dismissed) {
        job = fj;
        void follow().then(() => jobPoll.kick());
      }
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  // Again on every (re)connection and when the browser tab is shown again,
  // and 5 s after each answer while the tab is shown and the link is open:
  // a reload or a bring-up changes what the devices run. One call at a
  // time; none while hidden or disconnected.
  let hidden = $state(typeof document !== 'undefined' && document.visibilityState === 'hidden');
  const poll = new Poller(refresh, 5000, () => !hidden && session.link === 'open');
  $effect(() => {
    void session.epoch;
    void session.link;
    void hidden;
    untrack(() => poll.kick());
  });
  $effect(() => {
    const vis = () => (hidden = document.visibilityState === 'hidden');
    document.addEventListener('visibilitychange', vis);
    return () => document.removeEventListener('visibilitychange', vis);
  });
  onDestroy(() => {
    poll.stop();
    jobPoll.stop();
  });
  $effect(() => {
    void session.link;
    void hidden;
    untrack(() => jobPoll.kick());
  });

  const device = $derived<FwDevice | null>(st?.devices.find((d) => d.name === chosen) ?? null);
  // No guide for a device whose image cannot be built: no command would work.
  const guide = $derived(st && device && !device.unbuildable ? (device.methods.find((m) => m.id === method) ?? device.methods[0] ?? null) : null);

  function choose(d: FwDevice): void {
    chosen = chosen === d.name ? null : d.name;
    method = d.methods[0]?.id ?? null;
  }

  async function request(): Promise<void> {
    busy = 'request';
    transfer = null;
    try {
      saveBlob(await api.request(), 'request.zip');
      transfer = { ok: true, text: 'request.zip downloaded: build it on a machine with Rust (ks-fw build request.zip --out images.zip), then upload images.zip here.' };
    } catch (e) {
      transfer = { ok: false, text: `The build request failed: ${e instanceof Error ? e.message : String(e)}` };
    } finally {
      busy = null;
    }
  }

  async function upload(f: File | undefined): Promise<void> {
    if (!f) return;
    busy = 'upload';
    transfer = null;
    imported = null;
    try {
      imported = await api.upload(f);
      transfer = { ok: imported.refused.length === 0 && imported.stored.length > 0, text: importLine(imported) };
      poll.kick();
    } catch (e) {
      transfer = { ok: false, text: `The upload was refused: ${e instanceof Error ? e.message : String(e)}` };
    } finally {
      busy = null;
      if (fileInput) fileInput.value = '';
    }
  }

  async function copy(text: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      // No clipboard (plain http on another host): the text is selectable.
    }
  }

  const noZips = $derived(st?.fw_tool ? 'A deploy has no firmware source: build in the checkout and deploy again' : 'The daemon has no ks-fw to run');

  const methodTitle = (s: FirmwareStatus, d: FwDevice): string => {
    const m = d.methods[0];
    if (!m) return isHost(d) ? 'none (a process of this computer)' : d.simulated ? 'none (simulated)' : 'none';
    return methodGuide(s, d, m).title;
  };
</script>

<section class="fw" data-testid="firmware">
  <div class="card bar">
    <h2>Firmware</h2>
    {#if st}<span class="small dim" data-testid="fw-tools" title={st.toolchain_note}>{toolLine(st)}</span>{/if}
    <span class="sp"></span>
    <button class="btn sm" disabled={!st || !zips(st) || busy !== null || st.devices.length === 0} onclick={() => void request()} data-testid="fw-request" title={zips(st) ? 'What every device image needs, in one zip, for a machine with Rust' : noZips}>
      {busy === 'request' ? 'Making the request…' : 'Download build request (zip)'}
    </button>
    <button class="btn sm" disabled={!zips(st) || busy !== null} onclick={() => fileInput?.click()} title={zips(st) ? 'The images zip a build made: ks-fw import checks and stores each image' : noZips}>
      {busy === 'upload' ? 'Importing…' : 'Upload images (zip)'}
    </button>
    <input bind:this={fileInput} type="file" accept=".zip,application/zip" hidden data-testid="fw-upload" onchange={(e) => void upload((e.currentTarget as HTMLInputElement).files?.[0])} />
  </div>

  {#if job && job.id !== dismissed}
    <FlashJobPanel {job} {lines} {cancelling} connected={session.link === 'open'} oncancel={() => void cancel()} ondismiss={() => (dismissed = job?.id ?? null)} />
    {#if jobError}<p class="banner fault" role="alert">{jobError}</p>{/if}
  {/if}
  {#if error}<p class="banner fault" role="alert">{error}</p>{/if}
  {#if st && !st.fw_tool}
    <p class="small muted">
      The build request and the images upload need a <span class="mono">ks-fw</span> the daemon can run: the one beside it in a release package, or one named with
      <span class="mono">ks-printer serve --fw-tool PATH</span>.
    </p>
  {/if}
  {#if st?.fw_tool && !zips(st)}
    <p class="small muted" data-testid="fw-deploy">
      The daemon runs from a deploy, which has prebuilt images and no firmware source. To change an image, build in the checkout and run
      <span class="mono">scripts/deploy.sh</span> again.
    </p>
  {/if}
  {#if transfer}
    <div class="card result" data-testid="fw-import-result">
      <p class={transfer.ok ? 'ok' : 'fault'}>{transfer.text}</p>
      {#if imported}
        <ul class="list">
          {#each imported.stored as s (s)}<li><span class="tag ok">stored</span><span class="mono small">{s}</span></li>{/each}
          {#each imported.refused as r (r.stem)}<li><span class="tag fault">refused</span><span class="mono small">{r.stem}</span><span class="small muted grow">{r.reason}</span></li>{/each}
        </ul>
      {/if}
    </div>
  {/if}

  {#if st && st.config !== 'ok'}
    <p class="card" data-testid="fw-no-config">
      No devices to show: {st.problem ?? 'the config does not load'}. <a href="#/file/printer">Open the printer config</a>
    </p>
  {:else if st}
    <div class="card table" data-testid="fw-devices">
      <table>
        <thead>
          <tr><th>device</th><th>board</th><th>flash method</th><th>needs</th><th>runs</th><th>image</th><th></th></tr>
        </thead>
        <tbody>
          {#each st.devices as d (d.name)}
            {@const runs = runsTag(d, st)}
            {@const image = imageTag(d, st)}
            {@const offer = flashOffer(d, job)}
            <tr data-testid={`fw-device-${d.name}`} class:sel={chosen === d.name}>
              <td><b>{d.name}</b><div class="small dim">{d.transport}</div></td>
              <td class="mono">{d.board}<div class="small dim">{d.chip}</div></td>
              <td>{methodTitle(st, d)}{#if d.no_method}<div class="small dim">{d.no_method}</div>{/if}</td>
              <td class="mono small">
                <span title={d.expected}>build {shortHash(d.expected)}</span>
                {#if optionLine(d)}<div class="dim">{optionLine(d)}</div>{/if}
                {#if d.unbuildable}<div><span class="tag fault" title={d.unbuildable}>cannot build</span></div>{/if}
              </td>
              <td>
                <span class="tag {runs.tone}" title={runs.title} data-testid={`fw-runs-${d.name}`}>{runs.text}</span>
                {#if d.matches === false && d.running}<div class="small dim mono">running {shortHash(d.running)}</div>{/if}
                {#if d.image_id}<div class="small dim mono">image {d.image_id}</div>{/if}
              </td>
              <td>
                {#if image}<span class="tag {image.tone}" title={image.title} data-testid={`fw-image-${d.name}`}>{image.text}</span>{/if}
                {#if d.imported}<div class="small dim">imported {d.imported.replace('T', ' ').replace(/:\d\dZ$/, '')}</div>{/if}
              </td>
              <td>
                {#if d.unbuildable}
                  <span class="small dim" title={d.unbuildable}>no image to flash</span>
                {:else if d.methods.length > 0}
                  <div class="acts">
                    {#if !d.simulated || offer.ok}
                      <button class="btn sm" class:primary={d.matches === false && offer.ok} disabled={!offer.ok} title={offer.why ?? 'Flash this device from the page: a dry run first, then a confirmation'} onclick={() => (flashing = d.name)} data-testid={`fw-flash-${d.name}`}>Flash…</button>
                    {/if}
                    <button class="btn sm" class:primary={d.matches === false && !offer.ok} onclick={() => choose(d)} aria-expanded={chosen === d.name} data-testid={`fw-how-${d.name}`}>How to flash…</button>
                  </div>
                  {#if !offer.ok && offer.why && !d.simulated && !(job?.state === 'running')}<div class="small dim why" data-testid={`fw-flash-why-${d.name}`}>{offer.why}</div>{/if}
                {/if}
              </td>
            </tr>
          {:else}
            <tr><td colspan="7" class="dim small">The config has no device.</td></tr>
          {/each}
        </tbody>
      </table>
      {#if !st.package && !st.deploy}
        <p class="small dim">A checkout keeps no saved images: <span class="mono">cargo fw flash</span> builds the image as it flashes.</p>
      {/if}
    </div>

    {#if flashing}
      {@const fd = st.devices.find((x) => x.name === flashing)}
      {#if fd}<FlashDialog {api} status={st} device={fd} onclose={() => (flashing = null)} onstarted={started} />{/if}
    {/if}

    {#if device && guide}
      {@const g = methodGuide(st, device, guide)}
      <div class="grid">
        <div class="card" data-testid="fw-guide">
          <h3>Flashing {device.name} by hand</h3>
          {#if device.flash_refusal && !device.simulated}<p class="small muted">Not from this page: {device.flash_refusal}</p>{/if}
          {#if device.methods.length > 1}
            <div class="seg" role="group" aria-label="Flash method">
              {#each device.methods as m (m.id)}
                <button aria-pressed={m.id === guide.id} onclick={() => (method = m.id)}>{methodGuide(st, device, m).title}{m.auto ? '' : ' (alternative)'}</button>
              {/each}
            </div>
          {/if}
          <p class="small muted">{g.title}{g.auto ? ', the method ks-fw chooses for this board and link' : ', named on the command line'}. See <span class="mono">docs/{g.doc}</span>.</p>
          {#if st.package && st.data_dir}<p class="small dim">The command names the daemon's data directory (<span class="mono">KISEKI_DATA</span>), where its saved images are; run it as a user who can read it.</p>{/if}
          <h4>What you need</h4>
          <ul>{#each g.needs as n (n)}<li>{n}</li>{/each}</ul>
          <h4>The command</h4>
          <div class="cmd"><pre class="mono" data-testid="fw-command">{g.command}</pre><button class="btn sm" onclick={() => void copy(g.command)}>Copy</button></div>
          {#each g.more as m (m.text)}
            <p class="small">{m.text}</p>
            {#if m.command}<div class="cmd"><pre class="mono">{m.command}</pre><button class="btn sm" onclick={() => void copy(m.command ?? '')}>Copy</button></div>{/if}
          {/each}
          {#if !st.package && !st.deploy}<p class="small dim">In a checkout the command is <span class="mono">cargo fw flash</span>, run in the checkout, as shown.</p>{/if}
        </div>
        <div class="card">
          <h3>Before you flash</h3>
          <ol class="steps" data-testid="fw-steps">
            {#each commonSteps(st, device, guide) as s (s.text)}
              <li>{s.text}{#if s.command}<div class="cmd"><pre class="mono">{s.command}</pre></div>{/if}</li>
            {/each}
            <li>A board that runs other firmware needs a first flash by hand: <span class="mono">docs/user/05-flashing.md</span>, "First flash from other firmware".</li>
          </ol>
          <details>
            <summary class="small">The firmware options of {device.name} and where each comes from</summary>
            <table class="opts">
              <tbody>
                {#each device.options as o (o.key)}<tr><td class="mono">{o.key}</td><td class="mono">{o.value}</td><td class="small dim">{o.from}</td></tr>{/each}
              </tbody>
            </table>
          </details>
        </div>
      </div>
    {/if}
  {:else if !error}
    <p class="card dim">Reading the firmware status…</p>
  {/if}
</section>

<style>
  .fw {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
  }
  .bar h2 {
    margin: 0;
    font-size: var(--f-md);
  }
  .sp {
    flex: 1;
  }
  .table {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th {
    text-align: left;
    font-size: var(--f-sm);
    font-weight: 500;
    color: var(--text-3);
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
  }
  td {
    padding: 8px;
    vertical-align: top;
    border-bottom: 1px solid var(--border);
  }
  tr.sel td {
    background: var(--accent-soft);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(340px, 1fr));
    gap: var(--s3);
  }
  h4 {
    margin: var(--s3) 0 var(--s1);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .cmd {
    display: flex;
    gap: var(--s2);
    align-items: flex-start;
    margin: 4px 0 var(--s2);
  }
  .cmd pre {
    flex: 1;
    margin: 0;
    padding: 6px 8px;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r);
    white-space: pre-wrap;
    word-break: break-all;
    user-select: all;
  }
  .steps li {
    margin-bottom: 6px;
  }
  .acts {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .why {
    max-width: 28em;
    margin-top: 4px;
  }
  .result .ok {
    color: color-mix(in srgb, var(--ok) var(--tone-ink), var(--text));
  }
  .result .fault {
    color: color-mix(in srgb, var(--fault) var(--tone-ink), var(--text));
  }
  .opts td {
    padding: 2px 8px;
  }
  a {
    color: var(--accent-text);
  }
</style>
