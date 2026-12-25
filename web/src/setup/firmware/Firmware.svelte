<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The Firmware tab: per device of the config on disk, the build it needs,
     what it runs and whether an image is saved; the build request and the
     images upload (zips); flashing a device from the page as a daemon job
     (`FlashDialog`) where the daemon can drive its method, and how to flash
     each device by hand. -->
<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import type { Session } from '../session.svelte';
  import { DaemonFirmwareApi, saveBlob, type FirmwareApi } from './api';
  import { MockFirmwareApi } from './mock';
  import { commonSteps, imageTag, importLine, isHost, methodGuide, optionLine, Poller, runsTag, shortHash, toolLine, zips } from './logic';
  import { flashOffer, JOB_POLL_MS, JobLog, jobOpen, stateText } from './flash';
  import FlashDialog from './FlashDialog.svelte';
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

  // Flashing from the page: the job followed (the daemon's current or last
  // one) and its log, and the window's device and job (`null` before the
  // start). `lost`: the start was not answered, so a job other than
  // `before` is taken for it.
  let win = $state.raw<{ device: string; job: string | null; lost?: { before: string | null } } | null>(null);
  let job = $state.raw<FlashJob | null>(null);
  let lines = $state.raw<string[]>([]);
  let cancelling = $state(false);
  let jobError = $state<string | null>(null);
  let log = new JobLog();

  /** Take the daemon's job; another job starts with an empty log. A window
   *  that shows a job goes on to the new one; one that shows a plan stays on
   *  it (the daemon makes a job for a start it refuses, too), unless its own
   *  start was not answered. */
  function take(j: FlashJob | null): void {
    if (j?.id !== job?.id) {
      log = new JobLog();
      lines = [];
      jobError = null;
    }
    job = j;
    if (!j || !win || win.job === j.id) return;
    if (win.job !== null || (win.lost && win.device === j.device && win.lost.before !== j.id)) win = { device: j.device, job: j.id };
  }

  async function follow(): Promise<void> {
    const [id, since] = [job?.id, log.next];
    try {
      const r = await api.job(since);
      // Another call was answered first: this answer is old.
      if (job?.id !== id || log.next !== since) return;
      const was = job?.state;
      take(r.job);
      // The next job's lines from `since` on are not its whole log.
      if (r.job?.id !== id && since !== 0) return await follow();
      if (log.take(r)) lines = [...log.lines];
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

  /** Start the flash of the window's plan; throws when it did not start or
   *  the answer was lost. */
  async function start(device: string, planHash: string): Promise<void> {
    const before = job?.id ?? null;
    win = { device, job: null };
    try {
      const j = await api.start(device, planHash);
      win = { device, job: j.id };
      take(j);
      void follow().then(() => jobPoll.kick());
    } catch (e) {
      if (asSetupError(e).lost) {
        // The status says whether a job runs.
        win = { device, job: null, lost: { before } };
        take(job);
        poll.kick();
      }
      throw e;
    }
  }

  async function refresh(): Promise<void> {
    const known = job?.id;
    try {
      st = await api.status();
      error = null;
      // A job seen in the status (another client's, or one from before a
      // reload of the page), or one whose log was never read: follow it. Not
      // when a job was taken meanwhile: this answer may be older.
      const fj = st.flash_job ?? null;
      if (fj && job?.id === known && (fj.id !== known || log.job !== fj.id)) {
        take(fj);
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
    <span class="small dim tools" data-testid="fw-tools" title={st ? `${toolLine(st)}\n${st.toolchain_note}` : null}>{st ? toolLine(st) : ''}</span>
    {#if job && jobOpen(job)}
      <button class="btn sm link" onclick={() => job && (win = { device: job.device, job: job.id })} data-testid="flash-show">
        {job.state === 'running' ? `Flashing ${job.device}…` : `Flash of ${job.device}: ${stateText(job.state).text}`}
      </button>
    {/if}
    <button class="btn sm" disabled={!st || !zips(st) || busy !== null || st.devices.length === 0} onclick={() => void request()} data-testid="fw-request" title={zips(st) ? 'What every device image needs, in one zip, for a machine with Rust' : noZips}>
      {busy === 'request' ? 'Making the request…' : 'Download build request (zip)'}
    </button>
    <button class="btn sm" disabled={!zips(st) || busy !== null} onclick={() => fileInput?.click()} title={zips(st) ? 'The images zip a build made: ks-fw import checks and stores each image' : noZips}>
      {busy === 'upload' ? 'Importing…' : 'Upload images (zip)'}
    </button>
    <input bind:this={fileInput} type="file" accept=".zip,application/zip" hidden data-testid="fw-upload" onchange={(e) => void upload((e.currentTarget as HTMLInputElement).files?.[0])} />
  </div>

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
                      <button class="btn sm" class:primary={d.matches === false && offer.ok} disabled={!offer.ok} title={offer.why} onclick={() => (win = { device: d.name, job: null })} data-testid={`fw-flash-${d.name}`}>Flash</button>
                    {/if}
                    <button class="btn sm link" onclick={() => choose(d)} aria-expanded={chosen === d.name} data-testid={`fw-how-${d.name}`}>Manual instructions</button>
                  </div>
                {/if}
              </td>
            </tr>
          {:else}
            <tr><td colspan="7" class="dim small">The config has no device.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>

    {#if device && guide}
      {@const g = methodGuide(st, device, guide)}
      <div class="grid">
        <div class="card" data-testid="fw-guide">
          <h3>Flash {device.name} by hand</h3>
          {#if device.flash_refusal && !device.simulated}<p class="small muted">Not from this page: {device.flash_refusal}</p>{/if}
          {#if device.methods.length > 1}
            <div class="seg" role="group" aria-label="Flash method">
              {#each device.methods as m (m.id)}
                <button aria-pressed={m.id === guide.id} onclick={() => (method = m.id)}>{methodGuide(st, device, m).title}{m.auto ? '' : ' (alternative)'}</button>
              {/each}
            </div>
          {/if}
          <p class="small muted">{g.title}. See <span class="mono">docs/{g.doc}</span>.</p>
          {#if st.package && st.data_dir}<p class="small dim">Run it as a user who can read the daemon's data directory (<span class="mono">KISEKI_DATA</span>).</p>{/if}
          <h4>What you need</h4>
          <ul>{#each g.needs as n (n)}<li>{n}</li>{/each}</ul>
          <h4>The command</h4>
          <div class="cmd"><pre class="mono" data-testid="fw-command">{g.command}</pre><button class="btn sm" onclick={() => void copy(g.command)}>Copy</button></div>
          {#each g.more as m (m.text)}
            <p class="small">{m.text}</p>
            {#if m.command}<div class="cmd"><pre class="mono">{m.command}</pre><button class="btn sm" onclick={() => void copy(m.command ?? '')}>Copy</button></div>{/if}
          {/each}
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

  {#if win}
    <FlashDialog
      {api}
      device={win.device}
      session={st?.session ?? false}
      job={job && job.id === win.job ? job : null}
      {lines}
      {jobError}
      connected={session.link === 'open'}
      {cancelling}
      oncancel={() => void cancel()}
      onclose={() => (win = null)}
      onstart={(hash) => start(win?.device ?? '', hash)}
    />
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
  .tools {
    flex: 1 1 200px;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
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
