---
# ksk-ibis
title: Retire the state topic (decision 6 (a))
status: completed
type: task
priority: normal
created_at: 2026-12-07T18:55:59Z
updated_at: 2026-12-07T20:42:27Z
parent: ksk-htax
---

docs/api-object-model-proposal.md section 9 and decision 6 (a): the state topic is retired once no client in the repo uses it; state.get stays as a snapshot built from the model. After OM2 (ksk-zj0g) web/ and kiseki-cli no longer subscribe to it. Still using it: kiseki-printer's one-shot run mode (crates/kiseki-printer/src/oneshot.rs subscribes [job, state]) and the daemon's tests (crates/kiseki-printer/tests/server.rs, eddy.rs, daemon.rs, diagnostics.rs, objects.rs; LocalClient::wait_state). Move those to objects, then remove Topic::State (kiseki-api), its publishing in core.rs, the fixture's state notification and the web type; user guide 06 scripting example.

The web Resonance section was ported to the object model by ksk-ehyq.

## Summary of Changes

- kiseki-printer run (oneshot.rs) follows objects.subscribe "*" through a kiseki_api Mirror; heaters and the end-of-job fallback come from Model::state_doc; output unchanged.
- Topic::State and Notification::State removed from kiseki-api; subscribing to `state` is refused bad-request like an unknown topic; state.get unchanged (the publisher still keeps the document and derives events from it; the state-topic send, its rate rule and same_but_time are gone).
- server.rs outbox: the 'newest state replaces the queued one' tag removed (forced by the variant's removal); its test now covers responses and the bound.
- Daemon tests moved: daemon.rs (fault seen as a daemon.summary delta; two clients compared through a Mirror; the state topic refused), eddy.rs (sweep progress from calibration.eddy deltas), server.rs (state refused, objects.subscribe answer), diagnostics.rs (state.get fresh diagnostics only).
- Web: fixture regenerated (no state notification, topics list), Topic/Notification types, schema-check, client and page tests.
- Docs: proposal section 9 'As built: the state topic retired', table row, status line; user guide 06; dev 09; web/README; AGENTS.md row; 12-status.
- Also in this branch: delta review findings 1-3 of OM1b (Shared::daemon_obj shared by the publisher and macro reads; macro_objects.rs checks the job clocks by value and queue_running against the method names; lock-order note names the two older nestings), dev 09 object-model sentence, config error messages name kiseki-cli model list / model get.
