---
# ksk-ibis
title: Retire the state topic (decision 6 (a))
status: todo
type: task
priority: normal
created_at: 2026-12-07T18:55:59Z
updated_at: 2026-12-07T20:42:27Z
parent: ksk-htax
---

docs/api-object-model-proposal.md section 9 and decision 6 (a): the state topic is retired once no client in the repo uses it; state.get stays as a snapshot built from the model. After OM2 (ksk-zj0g) web/ and kiseki-cli no longer subscribe to it. Still using it: kiseki-printer's one-shot run mode (crates/kiseki-printer/src/oneshot.rs subscribes [job, state]) and the daemon's tests (crates/kiseki-printer/tests/server.rs, eddy.rs, daemon.rs, diagnostics.rs, objects.rs; LocalClient::wait_state). Move those to objects, then remove Topic::State (kiseki-api), its publishing in core.rs, the fixture's state notification and the web type; user guide 06 scripting example.

The web Resonance section was ported to the object model by ksk-ehyq.
