// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page (`/setup/`): its own entry, the printer page's login,
// theme and stylesheet.
import { mount } from 'svelte';
import App from './App.svelte';
import '@fontsource-variable/inter';
import '@fontsource-variable/jetbrains-mono';
import '../styles/app.css';
import './setup.css';
import { theme } from '../lib/theme.svelte';
import type { SetupApi } from './api';

theme.apply();

// `?mock` in a dev build: an in-memory daemon (`mock/`), for working on
// the page without one. A production build drops this branch and the
// mock with it.
async function start(): Promise<void> {
  let api: SetupApi | null = null;
  if (import.meta.env.DEV && new URLSearchParams(location.search).has('mock')) {
    const { createMock } = await import('./mock');
    api = createMock(location.search);
  }
  mount(App, { target: document.getElementById('app')!, props: { api } });
}
void start();
