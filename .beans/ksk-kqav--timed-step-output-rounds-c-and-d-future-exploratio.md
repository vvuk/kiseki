---
# ksk-kqav
title: 'Timed step output: rounds C and D (future exploration)'
status: todo
type: feature
created_at: 2026-12-03T06:59:23Z
updated_at: 2026-12-03T06:59:23Z
---

Split from ksk-3kkc (user decision 2026-12-02). Future exploration: precisely timed steps were found not to fix the immediate problem (lost motion ticks at 10 kHz, fixed by ksk-dphk in burst output), so this is not on the current path. Rounds A and B are built (ksk-3kkc).

## Left from ksk-3kkc
- [ ] Round C: driven motors burst vs timed, timed default on the G0, 10 kHz
- [ ] Round D: H723 DMA playback with the dead-man gate; EBB36
- [ ] Recorded minors left: relocated late steps do not update the track (next frame's first step may be 1 slot after a relocated one); tail rounds may run into the next frame; regrid uses each motor's latest window phase (a stream restarted mid-frame may let a merged step cross its old window); derivation of the empirical error bound (+5 %, S 2^-12) in docs
- [ ] Open from round B: EBB36 timed image above its 85 % flash budget (decisions.md OPEN); after a motion stall that clears, timed steps stay off until reset (PROPOSED)
- [ ] Fix round B leftovers: placement cost (item 5: one motor-sample about 330 QEMU instructions, place 224 of them; not reduced this round beyond removing the kick entry per tick), measure `G0_COST` on hardware and re-derive the limit (#170)
- [ ] hardware #171: cost model, limits, analyser
- [ ] optimisation: the handler runs ~300 instructions per event (Rust codegen, spills); a hand-shaped hot loop (target ~120) would raise the four-motor limit from 1 to about 3 steps/tick (bean ksk-3380)
- [ ] handler cost target <= 200 cycles/step not met (QEMU: 491-676 cycles + ~45): hand-shaped hot path (ksk-3380)
- [ ] 64-tick stream-start trace (`--trace`) not built
- [ ] hand-shaped handler (ksk-3380) and 5 kHz tick (user decision 2026-11-30)
- [ ] review D finding 4: our PRIMASK sections (outbox copy, TxRoom, LINK_WORK) shorter, then calibrate `lead`
- [ ] driven motors burst vs timed; timed default switch
- [ ] EBB36 (flash budget), H723 DMA playback
- [ ] hardware #173
- [ ] OPEN: on one constant-rate motor about 10 % of intervals deviate by more than 1 us (up to +-4.5 us), timed and burst; attributed (not proven) to interrupt-masked sections
- [ ] `lead` calibration, driven motors, default switch, EBB36, H723
