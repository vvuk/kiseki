---
# ksk-v9hw
title: 'One-shot --stats: total frames and bus load on a simulated CAN bus'
status: scrapped
type: feature
priority: normal
created_at: 2026-12-04T00:46:29Z
updated_at: 2026-12-04T01:41:07Z
parent: ksk-jlr9
---

Gap 4 of docs/binaries-proposal.md section 24 (slice 6, ksk-s4w3). The standalone gcode on a CAN simulation printed every frame on the simulated bus (both directions) and the classic CAN load at 1 Mbit/s; kiseki-printer exec --file --stats and kiseki-cli batch --stats print only the segment frames per device. Developer-only; smallest form a sim-only line in the one-shot statistics.

Waiting on it: no hwtest (developer measurement only).

## Reasons for Scrapping

Merged into ksk-5mvm ("Printer diagnostics in the state document", user decision 2026-12-03: the five gaps are built as one slice).
