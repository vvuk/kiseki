---
# ksk-59xb
title: "hwtest 163: Bench image: tick cost with motors streaming, enables held off (bench-stream)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 163 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 163" or "#163" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-t9n3

- [ ] **Closes:** the bench measurement build (bean in `.beans/`, "Bench
  stream image"); feeds #73 and #150 (cost with motors streaming, without
  configuring or energising a driver).
- **Safety precondition (read first).** The motor supply may be on and
  motors wired: in this image the driver ENABLE pins are held at their
  inactive level (TMC2209 ENN high = power stage off, outputs floating)
  from boot on and nothing writes them, so STEP/DIR activity produces
  no torque (TMC2209 Rev. 1.09 p. 9: outputs floating with ENN high;
  that the driver's microstep counter only advances meanwhile is an
  assumption, not a datasheet statement). Heater and fan pins are never
  written and no heater can be configured (`fw/README.md` "Bench
  image"). This rests on the board file's `enable ... active-low=#true`
  being right and EN not strapped to GND. The host command checks twice
  before streaming: `bench: true` in system info, and for every motor no
  driver bus (`kiseki/driver/info` = `NoBus`) and not enabled or moving
  (`kiseki/motor/position`). On any exit (end, error, Ctrl-C) it halts
  the device and disables every motor. The first time: before any
  stream, check with `identify` that the firmware version ends in
  `-bench` and system info shows `bench: true`, that the LED shows the
  bench pattern (one long, one short flash), and, with the 24 V motor
  supply on, turn a motor shaft by hand: it must turn freely (no holding
  torque). Do this hand-turn test before the first profile. During the first profile keep a hand near the motor supply
  switch and watch for a shaft turning or humming; stop at once if one
  does. Unattended runs only after that first run behaved.
- **Equipment:** SKR Mini E3 V3.0 (USB) with the debug probe (for the log
  cross-check only), motor supply on or off; optionally EBB36 for (d).
- **Build:** for the ksk-t9n3 runs, the saved ELFs and rebuild
  commands of "163, ksk-t9n3" below (each needs its own `kiseki-cli`).
  First bench build (kept for reference), level 2 and `s`:
  ```sh
  CARGO_TARGET_DIR=target-bench cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  (cd fw && KISEKI_OPT_LEVEL=s CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_TARGET_DIR=target-bench-s cargo build --release --features bench-stream)   # no tool equivalent: the tool strips CARGO_PROFILE_*
  # ELFs: fw/target-bench/thumbv6m-none-eabi/release/kiseki-fw-stm32, fw/target-bench-s/...
  # EBB36: CARGO_TARGET_DIR=target-bench-ebb36 cargo build-fw btt-ebb36-v1.2 --board --features bench-stream
  ```
- **Do (per build):**
  ```sh
  $DEVICE --serial $DEV identify          # firmware ...-bench, SystemInfo bench: true
  $DEVICE --serial $DEV bench stream --profile a --seconds 30
  $DEVICE --serial $DEV bench stream --profile b --seconds 60
  $DEVICE --serial $DEV bench stream --profile c --seconds 30
  $DEVICE --serial $DEV bench stream --profile d --seconds 60
  ```
  (`--profile all` runs the four in a row; `b` and `d` first record
  `configs/printers/test-print.gcode` on a simulated `configs/printers/ender3-skr-mini-test-fixture.kdl`
  printer, a few seconds of CPU.) No second process on the same tty
  (two readers of one CDC-ACM port steal each other's bytes); the bench
  command itself polls `kiseki/system/timing` during the run, which is
  host traffic. EBB36: the EBB36 bench build, `--profile d --motor 0`.
- **Expected:** each profile prints a table over the streaming window
  only (sampled from shortly after the streams start to shortly before
  the stop ramp): tick, fast path and each chore as max (largest of any
  sample) and typical (running mean, min / median / max over the
  samples); the thermal chore includes ADC sampling, reports and PWM
  bookkeeping but not the per-heater checks (no heater can be configured
  in this image); entry lateness with its site, lock holds per site,
  overrunning ticks, guard tripped, queue low-water and longest Credit
  gap per motor, fault, `final positions bit-exact`. Shape: (a) close to
  the idle figures of #158 (tick typical about 70, max a few hundred
  with host traffic); (b) and (d) a little above (a); (c) the worst: the
  tick max is data (#73's pass rule: typical <= 350, no fault, no lost
  tick, guard not tripped; the guard trips at 350 for 8 ticks in a row),
  no `TickOverrun`, no fault. `s`
  slower than 2. No fault in any profile; if `c` trips the guard (the
  device locks out until reset, LED triple flash), record the figures
  and reset. The 10 s defmt log lines should agree with the tables (they
  read the same maxima in their own window).
- **Record:** both builds' tables, in this entry.

### 163, ksk-t9n3 (motion tick cost with motors moving)

**Stop 1 measured** (2026-11-29, SKR Mini, level 2, ELF of `18f917c2`,
device ticks, period 400):

| profile | tick max | tick typical (min/med/max) | fast max | fast typical | segment-start ticks max / typical | other moving ticks max / typical | overruns | result |
|---|---|---|---|---|---|---|---|---|
| a (one motor, 31 segments) | 366 | 141/145/155 | 238 | 93/97/102 | 236 / 21-154-203 | 238 / 93-97-102 | 0 | ok, bit-exact |
| d (extruder, 435 segments) | 474 | 139/141/149 | 425 | 91/94/99 | 240 / 117-122-141 | 425 / 91-94-99 | 3 | ok, bit-exact |
| b (four motors) run 1 | - | - | - | - | - | - | - | device latched `Motor(2) SequenceGap` (expected 94, got 95) while queuing |
| b run 2 (after clear) | - | - | - | - | - | - | 337 while moving | host timeout on `kiseki/system/timing`; no fault latched |

Before stop 1: a: tick typical 138, fast 106, max 1557; d: 134 / 102 /
1421; overruns 31 and 987. Lock holds max: usb-handle 855 (a), 3255 (d);
link-work 356; supervisor 248. The entry lateness of that image
(132,772 / 1,284,789 / 3,352,285) was cumulative (the baseline never
recovered after a lost tick); fixed after stop 1 (below).

**Next run: plan (pending hardware run).** SKR Mini E3 V3.0 over USB,
level 2, period 400 device ticks. Seven saved ELFs under `fw/`, each
`<dir>/thumbv6m-none-eabi/release/kiseki-fw-stm32`; do not rebuild them
(the saved ones are what was built from these commits):

| # | dir | commit | features | `kiseki-cli` of |
|---|---|---|---|---|
| 1 | `target-bench` | `18f917c2` (stop 1) | `bench-stream` | `18f917c2` |
| 2 | `target-bench2` | `fe319bc0` | `bench-stream` | `fe319bc0` |
| 3 | `target-bench-lean` | `fe319bc0` | `bench-lean` | `fe319bc0` |
| 4 | `target-bench-ram` | `fe319bc0` | `tick-in-ram` | `fe319bc0` |
| 5 | `target-bench3` | `b3bd30b7` | `bench-stream` | `b3bd30b7` (or the `movecost` tip: later commits change only tests, scripts and docs) |
| 6 | `target-bench3-lean` | `b3bd30b7` | `bench-lean` | as 5 |
| 7 | `target-bench3-ram` | `b3bd30b7` | `tick-in-ram` | as 5 |

The timing pages changed at `fe319bc0` and again at `b3bd30b7`, so a
mismatched cli fails to decode them. Build each cli in a scratch
workspace, e.g. `jj workspace add --name cli-fe31 -r fe319bc0
../kiseki-cli-fe31 && (cd ../kiseki-cli-fe31 && cargo build --release -p
kiseki-cli)`, then `jj workspace forget cli-fe31` and remove the
directory. Rebuilding an ELF (only if one is lost), from `fw/` at its
commit: `CARGO_TARGET_DIR=<dir> cargo build-fw btt-skr-mini-e3-v3.0 --board --features
<features>`.

What each comparison isolates:

| compare | isolates |
|---|---|
| 1 -> 2 | segment work before the device lock (lock holds, `segment requests` line), the entry-lateness fix (longest single delay, `lost` counted apart), new counters |
| 2 -> 3, 5 -> 6 | the cost of the per-tick instrumentation itself (lean reads only the whole-tick cost; other rows 0) |
| 2 -> 4, 5 -> 7 | flash wait states: the tick code run from SRAM |
| 2 -> 5 | per-tick round 2: busy fast path gate, one-pass motor loop, step hand-over out of line, the segment-start position check; and the new diagnostics |
| 6 vs 7 | the leanest flash build against SRAM with instrumentation: does four-motor (c) fit the 400 period at all |

Order per ELF: `identify` (version `...-bench`, `bench: true`), then
profiles a (30 s), d (60 s), b (60 s), then c (30 s), each a separate
command so a fault in one leaves the others measured:
```sh
$DEVICE --serial $DEV identify
$DEVICE --serial $DEV bench stream --profile a --seconds 30
$DEVICE --serial $DEV bench stream --profile d --seconds 60
$DEVICE --serial $DEV bench stream --profile b --seconds 60
$DEVICE --serial $DEV bench stream --profile c --seconds 30
```
c last: it may trip the guard (`TickOverrun`, lock-out until reset, LED
triple flash); record and reset. If time runs short, the priority is 5,
7, 6, then 2, 4, 3; 1 is measured already (re-run only profile a, as a
check that the setup matches the earlier day).

Record per ELF and profile: tick max / typical (min/med/max), fast path
max / typical, segment-start ticks vs other moving ticks (max /
typical, count), lock holds per site, `segment requests: lock hold max,
work before the lock max` (estimate, pending hardware run: hold a few
hundred device ticks, was 855 / 3255; work 1000-4000), entry lateness
(longest single delay) and site, `motion ticks lost`, `received frames
dropped`, overruns, guard tripped, fault, `final positions bit-exact`.
ELFs 5-7 also: `frames that failed to parse`, `partial frames lost on a
session reset`, `replies and reports not queued (tx dropped)`. Profile
b: whether the `SequenceGap` recurs; with the cli of 5 a wire error
reply to an enqueue now ends the stream with "segment refused with a
wire error" (that would be candidate (c) of the review); a gap with
`received frames dropped` up is a USB framing error (a), with `frames
that failed to parse` up a frame that failed the header split (b).

Expectation (static counts, not measured): one moving motor's fast-path
typical about 97 -> 80 device ticks from flash (5 vs 2), lower again from
SRAM (7); four motors from flash near or over the 400 period, SRAM may
fit. Results: (pending hardware run).
