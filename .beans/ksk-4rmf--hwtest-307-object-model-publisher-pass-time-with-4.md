---
# ksk-4rmf
title: 'hwtest 307: object model publisher pass time with 4 subscribers during a print'
status: todo
type: task
created_at: 2026-12-07T17:50:21Z
updated_at: 2026-12-07T17:50:21Z
parent: ksk-esyi
---

Implementation: ksk-sg3o (OM1, docs/api-object-model-proposal.md section 10 Costs, As built OM1).

On the printer host (Pi class) running kiseki-printer on the Ender 3 (SKR Mini E3 V3.0): during a heated print of a test file, with four clients subscribed to objects (two to `*`, one to heaters and toolhead, one to the web control page's state topic), measure the publisher pass time (Shared::refresh: look, model build, document view, deltas to every subscriber) and compare it with the pass time without object subscribers. Record mean and max per pass, the bytes per second per subscriber, and that the emergency stop answer time is unchanged (kiseki-cli estop during the print).

Expected (unmeasured): tens of microseconds added per pass on a Pi 5; a heater-only change about 100 bytes per delta.

Needs a timing probe on refresh (a debug log of its duration or a telemetry counter): add it in the bench brief if none exists.

## Fix round (ksk-sg3o review, finding 11)

Two easy pass-cost wins were flagged in review:

* **The whole-model JSON serialisation on every pass** (`store_model`
  called `model.values()` even with no object subscriber) is now done
  lazily: `Built::values` is a `OnceLock`, built on the first
  `objects.get`/`objects.subscribe`/delta. A pass with no object
  subscriber or reader no longer pays for it. Re-check this number in the
  bench.
* **`model::heater` and `model::device` rebuild `convert::diagnostics`
  per heater and per device on every pass** (O(n²) in collection size).
  Still as flagged; cheap on today's printers, left to this hwtest to
  decide whether to change.
