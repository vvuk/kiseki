// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The page's password hash against the Rust one: the vectors are those of
// `crates/kiseki-api/src/lib.rs` (`PASSWORD_VECTORS`), whose test checks
// that every one of them is in this file.
import { describe, expect, it } from 'vitest';
import { credential, isTokenShaped, passwordCredential, trimEntry } from './credential';

const VECTORS: [string, string][] = [
  ['kiseki', '9347b09e5bf7ad9fe428c0a7b8c80c7661b4a879cbd3d2771204e1776de28fa8'],
  ['secret', '51c542b537d42677eae43d93910309b501f8ff08bf6d9ce7b58511b06b147868'],
  ['pässwörd', 'a6ddbb52d21b564c00af8c92f2de4d89de093c741be2c3fa1f75aeef50dc6993'],
  ['', 'b78877d051171caca21f590e8d2d3e6a9ff11c5942e6b91c21d30470431a95e3'],
  ['correct horse battery staple', '825ccc83899c724b539b7b617c5d4437611ee9401ecd8b3cedc2106a0258904c'],
];

describe('credential', () => {
  it('hashes a password as the Rust clients do', () => {
    for (const [p, h] of VECTORS) {
      expect(passwordCredential(p)).toBe(h);
      expect(isTokenShaped(h)).toBe(true);
    }
  });

  it('sends 64 hex characters unchanged and hashes anything else', () => {
    const t = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef';
    expect(credential(t)).toBe(t);
    expect(credential(` ${t}\n`)).toBe(t);
    // Upper case: a token's shape, sent in lower case (review finding 4).
    expect(credential(t.toUpperCase())).toBe(t);
    expect(credential(t.slice(1))).toBe(passwordCredential(t.slice(1)));
    expect(credential(`${t}0`)).toBe(passwordCredential(`${t}0`));
    expect(credential(t.replaceAll('a', 'g'))).toBe(passwordCredential(t.replaceAll('a', 'g')));
    expect(credential(' kiseki\n')).toBe(VECTORS[0][1]);
  });

  // The entries of the Rust test `only_ascii_spaces_are_dropped_around_an_entry`
  // (review finding 5): ASCII space, tab, LF, FF, CR only.
  it('drops only ASCII spaces around an entry, as the Rust clients do', () => {
    expect(credential(' \t\n\f\rkiseki \t\n\f\r')).toBe(VECTORS[0][1]);
    for (const kept of ['\u{feff}kiseki', 'kiseki\u{85}', '\u{a0}kiseki', '\vkiseki']) {
      expect(trimEntry(kept)).toBe(kept);
      expect(credential(kept)).toBe(passwordCredential(kept));
    }
  });
});
