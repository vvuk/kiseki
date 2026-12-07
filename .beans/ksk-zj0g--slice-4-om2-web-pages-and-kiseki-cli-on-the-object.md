---
# ksk-zj0g
title: 'Slice 4 OM2: web pages and kiseki-cli on the object model'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:12Z
updated_at: 2026-12-07T18:56:29Z
parent: ksk-htax
blocked_by:
    - ksk-sg3o
---

docs/api-object-model-proposal.md section 9 step OM2. Delta store in web/src/lib/api, control and calibration pages on objects, per-kind TS types checked against the fixture; kiseki-cli status and tui on objects. The state topic stays served. About 800 lines.


## Summary of Changes

- kiseki-api: `objects::Mirror` (a client's copy: snapshot plus deltas, the daemon's order from `objects.list`, `model()` for `Model::state_doc`), `Kind::of_id`, `Object::from_value`; fixture tests (mirror rebuilds the model in order through a reload delta; every id names its kind).
- kiseki-cli: `status`, `temps` (and `--verbose`), the eddy words and the console's connect line read `objects.get` and print the state document view (output unchanged, tested against `state.get`); `offset` reads `gcode_offset`; `print`'s hold summary reads `job`/`last_job`; console/TUI follow `objects.subscribe *` instead of the `state` topic (TUI log stamps from the last live event plus client time); new `model list | get [SELECT] | watch [--count N] [SELECT]` (refused in the console). `model` added to kiseki-config's macro client words.
- web: `ObjectStore` (`web/src/lib/api/objects.ts`): merged wants, `collection.*` expanded from `objects.list`, one subscription per connection, deltas, added/removed, new generation and reconnect subscribe again; control page, job plate and eddy calibration read objects; the eddy page no longer re-reads after each request; reading age counted on the page. Store and page tests (`objects.test.ts`, `objects-testkit.ts`).
- Docs: proposal section 9 "As built: OM2", web/README.md, user guide 06 (`model` commands, scripting), dev 09, binaries-proposal (TUI), status row.
- Not done here: retiring the `state` topic (ksk-ibis: one-shot `run` and the daemon's tests still use it), console replay (ksk-i1pg), oracle removal (ksk-25ga, after landing). No hardware claims (no hwtest bean).
