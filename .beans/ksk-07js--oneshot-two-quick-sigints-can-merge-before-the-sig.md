---
# ksk-07js
title: 'oneshot: two quick SIGINTs can merge before the signal thread reads the first'
status: todo
type: bug
created_at: 2026-12-07T01:28:22Z
updated_at: 2026-12-07T01:28:22Z
---

Found in the review of ksk-b3cn (finding 3, ~/proj/kiseki-docs/reviews/ksk-b3cn-review.md).

signal-hook's iterator keeps one pending flag per signal, so a second SIGINT that arrives before the one-shot's signal thread (crates/kiseki-printer/src/main.rs, oneshot_signal and its Signals loop) has read the first is merged into it. A user pressing Ctrl-C twice fast may then get only the clean cancel and need a third press for the emergency stop (and the press after that exits at once).

Rare: two human presses are about 100 ms or more apart, so the signal thread has to be starved that long (possible on a loaded SBC printer host), and the effect stays inside the 1 s safety reaction allowance (AGENTS.md).

No end-to-end test sends two SIGINTs any more: the two-stop case in tests/oneshot_bin.rs sends SIGINT + SIGTERM to a process frozen by SIGSTOP (two pending SIGINTs merge in the kernel too); signals_count_stops only tests the counter. Its test name a_first_sigint_cancels_with_130_a_second_halts_with_131 now describes a SIGTERM as the second; rename or comment.

Fix direction (from the review): count stops in the signal handler itself (signal_hook::low_level::register with an AtomicU32 fetch_add, async-signal-safe) and let the thread only act on the count, so only the kernel's pending merge (process frozen or blocked) can drop one; or record the limit in docs/binaries-proposal.md as built and the user guide.

- [ ] count stops in the handler, or document the limit
- [ ] an end-to-end test with two SIGINTs if the handler counts them
