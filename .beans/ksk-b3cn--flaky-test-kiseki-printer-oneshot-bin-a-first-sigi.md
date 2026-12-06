---
# ksk-b3cn
title: 'Flaky test: kiseki-printer oneshot_bin a_first_sigint_cancels_with_130_a_second_halts_with_131 under load'
status: todo
type: bug
created_at: 2026-12-06T22:15:07Z
updated_at: 2026-12-06T22:15:07Z
---

Failed in cargo test-quick on the tune-distance fix round (machine load average about 90) at crates/kiseki-printer/tests/oneshot_bin.rs:390 (exit code of the two-SIGINT run is not 131), failed once more alone, then passed alone. Likely the second SIGINT arriving after the cancel has already ended the run under heavy load. Unrelated to the branch (small-print.gcode uses neither FORCE_MOVE nor STALLGUARD_TUNE).
