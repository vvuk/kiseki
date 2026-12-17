// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The login form: a wrong token shows why, the right one clears the field.
import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { Auth, type Fetch } from './auth.svelte';
import Login from './Login.svelte';
import { credential } from './credential';

const tick = () => new Promise((r) => setTimeout(r, 0));
let mounted: object | null = null;
afterEach(() => {
  if (mounted) void unmount(mounted);
  mounted = null;
  document.body.innerHTML = '';
});

describe('Login', () => {
  it('shows a refusal and logs in', async () => {
    let ok = false;
    const f: Fetch = async (url, init) => {
      if (url === '/api/login') {
        ok = JSON.parse(init?.body ?? '{}').token === credential('good');
        return { ok, status: ok ? 204 : 401, json: async () => null };
      }
      return { ok: true, status: 200, json: async () => ({ required: true, ok, name: ok ? 'n' : null }) };
    };
    const auth = new Auth(f);
    await auth.check();
    const target = document.createElement('div');
    document.body.appendChild(target);
    mounted = mount(Login, { target, props: { auth } });
    const q = <T extends HTMLElement>(id: string) => target.querySelector<T>(`[data-testid="${id}"]`);
    // The form is the label, the field and "Connect", nothing else (K-938).
    const form = q('login')!;
    expect(form.querySelector('h2')).toBeNull();
    expect(form.textContent!.replace(/\s+/g, ' ').trim()).toBe("Enter token or password (default 'kiseki'): Connect");
    expect(q('login-submit')!.textContent).toBe('Connect');
    const input = q<HTMLInputElement>('login-token')!;
    expect(input.type).toBe('password');
    const submit = async (v: string) => {
      input.value = v;
      input.dispatchEvent(new Event('input'));
      q<HTMLFormElement>('login')!.dispatchEvent(new Event('submit', { cancelable: true }));
      for (let i = 0; i < 5; i++) await tick();
      flushSync();
    };
    await submit('bad');
    expect(q('login-failure')?.textContent).toMatch(/not valid/);
    expect(auth.needed).toBe(true);
    await submit('good');
    expect(q('login-failure')).toBeNull();
    expect(auth.needed).toBe(false);
    expect(input.value).toBe('');
  });
});
