<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The login form of a daemon that needs an API token. -->
<script lang="ts">
  import { auth as shared, type Auth } from './auth.svelte';

  let { auth = shared }: { auth?: Auth } = $props();
  let token = $state('');

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (await auth.login(token)) token = '';
  }
</script>

<form class="login" onsubmit={submit} data-testid="login">
  <h2>Log in</h2>
  <p>
    This printer's daemon needs an API token. Create one on the printer host with
    <code>kiseki-printer --config FILE token add NAME</code> and paste it here. This browser keeps it as a cookie.
  </p>
  <p class="no-estop" data-testid="login-no-estop">
    Without a token this page cannot stop the printer: use the printer's power switch, or
    <code>kiseki-cli estop</code> on the printer host.
  </p>
  <label>
    Token
    <input type="password" autocomplete="current-password" bind:value={token} data-testid="login-token" />
  </label>
  <button type="submit" disabled={auth.busy} data-testid="login-submit">Log in</button>
  {#if auth.failure}
    <p class="failure" role="alert" data-testid="login-failure">{auth.failure}</p>
  {/if}
</form>

<style>
  .login {
    max-width: 32rem;
    margin: var(--s4) auto;
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  h2 {
    margin: 0;
  }
  p {
    margin: 0;
    color: var(--text-2);
  }
  label {
    display: flex;
    flex-direction: column;
    gap: var(--s1);
  }
  input {
    font: inherit;
    padding: var(--s1) var(--s2);
  }
  button {
    align-self: flex-start;
  }
  .failure {
    color: var(--fault);
  }
</style>
