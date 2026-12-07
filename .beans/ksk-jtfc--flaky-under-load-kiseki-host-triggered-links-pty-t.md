---
# ksk-jtfc
title: 'Flaky under load: kiseki-host triggered_links pty_to_pty_clean_trigger (overshoot 5)'
status: todo
type: bug
priority: low
created_at: 2026-12-07T00:23:23Z
updated_at: 2026-12-07T00:23:23Z
---

Failed once in the ksk-jl3z landing gate (cargo test-gate, 2026-12-06) with 'overshoot 5' at a load average of about 49 on 16 cores; passed when run alone at load 48. The branch under test touched no kiseki-host code. Real-time PTY test, load-sensitive like ksk-cuc7 and ksk-b3cn. Decide: widen the bound, move it to virtual time, or put it on the slow list.
