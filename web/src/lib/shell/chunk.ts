// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Code the first paint does not need, loaded when it is first shown
// (K-852): the settings, the keyboard help, edit mode (its bar, the
// panel library, the layout file box) and the tab dialog. `chunk(load)`
// gives a function that starts the import once and hands every caller
// the same promise; a failed import is forgotten, so the next call tries
// again (`Lazy.svelte` shows the failure with Retry). The app is served
// by the daemon: a failed import means the printer did not answer.

export type Chunk<T> = (() => Promise<T>) & { loaded: () => T | null };

export function chunk<T>(load: () => Promise<T>): Chunk<T> {
  let p: Promise<T> | null = null;
  let done: T | null = null;
  const get = () =>
    (p ??= load().then(
      (m) => (done = m),
      (e: unknown) => {
        p = null;
        throw e;
      },
    ));
  return Object.assign(get, { loaded: () => done });
}

export const settingsChunk = chunk(() => import('./Settings.svelte'));
export const keysHelpChunk = chunk(() => import('./KeysHelp.svelte'));
export const tabDialogChunk = chunk(() => import('../panels/TabDialog.svelte'));
export const editBarChunk = chunk(() => import('../panels/EditBar.svelte'));
export const libraryChunk = chunk(() => import('../panels/Library.svelte'));
export const layoutFilesChunk = chunk(() => import('../panels/LayoutFiles.svelte'));

/** Every chunk above (the tests load them first, as a browser that has
 *  them already shows them at once). */
export const ALL_CHUNKS: Chunk<unknown>[] = [settingsChunk, keysHelpChunk, tabDialogChunk, editBarChunk, libraryChunk, layoutFilesChunk];
