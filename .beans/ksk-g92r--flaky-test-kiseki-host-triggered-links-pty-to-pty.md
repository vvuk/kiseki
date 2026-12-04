---
# ksk-g92r
title: 'Flaky test: kiseki-host triggered_links pty_to_pty_clean_trigger fails now and then in a full run'
status: todo
type: bug
created_at: 2026-12-04T21:19:32Z
updated_at: 2026-12-04T21:19:32Z
---

Failed once in a reviewer's cargo test-quick (2026-12-04, right after a /tmp disk-quota error) and once in a fixer's cargo test-quick the same day; passed when rerun alone both times, and passed in three landing-gate runs. A pty timing test; neither branch touched kiseki-host. Find the real-time dependence and make it deterministic (iteration-capped wait, or virtual time).
