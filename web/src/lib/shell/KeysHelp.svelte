<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->
<script lang="ts">
  // The "Keyboard" box (`?`): the page's shortcuts, the monitor's keys
  // beside them, and the rule that no shortcut acts on the printer (`/` only
  // moves the typing into the console line). A Popout:
  // non-modal, under the top bar, so the emergency stop stays in reach.
  import Popout from './Popout.svelte';
  import { MONITOR_KEYS, SHORTCUTS } from './shortcuts';
  import type { Prefs } from './prefs.svelte';

  let { prefs, onclose }: { prefs: Prefs; onclose: () => void } = $props();
</script>

<Popout label="Keyboard shortcuts" title="Keyboard" {onclose} width={460} align="end" testid="keys-help">
  <p class="safe" data-testid="keys-safe">
    <b>No shortcut acts on the printer.</b> There is no shortcut to stop, pause, cancel, home or heat: a stray key must never move or stop a machine. Use the buttons (the emergency stop is always in the top bar).
  </p>
  <p class="safe" data-testid="keys-console">
    <b>/ moves the typing into the console line.</b> What you type there and send with Enter goes to the printer like any console line; Esc leaves the line (the first Esc drops a line recalled from the history).
  </p>
  {#if !prefs.shortcuts}
    <p class="off" data-testid="keys-off">The shortcuts are off (Settings, Keyboard).</p>
  {/if}
  <table data-testid="keys-list">
    <tbody>
      {#each SHORTCUTS as k (k.what)}
        <tr>
          <td class="k">{#each k.keys as key, i (key)}{#if i}<span class="then">then</span>{/if}<kbd>{key}</kbd>{/each}</td>
          <td>{k.what}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  <h3>On the monitor charts</h3>
  <table data-testid="keys-monitor">
    <tbody>
      {#each MONITOR_KEYS as k (k.what)}
        <tr>
          <td class="k">{#each k.keys as key (key)}<kbd>{key}</kbd>{/each}</td>
          <td>{k.what}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  <p class="hint">
    Keys act only when you are not typing in a field and no menu, box or question is open. A digit picks a tab only right after <kbd>g</kbd>; on its own it is the monitor's. In edit mode, <kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes and <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> redoes.
  </p>
  <label class="tog">
    <input type="checkbox" checked={prefs.shortcuts} onchange={(e) => prefs.setShortcuts(e.currentTarget.checked)} data-testid="keys-toggle" />
    Use these shortcuts in this browser
  </label>
</Popout>

<style>
  .safe {
    margin: 0 0 var(--s3);
    padding: var(--s2) var(--s3);
    border-radius: var(--r);
    border-left: 3px solid var(--estop);
    background: color-mix(in srgb, var(--estop) 8%, var(--surface));
    font-size: var(--f-sm);
    line-height: 1.45;
  }
  .off {
    margin: 0 0 var(--s3);
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--f-sm);
  }
  td {
    padding: 5px 0;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  td.k {
    width: 9.5em;
    white-space: nowrap;
  }
  h3 {
    margin: var(--s4) 0 var(--s1, 4px);
    font-size: var(--f-xs);
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-2);
  }
  kbd {
    display: inline-block;
    min-width: 1.6em;
    margin-right: 3px;
    padding: 1px 5px;
    border: 1px solid var(--border);
    border-bottom-width: 2px;
    border-radius: 4px;
    background: var(--surface-2);
    font: 600 var(--f-xs) var(--mono);
    text-align: center;
  }
  .then {
    margin: 0 4px 0 1px;
    color: var(--text-2);
    font-size: var(--f-xs);
  }
  .hint {
    margin: var(--s3) 0;
    color: var(--text-2);
    font-size: var(--f-sm);
    line-height: 1.45;
  }
  .tog {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--f-sm);
  }
  .tog input {
    accent-color: var(--accent);
  }
</style>
