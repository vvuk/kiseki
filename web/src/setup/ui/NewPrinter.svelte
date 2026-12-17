<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Start a new printer: built from its main board (the device, how the
     host reaches it, the kinematics; the rest is added in the Components
     view, whose checklist says what is left), or from a template (its text
     copied, or included and overridden). The result opens in the editor as
     an unsaved draft of the printer config. -->
<script lang="ts">
  import Modal from './Modal.svelte';
  import { ask } from '../ask.svelte';
  import { builtPrinter, includingTemplate, type LinkChoice } from '../start';
  import type { BoardResources } from '../types';
  import type { Session } from '../session.svelte';
  import type { Nav } from '../nav.svelte';

  let { session, nav, from = 'blank', template = '', onclose }: { session: Session; nav: Nav; from?: 'blank' | 'template'; template?: string; onclose: () => void } = $props();

  // svelte-ignore state_referenced_locally
  let mode = $state<'blank' | 'template'>(from);
  let res = $state.raw<BoardResources | null>(null);
  let resError = $state<string | null>(null);
  let linkName = $state('');
  let how = $state<LinkChoice['how']>('id');
  let linkId = $state('');
  let linkPath = $state('');
  let iface = $state('can0');
  let kin = $state<'cartesian' | 'corexy' | 'none'>('cartesian');
  const linkKind = $derived(res?.links.find((l) => l.name === linkName)?.kind ?? 'usb');
  const hows = $derived<{ v: LinkChoice['how']; label: string }[]>(
    linkKind === 'can'
      ? [
          { v: 'can', label: 'On a CAN interface, by device id' },
          { v: 'sim', label: 'Simulated' },
        ]
      : linkKind === 'usb'
        ? [
            { v: 'id', label: 'By device id (USB serial number)' },
            { v: 'path', label: 'By serial path' },
            { v: 'sim', label: 'Simulated' },
          ]
        : [
            { v: 'path', label: 'By serial path' },
            { v: 'sim', label: 'Simulated' },
          ],
  );
  // The board's links, once a board is picked.
  $effect(() => {
    const b = board;
    if (!b || mode !== 'blank') return;
    res = null;
    resError = null;
    session.boardResources(b).then(
      (r) => {
        if (board !== b) return;
        res = r;
        if (!r.links.some((l) => l.name === linkName)) linkName = r.links[0]?.name ?? 'usb';
      },
      (e) => (resError = e instanceof Error ? e.message : String(e)),
    );
  });
  $effect(() => {
    if (!hows.some((h) => h.v === how)) how = hows[0].v;
  });
  const templates = $derived(session.files.filter((f) => f.kind === 'template'));
  const boards = $derived(session.files.filter((f) => f.kind === 'board'));
  // svelte-ignore state_referenced_locally
  let tpl = $state(template);
  let tplHow = $state<'copy' | 'include'>('copy');
  let device = $state('main');
  let board = $state('');
  let error = $state<string | null>(null);
  $effect(() => {
    if (!tpl && templates.length) tpl = templates[0].id.slice('template:'.length);
    if (!board && boards.length) board = boards.find((b) => b.id === 'board:btt-skr-mini-e3-v3.0')?.id.slice(6) ?? boards[0].id.slice(6);
  });

  async function create(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    let text: string;
    if (mode === 'blank') {
      if (!/^[A-Za-z0-9_-]+$/.test(device)) {
        error = 'A device name is letters, digits, `-` and `_`.';
        return;
      }
      text = builtPrinter({
        device,
        board,
        boardTitle: res?.name ?? null,
        link: { name: linkName || 'usb', how, id: linkId.trim(), path: linkPath.trim(), iface: iface.trim() },
        kinematics: kin === 'none' ? null : kin,
      });
    } else if (tplHow === 'include') text = includingTemplate(tpl);
    else {
      try {
        text = (await session.api.read(`template:${tpl}`)).text;
      } catch (err) {
        error = err instanceof Error ? err.message : String(err);
        return;
      }
    }
    const cur = session.info('printer');
    if (cur?.exists && (cur.size ?? 0) > 0) {
      const a = await ask({
        title: 'Replace the printer config in the editor?',
        body: `${cur.path} has a config. The new one opens as a draft in its place; nothing is written until you save it.`,
        choices: [
          { label: 'Cancel', value: 'no' },
          { label: 'Open the new draft', value: 'yes', tone: 'primary' },
        ],
        cancel: 'no',
      });
      if (a !== 'yes') return;
    }
    session.seed('printer', text);
    onclose();
    nav.go('#/file/printer');
  }
</script>

<Modal title="Start a new printer" {onclose} testid="new-printer">
  <form onsubmit={create} class="form">
    <fieldset>
      <legend class="sr-only">Start from</legend>
      <label class="choice"><input type="radio" bind:group={mode} value="blank" data-testid="np-build" /> <span><b>Build it here</b><span class="small muted">Pick the main board, its link and the kinematics; add the rest as components, with a checklist of what is left.</span></span></label>
      <label class="choice"><input type="radio" bind:group={mode} value="template" /> <span><b>From a template</b><span class="small muted">A shipped printer to change.</span></span></label>
    </fieldset>
    {#if mode === 'blank'}
      <label
        >Main board
        <select bind:value={board} data-testid="np-board">
          {#each boards as b (b.id)}<option value={b.id.slice(6)}>{b.title ? `${b.title} (${b.id.slice(6)})` : b.id.slice(6)}</option>{/each}
        </select>
        {#if res}<span class="small dim">{res.mcu.chip}{res.mcu.bootloader !== 'none' ? `, ${res.mcu.bootloader} bootloader` : ''} · {res.steppers.length} stepper sockets, {res.heaters.length} heater outputs, {res.pwm_outputs.length} PWM outputs{res.simulated ? ' · simulator only' : ''}</span>{/if}
        {#if resError}<span class="small err pre" data-testid="np-board-error">Cannot build on this board: {resError.replace(/^setup\.board_resources: /, '')}</span>{/if}
      </label>
      <label>Device name <input bind:value={device} autocomplete="off" data-testid="np-device" /><span class="small dim">How the config names this board: sockets are written <span class="mono">{device || 'main'}:X</span>.</span></label>
      <fieldset class="link">
        <legend>Link: how the host reaches it</legend>
        {#if res && res.links.length > 1}
          <label
            >Board link
            <select bind:value={linkName} data-testid="np-link">
              {#each res.links as l (l.name)}<option value={l.name}>{l.name} ({l.kind}{l.connector ? `, ${l.connector}` : ''})</option>{/each}
            </select>
          </label>
        {:else if res}
          <span class="small muted">Board link <span class="mono">{linkName}</span> ({linkKind})</span>
        {/if}
        <div class="hows" role="radiogroup" aria-label="How the device is found">
          {#each hows as h (h.v)}<label class="opt"><input type="radio" bind:group={how} value={h.v} data-testid={`np-how-${h.v}`} /> {h.label}</label>{/each}
        </div>
        {#if how === 'id' || how === 'can'}
          {#if how === 'can'}<label>CAN interface <input bind:value={iface} autocomplete="off" /></label>{/if}
          <label>Device id <input bind:value={linkId} autocomplete="off" placeholder="e.g. q0eysk1s87ex" data-testid="np-id" /><span class="small dim"><span class="mono">ks-device devices{how === 'can' ? ' --can can0' : ''}</span> lists the ids present. Left empty, the checklist asks for it.</span></label>
        {:else if how === 'path'}
          <label>Serial path <input bind:value={linkPath} autocomplete="off" placeholder="/dev/serial/by-id/…" /></label>
        {:else}
          <span class="small dim">For a daemon run with <span class="mono">--sim</span>, or to try the config without the board.</span>
        {/if}
      </fieldset>
      <fieldset>
        <legend>Kinematics</legend>
        <div class="hows" role="radiogroup" aria-label="Kinematics">
          <label class="opt"><input type="radio" bind:group={kin} value="cartesian" data-testid="np-kin-cartesian" /> Cartesian (x, y, z)</label>
          <label class="opt"><input type="radio" bind:group={kin} value="corexy" data-testid="np-kin-corexy" /> CoreXY (a, b, z)</label>
          <label class="opt"><input type="radio" bind:group={kin} value="none" data-testid="np-kin-none" /> Later</label>
        </div>
      </fieldset>
    {:else}
      <label
        >Template
        <select bind:value={tpl}>
          {#each templates as t (t.id)}<option value={t.id.slice(9)}>{t.id.slice(9)}</option>{/each}
        </select>
      </label>
      <fieldset>
        <legend class="small muted">How</legend>
        <label class="choice"><input type="radio" bind:group={tplHow} value="copy" /> <span><b>Copy it</b><span class="small muted">Its text becomes your file: one file you edit fully.</span></span></label>
        <label class="choice"><input type="radio" bind:group={tplHow} value="include" /> <span><b>Include it</b><span class="small muted">Your file includes it and overrides only what differs; it follows Kiseki updates.</span></span></label>
      </fieldset>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <p class="small dim">Opens in the editor as a draft. Nothing is written until you save.</p>
    <div class="row">
      <button type="button" class="btn" onclick={onclose}>Cancel</button>
      <button type="submit" class="btn primary" data-testid="new-printer-create" disabled={mode === 'blank' && !res} title={mode === 'blank' && resError ? 'The board file does not load: pick another board' : undefined}>{mode === 'blank' ? 'Start building' : 'Open in the editor'}</button>
    </div>
  </form>
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .choice {
    flex-direction: row;
    align-items: flex-start;
    gap: 8px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: 8px 10px;
    cursor: pointer;
  }
  .choice:has(input:checked) {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .choice span {
    display: flex;
    flex-direction: column;
  }
  .choice input {
    margin-top: 3px;
  }
  .row {
    display: flex;
    gap: var(--s2);
    justify-content: flex-end;
  }
  .opt {
    flex-direction: row;
    align-items: center;
    gap: 6px;
  }
  .hows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  legend {
    font-weight: 600;
    margin-bottom: 4px;
  }
  .err {
    color: var(--danger-text);
    margin: 0;
  }
  .pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
  }
</style>
