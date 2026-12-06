---
# ksk-td3j
title: 'Exclude object slice 3: web plate view on the control page'
status: completed
type: task
priority: normal
created_at: 2026-12-06T19:44:28Z
updated_at: 2026-12-06T22:29:44Z
parent: ksk-nqp5
blocked_by:
    - ksk-wt1c
    - ksk-6b6k
---

Slice 3 of docs/exclude-object-proposal.md (section 7). Objects plate view on #/control (SVG in bed coordinates from job.objects, outlines or centre dots, current highlighted, excluded hatched, select + confirm, one job.exclude_object per confirmed click), list fallback, hidden without objects; API fixture and web tests.

- [x] plate view and list
- [x] fixture and tests

## Summary of Changes

Objects panel on `#/control` (web only): `web/src/lib/control/Objects.svelte`, `plate.ts`, object state and fetch logic in `view.svelte.ts`, placed in `routes/Control.svelte`. SVG plate in bed coordinates (Y flipped), outline polygons, centre dots, list-only for bare objects, current highlighted, excluded hatched and unselectable, optional zoom to the objects, list fallback, select then confirm, one `job.exclude_object {name, job}` with the job id from the drawn list, refusals shown and list re-read, "skipping now" notice. `job.objects` is fetched when the (job id, object_count) pair changes, never on a timer. Tests: `plate.test.ts`, `Objects.test.ts` (mutation-checked). Docs: proposal section 16, user guides 06 and 09, status, AGENTS.md. Verified by component tests only, not in a browser; hwtest 282 got a web step (step 5).
