---
# ksk-i1pg
title: console topic replays its last 200 entries to a new subscriber
status: todo
type: task
created_at: 2026-12-07T17:50:21Z
updated_at: 2026-12-07T17:50:21Z
parent: ksk-htax
---

docs/api-object-model-proposal.md section 4.5: the console topic replays its last 200 entries to a new subscriber, as event replays 500. Listed under OM1 in section 9 but left out of slice OM1 (ksk-sg3o) to keep that slice to the model: existing tests that subscribe to console after running lines would see replayed entries and need checking. Keep the entries in Published (core.rs) next to the events; replay on Subscribe(Console).
