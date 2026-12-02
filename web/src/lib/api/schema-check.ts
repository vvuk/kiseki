// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Compile-time check (run by `npm run check`): the deep shape of
// fixture.json, which `cargo test -p kiseki-api --test fixture` writes
// from the Rust types, must equal the shape of the TypeScript types, for
// the hello, every method's request and result, the response envelope and
// every topic's notification. A field or a method added, removed or
// retyped on either side fails the type check. Nullability is not compared
// (`NonNullable`): keep `| null` on every Rust `Option` by hand. Not
// compared: `StateDoc.ext` (untyped by design) and `Response.result`
// (typed per method, checked through `Methods`).
import type fixture from './fixture.json';
import type { ApiError, Hello, Methods, Notification, Request, StateDoc, UploadResult } from './types';

type Leaf<T> = T extends string ? 'string' : T extends number ? 'number' : T extends boolean ? 'boolean' : never;
type Shape<T> = T extends readonly (infer U)[]
  ? [Shape<NonNullable<U>>]
  : T extends object
    ? { [K in keyof T]-?: Shape<NonNullable<T[K]>> }
    : Leaf<T>;
// Literal tags ('hello', method names) widen to string, as JSON imports do.
type Equal<A, B> = (<X>() => X extends A ? 1 : 2) extends <X>() => X extends B ? 1 : 2 ? true : false;
type Assert<T extends true> = T;

type F = typeof fixture;
/** A state document without its untyped part. */
type NoExt<T> = T extends StateDoc ? Omit<T, 'ext'> : T extends { ext: unknown; summary: unknown } ? Omit<T, 'ext'> : T;
type Note<T extends Notification['topic']> = Extract<Notification, { topic: T }>;
type NoteShape<N extends { data: unknown }> = Shape<{ topic: string; data: NoExt<N['data']> }>;

export type Checks = [
  Assert<Equal<Shape<F['hello']>, Shape<Hello>>>,
  Assert<Equal<Shape<F['upload']>, Shape<UploadResult>>>,
  // The same methods on both sides.
  Assert<Equal<keyof F['requests'], keyof Methods>>,
  Assert<Equal<keyof F['results'], keyof Methods>>,
  Assert<Equal<Shape<F['requests']>, Shape<{ [M in keyof Methods]: Request<M> }>>>,
  Assert<
    Equal<
      Shape<{ [M in keyof F['results']]: NoExt<F['results'][M]> }>,
      Shape<{ [M in keyof Methods]: NoExt<Methods[M]['result']> }>
    >
  >,
  Assert<Equal<Shape<Omit<F['response'], 'result'>>, Shape<{ id: number; error: ApiError }>>>,
  Assert<Equal<keyof F['notifications'], Notification['topic']>>,
  Assert<Equal<NoteShape<F['notifications']['state']>, NoteShape<Note<'state'>>>>,
  Assert<Equal<Shape<F['notifications']['event']>, Shape<Note<'event'>>>>,
  Assert<Equal<Shape<F['notifications']['console']>, Shape<Note<'console'>>>>,
  Assert<Equal<Shape<F['notifications']['job']>, Shape<Note<'job'>>>>,
];
