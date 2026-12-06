---
# ksk-wt1c
title: 'Exclude object slice 2: API, state document and kiseki-cli'
status: completed
type: task
priority: normal
created_at: 2026-12-06T19:44:28Z
updated_at: 2026-12-06T21:57:11Z
parent: ksk-nqp5
blocked_by:
    - ksk-zdij
---

Slice 2 of docs/exclude-object-proposal.md (section 7). job.objects (read) and job.exclude_object (immediate) in kiseki-api and the daemon; state document job fields current_object, excluded_objects, object_count (also in last_job); event lines; kiseki-cli objects / exclude NAME (unique case-insensitive prefix); user guide daemon and CLI pages.

- [x] API types and daemon methods
- [x] state and last_job fields, events
- [x] kiseki-cli objects / exclude
- [x] tests and user guide

## Summary of Changes

Slice 2 built on the simulator (proposal section 15). `kiseki-api`:
`job.objects` (read) and `job.exclude_object` (immediate), `ObjectState`,
`BedRange`, `JobObjectsResult`, `ExcludeObjectParams`; `JobStatus` gains
`current_object`, `excluded_objects`, `object_count` (state `job`, `job`
topic, `last_job.status`). `kiseki-printer`: both methods answered on the
intake thread through `JobHandle::objects()` / `exclude_object()` (the same
path as the G-code command), event lines for each new exclusion and each
refusal, bed limits from the config, journal restore clears the fields.
`kiseki-cli`: `objects`, `exclude NAME` (exact name or unique
case-insensitive prefix, resolved on the client). Web fixture and
`types.ts` updated (the plate view is ksk-td3j). Tests: `tests/exclude_object.rs`
(daemon, virtual time), cli tests, text and journal unit tests. Docs: proposal
section 15, user guide pages 7 and 9, status, development.md slow list, daemon
proposal method table. hwtest: ksk-0wf1 (hwtest 282). Not built: the
"takes effect" event line (the job output has it).
