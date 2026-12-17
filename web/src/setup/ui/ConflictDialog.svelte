<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The file changed on disk since the draft was made from it (another
     browser, an editor on the host): both texts side by side, the lines
     only one of them has marked; keep the draft (write it over the file)
     or take the file's text. -->
<script lang="ts">
  import Modal from './Modal.svelte';
  import { lineDiff } from '../diff';

  let { mine, theirs, path, onchoose }: { mine: string; theirs: string; path: string; onchoose: (c: 'mine' | 'theirs' | 'cancel') => void } = $props();

  const d = $derived(lineDiff(mine, theirs));
</script>

<Modal title="The file changed since you opened it" onclose={() => onchoose('cancel')} wide testid="conflict">
  <p class="muted">
    <span class="mono">{path}</span> on the daemon is no longer the text your draft started from. Marked lines are only in one of the two.
  </p>
  <div class="two">
    <section>
      <h3>Your draft</h3>
      <pre>{#each d.a as l, i (i)}<span class:only={l.only}>{l.text}
</span>{/each}</pre>
    </section>
    <section>
      <h3>The file now</h3>
      <pre>{#each d.b as l, i (i)}<span class:only={l.only}>{l.text}
</span>{/each}</pre>
    </section>
  </div>
  <div class="row">
    <button class="btn" onclick={() => onchoose('cancel')}>Cancel</button>
    <button class="btn" onclick={() => onchoose('theirs')} data-testid="conflict-theirs">Take the file's text (drop my draft)</button>
    <button class="btn danger" onclick={() => onchoose('mine')} data-testid="conflict-mine">Write my draft over it</button>
  </div>
</Modal>

<style>
  p {
    margin: 0;
  }
  .two {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--s3);
  }
  h3 {
    margin: 0 0 4px;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  pre {
    margin: 0;
    max-height: 50vh;
    overflow: auto;
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.5;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: 8px;
  }
  .only {
    background: color-mix(in srgb, var(--warn) 22%, transparent);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    justify-content: flex-end;
  }
  @media (max-width: 760px) {
    .two {
      grid-template-columns: 1fr;
    }
  }
</style>
