---
# ksk-25ga
title: remove the state document oracle (doc_direct) after OM2
status: todo
type: task
created_at: 2026-12-07T17:50:26Z
updated_at: 2026-12-07T17:50:26Z
parent: ksk-htax
---

OM1 (ksk-sg3o) keeps the old state document assembly as a test-only oracle: Shared::doc_direct in crates/kiseki-printer/src/core.rs (feature test-hooks) compares the document built as a view of the object model with the directly assembled one on every refresh; DaemonHandle::doc_oracle reports mismatches (tests/objects.rs asserts none). docs/api-object-model-proposal.md section 10 keeps it for one slice. Remove it (and the doc_oracle hook) once OM2 has landed.
