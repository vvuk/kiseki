---
# ksk-zu1d
title: 'Flaky test: ownership a_running_oneshot_owns_its_printer_until_it_ends ("the owner exited")'
status: todo
type: bug
created_at: 2026-12-04T02:20:24Z
updated_at: 2026-12-04T02:20:24Z
parent: ksk-jlr9
---

`crates/kiseki-printer/tests/ownership.rs` `a_running_oneshot_owns_its_printer_until_it_ends` (added by slice 6, ksk-s4w3) fails with "the owner exited" in about half of the full `cargo test-gate` runs on `main` (3 of 6) and passes alone; seen at the landing gate of ksk-5mvm, 2026-12-03 (`diag-gate-report.md`). Find whether the test or the one-shot is at fault (the owner one-shot ending early under load would be a product bug) and fix it; no retry loop as the fix.
