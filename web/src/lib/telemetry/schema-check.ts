// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Compile-time check (run by `npm run check`): the deep shape of
// fixture.json, which `cargo test -p kiseki-monitor --test schema` writes
// from the Rust types, must equal the shape of the TypeScript types.
// A field added, removed or retyped on either side fails the type check.
// Nullability is not compared (`NonNullable`): a Rust `Option` declared
// non-null here would pass, so keep `| null` on every `Option` field by hand.
import type fixture from './fixture.json';
import type { BacklogEnd, Event, Hello, LoadCellRec, MonitorStatus, Snapshot } from './types';

type Leaf<T> = T extends string ? 'string' : T extends number ? 'number' : T extends boolean ? 'boolean' : never;
type Shape<T> = T extends readonly (infer U)[]
  ? [Shape<NonNullable<U>>]
  : T extends object
    ? { [K in keyof T]-?: Shape<NonNullable<T[K]>> }
    : Leaf<T>;
// Literal tags ('snap') widen to string, as JSON imports do.
type Equal<A, B> = (<X>() => X extends A ? 1 : 2) extends <X>() => X extends B ? 1 : 2 ? true : false;
type Assert<T extends true> = T;

type F = typeof fixture;
export type Checks = [
  Assert<Equal<Shape<F['hello']>, Shape<Hello>>>,
  Assert<Equal<Shape<F['snap']>, Shape<Snapshot>>>,
  Assert<Equal<Shape<F['event']>, Shape<Event>>>,
  Assert<Equal<Shape<F['load_cell']>, Shape<LoadCellRec>>>,
  Assert<Equal<Shape<F['backlog_end']>, Shape<BacklogEnd>>>,
  Assert<Equal<Shape<F['monitor']>, Shape<MonitorStatus>>>,
];
