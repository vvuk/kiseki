<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A non-modal box of the shell (the top bar's popovers, the settings):
     fixed under the top bar and the banners (never over either: measured
     again when a banner comes, goes or grows), lined up with its anchor,
     no backdrop and nothing that blocks pointer events on the page, so
     the emergency stop takes the first click while it is open. Esc and
     the close button close it; so does a press outside it unless `sticky`
     (the press itself goes on to what it hit: a click on the stop is one
     stop). The focus goes in when it opens and back to the anchor when
     Esc or the close button closes it. -->
<script lang="ts">
  import { onMount, tick, type Snippet } from 'svelte';
  import XIcon from '@lucide/svelte/icons/x';
  import { followClearTop } from './clear-top';

  let {
    anchor = null,
    label,
    title,
    onclose,
    sticky = false,
    align = 'start',
    width = 420,
    testid = 'popout',
    children,
    aside,
  }: {
    /** The element it opens from (its left edge lines it up; the focus
     *  returns there). */
    anchor?: HTMLElement | null;
    label: string;
    title: string;
    onclose: () => void;
    sticky?: boolean;
    align?: 'start' | 'end';
    width?: number;
    testid?: string;
    children: Snippet;
    aside?: Snippet;
  } = $props();

  let box = $state<HTMLElement | null>(null);
  // Below 900 px a bottom sheet: the full width, from the bottom edge up,
  // its top never above the bar and the banners.
  let sheet = $state(typeof window !== 'undefined' && window.innerWidth < 900);
  $effect(() => {
    if (typeof window.matchMedia !== 'function') return;
    const m = window.matchMedia('(max-width: 899px)');
    const f = () => (sheet = m.matches);
    f();
    m.addEventListener('change', f);
    return () => m.removeEventListener('change', f);
  });
  let top = $state(56);
  let left = $state<number | null>(null);
  const w = $derived(typeof window === 'undefined' ? width : Math.min(width, window.innerWidth - 16));

  function place() {
    if (!anchor) return;
    const r = anchor.getBoundingClientRect();
    const x = align === 'end' ? r.right - w : r.left;
    left = Math.max(8, Math.min(x, window.innerWidth - w - 8));
  }

  function close(focusBack: boolean) {
    onclose();
    if (focusBack) void tick().then(() => anchor?.focus());
  }

  onMount(() => {
    const stop = followClearTop((t) => {
      top = t + 6;
      place();
    });
    void tick().then(() => {
      // The content may have put the focus where it belongs already.
      if (box?.contains(document.activeElement)) return;
      const f = box?.querySelector<HTMLElement>('[data-autofocus]') ?? box?.querySelector<HTMLElement>('input:not(:disabled), button:not(:disabled), [tabindex="0"]');
      (f ?? box)?.focus();
    });
    const down = (e: PointerEvent) => {
      if (sticky) return;
      const t = e.target as Node | null;
      if (box?.contains(t) || anchor?.contains(t)) return;
      close(false);
    };
    window.addEventListener('pointerdown', down, true);
    return () => {
      stop();
      window.removeEventListener('pointerdown', down, true);
    };
  });
</script>

<div
  class="popout"
  class:sheet
  role="dialog"
  aria-modal="false"
  aria-label={label}
  tabindex="-1"
  bind:this={box}
  style:top={sheet ? null : `${top}px`}
  style:left={sheet || left == null ? null : `${left}px`}
  style:width={sheet ? null : `${w}px`}
  style:max-height={sheet ? `calc(100svh - ${top + 4}px)` : `calc(100vh - ${top + 10}px)`}
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      e.stopPropagation();
      close(true);
    }
  }}
  data-testid={testid}
>
  <header class="phead">
    <h2>{title}</h2>
    {#if aside}<div class="paside">{@render aside()}</div>{/if}
    <span class="sp"></span>
    <button class="pclose" onclick={() => close(true)} aria-label={`Close ${label}`} data-testid={`${testid}-close`}><XIcon aria-hidden="true" /></button>
  </header>
  <div class="pbody">
    {@render children()}
  </div>
</div>

<style>
  .popout {
    position: fixed;
    right: auto;
    /* Under the top bar (10001); never over it or the banners (its top
       is measured under both). */
    z-index: 60;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--panel-radius);
    box-shadow: 0 18px 48px -12px rgb(0 0 0 / 0.45);
    outline: none;
    overflow: hidden;
    container: panel / inline-size;
  }
  .phead {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px 10px 16px;
    border-bottom: 1px solid var(--border);
    min-width: 0;
  }
  .phead h2 {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    white-space: nowrap;
  }
  .paside {
    font-size: var(--f-sm);
    color: var(--text-3);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sp {
    flex: 1 1 auto;
  }
  .pclose {
    width: 28px;
    height: 28px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .pclose:hover {
    background: var(--surface-2);
  }
  .pclose :global(svg) {
    width: 16px;
    height: 16px;
  }
  /* The bottom sheet (below 900 px). */
  .popout.sheet {
    left: 0;
    right: 0;
    bottom: 0;
    border-radius: 16px 16px 0 0;
    border-bottom: 0;
    padding-bottom: env(safe-area-inset-bottom);
    box-shadow: 0 -12px 40px -8px rgb(0 0 0 / 0.45);
  }
  .sheet .phead {
    padding-left: max(16px, env(safe-area-inset-left));
    padding-right: max(12px, env(safe-area-inset-right));
  }
  .sheet .pclose {
    width: 44px;
    height: 44px;
  }
  .pbody {
    overscroll-behavior: contain;
    padding: 12px 16px 14px;
    overflow-y: auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
</style>
