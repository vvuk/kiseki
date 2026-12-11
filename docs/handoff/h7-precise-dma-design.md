# Handoff: precise-dma design pass (K-643)

Design: `docs/h7-dma-step-output-proposal.md` (accepted 2026-12-11, not built).
Lific: K-643 (feature), K-644 (slice 0, the rename), K-645 (slice 1);
K-367 round D points to K-643. No hwtest issues filed (the list is in the
doc, section 14).

User decision recorded in the doc (2026-12-11): `step-output` values
`burst`, `precise-interrupt`, `precise-dma`; `timed` removed, no alias.

## Decisions (user, 2026-12-11: all eight recommendations accepted)

1. Pacer and gate timers: (a) TIM5 paces, TIM8 gates, on both H7 parts,
   TIM8 not a `pwm=` timer in precise-dma images; (b) per chip (TIM23 on
   the H723). Recommend (a).
2. Gate trip with steps in flight: (a) lock-out with the exact unplayed
   count, idle trip re-arms silently; (b) relocate late and continue.
   Recommend (a).
3. Gate time G: (a) 4 motion ticks (200 us); (b) 2; (c) 8. Recommend (a).
4. Slot length: (a) 1 us; (b) 0.5 us. Recommend (a).
5. Motion tick: (a) 20 kHz as the H7 burst build; (b) 10 kHz. Recommend (a).
6. Socket line during playback: (a) allow both, measure; (b) refuse line
   jobs while playback runs. Recommend (a).
7. Advertised limit: (a) 25 per tick if the fill cost model allows,
   re-derived on the bench; (b) burst's 17 until measured. Recommend (a).
8. Default: (a) H7 default once hwtests a-d pass; (b) stays opt-in.
   Recommend (a), decided after slice 4.

## Slices

0 rename (S, mechanical); 1 fw-support `step_ring` + simulator back end +
e2e on the Zero config (M); 2 H7 firmware `precise_dma.rs`, build surface,
bench page (M, safety-critical review); 3 Zero bench, drivers released;
4 driven comparison; 5 Octopus bench.

## Checks

Docs and Lific only; no code changed, no checks run.
