---
# ksk-sg3o
title: 'Slice 4 OM1: API object model and reads'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:18:59Z
updated_at: 2026-12-07T17:50:59Z
parent: ksk-htax
blocked_by:
    - ksk-tumg
---

docs/api-object-model-proposal.md sections 3-6, 10 (decisions 1-6 DECIDED 2026-12-06; after OM0 ksk-tumg). Axes as named members; one builder function per kind; the look gains toolhead limits in force, shapers and the live G-code offset (kiseki-machine). Object types per kind in kiseki-api, Model built from the publisher's look, StateDoc as a view, objects.list/get/schema/subscribe/unsubscribe, topic objects with field deltas, diagnostics never push alone, console replay, seq on responses, started_wall, limits and max_target static fields, config name check, schema via schemars into the fixture (no stability attribute: decision 5 b), the weak macro rule test (every name the resolver accepts is a schema path of the same type; the full rule test is OM1b ksk-sfui). Crates: kiseki-api, kiseki-printer core, kiseki-machine, kiseki-config. About 1500 lines.

- [x] object types and Model
- [x] objects.* methods and objects topic
- [x] schema and fixture
- [x] virtual-time tests (consistency, ordering, diagnostics, generation)
- [x] docs: proposal as built, daemon-proposal, user guide


Round 3: the model is shaped for several toolheads (proposal 3.2): collection toolheads.t<n> (t0 today, always active), singleton toolhead = view of the active one with id, active flag per toolhead, a full-values delta when the active one changes (tested on a synthetic two-toolhead status), machine-wide motion object (limits in force, last_move.cruise macro-only), reserved fields name and offset. About 1600 lines.

## Summary of Changes

Built on the simulator (docs/api-object-model-proposal.md section 9 "As built: OM1"):

* kiseki-api `objects` module: one struct per kind (20 kinds: daemon, config, machine, motion, toolhead for `toolheads.t<n>` and the `toolhead` view, shaper, gcode_offset, heater, fan, sensor, led, device, stepper, job, job_report, files, mesh, eddy_calibration, probe, sim), axes as named members, unit (`x-unit`) and class (`x-class`) on every field; schema derived with schemars 1.2.1 (MIT) and walked into `objects.schema`; `Model` with `Model::state_doc` (the state document as a view); pure delta helpers (project, diff, merge, compute_delta, ObjectsDelta::absorb). New methods `objects.list`, `objects.schema`, `objects.get`, `objects.subscribe`, `objects.unsubscribe`; topic `objects`; `seq` on `Response`.
* kiseki-machine: `Status` carries the limits in force and the input shapers, read in `status_of` under the lock `try_status` already holds.
* kiseki-printer: `model.rs` (one builder per kind from the publisher's look, `Statics` from the config, refreshed on reload); `Shared::refresh` builds the model, the document as its view and per-connection deltas (diagnostics never alone; urgent fields at once; forced on a waiting refresh so the delta precedes the answer); generation from the id set; `seq` on every response; outbox merge of queued deltas (never across a response); `files` object listing (start, list, delete, upload); `DaemonOptions::started_wall` (set by the binary); test-only oracle comparing the view with the old assembly.
* kiseki-kdl: names refuse `"` and control characters as well (config and board files).
* Fixture with one instance of every kind and every schema; web `types.ts` per-kind types, `schema-check.ts` and `schema.test.ts` extended; `client.ts` accepts the `objects` topic.
* Tests: kiseki-api schema/unit/class, schema paths equal struct fields, weak macro rule, delta functions; kiseki-printer `tests/objects.rs` (7 virtual-time tests), model.rs (synthetic two-toolhead switch), server.rs (outbox merge); kiseki-kdl name rule.
* Docs: proposal status and As built OM1, dev 09, dev 12, daemon-proposal pointer, user guide 06 scripting, config.md and board-definition.md name rule.

Deferred: console replay (ksk-i1pg), oracle removal after OM2 (ksk-25ga). Hardware: hwtest 307 (ksk-4rmf), publisher pass time with four subscribers.
