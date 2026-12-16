// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the login form sends for an entered token or password, as the Rust
// clients do (`kiseki_api::credential`): 64 hex characters are a token,
// sent unchanged; anything else is the printer config's password, sent as
// lowercase hex of SHA-256("kiseki-password:" + password). The hash is
// computed in the page with `@noble/hashes`: `crypto.subtle` is missing on
// a plain-HTTP origin that is not localhost (a printer on the LAN).
import { sha256 } from '@noble/hashes/sha2.js';
import { bytesToHex, utf8ToBytes } from '@noble/hashes/utils.js';

/** What is hashed before the password. */
export const PASSWORD_PREFIX = 'kiseki-password:';

/** A token's shape: exactly 64 hex characters. */
export function isTokenShaped(s: string): boolean {
  return /^[0-9a-fA-F]{64}$/.test(s);
}

/** The credential of a password (64 lowercase hex characters). */
export function passwordCredential(password: string): string {
  return bytesToHex(sha256(utf8ToBytes(PASSWORD_PREFIX + password)));
}

/** The characters dropped around an entry: ASCII space, tab, LF, FF, CR,
 *  as `kiseki_api::ENTRY_SPACE` (JavaScript's own `trim` also drops
 *  Unicode spaces Rust's keeps; the Rust test reads this line). */
const ENTRY_SPACE = ' \t\n\f\r';
const AROUND = new RegExp(`^[${ENTRY_SPACE}]+|[${ENTRY_SPACE}]+$`, 'g');

/** `entered` without the `ENTRY_SPACE` around it. */
export function trimEntry(entered: string): string {
  return entered.replace(AROUND, '');
}

/** What to send for `entered`: the `ENTRY_SPACE` around it dropped, then a
 *  token in lower case (tokens are printed and compared in lower case) or
 *  a password's credential. */
export function credential(entered: string): string {
  const t = trimEntry(entered);
  return isTokenShaped(t) ? t.toLowerCase() : passwordCredential(t);
}
