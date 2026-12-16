// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Helpers the components in `ui/` (from shadcn-svelte) import as
// `$lib/utils.js`: class joining and the prop types they use. `cn` and
// the `With*` types are shadcn-svelte's (MIT, `ui/LICENSE.md`).
import { clsx, type ClassValue } from 'clsx';

/** Join class values. Not merged (tailwind-merge cost 30 kB of the first
 *  load, K-852): a component's own classes and the ones passed to it must
 *  not set the same thing (the menu's width and the label's colour and
 *  weight are left to the caller in `ui/dropdown-menu`). */
export function cn(...inputs: ClassValue[]): string {
  return clsx(inputs);
}

/* eslint-disable @typescript-eslint/no-explicit-any */
export type WithoutChild<T> = T extends { child?: any } ? Omit<T, 'child'> : T;
export type WithoutChildren<T> = T extends { children?: any } ? Omit<T, 'children'> : T;
/* eslint-enable @typescript-eslint/no-explicit-any */
export type WithoutChildrenOrChild<T> = WithoutChildren<WithoutChild<T>>;
export type WithElementRef<T, U extends HTMLElement = HTMLElement> = T & { ref?: U | null };
