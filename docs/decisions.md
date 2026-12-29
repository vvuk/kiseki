# Decisions

The decisions that still constrain future work, with the reason where it
is not obvious. Read this before changing direction, safety behaviour or
anything a user chose.

**What belongs here.** A user decision on direction, safety policy or
architecture that a later change could break without noticing, a standing
rule not already in `AGENTS.md`, an `unsafe` use, or a real open question.
Syntax, defaults, limits, flags and implementation choices live in the
feature's doc and the code; history lives in the Lific issue. Superseded
decisions are deleted, not struck through.

**Marks.** "(user, date)" = decided by the user; unmarked entries are the
design as built. `AGENTS.md` holds the working rules (clean-room,
licence, checks, landing, `unsafe` policy, safety reaction time,
representative and machine configs, `PROTOCOL_VERSION`).

## Scope and process

- One further clean-room grant was given for one task only: Moonraker's
  own API documentation and code, and Klipper's `get_status()` object
  shapes, could be read to build `ks-moonraker` (user, 2026-12-13). It is
  **not** standing; Fluidd and Mainsail stayed off-limits.
- Clean-room exception 4 (`AGENTS.md`): Klipper's source may be read, by
  a separate fact-extraction agent only, for the serial interface facts
  needed to identify a Klipper board and reboot it into its bootloader;
  facts in its own words, no code; Kiseki agents use only
  `docs/klipper-interface.md` (user, 2026-12-19).
- Prunt core may be read, but not its `dimension_check/` directory, its
  board software, its separate simulator or its Kalico repositories: those
  are GPL. Of the MIT-licensed `cbruiz/printhor`, `input_shaping.rs`,
  `s_plot.rs`, `motion_config.rs`, `pressure_advance.rs` and
  `task_trinamic.rs` are off limits, because they say that they follow
  Klipper or Marlin.
- The RP2040's CAN controller is a standalone crate, `fw/rp-pio-can`,
  MIT OR Apache-2.0 so that it can be offered to Embassy, with no
  dependency on Kiseki. It lives here until it is published, and before
  that a separate agent compares it with can2040 and reports only which
  parts are too close. can2040 and its Rust port are GPL-3.0: nobody who
  builds or reviews the crate reads them (user, 2026-12-21).
- An RP2040 on CAN is flashed through Katapult, the board's own or one the
  user builds; Kiseki ships none. An image that starts but cannot talk
  then needs the BOOT button, which is accepted. The printer config says
  that Katapult is there (`bootloader "katapult" offset=0x4000`), it is
  never assumed. A board that crashes three times in a row waits in its
  bootloader (user, 2026-12-22; `docs/rp2040.md` "Behind Katapult").
- A third-party licence notice that carries its authors' names (as
  `web/src/lib/ui/LICENSE.md` does) is an accepted exception to "no
  personal names in files" (user, 2026-12-15).
- Nothing is released: renames and removals are done at once, with no
  compatibility aliases; the schema hash guards mismatches (user).
- Job queue, print history and webcams are not core. The daemon core has a
  flat G-code file store and one job at a time (user, 2026-11-30).
- A printer host that cannot build (the Trident's Raspberry Pi CM5): host
  programs are cross-built on the development machine, deployed with the
  firmware images and configs of the same tree, and run over ssh; nothing
  is built on the printer host (user, 2026-12-05).
- Build directories: one `target/` per jj workspace and no compiler cache
  shared between workspaces (sccache). Rejected on measurement twice: K-585
  (user, 2026-12-09; sccache 0.13, no hit across paths) and K-839
  (2026-12-15; sccache 0.21 with `SCCACHE_BASEDIRS`: 97 % hits, but a
  fresh workspace's test build is no faster, the dependencies being off
  its critical path, and a hit for a crate that uses a proc-macro is not
  the rlib that workspace would build). Numbers: `docs/development.md`
  "Test speed".
- Landing tests only what a change can affect (user, 2026-12-19): `land`
  runs the tests of the changed crates and their reverse dependencies,
  and the sweep tier's binaries only when one of their declared inputs
  changed; a crate's `Cargo.toml`, and any path outside `crates/` that is
  not documentation (what `docs-land` accepts), select every test. fmt,
  clippy and the no_std build stay full. The backstop is a scheduled
  nightly run of every check on `main` (`full all`). This supersedes the
  rule (AGENTS.md, `docs/development.md`) that `land` runs every test.
  How it works: `docs/development.md` "Test speed".

## Architecture

- A host daemon on a small Linux machine does G-code, kinematics and
  planning; microcontroller devices execute per-motor segments, pin
  schedules and sensors. Several devices per host.
- The host owns time and converts per device; every device needs a clock
  model, there is no fallback.
- Any device fault, lost link or unanswered request faults the whole
  machine (a lost segment is sent again first: "Protocol and links"):
  every reachable device is halted, homing is lost, motion is
  refused until an explicit `recover`. Anything decided before sending is a
  refusal that changes nothing (2026-11-26).
- Halt only stops; clearing a fault is a separate step, so a halt cannot
  mask a fault.
- Host processing takes zero virtual time, so "host too slow" cannot occur
  in a virtual run (known limitation of the simulator).
- Steppers have free names; `kinematics` maps roles to steppers (user,
  2026-11-26).
- Temperature and probe maths are on the host: devices report raw ADC sums
  and raw sensor data and apply raw limits and thresholds the host computed.

## Motion

- Per-motor polynomial segments (order <= 3, fixed point, microsteps over
  motion ticks). Position is continuous, never sent per segment; host and
  device share one integer evaluator and must stay bit-exact. Hence a
  device takes segments only in sequence; a lost one is sent again
  ("Protocol and links").
- Bounded per-motor device queues with credit; the host releases only
  motion planned to rest; an underrun is a fault that stops the device.
- Input shaping and pressure advance are a host transform stage between
  lookahead and segment generation, with no wire change (user, 2026-11-27).
  All channels share one delay; advance applies only to moves with X/Y/Z
  motion; homing, probing and the machine's own moves are not shaped (user,
  2026-11-30).
- When a link cannot carry the segments the planner slows down rather than
  underrun; the corner tolerance follows the merge tolerance (user,
  2026-11-27 and 2026-11-30).
- Kinematics is host-only: no kinematics type, trait object or wire field
  on a device; a new kinematics (delta, polar) is a host-only change. On
  the host one `Kinematics` enum behind the `KinematicsModel` trait (`dyn`
  allowed but avoided). Cartesian and CoreXY segment output stays
  bit-identical through the seam, pinned by golden tests (user,
  2026-12-09).
- After a probe descent's stop (triggered or not) or a travel guard stop,
  if the kinematics gives no toolhead position for the stopped motors, the
  machine faults; it never stays Ready with the axes shown homed (user,
  2026-12-09).
- Unknown G-code: only a built-in list of commands that can never affect
  motion, temperature or safety is skipped; anything else unknown stops the
  job. A skipped M109 would print cold (user, 2026-11-27).
- `SET_VELOCITY_LIMIT` applies to G-code moves only; homing, probing and
  the machine's own moves use the config's limits; overrides reset at job
  start and end (user, 2026-12-02/03).
- The live G-code offset is separate from G92 and added before bed-mesh
  compensation; only a per-command change limit, no total bound; kept
  across recover, reconnect and reload (user, 2026-12-03).
- A `G28` that fails after anything moved unhomes every axis and clears
  their G-code state, like a failed `STALLGUARD_TUNE`; one refused before
  anything moved changes nothing (user, 2026-12-06). A homing by tap that
  fails without a fault leaves the axes homed as before the command (user,
  2026-12-29).
- Force-move accepts any relative X/Y/Z distance, homed or not, with no
  limit or direction check; every moved axis becomes unhomed (user,
  2026-12-02). One motor of several on an axis, moved alone, goes at most
  5 mm.
- No protection against a Z motor that runs backwards: it is noticed at
  setup, for which `STEPPER_BUZZ` exists (user, 2026-12-25).
- Resonance measurement: a ringing tower and an accelerometer sweep. The
  sweep may exceed the kinematics `max-accel` only up to `resonance-test
  max-accel` (default: the kinematics value). It starts from the daemon
  method, the CLI or the web page, never from G-code. Measuring
  only suggests a shaper; applying it saves it in the saved data (user,
  2026-12-22); the daemon does not write the config. Accelerometer code is in an image only when
  the config declares an accelerometer on that device (user, 2026-12-06).
- Shapers changed by a job last only for that job: restored when it ends,
  on every path (done, cancel, abort, fault). A shaper set outside a job is
  untouched (user, 2026-12-06).
- A job cancel (`stop_motion`) does not cut committed motion: moves stay
  committed whole, so the move under way finishes, and one more if the
  cancel lands within the 250 ms commit horizon of its end; on long slow
  moves that is tens of seconds. The emergency stop halts at once (user,
  2026-12-15, K-825 won't do).
- Motor groups (`docs/host-architecture.md` "Motor groups"): a
  kinematics role with two or more steppers is a motor group; an attribute
  on the role opts it out. Grouped members differing in microsteps per mm,
  or on more than one device, are a config error. A joined group is one
  segment stream (segment format unchanged). The host joins and splits
  explicitly, only with every motor of the device idle; devices boot split
  and never change grouping on their own. A join aligns the sub-microstep
  phase without a step; inverted members are allowed. The device returns
  the step limit of its current grouping at each join or split and the
  planner uses it; `Capabilities` gains no field. Only `precise-ring`
  carries groups at first; elsewhere a group runs ungrouped with no
  refusal (extended 2026-12-20: groups in every step output, "Firmware
  and step output"). Images without `motor-groups` keep today's merger and limits
  until a measurement justifies unifying them. A `motor-offset` plugin
  stage on a grouped role is refused at configure (user, 2026-12-14).
  Images without a group compile the group code out and only answer the
  motor-group `get` (no groups) and refuse `set`; they are not
  byte-identical to the images before motor groups (new endpoints and
  schema hash), and slice 4 compares them byte for byte against slice 2's
  (user, 2026-12-15). That comparison is "identical up to defmt ids":
  code, data and allocated sections identical to the base, the only
  accepted differences defmt string ids permuted among strings of the
  same text and the image id; `scripts/compare-images.sh
  --allow-defmt-ids` is the check (user, 2026-12-15). The group limits
  count a joined group's extra DIR events and the G0's track reset as
  estimates; the H7's extra DIR event stays at 2 device ticks (the
  Trident shape's joined limit 13) until the H723 measurement, whose
  pass criterion is at most 4 ticks per extra DIR event with a Z
  reversal in every tick, before any print at the joined limit; above 4
  the joined limit falls to 5 and the user decides (user, 2026-12-15).

## Firmware and step output

- Embassy. One crate for every STM32 family (`kiseki-fw-stm32`, chip code
  in `src/chip/`); the RP2040 has its own crate; fw-core and fw-support are
  shared (user, 2026-12-01). Boards differ only by board-file data.
- Three execution contexts: motion (top interrupt, no locks), housekeeping,
  link (thread mode), joined by single-writer atomics and SPSC rings. One
  code path for all chips, the same shape for a second core (user,
  2026-11-28).
- Motion tick: G0 burst 10 kHz (four motors cannot step every tick at
  20 kHz, hwtest 73), H723 20 kHz. The advertised step limit comes from
  the cost model fitted to hwtest 73 (user, 2026-11-30 and 2026-12-01).
- RP2040 main boards (user, 2026-12-16): the whole image runs from
  SRAM; `burst` on one core first, then the motion tick on core 1, then a
  PIO step output, not a `precise-ring` port; system clock 125 MHz.
- RP2040 precise step output (user, 2026-12-17): one PIO0 state machine
  per motor, fed with per-sample run words; an empty FIFO stalls the
  machine with STEP low, and that FIFO drain is the dead-man. This
  supersedes the slot words and the PIO countdown gate decided on
  2026-12-16. A tick that comes late while moving is a counted slip, not
  a lock-out; delay that builds up past 400 us raises `Late`, an ordinary
  stop. `docs/rp2040.md` "Precise step output".
- CAN on the RP2040 takes at most one PIO block. An image with it has no
  neopixel driver, and `precise-pio` stays usable (user, 2026-12-21).
  `docs/rp2040.md` "CAN link".
- The cap on steps per tick is one per step output; `burst`'s is 40 on
  every chip, the RP2040 included (25 before), and the cost models decide
  below it (user, 2026-12-25).
- Step outputs consolidated (user, 2026-12-20), superseding the entry
  below where they differ:
  - `burst` is built on every chip: the most straightforward output.
  - `precise-ring` is built for every STM32 family (G0, H7, F4, F103 low
    and high density). Chip-specific step output modes stay few: each is
    a maintenance and testing burden.
  - `precise-dma` stays, the best path on the higher-performance chips;
    `precise-pio` stays, its RP2040 counterpart (the PIO output, not a
    `precise-ring` port, still holds).
  - `precise-interrupt` (G0 only, an early experiment) is removed.
  - Motor groups are a baseline concept: every step output understands
    them and uses them to save work (one evaluation, one plan, one
    schedule per joined group), or at least does not duplicate work.
    This extends the 2026-12-14 rule that only `precise-ring` carries
    groups at first.
  - `burst` stays the default. Whether `precise-ring` replaces it is
    asked again per family, once that family's tick measurement, limit
    sweep and print comparison have run (K-1349).
  - A split group's step limit assumes every schedule moves: no credit
    for motors idle during the split (it would need a device refusal
    and a wire change).
  - `precise-ring` motion tick: 5 kHz on the F103, 10 kHz on the F4.
  - Group code is compiled only into images whose config has a group.
  - Order: `burst` on several STEP ports and groups in `burst` (the
    Sovol SV08 main board) before the `precise-ring` ports.
  - The F103CB builds `precise-ring` and is gate-tested on a fixture
    image; its toolhead images keep `burst`.
  - The stages are built without waiting for their hardware tests (user,
    2026-12-21): new cost terms stay estimates until their hardware tests
    run and refit them; the limit rule (`BurstCost::advertised`, the worst
    case) stays as it is meanwhile.
- Step outputs (user, 2026-11-29/30, 2026-12-11, 2026-12-14; changed
  2026-12-20, above):
  - `burst` is the default; `precise-interrupt` (G0 only) was
    experimental and is removed (2026-12-20, above).
  - `precise-ring` (STM32G0 at a 5 kHz motion tick, K-736; STM32H7 at 10 kHz,
    one BSRR word per STEP port, K-764; its code runs from flash and its
    locks stay PRIMASK sections until a measurement asks for more): the
    grouping window widens above the event budget. Whether that coarsening
    stays is decided from hwtests 390 and 391 (K-739, K-740).
  - `precise-dma` (STM32H7) becomes the H7 default once its bench hardware
    tests pass. The Sovol Zero's main board uses it from 2026-12-11 (after
    hwtests 374 to 376); other H7 boards keep `burst` until the H7-wide
    switch (user, 2026-12-11).
  - precise-dma: after a lock-out the playback stays stopped until reset;
    an idle dead-man gate trip re-arms silently (user, 2026-12-11).
  - precise-dma advertised limit: the least of the cost model and the
    reversal rule (a tick at the limit must also hold one reversal;
    `step_ring::reversal_limit`), computed at build time from the driven
    motors' pins; bench images may set up to the pulse rule's 25, or 50
    with a step on both edges (user, 2026-12-11 and
    2026-12-12, K-702, K-703).
- STM32H7 RAM: the stack and the motion statics (`MOTION`, `MOTION_CTX`,
  `SHARED`, `M_CORE`) live in the DTCM; everything a DMA master or the USB core
  touches, the task pool and the Katapult request slot stay in the AXI
  SRAM; the D-cache stays off. A new DMA user's buffer must not be on the
  stack or in those statics (user, 2026-12-11, K-665; `fw/README.md` "H7
  memory").
- On an ordinary stop the steps already placed play out, so the reported
  position never leads the motor; steps are dropped only where the firmware
  no longer trusts itself (user, 2026-11-29).
- An isolated step-timing slip never stops motion; it is counted and
  reported. Sustained overrun is covered by `Late` and the tick guard
  (user, 2026-12-01).
- USB must always come up: a motion tick that keeps exceeding its budget
  trips a guard that stops tick work. The device then stays reachable
  (identify, fault report, bootloader entry) and locked out until reset,
  rather than resetting itself (user, 2026-11-28).
- Firmware log lines are dropped and counted, never blocking.
- Release profile opt-level 2; boards with 128 KiB flash or less (after
  the bootloader offset) build `release-small` and without defmt logging
  by default (a rebuild with logging is the way to debug one with a probe)
  (user, 2026-12-05). The motion tick runs from SRAM by default on the G0
  (`tick-in-ram`, user, 2026-11-29).
- Flash budgets: the link fails above 85 % (user, 2026-11-28), except the
  EBB36 at 96 % (user, 2026-12-20; 95 % from 2026-12-06), the Sovol Zero
  toolhead at 92 % (user, 2026-12-11, K-639) and the Sovol SV06 ACE
  toolhead at 90 % (user, 2026-12-22, K-919). Budgets and the writable
  window are measured against the chip's actual flash after the bootloader
  offset; Kiseki assumes a Katapult built for the whole flash (user,
  2026-12-05).
- The Sovol Zero toolhead is an STM32F103xB (128 KiB flash, 20 KiB RAM;
  hwtest 333 read it), built as the STM32F103CB (user, 2026-12-09).
- The firmware keeps the status LED; the host and the printer config cannot
  bind it (user, 2026-11-26). The plain slow blink (1 s on / 1 s off)
  means normal operation; every other pattern means an irregular state
  (user, 2026-12-06).

## Safety: motors

- Drivers start released; the device never enables on its own.
- A motor with a driver register bus is refused (enable, stream, group)
  until the host configured its driver since boot. The firmware enforces
  this, with no build option to bypass it (user, 2026-11-26).
- Stepper drivers are fixed at build time from the printer config: an
  image carries only the drivers its config uses (board-soldered and
  socket modules alike); no run-time attach. Every motor whose driver is in
  the image's table is gated from boot; a changed module needs a new image
  (user, 2026-12-08).
- Host loss is detected on the device. After the timeout (default 5 s,
  configurable, can be off) it halts and releases the motors (user,
  2026-11-27). Only commands and configuration restart the timer; reads
  never do, so a tool that only looks cannot keep a dead host's board alive
  (user, 2026-12-02).
- Homing (`G28`, `machine.home`, `ks home`) turns released motors on
  first, every motor as `M17` does, then homes; a homing refused after
  that leaves them on. Faulted, Shutdown, a running job and a busy
  daemon are still refused (user, 2026-12-16).
- A Z that homes to `min` goes up 5 mm before a homing that includes it,
  unless the config says otherwise (`hop 0`: not at all). An unhomed Z is not
  walked up by it: failed homings one after another lift it once. Accepted:
  an unhomed Z within the hop of its top drives into it. Homing X or Y alone
  does not lift Z (user, 2026-12-28). `docs/config.md` "Hop".
- Halt, faults and triggered stops keep the drivers enabled (releasing
  loses position); the host releases them after the machine
  has sat Faulted for `faulted-release-timeout` (2026-11-26).
- An idle machine is released after the printer config's `idle-timeout`,
  off by default (user, 2026-12-02). One timeout for everything: motors
  released, heaters and free fans off. Idle means no command and no job;
  the clock starts when the last command has finished (nothing moving,
  no wait running). A paused job is not idle; a heater at its target with
  nothing running and an open calibration session with nothing taking
  place are, and the release closes the session (user, 2026-12-16).
- A homing approach that ends without a trigger and with a motor short of
  its planned end faults the machine (user, 2026-12-02). So does one whose
  sensor device lost its arming (halted or reset from outside) or answered
  neither its group list nor its disarm in time; this covers homing,
  probe-at-point descents and the guarded eddy travel (user, 2026-12-15).
- Driver current and chopper may be changed on an enabled motor at
  standstill (no release); driver register writes are refused while the
  motor moves (user, 2026-12-06).
- Driver lines held low by the board (the Sovol SV06 ACE main board):
  the line is driven high between transfers and released only for a
  read's reply, on that board only, as a board-file fact (`comm-pin ...
  idle="driven"`); no general driven idle, and no H7 or F103 path (user,
  2026-12-17). `docs/tmc2209.md`, the STM32F4 lines.
- The same for the SV06 ACE toolhead's driver bus (owner, 2026-12-17):
  its STM32F103 single-wire bus is driven high between datagrams as a
  board-file fact (`uart-bus ... { idle "driven" }`). `docs/tmc2209.md`
  "Single wire on the STM32F103".
- A load-cell approach tares on whatever the cell reads at its start: no
  comparison with an earlier tare and no refusal because the nozzle may
  already press on the bed (user, 2026-12-24). The trigger and the force
  limit count from that tare.
- Sensorless homing on Z is accepted like on X and Y (user, 2026-12-06).
  A driver change on a Z motor that fails after its first register write
  releases that motor and faults the machine, as any driver fault
  (user, 2026-12-07).
- Late motion ticks during triggered moves (user, 2026-12-14, K-793): a
  trigger is stamped with the tick of the position the motors had actually
  stepped out; each motor device reports the largest step lag of the
  arming's motors in its disarm ack; the host refuses the reference of a
  homing or probe move (an error, not a fault; never corrected) when an
  unaccounted lag passes two motion ticks. `docs/triggered-stops.md`
  "Late motion ticks".

## Safety: heaters

- Every machine fault turns every heater off, bed included, and stops
  motion; fans keep running. While Faulted the host sends only duty 0
  (user, 2026-11-27).
- A heater command is a duty with a deadline (2 s after the report it
  answers, device cap 3 s); silence turns the heater off (user).
- No watchdog, no heating: fw-core refuses heater configuration without a
  running hardware watchdog. The watchdog is on in every image, chip and
  bootloader; opting out is for bench work only (user, 2026-12-03).
- Heaters are software PWM only; fans use hardware PWM where the pin has a
  timer channel (user, 2026-11-30).
- `max-temp` (hard limit, device shuts down) and `max-target` (highest
  target accepted) are two settings (user, 2026-11-27).
- Cold-extrusion guard, default minimum 170 °C per extruder. A feeding move
  refused at commit time faults the machine (user, 2026-11-27).
- Aborting a heat wait ends it with every target at 0 and the machine
  Ready, no fault (user, 2026-11-27).
- "All heaters off" (`heater.off_all`) is a convenience, not a safety stop
  (the emergency stop is), and works only while the printer is idle. Sent
  while not idle it is refused; one queued while idle that finds the
  printer not idle when it runs faults the machine (user, 2026-12-07).
- A thermal fuse or hardware cut-off is required for unattended printing;
  the software does not enforce it (user).
- A fan that cools a sensor (`cool`) never faults for failing to cool
  (user, 2026-11-30).
- The check of the hold duty against the calibrated model must not stop a
  healthy print (user, 2026-12-24): it warns 10 % outside the model's band
  and faults 30 % outside it, and filament heat only ever widens a limit
  (`thermal.md` "Filament heat").
- A fan's `max-power` is a hard limit on every path, the heater link
  included, on host and device. Fan duties in the API, macros and displays
  are fractions of `max-power` (user, 2026-12-11).
- "Stuck on" with duty 0 is three host rules, any one faulting: a rise
  within a sliding window, a rise above a held target, a rise above a
  passive ceiling. Outside warming of an idle heater must not fault; a
  short at print temperature must be reported (user, 2026-12-06;
  `thermal.md` "Stuck on").
- Built-in sensor types only with a cited source.
- A heater's safety defaults come from an explicit `kind` (`bed`,
  `hotend`, `chamber`, `other`), never from its `max-temp`; without `kind`
  the name decides. At most one heater of kind `bed`. M140/M190 address
  the `bed` heater whatever its name; M104/M109 address the toolhead's
  heater, which is of kind `hotend` unless written otherwise (refused)
  (user, 2026-12-14, K-792, and 2026-12-19; `config.md` "Heater",
  "Toolhead").
- Heater actions (typed calls outside the G-code stream): one that takes
  an extruder heater's target from at or above its extrusion minimum to
  below it is refused while a job prints or any non-job command runs; a
  heater raise received before a later `machine.abort`, `job.cancel` or
  `heater.off_all` is dropped, never applied after the stop (user,
  2026-12-12; `docs/dev/09-host.md` "Typed methods for the panels").

## Protocol and links

- postcard encoding; the Rust types in `kiseki-proto` are the schema,
  identified by `SCHEMA_HASH`. Every endpoint and topic has a hand-assigned
  1-byte key (2026-11-26).
- The sensor-only firmware (STM32F042) alone encodes and decodes its
  messages by hand instead of with serde/postcard, so that the probe's
  accelerometer fits beside a CAN link. Every other device and the host
  keep postcard. Every message that firmware reads or sends must be
  compared with postcard by the tests: its dispatch, codec and tests come
  from one list (`docs/protocol.md` "The sensor-only device's codec")
  (user, 2026-12-26).
- Point-to-point per link, no routing layer. A link is reliable ordered
  datagrams: USB is CDC-ACM with COBS and CRC-16; CAN has its own
  fragmentation (not ISO-TP).
- A gap in a motor's segment sequence does not stop motion: the device
  refuses the segment and runs on, and the host sends again from the one it
  expects. Motion stops only if that does not arrive before the queue runs
  dry (user, 2026-12-29; `docs/protocol.md` "Lost segments").
- A sensor wired to the Linux host is a device like any other: a process
  that runs the firmware core and speaks the protocol, started by the
  daemon from its own executable, never something the machine reads
  directly (user, 2026-12-22, K-906).
- Classic CAN at 1 Mbit/s only; CAN FD is later work (user, 2026-11-27).
- Frozen: the message header, stream framing, CAN fragmentation, the
  discovery subset needed to find a device, and the identify request with
  the `Identity` core (`docs/protocol.md`).
- Also frozen across schemas, beside identify: the bootloader request
  (key `0x1e`, `BootloaderEnter { magic }` ->
  `Result<BootloaderAck, BootloaderError>`, enums only appended) and the
  chip-id message (key `0x1d`, `ChipId { uid_hash }`, fields only
  appended). `ks-fw flash` sends a board on another schema to its
  bootloader with them, after the confirmation of an unknown state; on
  CAN, an image older than the chip-id message is told by being the one
  new Katapult node after the request, checked against the image's chip
  suffix when it has one (user, 2026-12-16, K-924). Without a chip
  suffix (user, 2026-12-16): after the reset the tool shows that node's
  UUID and asks on a terminal whether it is the board, a question
  `--yes` and `--accept-unknown-state` do not answer; without a
  terminal it refuses before the reset, naming `--katapult-uuid`.
- Device id: derived from the chip UID by default, or the config's `link
  id=` baked into the image; it is the USB serial number. A device found
  only under `previous-id=` is never used: the host says to rebuild and
  flash (user, 2026-12-01).
- Identical boards (a toolchanger's tools) use chip-suffixed ids: one image
  per prefix, each board appends the first 4 hex digits of its Katapult
  CAN UUID; two boards answering one full id are refused at bring-up, with
  no fallback (user, 2026-12-05).
- CAN: a passive scan never assigns or resets; bring-up resets then
  assigns; a device whose host is alive refuses an unforced reset.
- Triggered stops: the reference is the position at the trigger tick; the
  stop is immediate; a keepalive is mandatory for groups spanning devices;
  stops go through the host relay, whose threads ask for real-time
  priority by default (2026-11-26).
- Faults and errors get a specific kind for each condition that can be
  told apart; a generic kind (`InternalError`) only for what cannot (user,
  2026-12-11).
- Clock uncertainty limit for triggered moves: 350 µs by default, a setting
  of each device (user, 2026-12-02).
- One host process owns a device at a time (exclusive `flock` taken before
  any open); one daemon per CAN interface (user, 2026-12-02).
- A USB mainboard as the host's CAN interface: a gs_usb interface on the
  same composite device, next to the CDC-ACM interface that keeps carrying
  the mainboard's own stream; the host reaches the bus through SocketCAN
  with the existing `link "can"`. Not forwarding inside the Kiseki
  protocol. Bridge images present 1d50:606f, so the host identifies Kiseki
  devices by their USB strings, never by VID:PID; the OS sets the bridge's
  bit rate; the bridge keeps forwarding through the mainboard's own
  session end and faults (user, 2026-12-08; `docs/gs-usb-interface.md`).
- On the RP2040 a USB suspend ends the host session (`host_link_lost`),
  as a closed port or a bus reset does: without VBUS sensing a pulled
  cable reads as a suspend, and a host that suspends the device has
  stopped driving it. The STM32 USB images are unchanged until their
  unplug behaviour is checked on the bench (K-1046) (user, 2026-12-17).
- On the RP2040 an input slot whose line has no external pull rests on
  the pad pull-down until the host configures it (user, 2026-12-17).

## Boards, firmware build, flashing

How-to and flags: `docs/user/04-building-firmware.md`,
`docs/user/05-flashing.md`; build internals: `docs/dev/11-build-system.md`.

- Board files (`<id>.board.kdl`) drive both host resource names and the
  firmware build. A board sold with several MCUs is an abstract base plus
  one thin variant per chip (user, 2026-11-27). One namespace per board
  file and per printer config (user, 2026-12-02). Every bus of a board
  file is named `<X>-BUS` (a convention, not checked) and carries its chip
  peripheral and pins on its own line (`peripheral=`, required on every
  bus; a bit-banged `spi-bus` says `peripheral="none"`) (user, 2026-12-16).
- One KDL layering rule for printer configs (`include`) and board files
  (`based-on`), by merging, replacing whole-node replacement (user,
  2026-12-14, K-PLAN-24): a node with the identity of one below merges
  into it (properties key by key, children recursively); a child without
  a block replaces whole; keyed children by their first argument, list
  children replace as a set; `remove <type> [<key>]` at any depth;
  sequential order within a file (a `remove` after the file's own
  definition is a warning, of something not there an error); the same
  node more than once in one file merges in order (user, 2026-12-15,
  K-863); type annotations stay refused. The rules: `docs/config.md` "Includes".
- Board search (user, 2026-12-01; bases 2026-12-17, K-1012): `board=` is a
  bare id looked up in each `--board-dir`, the config's directory,
  `boards/` beside it, `../boards/`, then a release package's or (user,
  2026-12-22) a deploy tree's `configs/boards/`, first match wins. A
  board's `based-on` id is looked up in the caller's board search path first, then beside the board file,
  so a board earlier in the path overrides a base of the same id (there
  must be a way to override a base). Every host loader and `ks-fw` resolve
  a board alike; the firmware build script, which looks beside only, gets
  the merged board when its base is not the one beside it. The rules:
  `docs/board-definition.md` "Basing one board on another".
- Every board is assumed to have Katapult installed (user, 2026-11-27).
- A board's switched PWM-capable outputs are a generic resource
  (`pwm-output`, `kiseki/pwm/*`); `fan` and `led` are printer-config roles
  placed on one (user, 2026-12-04).
- Firmware options come from KDL, never from per-option environment
  variables: every image is built by `ks-fw` (`cargo fw`) from one device
  of a printer config, a board (board mode) or a test config
  (`fw/test-configs/`), and holds only what the printer uses. The options
  are folded into the build hash and the host refuses an image built with
  others. No hidden defaults (no default board, chip feature or per-chip
  alias); a bare `cargo build` in `fw/` fails. The tool's own variables
  carry the prefix `KISEKI_FW_` (user, 2026-12-01 to 2026-12-14, K-775).
- An SPI or I2C bus is opened by firmware only when the printer config
  declares it (`spi-bus` / `i2c-bus`); each declared bus is its own build
  option, never inferred from what is on it, and devices on a bus name it
  (user, 2026-12-08).
- Flashing (user, 2026-12-01/02, 2026-12-05, 2026-12-10):
  - the method follows the board's bootloader and link (Kiseki's own
    Katapult client, written from Katapult's documented protocol; RP2040
    ROM by PICOBOOT; probe-rs); USB through `nusb`, no C libusb;
  - an energised or moving board is refused; before the flash the tool
    sends reads only; it does not check heaters: entering a bootloader
    cuts them in firmware first (K-515);
  - a bootloader is written only if the tool watched the named board turn
    into it or the user named it; ambiguity refuses; Katapult's bus-wide
    clear is never sent;
  - a board's own USB serial port (`cdc_acm`, never a USB-to-UART
    adapter) that answers neither Kiseki's Identify nor as Katapult
    (other firmware such as Klipper, named by `--port`) gets the
    1200-baud touch directly, then is flashed through the Katapult that
    appears on its USB port path; no flag of its own, but its state is
    unknown (a terminal question, or `--accept-unknown-state`) and its
    identity is not checked (the shared rule: `--port` with `--yes`, or
    the terminal question), the notice before the touch says no other
    host may be using it, a port another process holds (busy or locked)
    is refused, and no Katapult after the touch fails with nothing
    written (user, 2026-12-16, K-929);
  - the same touch, under the same rules, for a board found by its
    Kiseki id (its USB serial number) that does not answer Identify (a
    Kiseki image that hangs), rather than refusing it (user, 2026-12-16,
    K-929);
  - success only when the board answers under its id with the build hash
    (and image id) just written; a prebuilt `--elf` is checked against the
    config's hash before anything is touched.
- The build hash stays one `u64` on the wire but is split (user,
  2026-12-10, K-622): the upper 32 bits a decoded must-match word (board,
  CPU, variant, bootloader offset, link kind; codes never reused), the
  lower 32 bits a hash of everything else. At startup any difference is
  refused unless the daemon is started with `--allow-firmware-mismatch`
  (command line only, not the API or config). Flashing refuses another link
  kind, CPU, variant, offset or board without an explicit flag.
- The device reports an **image id** (user, 2026-12-15, K-475): 32 bits
  of a hash of the image's loadable bytes, after the frozen identify core;
  it takes the whole identify extension budget (a further extension goes
  in `kiseki/describe`). The daemon only shows it; the flash's come-back
  check requires it, with no flag to skip.
- `ks-fw` is subcommands (`build`, `flash`; hidden developer commands
  `plan`, `debug-run`, `clippy`, `options-file`); old flag forms and
  aliases are removed with no compatibility (user, 2026-12-14, K-737,
  K-762). Without `--device`, `build` and `flash` cover every device of
  the config; `flash` builds all, pre-checks all, then flashes each (CAN
  first), stopping at the first failure (user, 2026-12-14, K-735, K-761).
- A packaged `ks-fw` saves every image it builds under
  `$KISEKI_DATA/firmware-builds/<YYYYMMDD>-<release id>/` with a key of everything that went into
  it, and reuses one only on an exact key match; a checkout saves nothing.
  The key holds a firmware source id (SHA-256 of the sources), not the
  toolchain (user, 2026-12-14, K-737).
- One data directory for everything Kiseki makes at run time (user,
  2026-12-15, K-853): `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else
  `~/.local/share/kiseki`; ks-printer and ks-fw honour `KISEKI_DATA`
  (ks-moonraker: K-854). It holds `firmware-builds/`, a package's firmware cargo
  target `fw-target/`, the print files `files/` shared by all printers, and
  per-printer state in `state/<printer>/` (user, 2026-12-15, K-861: moved
  from `<printer>/`, so no printer name is refused for colliding with the
  shared directories). Old locations are not migrated, except that an
  emergency-stop latch at an earlier place (`<printer>/`, or `--data`'s
  own directory) still counts as set; the installer carries only configs
  across upgrades.
- Firmware built on another machine (user, 2026-12-14, K-PLAN-23): plain
  files (`build-request` zip on the printer, images zip back, `import`) and
  through the daemon (`ks-fw build --printer <url>`). The printer config
  never leaves the printer; what travels is exactly the build's inputs. No
  `--ssh` mode, no prebuilt images in release packages.
  Uploading images needs no permission of its own beyond the regular API
  check.
- The printer listens, the builder connects (user, 2026-12-15, K-884):
  `ks-fw build --use-remote-builder` on the printer serves the request on
  port 8781 while it runs, `ks-fw remote-builder --printer HOST` on the
  desktop polls it. No authentication for now: the LAN is trusted and the
  builder's address is printed. The daemon paths and `build --printer`
  stay.
- Windows only builds firmware for a printer (user, 2026-12-27, K-1544):
  no printer, simulator or flashing there. The firmware build itself needs
  no shell, so it runs there too.
- The daemon refuses to build firmware while a print runs, once it can
  build (user, 2026-12-22, K-1007). `ks-fw build` run by hand on the
  printer's computer does not look at the print and stays so.
- CLI colour goes through `anstyle` and `anstream` (`kiseki-term`); text
  for the API, daemon state, logs and `--print` is plain (user,
  2026-12-14, K-747).

## Probing

- Naming: "probe" is generic; everything specific to the eddy-current probe
  is `eddy-probe` / `eddy_probe`; the chip driver is `ldc1612` (user,
  2026-12-01).
- Eddy probe scope: Z homing by threshold, calibration, static-reading bed
  mesh. No static curve of drift against temperature that readings are
  corrected by: not wanted (user, 2026-12-01). Correcting the readings
  against a height just measured by touching the bed is wanted (user,
  2026-12-26). The bed mesh may also be scanned, one guarded move per row;
  static readings stay the default until the scan's hardware tests pass
  (user, 2026-12-22).
- Eddy tap (user, 2026-12-26): the nozzle touches the bed and the coil's
  signal gives the contact. `METHOD=tap|scan` on the command chooses, `G28`
  always scans, and `HOME_AXIS Z METHOD=tap` homes by tap, at the Z homing
  spot moved by a configurable random distance. Refused above a
  configurable nozzle temperature, 150 °C by default. After it the probe's
  readings are corrected against the height the tap found; a stored curve of
  drift against temperature is not wanted. `docs/eddy-probe.md` "Tap".
- Probe Z homing works from any height and may run the whole Z travel; a
  probe that never sees the bed, or a wrong Z direction, is not stopped by
  distance (trade-off accepted). Z homing never moves X/Y unless
  `xy-position` is set (user, 2026-12-02).
- The probe bus clock and pull-ups are run-time settings, in no image or
  build hash (user, 2026-12-02).
- One LDC1612 driver task for every firmware crate, written against
  `embedded_hal_async::i2c::I2c` (user, 2026-12-01).
- Calibration runs through typed `eddy.*` daemon methods; Z is brought to
  the bed with force-move; X/Y motion is refused during a session; disable,
  reload and reconnect end it (user, 2026-12-02).
- Z tilt corrects a bed needing more than `max-correction` at a screw in
  steps of at most that, on by default; the whole need is checked against
  `max-total-correction` and `max-skew` first; each step's measured change
  must match its prediction or the run is undone; Z is homed again before
  the normal rounds (user, 2026-12-07).

## Host daemon and binaries

- OS threads on `kiseki-time` with synchronous sockets; no async runtime
  (user, 2026-11-30).
- Own JSON envelope over a Unix socket and a loopback WebSocket; typed
  methods (user, 2026-11-30). The API is a clean break from Moonraker; no
  Klipper macro or `printer.cfg` compatibility. Moonraker compatibility is
  a separate program in front of the daemon (`ks-moonraker`), and the
  daemon's API gains nothing Moonraker-shaped (user, 2026-12-13).
- State is an object model: typed objects named by collection and config
  name (`heaters.bed`), per-object subscriptions with field deltas, a
  schema derived from the Rust types and served at run time (user,
  2026-12-06; `docs/dev/09-host.md` "The object model").
- One model for remote clients, extensions and macros: where macro name
  and object path are the same, the data is the same. A macro name differs
  only for a stated reason, listed in `docs/dev/09-host.md` "The object
  model"; avoiding a rename is not one (user, 2026-12-06). The short form
  `printer.homed.<axis>` stays (user, 2026-12-12, K-711).
- The model and the macro names are shaped for more than one toolhead
  (user, 2026-12-06).
- No API stability promise while `api` is 0 (user, 2026-12-06).
- One serialised command queue for everything that changes the machine;
  the emergency stop and explicit actions run outside it.
- A G-code line (console, batch, macro, file) stays in its stream in
  order; a typed API call that sets an output or a live factor (fan,
  heater target, G-code offset, speed and flow) acts promptly outside
  every stream, idle or not (user, 2026-12-12;
  `docs/dev/09-host.md` "Typed methods for the panels"). The file is the
  print's plan: stream targets already queued still apply when their time
  comes (user, 2026-12-12, K-148 declined).
- Fan and heater actions do not act during homing and probing: those
  operations (and `probe.at`, Z tilt, bed mesh, eddy sweep) hold the
  machine lock throughout, and actions wait until they end (user,
  2026-12-15, K-726 cancelled).
- `ks` is as featureful as the web UI (user, 2026-12-12).
- Nothing is re-energised or released without the user: `recover` and
  `reconnect` are explicit, and a print interrupted by a restart is
  reported, never resumed (user, 2026-11-30).
- The emergency stop is a latch, cleared only by a recover requested after
  it; it survives a daemon restart, and a fault a board held at bring-up
  (other than `HostLost`) latches the same way. A panic in any daemon
  thread halts the machine and exits, except in the monitor feed (shares
  no lock with the machine): logged, feed off, printing continues (user,
  2026-11-30, 2026-12-01, 2026-12-11).
- An emergency stop button is watched by the device it is wired to, which
  stops itself without the host; the press latches as `M112` does (user,
  2026-12-26).
- Remote access assumes a trusted intranet: no TLS; the Unix socket by
  file mode, never a token; a non-loopback bind always with a token
  (named tokens in a file) or the password, loopback may.
  `--disable-web-auth` drops these for a non-loopback bind on request,
  and keeps the default bind on loopback (`127.0.0.1:8780`): the network
  is opened without a login only by an explicit `--listen` (user,
  2026-11-30, 2026-12-06; K-716, K-759, K-938).
- `ks-printer serve` alone is reachable from the LAN: the TCP port
  listens on `0.0.0.0:8780` by default, behind the password (default
  `kiseki`) or a token. A port that requires a token or password allows
  every browser `Origin` unless `--allow-origin` restricts it to those
  origins and the daemon's own addresses. Replaces "a non-loopback bind
  only on purpose" (user, 2026-12-16; K-938). The user accepts the risk
  this leaves (2026-12-16): a page reaching the daemon by DNS rebinding
  is same-origin with itself and can log in with the password, so while
  the default password is in use any site opened in a browser on the
  LAN can drive the printer; a page of another service on the printer's
  host (other port) is same-site and can ride the browser's cookie. No
  `Host` check; the remedies are your own password and `--allow-origin`.
  A loopback port without a token keeps the `Origin` check (else any
  site in a local browser could drive the printer): an implementation
  safety rule of K-938, not a user decision.
- Slicers upload and start prints over OctoPrint's protocol
  (`GET /api/version`, `POST /api/files/local`) without a token or
  password, on every port, for now (user, 2026-12-24; K-1429). Only these
  two paths; a request with another site's `Origin` is refused even where
  the port allows every origin (else any web page open on the LAN could
  start a print): an implementation safety rule, not a user decision.
- A password is accepted everywhere a token is: set in the printer config,
  on by default with the password `kiseki`, can be turned off (tokens
  only). Clients send hex(SHA-256(`kiseki-password:` + password)), which
  the daemon takes as one more token; an entry of exactly 64 hex
  characters is a token, anything else a password. With the default
  password a non-loopback bind starts, with a warning. A config that
  does not load at start gives the default password even when it sets
  its own or `#false` (fail-open, so a broken config does not lock the
  user out of a networked daemon; the startup line says the config did
  not load); a failed reload keeps the password in effect. Wrong
  credentials are slowed down daemon-wide. Clients take
  `--token TOKEN|PASSWORD` or `KISEKI_TOKEN` (the flag wins); no
  `--token-file` (user, 2026-12-16; K-920).
- Console lines during a print run between job lines under an allow-list;
  moves, homing, modal changes and waits are refused (user, 2026-12-01).
- Daemon SIGINT/SIGTERM: the job is cancelled, then shutdown with heaters
  off and motors released (user, 2026-12-01).
- Programs (user, 2026-12-03 and 2026-12-13, K-714): `ks-printer` is the
  daemon and, with a subcommand, a one-shot run through the same core; `ks`
  is only the client of a running daemon; `ks-device` the device-level
  tool; every program has the prefix `ks`, crates keep `kiseki-`. There is
  no standalone path.
- The monitor feed runs inside the daemon on its own threads, port and
  token; no separate monitor binary. It stays a diagnostic stream, not the
  API, and the daemon renders nothing (user, 2026-12-11). Diagnostics in
  the state document never cause a state push by themselves (user,
  2026-12-03).
- The host may rewrite a user's files, the printer config included; the
  earlier rule that it never does is lifted (user, 2026-12-15).
- Saved data: for a top-level config `<stem>.kdl` (the file `--config`
  names), a `<stem>.saved-data.kdl` beside it is always loaded when it
  exists, as the last layer: after the top file and all its includes,
  so its values win (user, 2026-12-15). Every calibration writes its
  result there, the eddy probe calibration included (it moves out of
  its own file and loader); saved-data may use `remove` like any layer.
  A user never has to edit it, but may (user, 2026-12-15). Built with
  the eddy calibration (K-864); the other calibrations follow (K-422).
  Heater and input shaper results are saved and in force, nothing to
  paste (user, 2026-12-22).
- Config overlays (user, 2026-12-28, K-1567): named sets of settings,
  without types, loaded and unloaded at run time by `OVERLAY` and applied
  in load order; only settings Kiseki marks as overridable. The saved
  data becomes the overlay `saved-data`, always loaded and first, and
  existing files are converted without asking. A calibration made with
  other overlays loaded needs an explicit destination. Partly built:
  `docs/proposals/config-overlays-proposal.md`.
- `depends-on <path> [{ <values> }]`, in any layer of any file: the
  enclosing block (the node whose children include it) is skipped with
  a warning (with a did-you-mean) unless the node at `<path>` exists in
  the merged tree before that block applies (lower layers and earlier
  in the same file). `<path>` is always the full path from the top,
  type and key pairs (`depends-on extruder "e0" nozzle`), even inside a
  nested block. An optional child block lists values that must match
  in the merged tree, only those it names (`depends-on eddy-probe
  "probe" { drive-current 15 }`); it need not list every value a result
  depends on, and some cannot be written this way. Whatever records
  its inputs this way should. Skipped blocks stay in the file (a way to
  fix them comes later); a skipped calibration leaves the defaults in
  force. The config docs explain the order rule (user, 2026-12-15).
  Built (K-864).
- The extruder belongs to a `toolhead` node, not to `kinematics`:
  kinematics is X/Y/Z motion only. A toolhead is a named node
  (`toolhead "<name>" [tool=<n>]`, `tool=` required on each when there
  are several); it assembles its extruder (nested), its hotend heater and
  part fan (referenced by name), with no defaults by name for that heater
  or fan: M104 and M106 follow the toolhead, and a toolhead's heater is a
  hotend by that reference. The config admits N toolheads; tool changing
  is a separate feature with its own proposal, and until it exists a
  config with more than one is checked in full, then refused. `T0` (the
  one toolhead's number) is accepted with no motion before tool changing.
  The old forms (`e` role, top-level `extruder`) are refused, with no
  compatibility period (user, 2026-12-19; `docs/config.md` "Toolhead").
- Web front end: Svelte 5, TypeScript and Vite in one project (user,
  2026-11-28). Tabs of movable panels on gridstack.js; generic controls
  from Bits UI, Tailwind 4 and shadcn-svelte, styled with our own tokens;
  layouts live in the browser; file details, thumbnails and a camera
  server stay outside the daemon (user, 2026-12-15).
- Touchscreen front end `ks-gui` (`crates/kiseki-gui/README.md`): built on
  Slint under GPL-3.0. Its source stays MPL-2.0 and its binary is GPL-3.0;
  no other crate may depend on Slint or on `kiseki-gui`. Its emergency
  stop takes two taps, one to arm and one to confirm, and stays armed for
  3 s. Recover always asks first. The font is compiled into the binary and
  rasterised at run time, so the scale setting can pick any size. Numbers
  are the only typing in its first version. Its settings are a `gui.kdl` file. It ships in the same
  release package as the other binaries, with the GPL-3.0 text. A
  microcontroller display is left out of the design for now (user,
  2026-12-17).
- Terminal front end `ks-tui` (`docs/user/08-terminal-interface.md`): a
  program of its own, which `ks tui` starts. Its emergency stop is Ctrl-\
  pressed twice, from every screen, text fields and questions included, or
  two clicks on the STOP chip (user, 2026-12-22, K-1356). A key acts on
  the machine only in the focused panel and only when the footer shows it.
  Actions that ask (cancel, exclude, delete, all heaters off, recover) use
  one question line, which ignores its answer for the first 500 ms and is
  withdrawn after 10 s. The mouse is on by default, with an off switch.
  Layouts are fixed by terminal size, with no editor. Every graphic has a
  form in character cells (user, 2026-12-16).

## Extensions and plugins

Not built yet: `docs/proposals/extensions-proposal.md` (Python),
`docs/proposals/plugin-interface-proposal.md`.

- Extensions run out of process (an extension host the daemon starts and
  supervises, over the daemon API), not in-process; in-process may come
  later (user, 2026-12-03).
- The programming model is an async function with a `printer` object, not
  a generator of commands (user, 2026-12-03).
- When a macro ends, `G90`/`G91` and `M82`/`M83` go back to what they were
  when it started, unless it says `restore-modes=#false` (user,
  2026-12-22).
- A `gcode-macro` written again replaces the earlier one whole, the one
  exception to the merge rule; with `rename-previous=` it overrides it, or
  a built-in command, and the earlier one stays callable under the new name
  (user, 2026-12-24).
- Plain macros are extended G-code in the printer config (control lines
  and `{}` expressions), evaluated line by line; scripting beyond that is
  an extension; no embedded second scripting engine (user, 2026-12-03).
- Per-move hooks are out of scope for now; the design must not close the
  door to them (user, 2026-12-03).
- A plugin is a directory with a `plugin.kdl` manifest, checked at config
  load without running plugin code. Its parts: an **extension** (out of
  process, command time) and **motion stages** (shared libraries the
  daemon calls at print time behind one small ABI per stage kind, with no
  host API). The two share no memory and never call each other. An
  extension host is any program speaking the envelope and the yield rule;
  one host process per plugin (user, 2026-12-14, for now).
- A stage kind is general: the host knows an offset, opaque parameters,
  controls and declared limits, never what a stage is for. A stage is
  installed or replaced only when nothing moves and the queue is empty; a
  correction that needs more segments than the budget has at some speed
  is faded out by the plugin, moves are not slowed for it (user,
  2026-12-21).
- Phase correction is rebuilt, and Shake&Tune is to be rebuilt, as GPL-3
  plugins outside this repo; the daemon stays MPL-2.0 and ships no plugin
  code. A plugin's process may render images the daemon serves as artifacts
  (user, 2026-12-14).
- Writing stepper driver registers needs a permission of its own,
  `driver-write`, separate from the one to read them, `driver-registers`:
  a microstep table can heat a motor more than the sine wave of its run
  current and stays in the chip until the motor supply is off (user,
  2026-12-22).

## `unsafe` register

Policy: `AGENTS.md` "Device crates". fw-core stays `forbid(unsafe_code)`.
The hardware rationale and citations are in each site's `SAFETY:`
comment.

| where | what | why |
|---|---|---|
| `fw/kiseki-fw-stm32/src/panic.rs` | `HardFault` and `DefaultHandler` | cortex-m-rt requires `unsafe fn`; they only force the safe levels and halt |
| `fw/kiseki-fw-stm32/src/panic.rs` | `hard_fault_vector` (`global_asm!`, F103 and H7 images): moves SP to the stack top before the Rust handler | after a stack overflow SP is outside the SRAM and a Rust prologue would lock the core up |
| `fw/kiseki-fw-stm32/src/logger.rs` | `_SEGGER_RTT`, `Sync` impls, the `&mut` in `with_frame`, `impl defmt::Logger` | a global logger cannot be written without them |
| `fw/kiseki-fw-stm32/src/ramtext.rs` | the `tick-in-ram` boot copy | code must be in RAM before it runs |
| `fw/kiseki-fw-stm32/src/chip/mod.rs` (ARMv7-M), `chip/g0.rs` (ARMv6-M), `fw/kiseki-fw-rp/src/main.rs` | NVIC and SysTick priority stores (the RP2040: core 0's NVIC lines only; core 1's SysTick keeps its reset priority) | no safe API sets priorities |
| `fw/kiseki-fw-rp/src/ramimage.rs` | `global_asm!` of `__wrap___pre_init`: the watchdog stopped, PSM reset of SIO and core 1, safe pin levels, the whole image and the vector table copied to SRAM and read back, VTOR, the branch to Katapult for a failed copy behind it; the `extern` block of its linker symbols | runs before RAM is initialised and before any `.text` exists in SRAM, so it can be neither Rust nor call Rust |
| `fw/kiseki-fw-rp/src/katboot.rs` | `global_asm!` of `.kiseki_head`, the start of an image behind Katapult: vectors, the request and reset into Katapult, watchdog stopped, ring oscillator enabled, PSM reset of SIO and core 1, safe pin levels, the other blocks in reset, NVIC, SysTick, VTOR and SP, the CRC check | runs from Katapult's jump before RAM is initialised and must work when the rest of the image is missing, so it can call no Rust code |
| `fw/kiseki-fw-rp/src/panic.rs` | the `HardFault` entry (`global_asm!`, `hard_fault_vector`): picks the faulting core's stack by SIO CPUID, a fresh stack pointer at its top, then the Rust handler; `DefaultHandler` declared `unsafe fn` | after a stack overflow no Rust code may push on the faulting SP; cortex-m-rt requires the handler's signature (its body is safe: terminal force, the other core stopped or told, halt) |
| `fw/kiseki-fw-rp/src/core1.rs` | `unsafe impl irq_cell::Core for MotionCore` (the calling core from SIO CPUID); the SIO_IRQ_PROC0 enable on core 0 (NVIC unmask) | the pinned cell's `Sync` rests on a true core id, which only the hardware gives; no safe API unmasks an NVIC line |
| `fw/kiseki-fw-rp/src/pio_ctrl.rs` | `store`: a write to the atomic set or clear address of a PIO block's `CTRL` | both cores' state machines have their enable bits in that register; a read and a write back could start a halted step machine; embassy-rp's own access is private |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `store_katapult_request`: one `STRD` | the AXI SRAM's 64-bit ECC word needs one 64-bit store; no `AtomicU64` on the M7 |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `store_katapult_request_dtcm` (H743, H750): stores to fixed DTCM addresses | the installed Katapult may read its slot there, where no Rust object exists |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `dtcm_clear` (`__pre_init`, `global_asm!`) | DTCM words must be written whole before any read; only pre-Rust code can zero the statics there |
| `fw/kiseki-fw-stm32/src/can_link/bxcan.rs` | `FovrLatch::on_interrupt` (embassy `Handler`) | the FIFO overrun flag must be read before embassy's handler clears it |
| `fw/kiseki-fw-stm32/src/uart_link.rs` | `RxDmaIrq::on_interrupt` (embassy `Handler`) | the UART link's receive stream: the only handler on its line, it counts and clears the half and end flags; embassy's `Handler` trait method is `unsafe fn`. The index logic it feeds is `kiseki-fw-support`'s `uart_rx` (Miri-tested) |
| `fw/kiseki-fw-stm32/src/uart_link.rs` | `LineIrq::on_interrupt` (embassy `Handler`) | the UART link's receive wake (RXNEIE and IDLEIE), ahead of embassy's USART handler on its line; embassy's `Handler` trait method is `unsafe fn`. Its decisions are `kiseki-fw-support`'s `uart_rx::arm` and `on_line_irq` (Miri-tested) |
| `fw/kiseki-fw-stm32/src/precise_ring.rs` | `NVIC::unmask(TIM2)`; the player's `UnsafeCell` state | no safe unmask; an `IrqCell` claim would cost every player entry |
| `fw/kiseki-fw-stm32/src/can_bridge.rs` | `ccu_ccfg` register by address; `NVIC::unmask(FDCAN1_IT0)` | `stm32-metapac` has no CCU block; no safe unmask |
| `fw/kiseki-fw-support/src/spsc.rs` | SPSC slot write and read, `Sync` (Miri-tested) | shared ring storage needs interior mutability |
| `fw/kiseki-fw-support/src/small_mem.rs`, `fw/kiseki-fw-f042/src/mem.rs` | copy, move and fill over raw pointers (Miri-tested), and the `no_mangle` functions that give them and a division the names the compiler calls | compiler-builtins' own take 2.8 KB of the STM32F042's 24; the interface is raw pointers |
| `fw/kiseki-fw-f042/src/chip.rs` | `__pre_init`: a naked function of four instructions that `Reset` calls, which clears `CONTROL` | a bootloader may jump on the process stack pointer; the switch must come before any use of the stack, so no Rust function body can do it |
| `fw/kiseki-fw-f042/src/chip.rs` | `interrupts_off`: SysTick stopped, the NVIC's enable and pending bits cleared by register; `interrupts_on`: `cortex_m::interrupt::enable` | the image must not depend on what the bootloader left enabled, pending or masked; both run once at the start, with one context and outside any critical section, and cortex-m has no safe API for either |
| `fw/kiseki-fw-f042/src/chip.rs` | `vectors_to_ram`: a reference to the 48-word vector table at the start of the flash window | the core has no vector offset register, so the table is copied to SRAM; no Rust object names the linker's table |
| `fw/kiseki-fw-f042/src/main.rs` | `HardFault` and `NonMaskableInt` | cortex-m-rt requires `unsafe fn`; their bodies are safe (the first waits for the watchdog, the second resets the chip after its crystal stopped) |
| `fw/kiseki-fw-f042/src/can.rs`, `usb.rs` | `NVIC::unmask` of the link's interrupt | no safe unmask; the handlers share only atomics with the loop |
| `fw/kiseki-fw-support/src/irq_cell.rs` | `IrqCell` write, `&mut` in `with`, `Sync` with `single-core`, or with `pinned-core` for a cell pinned to cores (the `unsafe trait Core`: its id must be the calling core's) (Miri-tested, two threads as two cores) | the motion interrupt owns `MotionCtx` without a lock, on one core or pinned to core 1 of the RP2040 |
| `fw/step-time-bench` | `no_mangle` / `link_section` items | QEMU bench, not shipped |
| `fw/rp-pio-can/src/driver.rs` | `Interrupt::enable` in `Can::new`; `InterruptHandler::on_interrupt` (embassy `Handler`) | no safe API unmasks an NVIC line, and the driver makes no critical section by masking one; embassy's `Handler` trait method is `unsafe fn`, its body is safe |
| `fw/rp-pio-can-example/src/bin/bench.rs` | `unsafe impl Binding` and the call of the driver's handler from the image's own | the stopwatch around the handler, which `bind_interrupts!` has no place for; a bench image only |
| `crates/kiseki-stage/src/export.rs` | the `extern "C"` functions that `export_motor_offset!` puts in a plugin's library: slices and an instance from the daemon's pointers, `Box` to and from a raw pointer, the `no_mangle` symbol (Miri-tested through the table) | the C ABI of a motion stage; runs in the plugin's library, with `catch_unwind` around the author's code |
| `crates/kiseki-stage/src/load.rs` | `dlopen` and the symbol lookup, reading the library's table, the calls through it, `Send` and `Sync` of a library and an instance (the calls are Miri-tested on a table in the test binary; `dlopen` cannot run under Miri) | a stage is foreign code called at print time (`docs/config.md` "Writing a motion stage"). The one host module that loads code; ABI number and size are checked before any call, nothing else about the library can be |
| `crates/kiseki-gui` (module `ui`) | the Rust that slint-build generates from `ui/*.slint` expands Slint's `vtable` macros (`ItemTreeVTable_static!`), whose items allow and use unsafe code; none is written by hand. `forbid` on the crate fails to build (E0453, at those macros), so the crate is `deny(unsafe_code)`; every hand-written module of `src/` forbids it again, and the crate root, `build.rs`, the tests and the example are `deny` (none has any) | Slint's macros expand it; the toolkit is the user's choice |

## Open

- Cross-device sync target (25 µs is a placeholder).
- Fault behaviour finer than "fault the whole machine".
- Performance targets.
- Whether extrusion should follow the shaper's smoothing of the toolhead
  speed.
- One expression language for config conditions and macros.
- EtherCAT: a different abstraction (actuator level), intent undecided.
- How the release package offers the source of the GPL-3.0 `ks-gui`
  binary: its `NOTICE` points to the repository at the `RELEASE`
  commit, which holds only while those commits stay public (K-1137).
- Whether the identity rule of `ks-fw restore` is right. It was proposed
  and never confirmed by the user. As built: an identity that differs from
  the record is refused. With nothing to compare, a record of another
  board id or device name is refused, and one with the same names is
  written after a confirmation, or with `--yes --accept-unknown-state`. So
  another board of the same type can be written by mistake.
  `docs/dev/11-build-system.md`.

Related backlog in Lific: driver-only reset detection (K-79),
`tick-in-ram` on the H723 (K-827), chip capability data
(K-7), link-delay asymmetry (K-14), lock hold and estop latency (K-830),
an RP2040 bootloader (K-828), a USB VID/PID (K-8), the smallest targets
(K-5), PS-ON (K-36), the MCU temperature sensor (K-114), saving the G-code
offset (K-379), saving calibrations to the config (K-422).
