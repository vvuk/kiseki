---
# ksk-8l3k
title: AGENTS.md fw check block still sets removed KISEKI_EDDY_PROBE_KHZ/PULLUPS
status: scrapped
type: bug
priority: normal
created_at: 2026-12-03T01:57:53Z
updated_at: 2026-12-03T01:59:03Z
---

Found by ksk-xnrj: the fw block lines 'KISEKI_EDDY_PROBE=EXP1.8,EXP1.6 KISEKI_EDDY_PROBE_KHZ=100 KISEKI_EDDY_PROBE_PULLUPS=internal cargo build --release' and 'KISEKI_EDDY_PROBE_KHZ=400 KISEKI_EDDY_PROBE_PULLUPS=external cargo build-rp' fail since ksk-i5di removed those options (build.rs refuses them). Drop the variables from both lines (or replace them by an i2c-bus speed/pull-up config check).

Scrapped: wrong claim. main's AGENTS.md fw block (since ksk-i5di) has no KISEKI_EDDY_PROBE_KHZ/PULLUPS lines; the failure was seen on a pre-rebase base.
