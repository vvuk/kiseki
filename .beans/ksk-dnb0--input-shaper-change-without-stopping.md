---
# ksk-dnb0
title: Input shaper change without stopping
status: todo
type: task
created_at: 2026-12-04T05:35:15Z
updated_at: 2026-12-04T05:35:15Z
parent: ksk-ppoi
---

Follow-up of ksk-9ubx (which built the no-stop change for pressure advance only). A shaper change still waits for queued motion. Splitting X/Y into epochs like the advance (each with its own impulse set) keeps positions continuous, but the shaped axis velocity is then no longer a weighted mean: at a time t the old set's late impulses and the new set's early ones can both be active, total weight up to the sum of two tails (e.g. ZV -> ZVD: 1.25), so proof 1 of the shaping limits (docs/host-architecture.md) fails and the step-rate and acceleration bounds need a new argument or a transition plan (slowing near the boundary). A change of the common delay D inside a run is a further problem (time shift of X/Y/Z).
