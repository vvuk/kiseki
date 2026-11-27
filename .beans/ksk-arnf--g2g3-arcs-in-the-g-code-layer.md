---
# ksk-arnf
title: G2/G3 arcs in the G-code layer
status: todo
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-27T18:19:40Z
parent: ksk-ppoi
---

Not built (ksk-59s5). Linearise arcs (I/J and R forms, XY plane first) into chords bounded by a chord-height tolerance, queue them as moves. Slicers with arc fitting (and Klipper-oriented profiles) emit them.
