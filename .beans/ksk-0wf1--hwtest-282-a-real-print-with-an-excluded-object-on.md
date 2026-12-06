---
# ksk-0wf1
title: 'hwtest 282: A real print with an excluded object on the Ender 3 (ksk-nqp5)'
status: todo
type: task
created_at: 2026-12-06T21:56:53Z
updated_at: 2026-12-06T21:56:53Z
parent: ksk-0juz
---

Implementation: ksk-nqp5 (slices ksk-zdij, ksk-wt1c; docs/exclude-object-proposal.md sections 14, 15).

**Closes:** that cancelling one labelled object of a running print, from the console, `kiseki-cli exclude` and `job.exclude_object`, leaves the rest of the plate printing correctly on the real printer: the skipped moves, the retraction balance and the rejoin travel (proposal O3).

**Equipment:** Ender 3 (SKR Mini E3 V3.0), filament loaded, kiseki-printer daemon, kiseki-cli.

**Setup:** slice a plate of three small objects (a few cm each, about 1 h or less) with OrcaSlicer 'Exclude objects' and the Klipper G-code flavour, once by layer and once by object; upload both. Hand on the power switch.

**Do:**
1. Print the by-layer file. `kiseki-cli objects` once the print has begun. At layer about 5 run `kiseki-cli exclude <prefix of the middle object>`. Watch.
2. Repeat on the by-object file, excluding an object not yet started, and then in another run the one printing now.
3. Exclude the last two of three objects in turn: the second must be refused.
4. Pause, `exclude`, resume.
5. In a browser, open `#/control` during the print: the Objects panel (ksk-td3j) draws the plate with the right orientation (Y up); exclude an object through it (select, confirm); it is hatched; the daemon's refusal for the last object is shown. Check a phone-sized window too.

**Expected:** the excluded object stops growing within about 3 s of queued motion and is skipped afterwards; the others finish like a print without the exclusion (no blob, no missing deretraction, no drag across the cancelled object, Z rises before travels); the filament is not pulled out of the extruder; refusals name the reason; the job ends done with `excluded objects: ...` in its output. Record the result and photos under bench-results.
