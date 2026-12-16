<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The first-run hint (stage 5): a note at the top of the page, in its
  // flow (never over the top bar or a banner), until it is dismissed;
  // then never again in this browser (`prefs.hintSeen`, `kiseki.hint`).
  // It says how the page is put together and where the stop is; it acts
  // on nothing.
  import XIcon from '@lucide/svelte/icons/x';
  import type { Prefs } from './prefs.svelte';

  let { prefs }: { prefs: Prefs } = $props();
</script>

<aside class="hint" aria-label="First steps" data-testid="first-run">
  <div class="text">
    <p class="head">Welcome to Kiseki</p>
    <p>
      Each tab is a set of panels you can arrange: <b>Edit layout</b> (the pencil in the bar, or the settings) moves, adds and removes them, and adds tabs.
      <b>STOP</b> at the top right is the emergency stop, on every page. <span class="keys">Press <kbd>?</kbd> for the keyboard.</span>
    </p>
  </div>
  <button class="close" onclick={() => prefs.setHintSeen(true)} aria-label="Got it: dismiss the first-run hint" title="Do not show this again" data-testid="first-run-close"><XIcon aria-hidden="true" /><span>Got it</span></button>
</aside>

<style>
  .hint {
    display: flex;
    align-items: flex-start;
    gap: var(--s3);
    margin: 0 0 var(--s3);
    padding: var(--s3) var(--s4);
    border: 1px solid color-mix(in srgb, var(--accent) 40%, var(--border));
    border-radius: var(--radius-panel, 10px);
    background: var(--accent-soft);
    color: var(--text);
    font-size: var(--f-sm);
  }
  .text {
    flex: 1 1 auto;
    min-width: 0;
  }
  .text p {
    margin: 0;
  }
  .head {
    font-weight: 600;
    font-size: var(--f-md);
    margin-bottom: 2px !important;
  }
  kbd {
    font: 500 var(--f-xs) var(--mono);
    padding: 0 5px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background: var(--surface);
  }
  .close {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: var(--control-h);
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-weight: 500;
    cursor: pointer;
  }
  .close :global(svg) {
    width: 14px;
    height: 14px;
  }
  /* A phone has no keyboard to speak of. */
  @media (pointer: coarse) {
    .keys {
      display: none;
    }
  }
</style>
