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
// (typed per method, checked through `Methods`). The object model: each
// kind's type against the fixture's full instance of that kind (`kinds`);
// the untyped maps of `objects.get`/`objects.subscribe` (`objects`) and of
// the `objects` delta (`changed`) and the `objects.schema` result are left
// out of the shape comparison (schema.test.ts checks the schemas), as is
// the `select` parameter (a map keyed by object id) and the values of the
// `controls` of motion stages and of `ext.state.set` (`values`), maps keyed
// by a name from a manifest, and a plugin's own fields in its object.
import type fixture from './fixture.json';
import type {
  ApiError,
  Hello,
  Kind,
  Methods,
  Notification,
  ObjectKinds,
  Request,
  StateDoc,
  UploadResult,
  AuthStatus,
  LoginRequest,
} from './types';

type Leaf<T> = T extends string ? 'string' : T extends number ? 'number' : T extends boolean ? 'boolean' : never;
type Shape<T> = T extends readonly (infer U)[]
  ? [Shape<NonNullable<U>>]
  : T extends object
    ? { [K in keyof T]-?: K extends 'controls' | 'values' ? 'map' : Field<K, NonNullable<T[K]>> }
    : Leaf<T>;
/** `motors` that is no list is a map keyed by stepper name: its values. */
type Field<K, V> = K extends 'motors' ? (V extends readonly unknown[] ? Shape<V> : { each: Shape<V[keyof V]> }) : Shape<V>;
// Literal tags ('hello', method names) widen to string, as JSON imports do.
type Equal<A, B> = (<X>() => X extends A ? 1 : 2) extends <X>() => X extends B ? 1 : 2 ? true : false;
type Assert<T extends true> = T;

type F = typeof fixture;
/** A message without its untyped part. */
type NoExt<T> = T extends StateDoc
  ? Omit<T, 'ext'>
  : T extends { ext: unknown; summary: unknown }
    ? Omit<T, 'ext'>
    : T extends { seq: unknown; generation: unknown; objects: unknown }
      ? Omit<T, 'objects'>
      : T extends { seq: unknown; generation: unknown; changed: unknown }
        ? Omit<T, 'changed'>
        : T;
type Typed<T> = Omit<T, 'objects.schema'>;
/** A request without an object selection (a map keyed by object id). */
type NoSelect<T> = T extends { params: { select: unknown } }
  ? Omit<T, 'params'> & { params: Omit<T['params'], 'select'> }
  : T;
/** The kinds without the plugin's own field that the fixture has. */
type Kinds = Omit<F['kinds'], 'plugin'> & { plugin: Omit<F['kinds']['plugin'], 'temp'> };
type Note<T extends Notification['topic']> = Extract<Notification, { topic: T }>;
type NoteShape<N extends { data: unknown }> = Shape<{ topic: string; data: NoExt<N['data']> }>;

export type Checks = [
  Assert<Equal<Shape<F['hello']>, Shape<Hello>>>,
  Assert<Equal<Shape<F['upload']>, Shape<UploadResult>>>,
  Assert<Equal<Shape<F['auth']>, Shape<AuthStatus>>>,
  Assert<Equal<Shape<F['login']>, Shape<LoginRequest>>>,
  // The same methods on both sides.
  Assert<Equal<keyof F['requests'], keyof Methods>>,
  Assert<Equal<keyof F['results'], keyof Methods>>,
  Assert<
    Equal<
      Shape<{ [M in keyof F['requests']]: NoSelect<F['requests'][M]> }>,
      Shape<{ [M in keyof Methods]: NoSelect<Request<M>> }>
    >
  >,
  Assert<
    Equal<
      Shape<Typed<{ [M in keyof F['results']]: NoExt<F['results'][M]> }>>,
      Shape<Typed<{ [M in keyof Methods]: NoExt<Methods[M]['result']> }>>
    >
  >,
  Assert<Equal<keyof F['results']['objects.schema']['kinds'], Kind>>,
  Assert<Equal<keyof F['kinds'], keyof ObjectKinds>>,
  Assert<Equal<keyof ObjectKinds, Kind>>,
  Assert<Equal<Shape<Pick<Kinds, keyof Kinds>>, Shape<ObjectKinds>>>,
  Assert<Equal<Shape<Omit<F['response'], 'result'>>, Shape<{ id: number; error: ApiError; seq: number }>>>,
  Assert<Equal<keyof F['notifications'], Notification['topic']>>,
  Assert<Equal<Shape<F['notifications']['event']>, Shape<Note<'event'>>>>,
  Assert<Equal<Shape<F['notifications']['console']>, Shape<Note<'console'>>>>,
  Assert<Equal<Shape<F['notifications']['job']>, Shape<Note<'job'>>>>,
  Assert<Equal<NoteShape<F['notifications']['objects']>, NoteShape<Note<'objects'>>>>,
];
