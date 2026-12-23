// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Calibrate tool last used in this run of the page (this browser tab,
// a reload included).
import { TOOLS, type ToolId } from './tools';

const KEY = 'kiseki.calibrate.tool';

export function recall(): ToolId | null {
  try {
    const id = sessionStorage.getItem(KEY);
    return TOOLS.find((t) => t.id === id)?.id ?? null;
  } catch {
    return null;
  }
}

export function remember(id: ToolId): void {
  try {
    sessionStorage.setItem(KEY, id);
  } catch {
    // No storage (a private window): the first tool opens next time.
  }
}
