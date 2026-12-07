---
# ksk-sfui
title: 'Slice 4 OM1b: macros read the object model through its schema'
status: completed
type: task
priority: normal
created_at: 2026-12-07T05:07:23Z
updated_at: 2026-12-07T18:58:41Z
parent: ksk-htax
blocked_by:
    - ksk-sg3o
---

docs/api-object-model-proposal.md sections 7.3-7.5, 7.7 (OM1b). Generic printer.<id>.<path> resolution over the kinds' schema (kiseki-config depends on kiseki-api), macro reads through the per-kind builders, ObjectSource from kiseki-printer for daemon objects, printer.ext.* resolved at run time, the rule test generated from the types. Scope depends on choice 7.6 (3). About 700 lines.


Round 3: covers printer.toolheads.t<n>.* and printer.toolhead.*; the rule test of proposal 7.8 (also toolhead == toolheads.t0, old names' load errors, singleton ids and collection words disjoint). Scope: every field of every object (choice 7.7 (2), DECIDED (a) 2026-12-06). About 750 lines.


## Summary of Changes

Built on the simulator (no hardware dependency, no hwtest):

* `kiseki-config` (now depends on `kiseki-api`): `printer.<id>.<path>` resolved at load through the kinds' schema (`resolve_state`, `object_ids`, `macro_leaves`, `leaf_type`): longest object id, then a schema leaf; the type from the schema; structures and arrays refused; unknown objects, members and fields are load errors listing what exists; OM0's old names still name the new ones; `config.axes`/`kinematics` folded; `printer.toolheads.t0.*` beside `printer.toolhead.*`; `printer.ext.<name>.<key>` a string resolved at evaluation. `StateRef` is `Field { id, kind, path }` or `Ext`.
* `kiseki-gcode`: the fields it read before are read as before; every other field through `macros::ObjectSource` (`Interpreter::object_source`, `JobOptions::object_source`); without a source a run-time error; `ext` reads always fail (no extensions).
* `kiseki-printer`: `DaemonObjects` source: machine objects built by the publisher's builders from a live look (`model::live_object`), the daemon's own from the last published model; set on the console interpreter (start, reconnect, reload) and every job.
* Tests: the rule test of section 7.8 (`kiseki-printer/tests/macro_objects.rs`, Trident + Ender, every leaf against `objects.get`), resolver tests in `kiseki-config`, source tests in `kiseki-gcode`, every-path selection test in `kiseki-api` (OM1 delta review finding 2); the OM1 weak rule test removed.
* Docs: proposal "As built: OM1b", section 4.1 normalisation and field-count refusal, OM1 as-built note on the estop's bounded clients-lock wait (review finding 1), 7.8; user guide 09 "Printer state"; config.md; dev 12 row; AGENTS.md docs row.
