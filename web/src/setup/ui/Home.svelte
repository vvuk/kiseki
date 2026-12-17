<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Setup home: what the daemon has (no printer, a config with errors, a
     config that loads), the ways to start a printer, and the files. -->
<script lang="ts">
  import NewPrinter from './NewPrinter.svelte';
  import NewBoard from './NewBoard.svelte';
  import { hrefFor, type Nav } from '../nav.svelte';
  import { fileLabel } from '../api';
  import { ask } from '../ask.svelte';
  import { count } from '../words';
  import { MAX_IMPORT } from '../limits';
  import type { Session } from '../session.svelte';

  let { session, nav }: { session: Session; nav: Nav } = $props();

  const st = $derived(session.state);
  const kind = $derived(st?.config.kind ?? null);
  const defined = $derived(kind === 'ok' || kind === 'errors');
  const printer = $derived(session.info('printer'));
  const includes = $derived(session.files.filter((f) => f.kind === 'include'));
  const templates = $derived(session.files.filter((f) => f.kind === 'template'));
  const boards = $derived(session.files.filter((f) => f.kind === 'board'));
  const yours = $derived(boards.filter((b) => b.writable));
  const shipped = $derived(boards.filter((b) => !b.writable));
  const errs = $derived(st?.config.diagnostics.filter((d) => d.severity === 'error') ?? []);

  let dialog = $state<null | { kind: 'printer'; from: 'blank' | 'template'; template?: string } | { kind: 'board'; base?: string }>(null);
  let fileInput: HTMLInputElement;
  let importError = $state<string | null>(null);

  async function imported() {
    importError = null;
    const f = fileInput.files?.[0];
    fileInput.value = '';
    if (!f) return;
    if (f.size > MAX_IMPORT) {
      importError = `${f.name} is over ${MAX_IMPORT / 1024} KiB: not a printer config.`;
      return;
    }
    const text = await f.text();
    if (printer?.exists && (printer.size ?? 0) > 0) {
      const a = await ask({
        title: `Open ${f.name} in place of the printer config?`,
        body: 'It opens as a draft and is checked before you save it; the file on disk is not changed until then.',
        choices: [
          { label: 'Cancel', value: 'no' },
          { label: 'Open as a draft', value: 'yes', tone: 'primary' },
        ],
        cancel: 'no',
      });
      if (a !== 'yes') return;
    }
    session.seed('printer', text);
    nav.go('#/file/printer');
  }
</script>

<div class="home" data-testid="home">
  {#if session.error && !st}
    <div class="banner fault" role="alert"><span class="dot fault"></span><p>Cannot read the daemon's setup state: {session.error}</p></div>
  {/if}
  {#if st}
    {#if kind === 'missing' && st.config.named}
      <div class="banner fault" data-testid="state-banner">
        <span class="dot fault"></span>
        <p>
          <b>The config file named is not there:</b> <b class="mono">{st.config.path}</b>
          <span class="muted"
            >(given with <span class="mono">--config</span> or <span class="mono">$KISEKI_CONFIG</span>). Check the path first: a new printer made here is saved at exactly this path. Nothing is driven until a config is saved and applied.</span
          >
        </p>
      </div>
    {:else if kind === 'missing' || kind === 'empty'}
      <div class="banner" data-testid="state-banner">
        <span class="dot warn"></span>
        <p>
          <b>No printer is defined.</b>
          <span class="muted"
            >The daemon is running with no printer: nothing is driven until a config is saved and applied. Config file: <span class="mono">{st.config.path}</span>
            {kind === 'missing' ? '(does not exist yet)' : '(empty)'}.</span
          >
        </p>
      </div>
    {:else if kind === 'errors'}
      <div class="banner fault" data-testid="state-banner">
        <span class="dot fault"></span>
        <div class="grow">
          <p><b>The config has errors</b> <span class="muted">({count(errs.length, 'error')}): the daemon runs with no printer until it loads. <span class="mono">{st.config.path}</span></span></p>
          <ul class="errs">
            {#each errs.slice(0, 4) as d, i (i)}<li><span class="mono">{d.line ? `${d.line}:${d.col ?? 1}` : ''}</span> {d.message}</li>{/each}
            {#if errs.length > 4}<li class="dim">and {errs.length - 4} more</li>{/if}
          </ul>
        </div>
        <a class="btn sm primary" href="#/file/printer">Fix in the editor</a>
      </div>
    {:else}
      <div class="banner ok" data-testid="state-banner">
        <span class="dot ok"></span>
        <p><b>The printer config loads.</b> <span class="muted"><span class="mono">{st.config.path}</span></span></p>
        <span class="grow"></span>
        <a class="btn sm" href="#/file/printer">Edit</a>
      </div>
    {/if}
    {#if st.config.load_errors?.length}
      <div class="banner fault" role="status" data-testid="reload-failed">
        <span class="dot fault"></span>
        <div class="grow">
          <p><b>The last reload failed:</b> <span class="muted">the printer runs on the config it loaded before; the file on disk has {count(st.config.load_errors.length, 'problem')}.</span></p>
          <ul class="errs">
            {#each st.config.load_errors.slice(0, 4) as d, i (i)}<li><span class="mono">{d.line ? `${d.line}:${d.col ?? 1}` : ''}</span> {d.message}</li>{/each}
            {#if st.config.load_errors.length > 4}<li class="dim">and {st.config.load_errors.length - 4} more</li>{/if}
          </ul>
        </div>
        <a class="btn sm primary" href="#/file/printer">Fix in the editor</a>
      </div>
    {/if}
    {#if st.default_password}
      <div class="banner fault" role="status" data-testid="password-warning">
        <span class="dot fault"></span>
        <p>
          <b>The default password is in force.</b>
          <span class="muted"
            >Anyone who can reach this daemon on the network can log in with <span class="mono">kiseki</span>. Set <span class="mono">machine &lbrace; password "…" &rbrace;</span> in the config, or make a token
            (<span class="mono">ks-printer token</span>).</span
          >
        </p>
      </div>
    {/if}
    {#if !st.writable}
      <div class="banner fault" role="status"><span class="dot fault"></span><p><b>Files cannot be written now:</b> {st.why_not ?? 'the daemon refuses writes'}.</p></div>
    {/if}
  {/if}

  {#if !defined}
    <section class="card hero" aria-labelledby="hero-h">
      <h1 id="hero-h">Define your printer</h1>
      <p class="muted">Start from nothing, from one of the shipped printers, or from a file you already have. You can switch to the raw KDL at any time.</p>
      <div class="choices">
        <div class="choice">
          <h2>Start a new printer</h2>
          <p class="small muted">Pick the main board, its link and the kinematics; then add steppers, axes, heaters and the rest as components, with a checklist of what is still missing. Every change is checked by the daemon as you go.</p>
          <button class="btn primary sm" onclick={() => (dialog = { kind: 'printer', from: 'blank' })} data-testid="start-new">New printer</button>
        </div>
        <div class="choice">
          <h2>Start from a template</h2>
          <p class="small muted">Copy a shipped printer and change it, or include it and override only what differs.</p>
          <button class="btn sm" onclick={() => (dialog = { kind: 'printer', from: 'template' })} data-testid="start-template">Choose template</button>
        </div>
        <div class="choice">
          <h2>Import a file</h2>
          <p class="small muted">Upload a <span class="mono">.kdl</span> printer config. It is checked before it is saved.</p>
          <button class="btn sm" onclick={() => fileInput.click()} data-testid="start-import">Import…</button>
        </div>
      </div>
    </section>
  {/if}
  <input type="file" accept=".kdl,text/plain" class="sr-only" tabindex="-1" aria-hidden="true" bind:this={fileInput} onchange={() => void imported()} data-testid="import-input" />
  {#if importError}<p class="banner fault" role="alert">{importError}</p>{/if}

  <div class="cols">
    <section class="card" aria-labelledby="files-h">
      <h2 id="files-h">Printer config</h2>
      <ul class="list">
        <li>
          <a class="mono" href="#/file/printer">{fileLabel('printer', printer)}</a>
          <span class="tag">yours</span>
          {#if printer && !printer.exists}<span class="tag warn">not created yet</span>{/if}
          <span class="grow"></span>
          <a class="btn sm" href="#/file/printer">Open</a>
          <span class="small dim path">{printer?.path ?? st?.config.path ?? ''}</span>
        </li>
        {#each includes as f (f.id)}
          <li>
            <a class="mono" href={hrefFor(f.id)}>{fileLabel(f.id)}</a>
            <span class="tag">{f.writable ? 'included, yours' : 'included, shipped'}</span>
            <span class="small dim path">{f.path}</span>
          </li>
        {/each}
      </ul>
      {#if defined}
        <div class="again">
          <span class="small dim">Start over:</span>
          <button class="btn link sm" onclick={() => (dialog = { kind: 'printer', from: 'blank' })} data-testid="again-new">New printer</button>
          <button class="btn link sm" onclick={() => (dialog = { kind: 'printer', from: 'template' })} data-testid="again-template">From a template</button>
          <button class="btn link sm" onclick={() => fileInput.click()}>Import a file</button>
        </div>
      {/if}
    </section>

    <section class="card" aria-labelledby="tpl-h">
      <h2 id="tpl-h">Templates</h2>
      <ul class="list tpls">
        {#each templates as t (t.id)}
          <li>
            <a class="mono" href={hrefFor(t.id)} title="View (read-only)">{t.id.slice(9)}</a>
            <span class="small muted grow clamp" title={t.title ?? ''}>{t.title ?? ''}</span>
            <button class="btn sm" onclick={() => (dialog = { kind: 'printer', from: 'template', template: t.id.slice(9) })}>Use</button>
          </li>
        {:else}
          <li class="dim small">No templates found (the package's <span class="mono">configs/printers/</span>).</li>
        {/each}
      </ul>
    </section>

    <section class="card" aria-labelledby="boards-h">
      <h2 id="boards-h">Boards <span class="dim small">{shipped.length} shipped, {yours.length} of yours</span></h2>
      <ul class="list">
        {#each [...yours, ...shipped.slice(0, Math.max(0, 6 - yours.length))] as b (b.id)}
          <li>
            <a class="mono" href={hrefFor(b.id)}>{b.id.slice(6)}</a>
            <span class="tag" class:accent={b.writable}>{b.writable ? 'yours' : 'shipped'}</span>
            <span class="small dim grow">{b.title ?? ''}</span>
          </li>
        {/each}
        <li>
          <a href="#/boards" class="small">All boards</a>
          <span class="grow"></span>
          <button class="btn sm" onclick={() => (dialog = { kind: 'board' })} data-testid="home-new-board">New board…</button>
        </li>
      </ul>
      {#if st}<p class="note small dim">Your boards go in <span class="mono">{st.user_board_dir}/</span>.</p>{/if}
    </section>
  </div>
</div>

{#if dialog?.kind === 'printer'}
  <NewPrinter {session} {nav} from={dialog.from} template={dialog.template} onclose={() => (dialog = null)} />
{:else if dialog?.kind === 'board'}
  <NewBoard {session} {nav} base={dialog.base} onclose={() => (dialog = null)} />
{/if}

<style>
  .home {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  .banner {
    margin: 0;
  }
  .errs {
    margin: 4px 0 0;
    padding-left: 18px;
    font-size: var(--f-sm);
  }
  .hero {
    text-align: center;
    padding: 32px 16px;
  }
  .hero h1 {
    font-size: 22px;
    margin: 0 0 6px;
  }
  .hero > p {
    margin: 0 auto;
    max-width: 60ch;
  }
  .choices {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--s3);
    max-width: 920px;
    margin: 18px auto 0;
    text-align: left;
  }
  .choice {
    border: 1px solid var(--border);
    border-radius: var(--panel-radius);
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    align-items: flex-start;
  }
  .choice:hover {
    border-color: var(--accent);
  }
  .choice h2 {
    margin: 0;
    font-size: var(--f-md);
  }
  .choice p {
    margin: 0 0 4px;
    flex: 1;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--s3);
    align-items: start;
  }
  .path {
    overflow-wrap: anywhere;
    flex-basis: 100%;
  }
  .again {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    margin-top: var(--s2);
  }
  .note {
    margin: var(--s2) 0 0;
  }
  .clamp {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  a {
    color: var(--accent-text);
  }
  @media (max-width: 1100px) {
    .cols {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  @media (max-width: 760px) {
    .choices,
    .cols {
      grid-template-columns: 1fr;
    }
    /* A template's description on its own line under the name. */
    .tpls li {
      flex-wrap: wrap;
    }
    .tpls li .clamp {
      order: 3;
      flex-basis: 100%;
    }
    .tpls li .btn {
      margin-left: auto;
    }
  }
</style>
