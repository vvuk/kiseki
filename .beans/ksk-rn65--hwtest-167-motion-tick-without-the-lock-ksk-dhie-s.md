---
# ksk-rn65
title: "hwtest 167: Motion tick without the lock (ksk-dhie step 3, firmware round 2)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 167 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 167" or "#167" mean this bean).

Implementation: ksk-dhie

- [ ] **Closes:** step 3 of `docs/firmware-contexts-proposal.md` on
  hardware (section 13 "Firmware"): SysTick runs M and H with no lock
  thread mode can hold; the receive rule (`LinkCtx::ready`) and the
  statistics snapshot on the chip; feeds the step-4 decision (H in its
  own interrupt).
- **Safety precondition:** as #163 (bench image: enables held inactive,
  heaters and fans never written). The normal image is for (4) only.
- **Equipment:** SKR Mini E3 V3.0 (USB, debug probe for the log).
- **Build** (branch `ctx3`):
  ```sh
  CARGO_TARGET_DIR=target-bench5 cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  cargo build-fw btt-skr-mini-e3-v3.0 --board           # normal SKR image
  cargo build --release -p kiseki-device     # matching kiseki-device
  ```
- **Do:** (1) bench image: `identify` (`-bench`), then `bench stream
  --profile a|b|c|d` as in #163, and the 10 s log. (2) Compare with the
  last #163 run (step 2, tick from SRAM): entry lateness max and its
  site, lost ticks, overruns, tick/fast/chore max and typical, per-site
  holds. (3) During (1), a `kiseki/system/timing` read every second
  (the bench command does this): no lost tick from the read itself.
  (4) Normal image: identify, a short stream (`kiseki-printer --config ...
  exec --file FILE`, the file starting with `M17`, on a
  config with the drivers unpowered or the motors free), close the port
  mid-stream and reopen: no stale reply, motion stopped; `#166` (1)
  repeated on this image.
- **Expected (estimates, not evidence):** entry lateness max well below
  the step-2 figures (no `usb-handle`/`link-work` lock holds in front of
  SysTick any more; what remains are the short masked sections listed in
  the proposal section 13, the TX copy about 10 device ticks, embassy's
  time queue the longest by address range); lost ticks 0 in every
  profile; overruns and guard as before or better (the tick no longer
  pays for the lock or for TX serialisation, but now pays the ring push
  and every-tick intake). Per-site "holds" now measure the link lock
  (thread-mode work per site) and may be as large as before without
  delaying the tick. A timing read waits up to four motion periods for
  the snapshot. Faults: none; bit-exact final positions as before.
- **Record:** the four profiles' tables and the log lines, in this entry.
- **Result 2026-11-29 (`d17517ff`, SKR, bench image, period 400 device
  ticks; raw tables kept outside the repo):** steps (1) to (3) done;
  (4) not yet.

  | profile | entry lateness max (site) | lost ticks | tick max / typical | fast max / typical | overrunning ticks |
  |---|---|---|---|---|---|
  | a (one motor) | 88 (unmarked) | 0 | 309 / 105 | 180 / 55 | 0 |
  | b (print mix, four motors) | 239 (usb-handle) | 0 (step 2: about 8 200) | 528 / 187 | 461 / 138 | 647 of 1.18 M |
  | c | fails with System/Late (ksk-afus) | | | | |
  | d (extruder) | 90 (usb-handle) | 0 | 381 / 100 | 293 / 51 | 0 |

  Profile b's entry lateness was about 1 500 on step 2. All bit-exact,
  0 enqueue replies lost, guard not tripped; b counted 6 topic messages
  not queued (`tx dropped`), d 1. Chore maxima (b): thermal 239, credits 171, others
  82 to 92. Lock holds (b): usb-handle 3 561, link-work 1 244. The
  lateness on this build counts the tick's own overrun too (review
  ctx3 major 1): with a tick max of 528 the next SysTick tail-chains up
  to 128 or more late, and two long ticks in a row explain 239, so the
  `usb-handle` label most likely does not point at a masked section.
  The fix round splits the figure (bench image: `late_max` from the end
  of the previous body, `late_own` apart, `stale`); **re-run (1) on
  the fix-round build** to get the thread-caused part on its own. That
  part is also the longest masked stretch in thread mode (SysTick has
  the highest priority, so only masking or another exception holds it
  off once the core is free).
- **Owed on the fix-round build:** (5) trigger-to-wire latency of a
  `Triggered` report (now ring, `link_work`, TX: one executor poll more
  than main), measured against main on the same setup; (6) a relayed
  group stop while the link is busy with telemetry: the stop takes
  effect within a motion tick of its arrival (`ready` no longer waits
  behind queued topics, second review of ctx3, major 1).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
