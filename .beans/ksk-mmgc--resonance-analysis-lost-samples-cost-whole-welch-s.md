---
# ksk-mmgc
title: 'Resonance analysis: lost samples cost whole Welch segments with a chirp'
status: todo
type: task
created_at: 2026-12-06T21:44:30Z
updated_at: 2026-12-06T21:44:30Z
parent: ksk-2xzs
---

Slice 2 (ksk-uxk2) skips every Welch segment touching a gap, as section 3.6 says. With a 2 Hz/s chirp a 2048-sample segment spans about 2.5 Hz of the sweep, and a gap removes about two segments, so many small gaps under the 1 % budget leave holes in the response or end in the 'too few gap-free stretches' refusal (e.g. one lost sample every 1500 samples). Options: fill short gaps (zero u and y over the gap, or interpolate), or shorter segments near gaps. Decide once slice 3/4 shows the real loss pattern (lost batches, FIFO overflow). Code: crates/kiseki-machine/src/resonance/spectrum.rs.

Review figures (ksk-uxk2 review, finding 5): random lost CAN batches of 8 samples on the 48 Hz plant leave 87 segments at 0.05 %, 66 at 0.2 % (157 of 160 bins used), 38 at 0.5 % (147 of 160 bins, mode still within 1 %); at 0.9 % every segment covering 5 to 8 Hz is gone and the run is refused (since fix round 1 with the lost-samples message `Refusal::LostBand`, before with "the sweep must start at the lowest frequency"). So the 1 % budget holds for a few long bursts, not for scattered losses (proposal section 12, item 8).

