// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Enum values, Rust against TypeScript (schema-check.ts compares field
// names and leaf types only: a string is a string to it). fixture.json,
// written by `cargo test -p kiseki-api --test fixture`, lists every
// variant of every string enum under `enums`; each list must equal the
// value list the TypeScript union is derived from, and every enum-typed
// value elsewhere in the fixture must be a member.
import { describe, expect, it } from 'vitest';
import fixture from './fixture.json';
import { ABORT_EFFECTS, ERROR_CODES, LEVELS, RELOAD_OUTCOMES, SESSIONS, SUMMARIES, TOPICS } from './types';

const lists: Record<keyof typeof fixture.enums, readonly string[]> = {
  summary: SUMMARIES,
  error_code: ERROR_CODES,
  topic: TOPICS,
  session: SESSIONS,
  level: LEVELS,
  reload_outcome: RELOAD_OUTCOMES,
  abort_effect: ABORT_EFFECTS,
};

/** Which enum a key holds, wherever it appears in a message. */
const keys: Record<string, readonly string[]> = {
  summary: SUMMARIES,
  code: ERROR_CODES,
  session: SESSIONS,
  level: LEVELS,
  topic: TOPICS,
  topics: TOPICS,
  outcome: RELOAD_OUTCOMES,
  effect: ABORT_EFFECTS,
};

function walk(v: unknown, path: string, seen: string[]): void {
  if (Array.isArray(v)) {
    v.forEach((x, i) => walk(x, `${path}[${i}]`, seen));
  } else if (v !== null && typeof v === 'object') {
    for (const [k, x] of Object.entries(v)) {
      // `session` under an eddy object or eddy method is the calibration
      // session (an object or its id), not the session-state enum.
      const eddy = k === 'session' && path.includes('.eddy');
      const list = eddy ? undefined : keys[k];
      if (list !== undefined && path !== '.enums') {
        for (const s of Array.isArray(x) ? x : [x]) {
          if (s === null) continue;
          expect(list, `${path}.${k} = ${JSON.stringify(s)}`).toContain(s);
          seen.push(`${path}.${k}`);
        }
      } else {
        walk(x, `${path}.${k}`, seen);
      }
    }
  }
}

describe('enum values', () => {
  it('are the same lists on both sides', () => {
    expect(Object.keys(fixture.enums).sort()).toEqual(Object.keys(lists).sort());
    for (const [name, list] of Object.entries(lists)) {
      const rust = fixture.enums[name as keyof typeof fixture.enums];
      expect([...rust].sort(), name).toEqual([...list].sort());
    }
  });

  it('hold for every enum-typed value in the fixture', () => {
    const seen: string[] = [];
    walk(fixture, '', seen);
    // The walk found the fields it is meant to check.
    for (const k of ['summary', 'code', 'session', 'level', 'topic', 'topics', 'outcome']) {
      expect(seen.some((p) => p.endsWith(`.${k}`)), k).toBe(true);
    }
    // The state document's session-state key is still checked as the enum.
    for (const p of ['.results.state.get.session', '.notifications.state.data.session']) {
      expect(seen, p).toContain(p);
    }
  });
});
