---
# ksk-13jx
title: 'extra-stats firmware feature: diagnostic statistics endpoints compiled in only on request'
status: todo
type: feature
created_at: 2026-12-02T04:01:18Z
updated_at: 2026-12-02T04:01:18Z
---

User request 2026-12-01: move diagnostic statistics such as kiseki/eddy-probe/stats (poll duration min/typical/max, longest poll interval; today compiled into every image with the eddy probe) behind an 'extra-stats' firmware build feature, so images that need the flash space can leave them out. Survey the other statistics-only endpoints and counters (motion tick statistics, link counters, LED update stats) and decide which belong to the feature and which are needed for normal operation or telemetry. The option goes through cargo build-fw (printer config firmware node and/or --set), enters the build hash, and the host must degrade cleanly when a stats endpoint is absent (unknown key). Report the bytes saved per image, EBB36 first.
