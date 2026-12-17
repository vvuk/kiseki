// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/** Largest config file the daemon writes (proposal section 4). */
export const MAX_FILE = 512 * 1024;
/** Largest file the import takes (the same limit). */
export const MAX_IMPORT = MAX_FILE;
