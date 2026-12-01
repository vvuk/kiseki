---
# ksk-h0vz
title: 'G0: timed step output by timer-triggered DMA playback instead of a per-step interrupt'
status: todo
type: feature
priority: normal
created_at: 2026-12-01T07:09:41Z
updated_at: 2026-12-01T07:09:41Z
---

Idea (user question 2026-11-30, recorded for later; not designed, not decided).

Today the G0's timed step output (`KISEKI_STEP_OUTPUT=timed`, experimental) plays one entry per step from a TIM2 compare interrupt at a 5 kHz motion tick. Each isolated step costs about 70 device ticks of interrupt time (hardware #173), which caps the SKR with four motors at 2 steps per tick = 10,000 steps/s per motor (DECIDED 2026-11-30): 125 mm/s at 80 steps/mm, below the Ender 3's 200 mm/s. The burst build has no such cap but emits each tick's steps back to back (tick moved to 10 kHz, ksk-afus).

Proposal to evaluate: on the G0, a timer-triggered DMA writes the STEP pins (GPIO BSRR words, or timer compare values) from a buffer the motion tick fills, so precise step timing costs no interrupt per step. `docs/step-timing-proposal.md` gives DMA playback as the H723 design and the event interrupt as the G0 design; this would bring the G0 to the same mechanism. The neopixel driver (ksk-qlgv) already runs timer + DMA on this chip (DMA1 channel 3, no interrupt).

Open questions for a design pass:
- Can the G0 prepare the playback buffer inside the tick? Evaluating four motors already costs about 110 + 33 per motor device ticks of an 800 (10 kHz) or 1600 (5 kHz) tick (#73 refit); what does filling per-step buffer entries add, per step?
- STEP pins sit on several GPIO ports on the SKR (and DIR must be set up before the first step): one DMA stream per port, or BSRR words on one port only; DIR setup/hold timing; minimum pulse width for the TMC2209 (two writes per step, or timer-generated pulse width).
- Time base and resolution: which timer triggers the DMA, at what rate (a fixed slot rate, as the replaced slot table had, versus variable intervals via ARR preload), and what timing error results compared with the interrupt build's measured figures.
- DMA channels and timers free on the G0B1 alongside the probe's I2C, the neopixel chain, fan PWM timers and the reserved timers (TIM2 device tick, TIM4 time driver, TIM16 entropy).
- Stops: a triggered stop or halt must end playback within a bounded number of steps and the device must know exactly how many steps were emitted (position bookkeeping, trigger-position reconstruction).
- Flash and RAM cost (buffers per port), EBB36 budget.

Related: ksk-3kkc (timed step output), ksk-3380, docs/step-timing-proposal.md, ksk-ga4u (total per-tick step budget), ksk-afus.
