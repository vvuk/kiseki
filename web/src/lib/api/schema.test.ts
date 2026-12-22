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
import {
  ABORT_EFFECTS,
  ERROR_CODES,
  FIELD_CLASSES,
  KINDS,
  LEVELS,
  RELOAD_OUTCOMES,
  EXT_HOST_STATUSES,
  SESSIONS,
  SUMMARIES,
  TOPICS,
} from './types';

const lists: Record<keyof typeof fixture.enums, readonly string[]> = {
  summary: SUMMARIES,
  error_code: ERROR_CODES,
  topic: TOPICS,
  session: SESSIONS,
  level: LEVELS,
  reload_outcome: RELOAD_OUTCOMES,
  ext_host_status: EXT_HOST_STATUSES,
  abort_effect: ABORT_EFFECTS,
  kind: KINDS,
  field_class: FIELD_CLASSES,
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
  class: FIELD_CLASSES,
};

function walk(v: unknown, path: string, seen: string[]): void {
  if (Array.isArray(v)) {
    v.forEach((x, i) => walk(x, `${path}[${i}]`, seen));
  } else if (v !== null && typeof v === 'object') {
    for (const [k, x] of Object.entries(v)) {
      // `session` under an eddy object or eddy method is the calibration
      // session (an object or its id), and under a `session.*` method the
      // number of an open session, not the session-state enum.
      const other = k === 'session' && (path.includes('.eddy') || path.includes('.session.'));
      const list = other ? undefined : keys[k];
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
    for (const p of ['.results.state.get.session']) {
      expect(seen, p).toContain(p);
    }
  });
});

describe('object schemas', () => {
  const schemas = fixture.results['objects.schema'].kinds as Record<
    string,
    { fields: { path: string; type: string; unit: string; class: string; enum: string[] | null }[] }
  >;

  it('cover every kind, every field with a unit and a class', () => {
    expect(Object.keys(schemas).sort()).toEqual([...KINDS].sort());
    for (const [kind, s] of Object.entries(schemas)) {
      expect(s.fields.length, kind).toBeGreaterThan(0);
      for (const f of s.fields) {
        expect(f.unit, `${kind}.${f.path}`).not.toBe('');
        expect(FIELD_CLASSES, `${kind}.${f.path}`).toContain(f.class);
      }
    }
  });

  it('list the fields of each kind instance', () => {
    const paths = (v: unknown, prefix: string, out: string[]): string[] => {
      if (v !== null && typeof v === 'object' && !Array.isArray(v)) {
        for (const [k, x] of Object.entries(v)) {
          const p = prefix === '' ? k : `${prefix}.${k}`;
          out.push(p);
          paths(x, p, out);
        }
      }
      return out;
    };
    for (const [kind, inst] of Object.entries(fixture.kinds)) {
      const want = schemas[kind].fields.map((f) => f.path);
      // The fixture's plugin has a field of its own, which no schema lists.
      if (kind === 'plugin') want.push('temp');
      want.sort();
      expect(paths(inst, '', []).sort(), kind).toEqual(want);
    }
  });

  it('give enum values the instances use', () => {
    const state = schemas.job.fields.find((f) => f.path === 'state');
    expect(state?.enum).toContain(fixture.kinds.job.state);
    expect(schemas.daemon.fields.find((f) => f.path === 'summary')?.enum).toEqual([...SUMMARIES]);
  });
});
